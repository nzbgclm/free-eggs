//! ★ WorkBuddy 协议层。
//!
//! 硬约束（AGENTS.md #2）：本供应商的所有 URL、header 名、响应字段名只允许
//! 出现在本文件。其他模块只能通过本文件的公开函数访问网络。
//! 通用 HTTP 配置（UA、超时）在 `crate::net`，不放在这里。

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use serde_json::{Value, json};

use super::model::{
    AccountMeta, Attempt, AuthGrant, AuthPoll, AuthSession, CheckinStatus, ClaimReport, Credential,
    Credits, PackageExpiry, Profile, StatusReport, TravelBuddy, TravelClaim, TravelConfig,
    TravelRecords, TravelStatus,
};

// ---------- 端点（仅此文件） ----------
const AUTH_BASE: &str = "https://copilot.tencent.com";
const AUTH_HOST: &str = "copilot.tencent.com";
const STATE_PATH: &str = "/v2/plugin/auth/state?platform=workbuddy";
const TOKEN_PATH: &str = "/v2/plugin/auth/token";
const ACCOUNT_PATH: &str = "/v2/plugin/account";
const LOGIN_ACCOUNT_PATH: &str = "/v2/plugin/login/account";

/// (可读标签, path)。按顺序探测，先新版 activity-status，再旧版 checkin-status。
const STATUS_ENDPOINTS: &[(&str, &str)] = &[
    (
        "v2/checkin-activity-status",
        "/v2/billing/meter/checkin-activity-status",
    ),
    (
        "no-v2/checkin-activity-status",
        "/billing/meter/checkin-activity-status",
    ),
    ("v2/checkin-status", "/v2/billing/meter/checkin-status"),
    ("no-v2/checkin-status", "/billing/meter/checkin-status"),
];

/// (可读标签, path)：积分余额（个人套餐 summary；企业号走 enterprise usage）。
const SUMMARY_ENDPOINTS: &[(&str, &str)] = &[
    (
        "v2/resource-summary",
        "/v2/billing/meter/get-user-resource-summary",
    ),
    (
        "no-v2/resource-summary",
        "/billing/meter/get-user-resource-summary",
    ),
];
const FREE_PACKAGES_ENDPOINTS: &[(&str, &str)] = &[
    (
        "v2/free-packages",
        "/v2/billing/meter/get-user-resource-free-packages",
    ),
    (
        "no-v2/free-packages",
        "/billing/meter/get-user-resource-free-packages",
    ),
];
const ENTERPRISE_USAGE_ENDPOINTS: &[(&str, &str)] = &[
    (
        "v2/enterprise-usage",
        "/v2/billing/meter/get-enterprise-user-usage",
    ),
    (
        "no-v2/enterprise-usage",
        "/billing/meter/get-enterprise-user-usage",
    ),
];

const CLAIM_ENDPOINTS: &[(&str, &str)] = &[
    ("v2/daily-checkin", "/v2/billing/meter/daily-checkin"),
    ("no-v2/daily-checkin", "/billing/meter/daily-checkin"),
];

/// 桌面端与 Web 端的 X-Domain 可能不同；业务域未知时依次探测。
const DEFAULT_DOMAINS: &[&str] = &["www.workbuddy.cn", "www.codebuddy.cn", "www.codebuddy.ai"];

/// 轮询 token 时，登录尚未完成会返回 HTTP 200 + 这个业务码。
const LOGIN_PENDING_CODE: i64 = 11217;
/// daily-checkin 在「今天已签到」时的业务码（HTTP 400 携带）。
const ALREADY_CHECKED_IN_CODE: i64 = 10001;

// ---------- 授权 ----------

pub async fn begin_auth(client: &Client) -> Result<AuthSession> {
    let url = format!("{AUTH_BASE}{STATE_PATH}");
    let resp = no_auth_headers(client.post(&url))
        .header("X-Domain", AUTH_HOST)
        .json(&json!({}))
        .send()
        .await
        .with_context(|| format!("POST {url} 失败"))?;

    let http = resp.status().as_u16();
    let body = read_json(resp).await?;
    if http != 200 || !business_ok(&body) {
        bail!("申请 state 失败：HTTP {http} body={}", redact(&body));
    }

    let data = data_of(&body);
    let state =
        str_at(data, &["state"]).ok_or_else(|| anyhow!("响应缺少 state：{}", redact(&body)))?;
    let auth_url = str_at(data, &["authUrl", "auth_url", "url"])
        .ok_or_else(|| anyhow!("响应缺少 authUrl：{}", redact(&body)))?;
    Ok(AuthSession { state, auth_url })
}

/// 轮询一次 token。202/404 视为 pending，由调用方控制间隔与超时。
pub async fn poll_auth(client: &Client, state: &str) -> Result<AuthPoll> {
    let url = format!("{AUTH_BASE}{TOKEN_PATH}");
    let resp = no_auth_headers(client.get(&url))
        .header("X-Domain", AUTH_HOST)
        .query(&[("state", state)])
        .send()
        .await
        .with_context(|| format!("GET {url} 失败"))?;

    let http = resp.status().as_u16();
    if resp.status() == StatusCode::ACCEPTED || resp.status() == StatusCode::NOT_FOUND {
        return Ok(AuthPoll::Pending {
            http_status: http,
            code: None,
        });
    }

    let body = read_json(resp).await?;
    let code = code_of(&body);
    if http == 200 && code == Some(LOGIN_PENDING_CODE) {
        return Ok(AuthPoll::Pending {
            http_status: http,
            code,
        });
    }
    if http == 200
        && let Ok(grant) = grant_from_token_body(&body)
    {
        return Ok(AuthPoll::Grant(grant));
    }
    Ok(AuthPoll::Failed {
        http_status: http,
        message: redact(&body).to_string(),
    })
}

fn grant_from_token_body(body: &Value) -> Result<AuthGrant> {
    let holders = containers(body);
    let holder = holders
        .iter()
        .copied()
        .find(|v| token_str(v).is_some())
        .ok_or_else(|| anyhow!("token 响应里没有 accessToken：{}", redact(body)))?;

    let access_token = token_str(holder).expect("holder 已确认含 token");
    let refresh_token = str_at(holder, &["refreshToken", "refresh_token"]).unwrap_or_default();

    let token_expires_at = int_at(
        holder,
        &[
            "expiresAt",
            "expires_at",
            "tokenExpiresAt",
            "token_expires_at",
        ],
    )
    .map(to_epoch_ms)
    .or_else(|| int_at(holder, &["expiresIn", "expires_in"]).map(|secs| now_ms() + secs * 1000))
    .unwrap_or_else(|| now_ms() + 2_419_200_000);

    // 注意：refreshExpiresAt 是绝对时间戳，refreshExpiresIn 是相对秒数，
    // 两者不能走同一个 to_epoch_ms（否则 2591999 会被当成 1970 年）。
    let refresh_expires_at = int_at(holder, &["refreshExpiresAt", "refresh_expires_at"])
        .map(to_epoch_ms)
        .or_else(|| {
            int_at(holder, &["refreshExpiresIn", "refresh_expires_in"])
                .map(|secs| now_ms() + secs * 1000)
        })
        .unwrap_or_else(|| now_ms() + 2_591_999_000);

    let uid = first_str(&holders, &["uid", "userId", "user_id"]).or_else(|| jwt_sub(&access_token));
    let nickname = first_str(&holders, &["nickname", "name"]);
    let domain = first_str(&holders, &["domain"]);

    Ok(AuthGrant {
        credential: Credential {
            access_token,
            refresh_token,
            token_expires_at,
            refresh_expires_at,
        },
        uid,
        nickname,
        domain,
    })
}

/// 用 access token 取 profile。主路径失败时回退到带 state 的 login/account。
pub async fn fetch_profile(
    client: &Client,
    cred: &Credential,
    state: Option<&str>,
) -> Result<(Profile, Value)> {
    let url = format!("{AUTH_BASE}{ACCOUNT_PATH}");
    let resp = client
        .get(&url)
        .bearer_auth(&cred.access_token)
        .header("accept", "application/json")
        .header("X-Requested-With", "XMLHttpRequest")
        .header("X-Domain", AUTH_HOST)
        .send()
        .await
        .with_context(|| format!("GET {url} 失败"))?;

    let http = resp.status().as_u16();
    let body = read_json(resp).await?;
    if http == 200 && business_ok(&body) {
        let profile = profile_of(&body);
        if profile.uid.is_some() {
            return Ok((profile, body));
        }
    }

    let fallback_url = format!("{AUTH_BASE}{LOGIN_ACCOUNT_PATH}");
    let mut rb = client
        .get(&fallback_url)
        .bearer_auth(&cred.access_token)
        .header("accept", "application/json")
        .header("X-Requested-With", "XMLHttpRequest")
        .header("X-Domain", AUTH_HOST)
        .header("X-No-User-Id", "true")
        .header("X-No-Enterprise-Id", "true")
        .header("X-No-Department-Info", "true");
    if let Some(st) = state {
        rb = rb.query(&[("state", st)]);
    }
    let resp = rb
        .send()
        .await
        .with_context(|| format!("GET {fallback_url} 失败"))?;
    let http = resp.status().as_u16();
    let body = read_json(resp).await?;
    if http == 200 && business_ok(&body) {
        let profile = profile_of(&body);
        if profile.uid.is_some() {
            return Ok((profile, body));
        }
    }

    bail!(
        "获取 profile 失败：HTTP {http}（/v2/plugin/account 与 login/account 均未拿到 uid）body={}",
        redact(&body)
    )
}

// ---------- 签到状态 ----------

pub async fn status(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
) -> Result<StatusReport> {
    status_impl(client, meta, cred, false).await
}

/// 只走无 `/v2` 的旧路径（M0 §10 第 3 项验证用）。
pub async fn status_legacy(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
) -> Result<StatusReport> {
    status_impl(client, meta, cred, true).await
}

async fn status_impl(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
    legacy_only: bool,
) -> Result<StatusReport> {
    let endpoints: Vec<(&str, &str)> = if legacy_only {
        STATUS_ENDPOINTS
            .iter()
            .filter(|(label, _)| label.starts_with("no-v2"))
            .copied()
            .collect()
    } else {
        STATUS_ENDPOINTS.to_vec()
    };
    let domains = domains_for(meta);
    let mut attempts = Vec::new();
    let mut last = (0u16, endpoints[0].0, String::new(), Value::Null);

    for domain in &domains {
        for &(label, path) in &endpoints {
            let url = format!("https://{domain}{path}");
            let resp = business_headers(client.post(&url), &meta.uid, domain)
                .bearer_auth(&cred.access_token)
                .json(&json!({}))
                .send()
                .await
                .with_context(|| format!("POST {url} 失败"))?;

            let http = resp.status().as_u16();
            let body = read_json(resp).await?;
            attempts.push(Attempt {
                endpoint: label,
                domain: domain.clone(),
                http_status: http,
                code: code_of(&body),
                message: msg_of(&body).unwrap_or_default(),
            });
            last = (http, label, domain.clone(), data_of(&body).clone());

            if http == 200 && business_ok(&body) {
                let data = data_of(&body).clone();
                return Ok(StatusReport {
                    ok: true,
                    http_status: http,
                    endpoint: label,
                    domain: domain.clone(),
                    parsed: parse_status(&data),
                    data,
                    attempts,
                });
            }
        }
    }

    let (http, endpoint, domain, data) = last;
    Ok(StatusReport {
        ok: false,
        http_status: http,
        endpoint,
        domain,
        parsed: parse_status(&data),
        data,
        attempts,
    })
}

// ---------- 积分余额 ----------

/// 查询账号当前剩余积分（best-effort，失败由调用方忽略）。
pub async fn credits(client: &Client, meta: &AccountMeta, cred: &Credential) -> Result<Credits> {
    let domains = domains_for(meta);
    let mut last_error = None;
    for domain in &domains {
        if let Some(enterprise_id) = meta.enterprise_id.as_deref() {
            for &(_, path) in ENTERPRISE_USAGE_ENDPOINTS {
                let url = format!("https://{domain}{path}");
                match enterprise_credits(client, &url, &meta.uid, domain, cred, enterprise_id).await
                {
                    Ok(Some(credits)) => return Ok(credits),
                    Ok(None) => {}
                    Err(error) => last_error = Some(error),
                }
            }
        }
        for &(_, path) in SUMMARY_ENDPOINTS {
            let url = format!("https://{domain}{path}");
            match summary_credits(client, &url, &meta.uid, domain, cred).await {
                Ok(Some(credits)) => return Ok(credits),
                Ok(None) => {}
                Err(error) => last_error = Some(error),
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow!("未能查询到 WorkBuddy 积分余额")))
}

async fn summary_credits(
    client: &Client,
    url: &str,
    uid: &str,
    domain: &str,
    cred: &Credential,
) -> Result<Option<Credits>> {
    let resp = business_headers(client.post(url), uid, domain)
        .bearer_auth(&cred.access_token)
        .json(&json!({}))
        .send()
        .await
        .with_context(|| format!("POST {url} 失败"))?;
    let http = resp.status().as_u16();
    let body = read_json(resp).await?;
    if http != 200 || !business_ok(&body) {
        return Ok(None);
    }
    let packages = body
        .get("data")
        .and_then(|data| data.get("Packages"))
        .and_then(Value::as_array);
    let Some(packages) = packages else {
        return Ok(None);
    };
    let mut total = 0.0;
    let mut remaining = 0.0;
    for package in packages {
        total += capacity(package, "CycleTotalCapacity");
        remaining += capacity(package, "CycleRemainCapacity");
    }
    Ok(Some(Credits { remaining, total }))
}

async fn enterprise_credits(
    client: &Client,
    url: &str,
    uid: &str,
    domain: &str,
    cred: &Credential,
    enterprise_id: &str,
) -> Result<Option<Credits>> {
    let resp = business_headers(client.post(url), uid, domain)
        .bearer_auth(&cred.access_token)
        .header("X-Enterprise-Id", enterprise_id)
        .json(&json!({}))
        .send()
        .await
        .with_context(|| format!("POST {url} 失败"))?;
    let http = resp.status().as_u16();
    let body = read_json(resp).await?;
    if http != 200 {
        return Ok(None);
    }
    let data = body
        .get("data")
        .and_then(|d| d.get("data"))
        .unwrap_or_else(|| body.get("data").unwrap_or(&Value::Null));
    let limit = number(data, "limitNum");
    let used = number(data, "credit");
    match (limit, used) {
        (Some(limit), Some(used)) => Ok(Some(Credits {
            remaining: (limit - used).max(0.0),
            total: limit,
        })),
        _ => Ok(None),
    }
}

fn capacity(value: &Value, key: &str) -> f64 {
    value
        .get(key)
        .and_then(|item| {
            item.as_f64()
                .or_else(|| item.as_str().and_then(|text| text.parse().ok()))
        })
        .unwrap_or(0.0)
}

/// 各免费资源包的到期信息（积分明细页用）。
///
/// 两步：先调 summary 拿本账号的 `PackageCode` 列表，再调
/// `get-user-resource-free-packages` 查每个包的 `CycleEndTime`。
/// 只保留还有剩余（`CycleCapacityRemain > 0`）且未过期（`ExpiredTime` 为空）的包。
/// 该接口前置 WAF 会校验浏览器头，故这里额外带 Origin/Referer/UA/X-Requested-With。
pub async fn package_expiries(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
) -> Result<Vec<PackageExpiry>> {
    let domains = domains_for(meta);
    let mut last_error = None;
    for domain in &domains {
        // 1) 拿 PackageCode 列表（summary 接口的 Packages[].PackageCode）。
        let mut codes: Vec<String> = Vec::new();
        for &(_, path) in SUMMARY_ENDPOINTS {
            let url = format!("https://{domain}{path}");
            let resp = business_headers(client.post(&url), &meta.uid, domain)
                .bearer_auth(&cred.access_token)
                .json(&json!({}))
                .send()
                .await
                .with_context(|| format!("POST {url} 失败"))?;
            let http = resp.status().as_u16();
            let body = read_json(resp).await?;
            if http != 200 || !business_ok(&body) {
                continue;
            }
            if let Some(packages) = body
                .get("data")
                .and_then(|data| data.get("Packages"))
                .and_then(Value::as_array)
            {
                for package in packages {
                    if let Some(code) = package.get("PackageCode").and_then(Value::as_str) {
                        if !code.is_empty() && !codes.iter().any(|c| c == code) {
                            codes.push(code.to_string());
                        }
                    }
                }
            }
            if !codes.is_empty() {
                break;
            }
        }
        if codes.is_empty() {
            continue;
        }

        // 2) 查每个包的到期时间。
        for &(_, path) in FREE_PACKAGES_ENDPOINTS {
            let url = format!("https://{domain}{path}");
            let resp = business_headers(client.post(&url), &meta.uid, domain)
                .bearer_auth(&cred.access_token)
                .header("Origin", format!("https://{domain}"))
                .header("Referer", format!("https://{domain}/"))
                .header(
                    "User-Agent",
                    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
                     AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36",
                )
                .header("X-Requested-With", "XMLHttpRequest")
                .json(&json!({
                    "PackageCodes": codes,
                    "PageNumber": 1,
                    "PageSize": 100,
                }))
                .send()
                .await
                .with_context(|| format!("POST {url} 失败"))?;
            let http = resp.status().as_u16();
            let body = read_json(resp).await?;
            if http != 200 || !business_ok(&body) {
                last_error = Some(anyhow!("{url} 返回 HTTP {http}"));
                continue;
            }
            let accounts = body
                .get("data")
                .and_then(|data| data.get("Accounts"))
                .and_then(Value::as_array);
            let Some(accounts) = accounts else {
                continue;
            };
            let mut out = Vec::new();
            for account in accounts {
                let remain = capacity(account, "CycleCapacityRemain");
                let expired = account
                    .get("ExpiredTime")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                if remain <= 0.0 || expired {
                    continue;
                }
                let end = account
                    .get("CycleEndTime")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let Some(expire_at) = parse_local_millis(end) else {
                    continue;
                };
                // 标题优先用 grantReason（更可读），退回 PackageName。
                let reason = account
                    .get("AccountAttributes")
                    .and_then(Value::as_array)
                    .and_then(|attrs| {
                        attrs.iter().find_map(|attr| {
                            let key = attr.get("Key").and_then(Value::as_str)?;
                            if key == "grantReason" {
                                attr.get("Value").and_then(Value::as_str)
                            } else {
                                None
                            }
                        })
                    })
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .or_else(|| {
                        account
                            .get("PackageName")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string())
                    })
                    .unwrap_or_else(|| "免费资源包".to_string());
                out.push(PackageExpiry {
                    title: reason,
                    expire_at,
                    amount: remain,
                });
            }
            out.sort_by_key(|item| item.expire_at);
            return Ok(out);
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow!("未能查询到 WorkBuddy 资源包到期信息")))
}

/// 解析 `"2026-12-09 15:49:24"`（本地时间，无时区）为毫秒时间戳。
fn parse_local_millis(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let naive = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").ok()?;
    // 按本机本地时区解释。
    use chrono::TimeZone;
    let local = chrono::Local
        .from_local_datetime(&naive)
        .single()
        .or_else(|| chrono::Local.from_local_datetime(&naive).earliest())?;
    Some(local.timestamp_millis())
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(|item| {
        item.as_f64()
            .or_else(|| item.as_str().and_then(|text| text.parse().ok()))
    })
}

// ---------- 领取 ----------

pub async fn claim(client: &Client, meta: &AccountMeta, cred: &Credential) -> Result<ClaimReport> {
    claim_impl(client, meta, cred, false).await
}

/// 只走无 `/v2` 的旧路径（M0 §10 第 3 项验证用）。
pub async fn claim_legacy(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
) -> Result<ClaimReport> {
    claim_impl(client, meta, cred, true).await
}

async fn claim_impl(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
    legacy_only: bool,
) -> Result<ClaimReport> {
    let endpoints: Vec<(&str, &str)> = if legacy_only {
        CLAIM_ENDPOINTS
            .iter()
            .filter(|(label, _)| label.starts_with("no-v2"))
            .copied()
            .collect()
    } else {
        CLAIM_ENDPOINTS.to_vec()
    };
    let domains = domains_for(meta);
    let mut attempts = Vec::new();

    for domain in &domains {
        for (idx, &(label, path)) in endpoints.iter().enumerate() {
            let url = format!("https://{domain}{path}");
            let resp = business_headers(client.post(&url), &meta.uid, domain)
                .bearer_auth(&cred.access_token)
                .json(&json!({}))
                .send()
                .await
                .with_context(|| format!("POST {url} 失败"))?;

            let http = resp.status().as_u16();
            let body = read_json(resp).await?;
            attempts.push(Attempt {
                endpoint: label,
                domain: domain.clone(),
                http_status: http,
                code: code_of(&body),
                message: msg_of(&body).unwrap_or_default(),
            });

            // 只有「路由不存在」才换下一条路径；其他任何响应都立刻停下，
            // 避免同一次点击被发成两次领取。
            if (http == 404 || http == 405) && idx + 1 < endpoints.len() {
                continue;
            }

            let code = code_of(&body);
            let ok = http == 200 && business_ok(&body);
            let data = data_of(&body).clone();
            let declared = bool_at(&data, &["success", "claimed"]);
            let success = ok && declared.unwrap_or(true);
            let message = msg_of(&body).unwrap_or_else(|| {
                if ok {
                    "（响应没有 msg 字段）".to_string()
                } else {
                    format!("HTTP {http}")
                }
            });
            // 「今天已签到」是 HTTP 400 + code 10001，不是 success=false；
            // M2 的状态机必须把这两种表现都映射成 AlreadyCheckedIn。
            let already = (ok && !success) || code == Some(ALREADY_CHECKED_IN_CODE);
            let credit = int_at(&data, &["credit", "reward", "credits"]).unwrap_or(0);

            return Ok(ClaimReport {
                ok,
                http_status: http,
                endpoint: label,
                domain: domain.clone(),
                success,
                already,
                credit,
                message,
                data,
                attempts,
            });
        }
    }

    let last = attempts.last().cloned();
    Ok(ClaimReport {
        ok: false,
        http_status: last.as_ref().map(|a| a.http_status).unwrap_or(0),
        endpoint: last.as_ref().map(|a| a.endpoint).unwrap_or(""),
        domain: last.as_ref().map(|a| a.domain.clone()).unwrap_or_default(),
        success: false,
        already: false,
        credit: 0,
        message: "所有候选路径都返回 404/405".to_string(),
        data: Value::Null,
        attempts,
    })
}

// ---------- 打码 / 响应解析 ----------

/// 递归打码：key 里含 token/secret/password 的字符串值只保留前 4 后 4。
pub fn redact(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if is_secret_key(k) {
                    let masked = match v.as_str() {
                        Some(s) => json!(crate::model::mask(s)),
                        None => json!("****"),
                    };
                    out.insert(k.clone(), masked);
                } else {
                    out.insert(k.clone(), redact(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact).collect()),
        other => other.clone(),
    }
}

fn is_secret_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.contains("token") || k.contains("secret") || k.contains("password")
}

fn business_headers(rb: RequestBuilder, uid: &str, domain: &str) -> RequestBuilder {
    rb.header("accept", "application/json")
        .header("Content-Type", "application/json")
        .header("X-User-Id", uid)
        .header("X-Domain", domain)
}

fn no_auth_headers(rb: RequestBuilder) -> RequestBuilder {
    rb.header("accept", "application/json")
        .header("Content-Type", "application/json")
        .header("X-No-Authorization", "true")
        .header("X-No-User-Id", "true")
        .header("X-No-Enterprise-Id", "true")
        .header("X-No-Department-Info", "true")
}

fn domains_for(meta: &AccountMeta) -> Vec<String> {
    if meta.domain.trim().is_empty() {
        DEFAULT_DOMAINS.iter().map(|d| (*d).to_string()).collect()
    } else {
        vec![meta.domain.clone()]
    }
}

async fn read_json(resp: reqwest::Response) -> Result<Value> {
    let text = resp.text().await.context("读取响应体失败")?;
    Ok(serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({ "__non_json__": truncate(&text, 500) })))
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// 依次尝试 data.data / data.account / data / body。
fn containers(body: &Value) -> Vec<&Value> {
    let data = body.get("data");
    let mut out = Vec::new();
    if let Some(data) = data {
        if let Some(inner) = data.get("data") {
            out.push(inner);
        }
        if let Some(account) = data.get("account") {
            out.push(account);
        }
        out.push(data);
    }
    out.push(body);
    out.retain(|v| v.is_object());
    out
}

fn data_of(body: &Value) -> &Value {
    body.get("data").filter(|v| !v.is_null()).unwrap_or(body)
}

fn str_at(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(v) = value.get(*key)
            && let Some(s) = v.as_str()
            && !s.is_empty()
        {
            return Some(s.to_string());
        }
    }
    None
}

/// 文本字段，允许数字（例如 start_time 可能是时间戳）。
fn text_at(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(v) = value.get(*key) {
            if let Some(s) = v.as_str()
                && !s.is_empty()
            {
                return Some(s.to_string());
            }
            if let Some(n) = v.as_i64() {
                return Some(n.to_string());
            }
        }
    }
    None
}

fn int_at(value: &Value, keys: &[&str]) -> Option<i64> {
    for key in keys {
        if let Some(v) = value.get(*key) {
            if let Some(n) = v.as_i64() {
                return Some(n);
            }
            if let Some(s) = v.as_str()
                && let Ok(n) = s.parse::<i64>()
            {
                return Some(n);
            }
        }
    }
    None
}

fn bool_at(value: &Value, keys: &[&str]) -> Option<bool> {
    for key in keys {
        if let Some(v) = value.get(*key) {
            if let Some(b) = v.as_bool() {
                return Some(b);
            }
            if let Some(n) = v.as_i64() {
                return Some(n != 0);
            }
            if let Some(s) = v.as_str() {
                return Some(s == "true" || s == "1");
            }
        }
    }
    None
}

fn first_str(holders: &[&Value], keys: &[&str]) -> Option<String> {
    holders.iter().find_map(|h| str_at(h, keys))
}

fn code_of(body: &Value) -> Option<i64> {
    int_at(body, &["code"])
}

fn msg_of(body: &Value) -> Option<String> {
    str_at(body, &["msg", "message", "error", "errorMsg", "error_msg"])
}

fn business_ok(body: &Value) -> bool {
    matches!(code_of(body), None | Some(0) | Some(200))
}

fn token_str(value: &Value) -> Option<String> {
    str_at(value, &["accessToken", "access_token", "token"])
}

fn profile_of(body: &Value) -> Profile {
    let holders = containers(body);
    Profile {
        uid: first_str(&holders, &["uid", "userId", "user_id"]),
        nickname: first_str(&holders, &["nickname", "name"]),
        uin: int_at(data_of(body), &["uin", "uinNumber"])
            .map(|n| n.to_string())
            .or_else(|| first_str(&holders, &["uin"])),
        domain: first_str(&holders, &["domain"]),
        account_type: first_str(&holders, &["account_type", "accountType", "type"]),
        enterprise_id: first_str(&holders, &["enterprise_id", "enterpriseId"]),
    }
}

fn parse_status(data: &Value) -> CheckinStatus {
    CheckinStatus {
        active: bool_at(data, &["active", "is_active", "isActive"]).unwrap_or(true),
        checked_in: bool_at(
            data,
            &[
                "today_checked_in",
                "todayCheckedIn",
                "today_checked",
                "todayChecked",
            ],
        )
        .unwrap_or(false),
        streak_days: int_at(data, &["streak_days", "streakDays"]).unwrap_or(0),
        daily_credit: int_at(data, &["daily_credit", "dailyCredit"]).unwrap_or(0),
        today_credit: int_at(data, &["today_credit", "todayCredit"]).unwrap_or(0),
        total_credits: int_at(data, &["total_credits", "totalCredits"]).unwrap_or(0),
        start_time: text_at(data, &["start_time", "startTime"]).unwrap_or_default(),
        end_time: text_at(data, &["end_time", "endTime"]).unwrap_or_default(),
        theme_name: text_at(data, &["theme_name", "themeName"]).unwrap_or_default(),
        activity_name: text_at(data, &["activity_name", "activityName"]).unwrap_or_default(),
    }
}

// ---------- 其它工具 ----------

/// 从 authUrl 里推断业务域（跳过授权站点自身）。
pub fn domain_from_auth_url(auth_url: &str) -> Option<String> {
    let rest = auth_url.split("://").nth(1)?;
    let host = rest.split(['/', '?', '#']).next()?.trim();
    if host.is_empty() || host == AUTH_HOST || host.ends_with(".tencent.com") {
        return None;
    }
    Some(host.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 兼容秒/毫秒两种时间戳。
fn to_epoch_ms(raw: i64) -> i64 {
    if raw > 10_000_000_000 {
        raw
    } else {
        raw * 1000
    }
}

/// JWT payload 里的 sub 作为 uid 的最后兜底。
fn jwt_sub(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = b64url_decode(payload)?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    str_at(&value, &["sub"])
}

fn b64url_decode(input: &str) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(input.len() * 3 / 4 + 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for ch in input.bytes() {
        let val = match ch {
            b'A'..=b'Z' => (ch - b'A') as u32,
            b'a'..=b'z' => (ch - b'a' + 26) as u32,
            b'0'..=b'9' => (ch - b'0' + 52) as u32,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => continue,
            _ => return None,
        };
        acc = (acc << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            buf.push((acc >> bits) as u8);
        }
    }
    Some(buf)
}

// ---------- 宠物派出旅行（growth buddy travel） ----------

const BUDDY_INFO_PATH: &str = "/v2/activity/growth/buddy/info";
const TRAVEL_CONFIG_PATH: &str = "/v2/activity/growth/buddy/travel/config";
const TRAVEL_STATUS_PATH: &str = "/v2/activity/growth/buddy/travel/status";
const TRAVEL_DEPART_PATH: &str = "/v2/activity/growth/buddy/travel/depart";
const TRAVEL_CLAIM_PATH: &str = "/v2/activity/growth/buddy/travel/claim";
const TRAVEL_RECORDS_PATH: &str = "/v2/activity/growth/buddy/travel/records";

pub async fn travel_buddy(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
) -> Result<Option<TravelBuddy>> {
    let body = travel_request(client, meta, cred, Method::GET, BUDDY_INFO_PATH, None).await?;
    let buddy = data_of(&body).get("buddy").cloned();
    match buddy {
        Some(value) if !value.is_null() => Ok(serde_json::from_value(value).ok()),
        _ => Ok(None),
    }
}

pub async fn travel_config(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
) -> Result<TravelConfig> {
    let body = travel_request(client, meta, cred, Method::GET, TRAVEL_CONFIG_PATH, None).await?;
    serde_json::from_value(data_of(&body).clone()).context("解析旅行目的地配置失败")
}

pub async fn travel_status(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
) -> Result<TravelStatus> {
    let body = travel_request(client, meta, cred, Method::GET, TRAVEL_STATUS_PATH, None).await?;
    serde_json::from_value(data_of(&body).clone()).context("解析宠物旅行状态失败")
}

pub async fn travel_depart(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
    location_id: i64,
) -> Result<TravelStatus> {
    travel_request(
        client,
        meta,
        cred,
        Method::POST,
        TRAVEL_DEPART_PATH,
        Some(json!({ "location_id": location_id })),
    )
    .await?;
    travel_status(client, meta, cred).await
}

pub async fn travel_claim(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
) -> Result<TravelClaim> {
    let body = travel_request(
        client,
        meta,
        cred,
        Method::POST,
        TRAVEL_CLAIM_PATH,
        Some(json!({})),
    )
    .await?;
    let data = data_of(&body);
    Ok(TravelClaim {
        credit: number(data, "reward_credit").unwrap_or(0.0),
        message: msg_of(&body).unwrap_or_else(|| "领取成功".to_string()),
        data: data.clone(),
    })
}

pub async fn travel_records(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
    page: i64,
    page_size: i64,
) -> Result<TravelRecords> {
    let path = format!("{TRAVEL_RECORDS_PATH}?page={page}&page_size={page_size}");
    let body = travel_request(client, meta, cred, Method::GET, &path, None).await?;
    serde_json::from_value(data_of(&body).clone()).context("解析旅行记录失败")
}

async fn travel_request(
    client: &Client,
    meta: &AccountMeta,
    cred: &Credential,
    method: Method,
    path: &str,
    payload: Option<Value>,
) -> Result<Value> {
    let domains = domains_for(meta);
    let mut last_error = None;
    for domain in &domains {
        let url = format!("https://{domain}{path}");
        let request = if method == Method::GET {
            client.get(&url)
        } else {
            client.post(&url)
        };
        let mut rb = business_headers(request, &meta.uid, domain).bearer_auth(&cred.access_token);
        if let Some(payload) = &payload {
            rb = rb.json(payload);
        }
        let resp = rb
            .send()
            .await
            .with_context(|| format!("{method:?} {url} 失败"))?;
        let http = resp.status().as_u16();
        let body = read_json(resp).await?;
        if http == 200 && business_ok(&body) {
            return Ok(body);
        }
        if http == 401 {
            bail!("授权已失效（HTTP 401）");
        }
        last_error = Some(anyhow!(
            "HTTP {http} code={:?} {}",
            code_of(&body),
            msg_of(&body).unwrap_or_else(|| redact(&body).to_string())
        ));
    }
    Err(last_error.unwrap_or_else(|| anyhow!("未能请求宠物旅行接口")))
}

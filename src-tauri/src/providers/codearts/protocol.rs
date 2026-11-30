//! CodeArts（华为云）协议层。
//!
//! **本文件是唯一允许出现 CodeArts URL / header / 字段名的地方。**
//! 上层只调用这里的函数，不拼 URL、不认字段。
//!
//! 协议来源：只读分析 `/Applications/CodeArts.app` 的 app bundle 并用一次性
//! Node 脚本实测（2026-11-27）。未读取客户端数据目录，也未解密其会话文件。

use std::collections::BTreeMap;

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64URL};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use p256::SecretKey;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use rand::RngCore;
use reqwest::{Client, Url};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::model::{Balance, Credential, Credits, DeliveryData, Identity, TokenResponse};

// ---- 华为云/CodeArts 固定值 -------------------------------------------------

const PORTAL_ORIGIN: &str = "https://codearts.huaweicloud.com";
/// OAuth 回调完成后浏览器落回华为门户，避免展示本机页面。
pub fn portal_landing() -> String {
    format!("{PORTAL_ORIGIN}/portal/")
}
/// 换个华为云账号授权时，先让浏览器退出当前登录态，再由 authui 跳回新的授权地址。
///
/// authui 的 `/authui/logout?service=` 只是清掉 authui 侧会话再 302 到 service，
/// 而桌面浏览器里真正让「已登录直接放行」的是 id1 的 SSO 会话，所以先走 AMW 登出。
pub fn switch_account_url(auth_url: &str) -> String {
    format!(
        "{ID_ORIGIN}{LOGOUT_PATH}?service={authui_service}",
        authui_service = percent_encode(&format!(
            "{AUTH_ORIGIN}{AUTHUI_LOGOUT_PATH}?service={}",
            percent_encode(auth_url)
        ))
    )
}
const AUTHORIZE_PATH: &str = "/portal/authorize";
const AUTH_ORIGIN: &str = "https://auth.huaweicloud.com";
const AUTHUI_LOGOUT_PATH: &str = "/authui/logout";
const ID_ORIGIN: &str = "https://id1.cloud.huawei.com";
const LOGOUT_PATH: &str = "/AMW/logout";
const STS_ORIGIN: &str = "https://sts.cn-north-4.myhuaweicloud.com";
const TOKEN_PATH: &str = "/v1/oauth2/tokens";
const CALLER_IDENTITY_PATH: &str = "/v5/caller-identity";
const POLICY_ORIGIN: &str = "https://snap-access.cn-north-4.myhuaweicloud.com";
const BENEFIT_ORIGIN: &str = "https://opengw.developer.huaweicloud.com";
const BALANCE_PATH: &str = "/api/v1/user/tokens/balance";
const STATISTICS_PATH: &str = "/snap-manager/v1/statistics/plugin";
const DELIVERY_PATH: &str = "/v1/ops/delivery";
const CLAIM_PATH: &str = "/v1/ops/claim";
const CONFIRM_PATH: &str = "/v1/ops/confirm";

const CLIENT_ID: &str = "codearts";
const PLUGIN_NAME: &str = "snap_AIIDE";
const PLUGIN_VERSION: &str = "5.1.0";
/// delivery 的活动渠道参数。
const CHANNEL: &str = "DESKTOP";
/// 华为云策略中心要求签名的客户端标识（来自客户端 bundle，不是账号信息）。
const AGENT_TYPE: &str = "PromptCenter";
const LANGUAGE: &str = "zh-cn";
/// 每日签到活动的类型。
pub const DAILY_KIND: &str = "USER_LOGIN";

/// OAuth 回来时本地 HTTP server 监听的路径。
pub const CALLBACK_PATH: &str = "/oauth/callback";

// ---- 授权（PKCE + DPoP） ---------------------------------------------------

/// 浏览器里最终落到华为登录页的授权地址。
pub fn authorize_url(port: u16, challenge: &str, ticket: &str) -> String {
    format!(
        "{PORTAL_ORIGIN}{AUTHORIZE_PATH}?theme=2&locale=zh-cn&uri_scheme={CLIENT_ID}&client_id={CLIENT_ID}&port={port}&code_challenge={challenge}&code_challenge_method=SHA-256&ticket_id={ticket}&plugin-name={PLUGIN_NAME}&plugin-version={PLUGIN_VERSION}"
    )
}

pub fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}{CALLBACK_PATH}")
}

/// PKCE：verifier 与 S256 challenge，均 base64url（无 padding）。
pub fn pkce_pair() -> (String, String) {
    let verifier = B64URL.encode(random_bytes(48));
    let challenge = B64URL.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

/// 生成 DPoP 的 P-256 私钥（base64url）与其公钥 JWK。
pub fn new_dpop_secret() -> String {
    B64URL.encode(random_bytes(32))
}

/// 授权链接里的 ticket_id（仅用于串起一次登录，无业务含义）。
pub fn ticket() -> String {
    hex(&random_bytes(16))
}

pub fn dpop_public_jwk(secret_b64: &str) -> Result<Value> {
    let secret = secret_key(secret_b64)?;
    let point = secret.public_key().to_encoded_point(false);
    let x = point.x().ok_or_else(|| anyhow!("DPoP 公钥缺少 x"))?;
    let y = point.y().ok_or_else(|| anyhow!("DPoP 公钥缺少 y"))?;
    Ok(json!({
        "kty": "EC",
        "crv": "P-256",
        "x": B64URL.encode(x),
        "y": B64URL.encode(y),
    }))
}

/// 生成一个 ES256 的 DPoP JWT。`htu` 不含 query。
pub fn dpop_jwt(secret_b64: &str, htm: &str, htu: &str) -> Result<String> {
    let secret = secret_key(secret_b64)?;
    let header = json!({
        "alg": "ES256",
        "typ": "dpop+jwt",
        "jwk": dpop_public_jwk(secret_b64)?,
    });
    let payload = json!({
        "htm": htm,
        "htu": htu,
        "iat": Utc::now().timestamp(),
        "jti": hex(&random_bytes(16)),
    });
    let signing_input = format!(
        "{}.{}",
        B64URL.encode(serde_json::to_vec(&header)?),
        B64URL.encode(serde_json::to_vec(&payload)?)
    );
    let signing_key = SigningKey::from_bytes(&secret.to_bytes())
        .map_err(|err| anyhow!("DPoP 私钥不可用: {err}"))?;
    let signature: Signature = signing_key.sign(signing_input.as_bytes());
    Ok(format!(
        "{signing_input}.{}",
        B64URL.encode(signature.to_bytes())
    ))
}

fn secret_key(secret_b64: &str) -> Result<SecretKey> {
    let bytes = B64URL
        .decode(secret_b64)
        .context("DPoP 私钥不是合法 base64url")?;
    SecretKey::from_slice(&bytes).context("DPoP 私钥不是合法 P-256 key")
}

// ---- OAuth token 交换 ------------------------------------------------------

/// 用一次性 code 换临时 AK/SK。
pub async fn exchange_code(
    client: &Client,
    code: &str,
    verifier: &str,
    dpop_secret_b64: &str,
    port: u16,
) -> Result<TokenResponse> {
    let dpop = dpop_jwt(dpop_secret_b64, "POST", &token_url())?;
    let form = [
        ("client_id", CLIENT_ID),
        ("code", code),
        ("code_verifier", verifier),
        ("grant_type", "authorization_code"),
        ("redirect_uri", &redirect_uri(port)),
    ];
    let response = client
        .post(token_url())
        .header("DPoP", dpop)
        .form(&form)
        .send()
        .await
        .context("请求华为云 token 接口失败")?;
    parse_token_response(response).await
}

/// 用 refresh_token 续期（华为的 refresh token 与 DPoP 密钥绑定）。
pub async fn refresh(
    client: &Client,
    refresh_token: &str,
    dpop_secret_b64: &str,
) -> Result<TokenResponse> {
    let dpop = dpop_jwt(dpop_secret_b64, "POST", &token_url())?;
    let form = [
        ("client_id", CLIENT_ID),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    let response = client
        .post(token_url())
        .header("DPoP", dpop)
        .form(&form)
        .send()
        .await
        .context("请求华为云 token 刷新失败")?;
    parse_token_response(response).await
}

fn token_url() -> String {
    format!("{STS_ORIGIN}{TOKEN_PATH}")
}

async fn parse_token_response(response: reqwest::Response) -> Result<TokenResponse> {
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!(
            "华为云 token 接口返回 HTTP {}: {}",
            status.as_u16(),
            truncate(&body)
        );
    }
    serde_json::from_str(&body).context("华为云 token 响应不是预期 JSON")
}

// ---- 已登录接口（AK/SK 签名） ---------------------------------------------

/// `GET /v5/caller-identity`：拿账号 id 与显示名。
pub async fn identity(client: &Client, credential: &Credential) -> Result<Identity> {
    let (status, body) = signed_get(
        client,
        credential,
        &format!("{STS_ORIGIN}{CALLER_IDENTITY_PATH}"),
    )
    .await?;
    let value: Value = serde_json::from_str(&body)
        .with_context(|| format!("caller-identity 响应不是 JSON（HTTP {status}）"))?;
    if !(200..300).contains(&status) {
        bail!(
            "caller-identity 返回 HTTP {status}: {}",
            truncate(value.to_string().as_str())
        );
    }
    let uid = value
        .get("principal_id")
        .or_else(|| value.get("user_id"))
        .or_else(|| value.get("account_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("caller-identity 里找不到账号 id"))?
        .to_string();
    // 华为云有时把 user_name 也填成 principal_urn（iam::<tenant>:user:naozi_），
    // 展示时只留最后一段。
    let fancy = |raw: &str| {
        raw.rsplit([':', '/'])
            .next()
            .filter(|part| !part.is_empty())
            .unwrap_or(raw)
            .to_string()
    };
    let name = value
        .get("user_name")
        .and_then(Value::as_str)
        .or_else(|| value.get("principal_urn").and_then(Value::as_str))
        .map(fancy)
        .unwrap_or_default();
    Ok(Identity {
        uid,
        name,
        raw: value,
    })
}

/// `GET /v1/ops/delivery?channel=DESKTOP`：活动列表（含每日签到）。
pub async fn delivery(client: &Client, credential: &Credential) -> Result<(DeliveryData, Value)> {
    let url = format!("{POLICY_ORIGIN}{DELIVERY_PATH}?channel={CHANNEL}");
    let (status, body) = signed_get(client, credential, &url).await?;
    let value: Value = serde_json::from_str(&body)
        .with_context(|| format!("delivery 响应不是 JSON（HTTP {status}）"))?;
    let code = value.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        bail!(
            "delivery 业务错误 HTTP {status} code={code}: {} raw={}",
            message_of(&value),
            truncate(&body)
        );
    }
    let data = value
        .get("data")
        .cloned()
        .ok_or_else(|| anyhow!("delivery 响应缺少 data"))?;
    let parsed: DeliveryData =
        serde_json::from_value(data).context("delivery data 结构不符合预期")?;
    Ok((parsed, value))
}

pub async fn credits(client: &Client, credential: &Credential) -> Result<(Credits, Value)> {
    let url = format!("{POLICY_ORIGIN}{STATISTICS_PATH}");
    let (status, body) = signed_get(client, credential, &url).await?;
    let value: Value = serde_json::from_str(&body)
        .with_context(|| format!("credits 响应不是 JSON（HTTP {status}）"))?;
    let metrics = value
        .get("metrics")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if metrics.is_empty() {
        bail!(
            "credits 响应缺少 metrics（HTTP {status}）raw={}",
            truncate(&body)
        );
    }
    let credit = metrics
        .iter()
        .find(|m| m.get("name").and_then(Value::as_str) == Some("usageTotalPackageCredit"))
        .or_else(|| {
            metrics
                .iter()
                .find(|m| number(m, &["package_credit_remain"]).is_some())
        });
    let remaining = credit.and_then(|m| number(m, &["package_credit_remain"]));
    let total = credit.and_then(|m| number(m, &["package_credit_amount"]));
    let used = credit.and_then(|m| number(m, &["package_credit_used"]));
    let package = value
        .get("package")
        .and_then(|pkg| {
            pkg.get("package_name_cn")
                .or_else(|| pkg.get("package_name_en"))
                .and_then(Value::as_str)
        })
        .map(str::to_string);
    Ok((
        Credits {
            remaining,
            used,
            total,
            package,
        },
        value,
    ))
}

pub async fn balance(client: &Client, credential: &Credential) -> Result<(Balance, Value)> {
    let url = format!("{BENEFIT_ORIGIN}{BALANCE_PATH}");
    let (status, body) = signed_get(client, credential, &url).await?;
    let value: Value = serde_json::from_str(&body)
        .with_context(|| format!("balance 响应不是 JSON（HTTP {status}）"))?;
    let error_code = value
        .get("error_code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if error_code != "0000" {
        bail!(
            "balance 业务错误 HTTP {status} error_code={error_code}: {} raw={}",
            value
                .get("error_msg")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            truncate(&body)
        );
    }
    let result = value.get("result").cloned().unwrap_or(Value::Null);
    let used = number(&result, &["used_amount", "usedAmount", "used_tokens"]);
    let total = number(&result, &["total_quota", "totalQuota", "total_tokens"]);
    let remaining = match (used, total) {
        (Some(used), Some(total)) => Some((total - used).max(0.0)),
        _ => None,
    };
    Ok((
        Balance {
            used,
            total,
            remaining,
        },
        value,
    ))
}

fn number(value: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| {
        let item = value.get(*key)?;
        item.as_f64()
            .or_else(|| item.as_str().and_then(|text| text.parse().ok()))
    })
}

/// `POST /v1/ops/claim`：领取。返回 HTTP 状态与原始 JSON，由上层判成功/已领。
pub async fn claim(
    client: &Client,
    credential: &Credential,
    campaign_id: i64,
) -> Result<(u16, Value)> {
    let body = json!({
        "campaignId": campaign_id,
        "idempotentKey": format!("claim_{campaign_id}_{}", now_ms()),
        "channel": CHANNEL,
    });
    signed_post_json(
        client,
        credential,
        &format!("{POLICY_ORIGIN}{CLAIM_PATH}"),
        &body,
    )
    .await
}

/// `POST /v1/ops/confirm`：确认领取结果（客户端在 claim 后立刻调用）。
pub async fn confirm(
    client: &Client,
    credential: &Credential,
    user_benefit_id: i64,
) -> Result<(u16, Value)> {
    let body = json!({ "userBenefitId": user_benefit_id });
    signed_post_json(
        client,
        credential,
        &format!("{POLICY_ORIGIN}{CONFIRM_PATH}"),
        &body,
    )
    .await
}

// ---- SDK-HMAC-SHA256 签名 -------------------------------------------------

async fn signed_get(client: &Client, credential: &Credential, url: &str) -> Result<(u16, String)> {
    let (authorization, date, host) = sign("GET", url, &BTreeMap::new(), "", credential)?;
    let response = client
        .get(url)
        .header("Host", host)
        .header("X-Sdk-Date", date)
        .header("X-Security-Token", &credential.security_token)
        .header("Agent-Type", AGENT_TYPE)
        .header("X-Language", LANGUAGE)
        .header("Authorization", authorization)
        .send()
        .await
        .context("请求 CodeArts 接口失败")?;
    read_response(response).await
}

async fn signed_post_json(
    client: &Client,
    credential: &Credential,
    url: &str,
    body: &Value,
) -> Result<(u16, Value)> {
    let body_text = serde_json::to_string(body)?;
    let mut headers = BTreeMap::new();
    headers.insert(
        "content-type".to_string(),
        "application/json; charset=utf-8".to_string(),
    );
    let (authorization, date, host) = sign("POST", url, &headers, &body_text, credential)?;
    let response = client
        .post(url)
        .header("Host", host)
        .header("X-Sdk-Date", date)
        .header("X-Security-Token", &credential.security_token)
        .header("Agent-Type", AGENT_TYPE)
        .header("X-Language", LANGUAGE)
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Authorization", authorization)
        .body(body_text)
        .send()
        .await
        .context("请求 CodeArts 接口失败")?;
    let status = response.status().as_u16();
    let text = response.text().await.unwrap_or_default();
    let value = serde_json::from_str(&text).with_context(|| {
        format!(
            "CodeArts 响应不是 JSON（HTTP {status}）: {}",
            truncate(&text)
        )
    })?;
    Ok((status, value))
}

async fn read_response(response: reqwest::Response) -> Result<(u16, String)> {
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    Ok((status, body))
}

/// 生成签名头。返回 `(Authorization, X-Sdk-Date, host)`。
fn sign(
    method: &str,
    url: &str,
    extra_headers: &BTreeMap<String, String>,
    body: &str,
    credential: &Credential,
) -> Result<(String, String, String)> {
    let parsed = Url::parse(url).context("签名 URL 不合法")?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("签名 URL 缺少 host"))?
        .to_string();
    let date = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();

    let mut headers = extra_headers.clone();
    headers.insert("host".to_string(), host.clone());
    headers.insert("x-sdk-date".to_string(), date.clone());
    headers.insert(
        "x-security-token".to_string(),
        credential.security_token.clone(),
    );

    let canonical_uri = canonical_uri(parsed.path());
    let canonical_query = canonical_query(&parsed);
    let (canonical_headers, signed_headers) = canonical_headers(&headers);
    let payload_hash = sha256_hex(body.as_bytes());

    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let string_to_sign = format!(
        "SDK-HMAC-SHA256\n{date}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let signature = hmac_sha256_hex(
        credential.secret_access_key.as_bytes(),
        string_to_sign.as_bytes(),
    );
    let authorization = format!(
        "SDK-HMAC-SHA256 Access={}, SignedHeaders={signed_headers}, Signature={signature}",
        credential.access_key_id
    );
    Ok((authorization, date, host))
}

/// 每个 path 段单独 percent-encode，并以 `/` 结尾。
fn canonical_uri(path: &str) -> String {
    let encoded: Vec<String> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(percent_encode)
        .collect();
    format!("/{}/", encoded.join("/"))
}

fn canonical_query(url: &Url) -> String {
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| (percent_encode(&key), percent_encode(&value)))
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn canonical_headers(headers: &BTreeMap<String, String>) -> (String, String) {
    let mut lines = String::new();
    let mut names = Vec::new();
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        lines.push_str(&format!("{name}:{}\n", value.trim()));
        names.push(name);
    }
    let signed = names.join(";");
    (lines, signed)
}

/// Huawei 的 canonical 编码：除 ALPHA / DIGIT / `-_.~` 外全部 %XX（大写）。
fn percent_encode(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let ch = *byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            output.push(ch);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

// ---- 小工具 ---------------------------------------------------------------

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn parse_expiry(value: &str) -> Result<i64> {
    Ok(DateTime::parse_from_rfc3339(value)
        .context("华为云 expiration 不是 RFC3339")?
        .timestamp_millis())
}

pub fn message_of(value: &Value) -> String {
    value
        .get("message")
        .or_else(|| value.get("msg"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub fn truncate(input: &str) -> String {
    const LIMIT: usize = 300;
    input.chars().take(LIMIT).collect()
}

fn random_bytes(length: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; length];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

fn sha256_hex(input: &[u8]) -> String {
    hex(&Sha256::digest(input))
}

fn hmac_sha256_hex(key: &[u8], input: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC 接受任意长度密钥");
    mac.update(input);
    hex(&mac.finalize().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_account_logs_out_before_authorizing() {
        let authorize = authorize_url(51234, "challenge", "ticket");
        let url = switch_account_url(&authorize);
        assert!(url.starts_with("https://id1.cloud.huawei.com/AMW/logout?service="));
        // 两层 service：AMW 登出 -> authui 登出 -> 授权地址，所以授权地址里的 `:` 是 `%253A`。
        assert!(
            url.contains("%3Fservice%3Dhttps%253A%252F%252Fcodearts.huaweicloud.com"),
            "{url}"
        );
        assert!(
            url.contains("%252Fportal%252Fauthorize%253Ftheme%253D2"),
            "{url}"
        );
        assert!(url.ends_with("%2526plugin-version%253D5.1.0"), "{url}");
        assert!(!url.contains("%26client_id%253Dcodearts="), "{url}");
    }

    #[test]
    fn switch_account_keeps_the_authorize_parameters() {
        let authorize = authorize_url(51234, "challenge", "ticket");
        let url = switch_account_url(&authorize);
        for part in [
            "port%253D51234",
            "ticket_id%253Dticket",
            "code_challenge%253Dchallenge",
            "code_challenge_method%253DSHA-256",
        ] {
            assert!(url.contains(part), "{part} missing in {url}");
        }
    }
}

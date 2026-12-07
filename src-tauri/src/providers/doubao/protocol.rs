//! 豆包（Doubao）协议层。
//!
//! **本文件是唯一允许出现豆包 URL / header / 字段名的地方。**
//! 协议来源：2026-11-27 只读抓包（Chromium CDP）并实测；未读取客户端数据目录。
//!
//! 鉴权是 `www.doubao.com` 的 Cookie；签到奖励是 200 额度（quota），
//! 接口按天幂等。

use anyhow::{Context, Result, anyhow};
use rand::Rng;
use reqwest::Client;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::model::{CheckinData, Credential, LandingData, ProfileData, QuotaExpiry};

const ORIGIN: &str = "https://www.doubao.com";
const LANDING_PATH: &str = "/alice/ug/campaign/landing/get";
const CHECKIN_PATH: &str = "/alice/ug/campaign/landing/checkin";
const QUOTA_PATH: &str = "/alice/commerce/sale/subscription/quota/summary/";
const PROFILE_PATH: &str = "/alice/profile/self";

const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36 SamanthaDoubao/2.37.18";

/// 登录窗口用的桌面浏览器 UA。
///
/// 必须在 WebView 里显式设置：iOS 的 WKWebView 默认用 iPhone UA，豆包会渲染成
/// 手机版页面，而手机版登录流程下发的 Cookie 形态和接口要的桌面端不一致。
/// 这里用不带 `SamanthaDoubao` 后缀的普通桌面 Chrome UA，让页面走网页版登录。
pub fn desktop_user_agent() -> &'static str {
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36"
}

/// 登录窗口用的 iPhone Safari UA。
///
/// 手机版网页版登录同样会下发 `sessionid` / `multi_sids`，而且页面布局在手机屏
/// 上完整可操作——比在窄屏里塞电脑版页面可靠得多。
pub fn mobile_user_agent() -> &'static str {
    "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1"
}

/// iOS 登录窗口注入的脚本：让页面避开刘海/状态栏与底部 Home 指示条。
///
/// 窗口铺满整屏时，页面顶部的「下载应用 / 登录」会被状态栏压住。这里给
/// `body` 加上安全区内边距，并把 `body` 高度限制在可视区内，避免内容被裁掉。
pub const SAFE_AREA_SCRIPT: &str = r#"
(function () {
  function apply() {
    var style = document.createElement('style');
    style.textContent = [
      'html, body { box-sizing: border-box !important; }',
      'body {',
      '  padding-top: env(safe-area-inset-top) !important;',
      '  padding-bottom: env(safe-area-inset-bottom) !important;',
      '  padding-left: env(safe-area-inset-left) !important;',
      '  padding-right: env(safe-area-inset-right) !important;',
      '}'
    ].join('\n');
    (document.head || document.documentElement).appendChild(style);
  }
  if (document.head) apply();
  else document.addEventListener('DOMContentLoaded', apply);
})();

"#;

const REFERER: &str = "chrome://doubao-chat/";
const ACCEPT: &str = "application/json, text/plain, */*";

const AID: &str = "582478";
const VERSION_CODE: &str = "20800";
const PC_VERSION: &str = "2.37.18";
const RUNTIME_VERSION: &str = "3.46.11";
const CHROMIUM_VERSION: &str = "147.0.7727.149";

/// 未登录/登录过期时服务端返回的业务码。
const AUTH_EXPIRED_CODE: i64 = 710012001;

/// 从 Cookie 里解析豆包 user_id（`multi_sids` 形如 `<uid>%<base64>`）。
pub fn uid_from_cookie(cookie: &str) -> String {
    for part in cookie.split(';') {
        let mut pieces = part.splitn(2, '=');
        let name = pieces.next().unwrap_or("").trim();
        let value = pieces.next().unwrap_or("");
        if name == "multi_sids"
            && let Some(uid) = first_digit_run(value)
        {
            return uid;
        }
    }
    // 兜底：Cookie 里没有 multi_sids 时用哈希，保证同一 Cookie 得到同一账号 id。
    let digest = Sha256::digest(cookie.as_bytes());
    format!("cookie-{}", hex(&digest[..8]))
}

fn first_digit_run(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut start = None;
    for (index, byte) in bytes.iter().enumerate() {
        if byte.is_ascii_digit() {
            start.get_or_insert(index);
        } else if let Some(begin) = start.take() {
            let len = index - begin;
            if (15..=20).contains(&len) {
                return Some(value[begin..index].to_string());
            }
        }
    }
    if let Some(begin) = start {
        let run = &value[begin..];
        if (15..=20).contains(&run.len()) {
            return Some(run.to_string());
        }
    }
    None
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digits(len: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| char::from(b'0' + rng.gen_range(0..10)))
        .collect()
}

fn uuid_like() -> String {
    format!(
        "{}-{}-{}-{}-{}",
        digits(8),
        digits(4),
        digits(4),
        digits(4),
        digits(12)
    )
}

fn endpoint_url(path: &str, device_id: &str) -> Result<reqwest::Url> {
    let mut url = reqwest::Url::parse(&format!("{ORIGIN}{path}"))?;
    let web_id = digits(19);
    let tab_id = uuid_like();
    let fp = format!("verify_{device_id}");
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in [
            ("aid", AID),
            ("device_platform", "web"),
            ("version_code", VERSION_CODE),
            ("pc_version", PC_VERSION),
            ("doubao_device_platform", "desktop"),
            ("pkg_type", "release_version"),
            ("region", "CN"),
            ("sys_region", "CN"),
            ("samantha_web", "1"),
            ("web_platform", "desktop"),
            ("use-olympus-account", "1"),
            ("runtime", "web"),
            ("runtime_version", RUNTIME_VERSION),
            ("client_platform", "pc_client"),
            ("chromium_version", CHROMIUM_VERSION),
            ("channel", "mac_official"),
        ] {
            query.append_pair(key, value);
        }
        query.append_pair("device_id", device_id);
        query.append_pair("tea_uuid", device_id);
        query.append_pair("web_id", &web_id);
        query.append_pair("web_tab_id", &tab_id);
        query.append_pair("fp", &fp);
    }
    Ok(url)
}

async fn post(client: &Client, cookie: &str, path: &str, device_id: &str) -> Result<Value> {
    post_json(client, cookie, path, device_id, json!({})).await
}

async fn post_json(
    client: &Client,
    cookie: &str,
    path: &str,
    device_id: &str,
    body: Value,
) -> Result<Value> {
    let url = endpoint_url(path, device_id)?;
    let response = client
        .post(url)
        .header(reqwest::header::COOKIE, cookie)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .header(reqwest::header::ACCEPT, ACCEPT)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::REFERER, REFERER)
        .json(&body)
        .send()
        .await
        .context("请求豆包接口失败")?;
    let status = response.status();
    let text = response.text().await.context("读取豆包响应失败")?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("豆包响应不是 JSON（HTTP {status}）"))?;
    let code = value["code"].as_i64().unwrap_or(-1);
    if code == AUTH_EXPIRED_CODE {
        return Err(anyhow!("豆包登录已过期，请重新粘贴 Cookie（code={code}）"));
    }
    if code != 0 {
        let message = value["msg"].as_str().unwrap_or("").to_string();
        let message = if message.is_empty() {
            value["message"].as_str().unwrap_or("未知错误").to_string()
        } else {
            message
        };
        return Err(anyhow!("豆包接口返回 code={code}：{message}"));
    }
    Ok(value)
}

/// 查询落地页（签到前会返回 daily_signin 卡片）。
pub async fn landing(client: &Client, credential: &Credential) -> Result<(LandingData, Value)> {
    let value = post(
        client,
        &credential.cookie,
        LANDING_PATH,
        &credential.device_id,
    )
    .await?;
    let data = serde_json::from_value::<LandingData>(value["data"].clone())
        .context("解析豆包落地页失败")?;
    Ok((data, value))
}

/// 签到；返回解析后的 data 与原始响应。
pub async fn checkin(client: &Client, credential: &Credential) -> Result<(CheckinData, Value)> {
    let value = post(
        client,
        &credential.cookie,
        CHECKIN_PATH,
        &credential.device_id,
    )
    .await?;
    let data = serde_json::from_value::<CheckinData>(value["data"].clone())
        .context("解析豆包签到响应失败")?;
    Ok((data, value))
}

/// 查询活动赠送额度余额（额度不是积分）。
pub async fn credits(
    client: &Client,
    credential: &Credential,
) -> Result<crate::providers::workbuddy::model::Credits> {
    let (credits, _) = credits_detail(client, credential).await?;
    Ok(credits)
}

/// 查询额度余额 + 到期明细（积分明细页用）。
pub async fn credits_detail(
    client: &Client,
    credential: &Credential,
) -> Result<(
    crate::providers::workbuddy::model::Credits,
    Vec<QuotaExpiry>,
)> {
    let value = post_json(
        client,
        &credential.cookie,
        QUOTA_PATH,
        &credential.device_id,
        json!({ "product_line": "membership" }),
    )
    .await?;
    let data = &value["data"];
    // 豆包额度接口的字段名在不同版本里出现过 `quota_remaining_amount` /
    // `quota_balance_amount` 两种写法，这里都认；取不到时返回 None，
    // 让列表显示「N 个账号」而不是误报「总剩余 0」。
    let remaining = optional_number(&data["quota_remaining_amount"])
        .or_else(|| optional_number(&data["quota_balance_amount"]))
        .or_else(|| optional_number(&data["remaining_amount"]))
        .unwrap_or(0.0);
    let total = data["quota_blance_usage"]
        .as_array()
        .or_else(|| data["quota_balance_usage"].as_array())
        .and_then(|items| items.first())
        .map(|item| number(&item["total_amount"]))
        .unwrap_or(0.0);
    // 到期明细在 incentive_quota_section.window_limit_groups 里：每组一个
    // `feature_group_name`，其 `window_limits[].end_time`（毫秒）是这批额度
    // 的到期时间。其他供应商的接口都没有到期字段，明细页只豆包有数据。
    let mut expiring: Vec<QuotaExpiry> = data["incentive_quota_section"]["window_limit_groups"]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .flat_map(|group| {
                    let title = group["feature_group_name"]
                        .as_str()
                        .unwrap_or("赠送额度")
                        .to_string();
                    group["window_limits"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|window| {
                            let expire_at = window["end_time"].as_i64()?;
                            if expire_at <= 0 {
                                return None;
                            }
                            // 每个 window 自带 total_amount / used_amount，
                            // 两者之差就是到期时会失效的额度。
                            let amount = optional_number(&window["total_amount"]).map(|total| {
                                (total - optional_number(&window["used_amount"]).unwrap_or(0.0))
                                    .max(0.0)
                            });
                            Some(QuotaExpiry {
                                title: title.clone(),
                                expire_at,
                                amount,
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .collect()
        })
        .unwrap_or_default();
    expiring.sort_by_key(|entry| entry.expire_at);
    Ok((
        crate::providers::workbuddy::model::Credits { remaining, total },
        expiring,
    ))
}

/// 在豆包登录窗的页面里执行的 JS。
///
/// `POST /alice/profile/self` 需要 URL 上的 `msToken`（前端 JS 动态生成），
/// Rust 侧只有 Cookie 造不出来（会返回 `710010202 系统错误`）。所以在页面
/// 上下文里直接 `fetch`，让页面自己带上 msToken。结果写进 `document.title`，
/// Rust 侧轮询 `window.title()` 读取——不碰原生视图、不挂 on_navigation，
/// 避开之前两次崩溃。
///
/// 返回的 title 形如 `__FREE_EGGS_PROFILE__<json>`，json 是接口原始响应。
pub fn profile_probe_script() -> String {
    format!(
        r#"
(function () {{
  var done = false;
  function report(payload) {{
    if (done) return;
    done = true;
    // iOS 的 WKWebView 里 document.title 不会同步到 window.title()，改用 cookie
    // 回传：Rust 侧本来就在轮询 window.cookies() 读登录态，这条通道在 iOS 上可靠。
    document.cookie = '__fe_profile=' + encodeURIComponent(payload) + '; path=/; max-age=120';
  }}
  try {{
    fetch('{PROFILE_PATH}', {{
      method: 'POST',
      credentials: 'include',
      headers: {{ 'Content-Type': 'application/json' }},
      body: '{{}}'
    }}).then(function (r) {{ return r.text(); }})
      .then(function (text) {{ report(text); }})
      .catch(function (e) {{ report(JSON.stringify({{ error: String(e) }})); }});
  }} catch (e) {{
    report(JSON.stringify({{ error: String(e) }}));
  }}
}})();
"#
    )
}

/// 从页面回传的 title 里解析 `ProfileData`；不是我们的标记就返回 `None`。
pub fn parse_profile_title(title: &str) -> Option<Result<ProfileData>> {
    let payload = title.strip_prefix("__FREE_EGGS_PROFILE__")?;
    let value: Value = match serde_json::from_str(payload) {
        Ok(value) => value,
        Err(err) => return Some(Err(anyhow!("解析豆包 profile 响应失败：{err}"))),
    };
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Some(Err(anyhow!("页面内请求豆包 profile 失败：{error}")));
    }
    let code = value["code"].as_i64().unwrap_or(-1);
    if code != 0 {
        let message = value["msg"].as_str().unwrap_or("未知错误");
        return Some(Err(anyhow!("豆包 profile 接口返回 code={code}：{message}")));
    }
    Some(
        serde_json::from_value::<ProfileData>(value["data"].clone())
            .context("解析豆包 profile 字段失败"),
    )
}

/// 允许直接粘贴 DevTools 的整段 `Cookie:` 头（可能带前缀与换行）。
pub fn normalize_cookie(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix("Cookie:")
        .or_else(|| trimmed.strip_prefix("cookie:"))
        .unwrap_or(trimmed)
        .trim();
    without_prefix
        .replace("\r\n", "; ")
        .replace('\n', "; ")
        .replace("; ;", ";")
}

/// 额度接口把数字序列化成字符串，这里两种都接受。
fn number(value: &Value) -> f64 {
    optional_number(value).unwrap_or(0.0)
}

/// 与 `number` 相同，但字段缺失时返回 `None`，用于区分「0」和「没这个字段」。
fn optional_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

/// 用一条 Cookie 验证登录并生成凭证。
pub async fn login(client: &Client, cookie: &str) -> Result<(String, Credential)> {
    let cookie = normalize_cookie(cookie);
    if cookie.is_empty() {
        return Err(anyhow!("Cookie 不能为空"));
    }
    let credential = Credential {
        cookie: cookie.to_owned(),
        device_id: digits(16),
    };
    let (_data, _raw) = landing(client, &credential).await?;
    Ok((uid_from_cookie(&cookie), credential))
}

/// 用一条 Cookie 判断它属于哪个豆包账号（只读，不签到、不建账号）。
///
/// `login` 会顺带请求落地页做校验；这里只需要 uid，供登录窗口轮询时判断
/// 「当前 Cookie 是不是已经加过的那个账号」——是的话就继续等用户换号登录。
pub fn account_uid(cookie: &str) -> Option<String> {
    let cookie = normalize_cookie(cookie);
    if cookie.is_empty() {
        return None;
    }
    let uid = uid_from_cookie(&cookie);
    if uid.starts_with("cookie-") {
        None
    } else {
        Some(uid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_uid_from_multi_sids() {
        let cookie = "sessionid=abc; multi_sids=4308347255005908%Zm9vYmFy; sid_tt=def";
        assert_eq!(uid_from_cookie(cookie), "4308347255005908");
    }

    #[test]
    fn falls_back_to_cookie_hash() {
        let cookie = "sessionid=abc; sid_tt=def";
        let uid = uid_from_cookie(cookie);
        assert!(uid.starts_with("cookie-"), "unexpected uid: {uid}");
        assert_eq!(uid, uid_from_cookie(cookie));
    }

    #[test]
    fn normalizes_cookie_header() {
        let raw = "Cookie: sessionid=abc;\n multi_sids=4308347255005908%xyz";
        let cookie = normalize_cookie(raw);
        assert!(cookie.starts_with("sessionid=abc;"));
        assert!(cookie.contains("multi_sids=4308347255005908%xyz"));
        assert_eq!(uid_from_cookie(&cookie), "4308347255005908");
    }

    #[test]
    fn parses_unchecked_landing_card() {
        let raw = r#"{"chosen_type":3,"landing_cards":[{"card_code":"daily_signin","task_code":"daily_signin","title":"今日签到领 <font type='highlight'>200</font> 额度","buttons":[{"button_id":"checkin","content":"立即签到"}]}]}"#;
        let data: LandingData = serde_json::from_str(raw).expect("landing json");
        assert_eq!(data.chosen_type, 3);
        assert_eq!(data.landing_cards.len(), 1);
        assert_eq!(data.landing_cards[0].card_code, "daily_signin");
        assert_eq!(data.landing_cards[0].buttons[0].button_id, "checkin");
    }

    #[test]
    fn parses_idempotent_checkin() {
        let raw = r#"{"checked_in":true,"checkin_date":"2026-11-28","continuous_days":1,"idempotent":true,"reward_amount":200,"reward_code":"quota_grant"}"#;
        let data: CheckinData = serde_json::from_str(raw).expect("checkin json");
        assert!(data.checked_in);
        assert!(data.idempotent);
        assert_eq!(data.reward_amount, 200);
    }
}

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

use super::model::{CheckinData, Credential, LandingData};

const ORIGIN: &str = "https://www.doubao.com";
const LANDING_PATH: &str = "/alice/ug/campaign/landing/get";
const CHECKIN_PATH: &str = "/alice/ug/campaign/landing/checkin";
const QUOTA_PATH: &str = "/alice/commerce/sale/subscription/quota/summary/";

const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36 SamanthaDoubao/2.37.18";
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
    let value = post_json(
        client,
        &credential.cookie,
        QUOTA_PATH,
        &credential.device_id,
        json!({ "product_line": "membership" }),
    )
    .await?;
    let data = &value["data"];
    let remaining = number(&data["quota_remaining_amount"]);
    let total = data["quota_blance_usage"]
        .as_array()
        .and_then(|items| items.first())
        .map(|item| number(&item["total_amount"]))
        .unwrap_or(0.0);
    Ok(crate::providers::workbuddy::model::Credits { remaining, total })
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
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or(0.0)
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

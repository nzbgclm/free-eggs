//! 商汤小浣熊（Raccoon）协议层。
//!
//! **本文件是唯一允许出现小浣熊 URL / header / 字段名的地方。**
//! 协议来源：2026-11-30 只读分析 app.asar 并用真实 token 实测；
//! 未读取客户端数据目录、未解密任何文件。
//!
//! 小浣熊没有独立的「签到」动作，而是「每日登录送积分」：桌面端启动后
//! 调 `POST /api/web/desktop/v1/login/points/grant`，服务端按天幂等发放。
//! 鉴权是 IAM 签发的 Bearer access token（JWT，`sub` 为平台用户 id）。

use anyhow::{Context, Result, anyhow};
use rand::RngCore;
use reqwest::Client;
use serde_json::{Value, json};

use super::model::{BalanceData, BillsData, Credential, GrantData, IamAccountData};

const ORIGIN: &str = "https://xiaohuanxiong.com";
const GRANT_PATH: &str = "/api/web/desktop/v1/login/points/grant";
const BALANCE_PATH: &str = "/api/web/points/v1/balance";
const BILLS_PATH: &str = "/api/web/points/v2/bills";
const ACCOUNT_PATH: &str = "/api/iam/v1/account";
const REFRESH_PATH: &str = "/api/web/auth/v1/refresh";

const CLIENT_PLATFORM: &str = "desktop-macos";
const CLIENT_VERSION: &str = "v1.2.6";

/// 网页版登录/授权入口。`desktop_callback=loopback` 是厂商给桌面客户端
/// 预留的通道：授权码由浏览器整页跳转到本机端口交回。
const AUTHORIZE_PATH: &str = "/authorize";
const LOOPBACK_PATH: &str = "/auth/callback";
const EXCHANGE_PATH: &str = "/api/web/auth/v1/login_with_authorization_code";
/// 授权页上展示的应用名（本 App 自己，不冒充官方客户端）。
const APP_NAME: &str = "FreeEggs";

/// 未登录 / token 失效时服务端返回的业务码。
const AUTH_EXPIRED_CODE: i64 = 200001;
const AUTH_VERIFY_FAILED_CODE: i64 = 200003;

/// 每日登录赠送的积分默认值；实际金额从当天流水里读，读不到才用它兜底。
pub const DAILY_REWARD: f64 = 100.0;

fn auth_headers(
    builder: reqwest::RequestBuilder,
    credential: &Credential,
) -> reqwest::RequestBuilder {
    let mut builder = builder
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", credential.access_token),
        )
        .header("X-Client-Platform", CLIENT_PLATFORM)
        .header("X-Client-Version", CLIENT_VERSION)
        .header(reqwest::header::ACCEPT, "application/json");
    if !credential.org_code.is_empty() {
        builder = builder.header("X-Org-Code", &credential.org_code);
    }
    builder
}

/// 统一解析 `{code, message, data}` 信封；非 0 码转成错误。
fn unwrap_envelope(value: Value, action: &str) -> Result<Value> {
    let code = value["code"].as_i64().unwrap_or(-1);
    if code == AUTH_EXPIRED_CODE || code == AUTH_VERIFY_FAILED_CODE {
        return Err(anyhow!("小浣熊登录已过期，请重新授权（code={code}）"));
    }
    if code != 0 {
        let message = value["message"]
            .as_str()
            .or_else(|| value["biz_code"].as_str())
            .unwrap_or("未知错误");
        return Err(anyhow!("小浣熊{action}失败 code={code}：{message}"));
    }
    Ok(value["data"].clone())
}

/// 每日登录积分发放（按天幂等）。
pub async fn grant(client: &Client, credential: &Credential) -> Result<(GrantData, Value)> {
    let response = auth_headers(client.post(format!("{ORIGIN}{GRANT_PATH}")), credential)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .json(&json!({}))
        .send()
        .await
        .context("请求小浣熊积分发放失败")?;
    let status = response.status();
    let text = response.text().await.context("读取小浣熊响应失败")?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("小浣熊响应不是 JSON（HTTP {status}）"))?;
    let data = unwrap_envelope(value.clone(), "积分发放")?;
    let parsed = serde_json::from_value::<GrantData>(data).context("解析小浣熊积分发放响应失败")?;
    Ok((parsed, value))
}

/// 积分余额。
pub async fn balance(client: &Client, credential: &Credential) -> Result<BalanceData> {
    let response = auth_headers(client.get(format!("{ORIGIN}{BALANCE_PATH}")), credential)
        .send()
        .await
        .context("请求小浣熊积分余额失败")?;
    let status = response.status();
    let text = response.text().await.context("读取小浣熊余额响应失败")?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("小浣熊余额响应不是 JSON（HTTP {status}）"))?;
    let data = unwrap_envelope(value, "积分查询")?;
    serde_json::from_value::<BalanceData>(data).context("解析小浣熊余额响应失败")
}

/// 最近的积分流水，用来判断今天是否已经发过「每日积分」。
pub async fn bills(client: &Client, credential: &Credential) -> Result<BillsData> {
    let response = auth_headers(
        client.get(format!("{ORIGIN}{BILLS_PATH}?page=1&page_size=20")),
        credential,
    )
    .send()
    .await
    .context("请求小浣熊积分流水失败")?;
    let status = response.status();
    let text = response.text().await.context("读取小浣熊流水响应失败")?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("小浣熊流水响应不是 JSON（HTTP {status}）"))?;
    let data = unwrap_envelope(value, "积分流水查询")?;
    serde_json::from_value::<BillsData>(data).context("解析小浣熊流水响应失败")
}

/// 收入流水（`type=income`），每条带 `expire_at`——积分明细页的到期数据来源。
pub async fn income_bills(client: &Client, credential: &Credential) -> Result<BillsData> {
    let response = auth_headers(
        client.get(format!(
            "{ORIGIN}{BILLS_PATH}?paging.limit=20&type=income"
        )),
        credential,
    )
    .send()
    .await
    .context("请求小浣熊收入流水失败")?;
    let status = response.status();
    let text = response.text().await.context("读取小浣熊收入流水响应失败")?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("小浣熊收入流水响应不是 JSON（HTTP {status}）"))?;
    let data = unwrap_envelope(value, "收入流水查询")?;
    serde_json::from_value::<BillsData>(data).context("解析小浣熊收入流水响应失败")
}

/// 当前登录账号信息。
pub async fn account(client: &Client, credential: &Credential) -> Result<IamAccountData> {
    let response = auth_headers(client.get(format!("{ORIGIN}{ACCOUNT_PATH}")), credential)
        .send()
        .await
        .context("请求小浣熊账号信息失败")?;
    let status = response.status();
    let text = response.text().await.context("读取小浣熊账号响应失败")?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("小浣熊账号响应不是 JSON（HTTP {status}）"))?;
    // IAM 接口的 code 是字符串 "OK"。
    let ok = value["code"].as_str() == Some("OK") || value["code"].as_i64() == Some(0);
    if !ok {
        let message = value["message"].as_str().unwrap_or("未知错误");
        return Err(anyhow!("小浣熊账号查询失败：{message}"));
    }
    serde_json::from_value::<IamAccountData>(value["data"].clone())
        .context("解析小浣熊账号响应失败")
}

/// 用 refresh token 换新 access token（轮换）。
pub async fn refresh(client: &Client, refresh_token: &str) -> Result<(String, String)> {
    let response = client
        .post(format!("{ORIGIN}{REFRESH_PATH}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .json(&json!({ "refresh_token": refresh_token }))
        .send()
        .await
        .context("请求小浣熊登录态刷新失败")?;
    let status = response.status();
    let text = response.text().await.context("读取小浣熊刷新响应失败")?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("小浣熊刷新响应不是 JSON（HTTP {status}）"))?;
    let data = unwrap_envelope(value, "登录态刷新")?;
    let access = data["access_token"].as_str().unwrap_or("").to_string();
    let refresh = data["refresh_token"].as_str().unwrap_or("").to_string();
    if access.is_empty() {
        return Err(anyhow!("小浣熊刷新未返回新的 access token"));
    }
    Ok((access, refresh))
}

// ---- 浏览器授权（与 CodeArts 同一套 loopback 结构） -------------------------

/// 本机回调地址：授权页只接受这个精确形状。
pub fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}{LOOPBACK_PATH}")
}

/// 32 字节随机数的 hex，授权页要求恰好 64 位小写十六进制。
pub fn new_state() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 浏览器要打开的授权页地址。
pub fn authorize_url(port: u16, state: &str) -> String {
    format!(
        "{ORIGIN}{AUTHORIZE_PATH}?lang=zh&login_source=desktop&desktop_callback=loopback&appname={app}&state={state}&redirect={redirect}",
        app = percent_encode(APP_NAME),
        redirect = percent_encode(&redirect_uri(port)),
    )
}

/// 用一次性授权码换 access / refresh token。
///
/// 授权页在发码前会校验人机验证（`captcha_result`），没过时服务端给的是
/// 明确的业务码；这里把它翻译成用户能懂的一句话。
pub async fn login_with_authorization_code(
    client: &Client,
    authorization_code: &str,
) -> Result<Credential> {
    let code = authorization_code.trim();
    if code.is_empty() {
        return Err(anyhow!("小浣熊授权码为空"));
    }
    let response = client
        .post(format!("{ORIGIN}{EXCHANGE_PATH}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header("X-Client-Platform", CLIENT_PLATFORM)
        .header("X-Client-Version", CLIENT_VERSION)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&json!({ "authorization_code": code }))
        .send()
        .await
        .context("请求小浣熊授权码换取登录态失败")?;
    let status = response.status();
    let text = response
        .text()
        .await
        .context("读取小浣熊授权码换取响应失败")?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("小浣熊授权码换取响应不是 JSON（HTTP {status}）"))?;
    let data = unwrap_envelope(value.clone(), "授权码换取登录态")?;
    let access = data["access_token"]
        .as_str()
        .filter(|token| !token.is_empty())
        .ok_or_else(|| anyhow!("小浣熊没有返回 access_token"))?;
    let refresh = data["refresh_token"].as_str().unwrap_or("").to_string();
    let (sub, exp) =
        parse_token(access).ok_or_else(|| anyhow!("小浣熊返回的 access_token 不是有效 JWT"))?;
    let credential = Credential {
        access_token: access.to_string(),
        refresh_token: refresh,
        expires_at: exp * 1000,
        org_code: data["org_code"].as_str().unwrap_or("").to_string(),
    };
    // 用账号接口确认这条登录态可用，顺便验证 uid 与 token 一致。
    let identity = account(client, &credential).await?;
    if !identity.user.platform_user_id.is_empty() && identity.user.platform_user_id != sub {
        return Err(anyhow!("小浣熊返回的账号与授权码不匹配"));
    }
    Ok(credential)
}

/// 当前时间（毫秒），遵循本文件之外的统一口径。
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 是否有可用的 refresh token（决定能否静默续期）。
pub fn has_renewal(credential: &Credential) -> bool {
    !credential.refresh_token.is_empty()
}

/// RFC 3986 编码：除 ALPHA / DIGIT / `-_.~` 外全部 %XX（大写）。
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

/// 从 JWT 里解析平台用户 id（`sub`）与过期时间（`exp`，秒）。
pub fn parse_token(access_token: &str) -> Option<(String, i64)> {
    let payload = access_token.split('.').nth(1)?;
    let decoded = base64_url_decode(payload)?;
    let value: Value = serde_json::from_slice(&decoded).ok()?;
    let sub = value["sub"].as_str()?.to_string();
    let exp = value["exp"].as_i64()?;
    Some((sub, exp))
}

fn base64_url_decode(input: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(input.trim_end_matches('='))
        .ok()
}

/// 用一条 access token 验证登录并生成凭证。
pub async fn login(client: &Client, access_token: &str) -> Result<(String, Credential)> {
    let token = normalize_token(access_token);
    if token.is_empty() {
        return Err(anyhow!("access token 不能为空"));
    }
    let (sub, exp) = parse_token(&token).ok_or_else(|| anyhow!("access token 不是有效的 JWT"))?;
    let credential = Credential {
        access_token: token,
        refresh_token: String::new(),
        expires_at: exp * 1000,
        org_code: String::new(),
    };
    // 用账号接口验证 token 是否可用。
    account(client, &credential).await?;
    Ok((sub, credential))
}

/// 允许直接粘贴 `Bearer xxx` 或整段 `Authorization:` 头。
pub fn normalize_token(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_header = trimmed
        .strip_prefix("Authorization:")
        .or_else(|| trimmed.strip_prefix("authorization:"))
        .unwrap_or(trimmed)
        .trim();
    without_header
        .strip_prefix("Bearer ")
        .or_else(|| without_header.strip_prefix("bearer "))
        .unwrap_or(without_header)
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_jwt(payload: &str) -> String {
        use base64::Engine;
        let enc = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!(
            "{}.{}.{}",
            enc.encode(b"{\"alg\":\"HS256\"}"),
            enc.encode(payload.as_bytes()),
            enc.encode(b"sig")
        )
    }

    #[test]
    fn parses_sub_and_exp_from_jwt() {
        let token = fake_jwt(r#"{"sub":"pu-01a22089","exp":1798434436}"#);
        let (sub, exp) = parse_token(&token).expect("parse");
        assert_eq!(sub, "pu-01a22089");
        assert_eq!(exp, 1798434436);
    }

    #[test]
    fn normalizes_bearer_prefix() {
        assert_eq!(normalize_token("Bearer abc.def.ghi"), "abc.def.ghi");
        assert_eq!(normalize_token("Authorization: Bearer abc"), "abc");
        assert_eq!(normalize_token("  abc  "), "abc");
    }

    #[test]
    fn rejects_non_jwt() {
        assert!(parse_token("not-a-jwt").is_none());
    }
}

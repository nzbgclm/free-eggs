//! M0 协议验证用到的数据结构。
//!
//! 注意：`Credential` 故意不 derive `Debug`，并手写一个只输出打码值的
//! `Debug` 实现，避免任何 `{:?}` 把 token 打进日志。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 敏感值打码：保留前 4 后 4，过短则全部隐藏。
pub fn mask(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

/// Keychain 里存的凭证。**不要** derive `Debug`。
#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix 毫秒
    pub token_expires_at: i64,
    /// Unix 毫秒
    pub refresh_expires_at: i64,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("access_token", &mask(&self.access_token))
            .field("refresh_token", &mask(&self.refresh_token))
            .field("token_expires_at", &self.token_expires_at)
            .field("refresh_expires_at", &self.refresh_expires_at)
            .finish()
    }
}

/// 账号元数据（不含 token）。M0 阶段写在 `.local/probe-accounts.json`，
/// M1 会迁移到正式 `accounts.json` 并补全 02 文档 §3 的字段。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountMeta {
    pub uid: String,
    pub nickname: String,
    pub domain: String,
    #[serde(default)]
    pub uin: Option<String>,
    #[serde(default)]
    pub account_type: Option<String>,
    #[serde(default)]
    pub enterprise_id: Option<String>,
    /// Unix 毫秒
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub uid: Option<String>,
    pub nickname: Option<String>,
    pub uin: Option<String>,
    pub domain: Option<String>,
    pub account_type: Option<String>,
    pub enterprise_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AuthSession {
    pub state: String,
    pub auth_url: String,
}

#[derive(Clone, Debug)]
pub struct AuthGrant {
    pub credential: Credential,
    pub uid: Option<String>,
    pub nickname: Option<String>,
    pub domain: Option<String>,
}

#[derive(Clone, Debug)]
pub enum AuthPoll {
    /// 服务器仍在等待用户完成登录：
    /// HTTP 202/404，或 HTTP 200 + 业务码 11217（"login ing..."）。
    Pending {
        http_status: u16,
        code: Option<i64>,
    },
    Grant(AuthGrant),
    /// 非预期响应，保留 HTTP 状态与（已打码的）消息用于排查。
    Failed {
        http_status: u16,
        message: String,
    },
}

#[derive(Clone, Debug)]
pub struct Attempt {
    pub endpoint: &'static str,
    pub domain: String,
    pub http_status: u16,
    pub code: Option<i64>,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct CheckinStatus {
    pub active: bool,
    pub checked_in: bool,
    pub streak_days: i64,
    pub daily_credit: i64,
    pub today_credit: i64,
    pub total_credits: i64,
    pub start_time: String,
    pub end_time: String,
    pub theme_name: String,
    pub activity_name: String,
}

#[derive(Clone, Debug)]
pub struct StatusReport {
    pub ok: bool,
    pub http_status: u16,
    pub endpoint: &'static str,
    /// 实际使用的业务域（`X-Domain` 与请求 host 一致）。
    pub domain: String,
    pub parsed: CheckinStatus,
    /// 响应 envelope 里的 `data`（错误时为原始 body），供逐字段打印。
    pub data: Value,
    pub attempts: Vec<Attempt>,
}

#[derive(Clone, Debug)]
pub struct ClaimReport {
    pub ok: bool,
    pub http_status: u16,
    pub endpoint: &'static str,
    pub domain: String,
    pub success: bool,
    pub already: bool,
    pub credit: i64,
    pub message: String,
    pub data: Value,
    pub attempts: Vec<Attempt>,
}

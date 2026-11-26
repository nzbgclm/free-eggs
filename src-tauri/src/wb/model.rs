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

/// 账号元数据（不含 token）。M0 阶段的最小结构，`wb::client` 只依赖
/// `uid` 与 `domain`，M1 起的正式模型见 [`Account`]。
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

/// 账号来源。v1 只用浏览器授权；`LocalImport` 是 v2 预留。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    BrowserAuth,
    LocalImport,
}

/// 正式账号模型（02 文档 §3.1，落在 `accounts.json`，**不含 token**）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub uid: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub uin: Option<String>,
    pub domain: String,
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub note: Option<String>,
    pub origin: Origin,
    /// Unix 毫秒
    #[serde(default)]
    pub created_at: i64,
    /// Unix 毫秒
    #[serde(default)]
    pub last_refresh_at: Option<i64>,
    /// Unix 毫秒
    #[serde(default)]
    pub token_expires_at: Option<i64>,
    /// Unix 毫秒
    #[serde(default)]
    pub refresh_expires_at: Option<i64>,
}

fn default_provider() -> String {
    "workbuddy".to_string()
}

fn default_enabled() -> bool {
    true
}

impl Account {
    /// 网络层只关心 uid / domain；转换时丢弃与协议无关的字段。
    pub fn to_meta(&self) -> AccountMeta {
        AccountMeta {
            uid: self.uid.clone(),
            nickname: self.nickname.clone(),
            domain: self.domain.clone(),
            uin: self.uin.clone(),
            account_type: None,
            enterprise_id: None,
            updated_at: self.last_refresh_at.unwrap_or(self.created_at),
        }
    }
}

/// 给前端的账号视图：元数据 + 是否已有 Keychain 凭证（不读 Keychain，只看过期时间是否已记录）。
#[derive(Clone, Debug, Serialize)]
pub struct AccountView {
    #[serde(flatten)]
    pub account: Account,
    pub has_credential: bool,
}

/// 一次进行中的授权（持久化到 `auth_pending.json`，不含 token）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingAuth {
    pub state: String,
    pub auth_url: String,
    /// Unix 毫秒
    pub created_at: i64,
}

/// 前端发起授权后拿到的信息。
#[derive(Clone, Debug, Serialize)]
pub struct StartAuth {
    pub state: String,
    pub auth_url: String,
    pub created_at: i64,
    /// 复用了重启前未完成的会话
    pub resumed: bool,
    /// 后端是否成功唤起默认浏览器（失败时前端仍可展示链接）
    pub opened: bool,
}

/// 单次轮询的结果。
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AuthProgress {
    Idle,
    Pending { http_status: u16, code: Option<i64> },
    Done { account: Account },
    Expired,
    Failed { http_status: u16, message: String },
}

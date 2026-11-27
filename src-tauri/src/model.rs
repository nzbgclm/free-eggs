//! 跨供应商的通用数据结构：本地账号、前端视图、授权会话中间态。
//!
//! 供应商私有字段（WorkBuddy 的 `AccountMeta`、原始签到响应等）在
//! `providers/<id>/model.rs`，不得放进这里。

use serde::{Deserialize, Serialize};

use crate::providers::Provider;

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

/// 账号来源。v1 只用浏览器授权；`LocalImport` 是 v2 预留。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    BrowserAuth,
    LocalImport,
}

/// 正式账号模型（02 文档 §3.1，落在 `accounts.json`，**不含 token**）。
///
/// `provider` 是枚举；`uid` 的语义是「该供应商内的账号 id」，同一家内唯一。
/// 跨供应商时用 `(provider, uid)` 复合主键。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub uid: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub uin: Option<String>,
    pub domain: String,
    #[serde(default)]
    pub provider: Provider,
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

fn default_enabled() -> bool {
    true
}

/// 给前端的账号视图：元数据 + 是否已有凭证（看过期时间是否已记录）。
#[derive(Clone, Debug, Serialize)]
pub struct AccountView {
    #[serde(flatten)]
    pub account: Account,
    pub has_credential: bool,
}

/// 一次进行中的授权（持久化到 `auth_pending.json`，不含 token）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingAuth {
    /// 旧版 `auth_pending.json` 没有这个字段，按 WorkBuddy 处理。
    #[serde(default)]
    pub provider: Provider,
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

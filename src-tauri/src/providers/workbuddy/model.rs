//! WorkBuddy 协议相关数据结构。
//!
//! 只在本供应商内部使用；跨供应商的通用类型（`Account` 等）在 `crate::model`。
//! `Credential` 故意不 derive `Debug`，手写的 `Debug` 只输出打码值。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::mask;

/// 本机凭证文件里存的 WorkBuddy 凭证。**不要** derive `Debug`。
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

/// 账号元数据（不含 token）。网络层只依赖 `uid` 与 `domain`。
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
    /// 实际使用的业务域（与请求 host 一致）。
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

/// WorkBuddy 积分余额（billing summary）。
#[derive(Debug, Clone, Copy, Default)]
pub struct Credits {
    pub remaining: f64,
    pub total: f64,
}

/// 一个免费资源包的到期信息（get-user-resource-free-packages）。
#[derive(Debug, Clone, Default)]
pub struct PackageExpiry {
    /// 来源描述（grantReason，如「Buddy 加油站签到」/「邀请好友奖励」）。
    pub title: String,
    /// 到期时间（毫秒）；来自 CycleEndTime（本地时间字符串）。
    pub expire_at: i64,
    /// 到这笔到期时失效的积分（CycleCapacityRemain）。
    pub amount: f64,
}

// ---------- 宠物派出旅行（growth buddy travel） ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TravelPhoto {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TravelPlace {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub description: String,
    pub cover_url: String,
    pub duration_hours_min: i64,
    pub duration_hours_max: i64,
    pub reward_credit_min: f64,
    pub reward_credit_max: f64,
    pub preview_photos: Vec<TravelPhoto>,
    pub traveling_photos: Vec<TravelPhoto>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TravelBuddy {
    pub instance_id: i64,
    pub name: String,
    pub personality: String,
    pub rarity: String,
    pub soul_desc: String,
    pub base_static_url: String,
    pub base_animated_url: String,
    pub full_animated_url: String,
    pub thumbnail_url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TravelStatus {
    pub state: String,
    pub buddy_id: i64,
    pub record_id: i64,
    pub location: Option<TravelPlace>,
    /// Unix 秒
    pub depart_at: i64,
    /// Unix 秒
    pub arrive_at: i64,
    /// Unix 秒
    pub server_now: i64,
    pub letter: Option<Value>,
    pub use_deeplink: String,
    pub daily_limit_reached: bool,
    pub duration_hours: i64,
    pub reward_credit: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TravelConfig {
    pub locations: Vec<TravelPlace>,
    pub intro_slogans: Vec<String>,
    pub server_now: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TravelRecord {
    pub id: i64,
    pub location: Option<TravelPlace>,
    pub depart_at: i64,
    pub arrive_at: i64,
    pub reward_credit: f64,
    pub use_deeplink: String,
    pub letter: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TravelRecords {
    pub records: Vec<TravelRecord>,
    pub total: i64,
    pub total_page: i64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TravelOverview {
    pub buddy: Option<TravelBuddy>,
    pub status: TravelStatus,
    pub config: TravelConfig,
    pub records: Vec<TravelRecord>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TravelClaim {
    pub credit: f64,
    pub message: String,
    pub data: Value,
}

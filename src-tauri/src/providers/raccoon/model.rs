//! 商汤小浣熊（Raccoon）协议数据结构。
//!
//! 登录态是 Bearer access token（JWT，`sub` 即平台用户 id），
//! `Credential` 不 derive `Debug`，手写 Debug 只输出打码值。

use serde::{Deserialize, Serialize};

use crate::model::mask;

/// 本机凭证文件里存的小浣熊凭证。
#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    /// IAM 签发的 access token（JWT）。
    pub access_token: String,
    /// 续期用的 refresh token；客户端未暴露时为空。
    #[serde(default)]
    pub refresh_token: String,
    /// access token 过期时间（毫秒时间戳）。
    #[serde(default)]
    pub expires_at: i64,
    /// 组织码，个人账号为空。
    #[serde(default)]
    pub org_code: String,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("access_token", &mask(&self.access_token))
            .field("refresh_token", &mask(&self.refresh_token))
            .field("expires_at", &self.expires_at)
            .field("org_code", &self.org_code)
            .finish()
    }
}

/// `POST /api/web/desktop/v1/login/points/grant` 的 data。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct GrantData {
    /// 本次是否真的发放了积分。
    #[serde(default)]
    pub granted: bool,
    /// 发放时的弹窗信息，未发放为 null。
    #[serde(default)]
    pub popup: Option<serde_json::Value>,
}

/// `GET /api/web/points/v1/balance` 的 data。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BalanceData {
    #[serde(default)]
    pub available_points: f64,
    #[serde(default)]
    pub daily_points: f64,
    #[serde(default)]
    pub monthly_points: f64,
    #[serde(default)]
    pub reward_points: f64,
    #[serde(default)]
    pub topup_points: f64,
    #[serde(default)]
    pub total_chargeable_points: f64,
    #[serde(default)]
    pub owner_id: f64,
}

/// `GET /api/web/points/v2/bills` 的 data。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BillsData {
    #[serde(default)]
    pub items: Vec<BillItem>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BillItem {
    #[serde(default)]
    pub event_name: String,
    #[serde(default)]
    pub points: f64,
    #[serde(default)]
    pub created_at: String,
    /// ISO 8601 带时区，如 `2026-12-08T23:59:59+08:00`；仅收入流水（type=income）有。
    #[serde(default)]
    pub expire_at: String,
}

/// `GET /api/iam/v1/account` 的 data.user。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct IamUser {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub platform_user_id: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct IamAccountData {
    #[serde(default)]
    pub user: IamUser,
}

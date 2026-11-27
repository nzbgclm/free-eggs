//! 豆包（Doubao）协议数据结构。
//!
//! Cookie 属于登录态，`Credential` 不 derive `Debug`，手写 Debug 只输出打码值。

use serde::{Deserialize, Serialize};

use crate::model::mask;

/// 本机凭证文件里存的豆包凭证。
#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    /// `www.doubao.com` 的完整 Cookie 串。
    pub cookie: String,
    /// 首次登录时生成的设备标识，后续请求沿用。
    #[serde(default)]
    pub device_id: String,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("cookie", &mask(&self.cookie))
            .field("device_id", &self.device_id)
            .finish()
    }
}

/// `POST /alice/ug/campaign/landing/checkin` 的 data。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct CheckinData {
    #[serde(default)]
    pub checked_in: bool,
    #[serde(default)]
    pub checkin_date: Option<String>,
    #[serde(default)]
    pub continuous_days: i64,
    #[serde(default)]
    pub idempotent: bool,
    #[serde(default)]
    pub reward_amount: i64,
    #[serde(default)]
    pub reward_code: Option<String>,
    #[serde(default)]
    pub reward_status: i64,
    #[serde(default)]
    pub reward_type: Option<String>,
}

/// 落地页卡片（签到前返回，签到后为空）。
#[derive(Clone, Debug, Default, Deserialize)]
pub struct LandingCard {
    #[serde(default)]
    pub card_code: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub buttons: Vec<LandingButton>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct LandingButton {
    #[serde(default)]
    pub button_id: String,
    #[serde(default)]
    pub content: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct LandingData {
    #[serde(default)]
    pub chosen_type: i64,
    #[serde(default)]
    pub landing_cards: Vec<LandingCard>,
}

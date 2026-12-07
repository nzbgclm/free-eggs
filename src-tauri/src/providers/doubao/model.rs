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

/// 豆包额度的到期明细（积分明细页用）。
///
/// 来自 `quota/summary` 的 `incentive_quota_section.window_limit_groups`：
/// 每组有 `feature_group_name`（如「活动赠送额度」）和 `window_limits`，
/// 每个 window 的 `end_time`（毫秒）是这批额度的到期时间。
#[derive(Clone, Debug, Default, Serialize)]
pub struct QuotaExpiry {
    /// 分组名，如「活动赠送额度」。
    pub title: String,
    /// Unix 毫秒。
    pub expire_at: i64,
    /// 这个窗口里尚未用掉的额度（total_amount - used_amount）；字段缺失时为 None。
    pub amount: Option<f64>,
}

/// `POST /alice/profile/self` 返回的 `data` 里我们关心的字段。
///
/// 昵称在 `profile_brief.nickname`，豆包号在 `profile_brief.user_name`。
/// 这个接口需要 URL 上的 `msToken`（前端 JS 动态生成），所以只能在 WebView
/// 的页面上下文里调用，Rust 侧拿 Cookie 直接请求会返回 `710010202 系统错误`。
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProfileData {
    #[serde(default)]
    pub profile_brief: ProfileBrief,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProfileBrief {
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub user_name: String,
    #[serde(default)]
    pub entity_id: String,
}

impl ProfileData {
    /// 组合成列表里显示的昵称：`昵称(豆包号)`；缺昵称时退回豆包号。
    pub fn display_nickname(&self) -> Option<String> {
        let nickname = self.profile_brief.nickname.trim();
        let user_name = self.profile_brief.user_name.trim();
        match (nickname.is_empty(), user_name.is_empty()) {
            (false, false) => Some(format!("{nickname}({user_name})")),
            (false, true) => Some(nickname.to_string()),
            (true, false) => Some(user_name.to_string()),
            (true, true) => None,
        }
    }
}

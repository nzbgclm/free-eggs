//! 豆包（Doubao）供应商。
//!
//! 签到活动是「今日签到领 200 额度」，接口按天幂等；复用 WorkBuddy 的
//! `CheckinStatus` / `StatusReport` / `ClaimReport` 形状，UI 不需要新分支。

pub mod model;
pub mod protocol;

use anyhow::Result;
use reqwest::Client;
use serde_json::Value;

use crate::model::Account;
use crate::providers::workbuddy::model::{Attempt, CheckinStatus, ClaimReport, StatusReport};

use model::Credential;

const DOMAIN: &str = "doubao";
const STATUS_ENDPOINT: &str = "doubao/landing";
const CLAIM_ENDPOINT: &str = "doubao/checkin";
const DEFAULT_REWARD: i64 = 200;

pub async fn status(
    client: &Client,
    _account: &Account,
    credential: &Credential,
) -> Result<StatusReport> {
    let (data, raw) = protocol::landing(client, credential).await?;
    let card = data
        .landing_cards
        .iter()
        .find(|card| card.card_code == "daily_signin")
        .or_else(|| {
            data.landing_cards.iter().find(|card| {
                card.buttons
                    .iter()
                    .any(|button| button.button_id == "checkin")
            })
        });
    let checked_in = card.is_none();
    let reward = card.and_then(reward_from_card).unwrap_or(DEFAULT_REWARD);
    let parsed = CheckinStatus {
        active: true,
        checked_in,
        streak_days: 0,
        daily_credit: reward,
        today_credit: if checked_in { reward } else { 0 },
        total_credits: 0,
        start_time: String::new(),
        end_time: String::new(),
        theme_name: "豆包".to_string(),
        activity_name: if checked_in {
            format!("豆包每日签到 · 今日 +{reward}")
        } else {
            "豆包每日签到".to_string()
        },
    };
    Ok(StatusReport {
        ok: true,
        http_status: 200,
        endpoint: STATUS_ENDPOINT,
        domain: DOMAIN.to_string(),
        parsed,
        data: raw,
        attempts: vec![Attempt {
            endpoint: STATUS_ENDPOINT,
            domain: DOMAIN.to_string(),
            http_status: 200,
            code: Some(0),
            message: "OK".to_string(),
        }],
    })
}

pub async fn claim(
    client: &Client,
    _account: &Account,
    credential: &Credential,
) -> Result<ClaimReport> {
    let (data, raw) = protocol::checkin(client, credential).await?;
    let success = data.checked_in && !data.idempotent;
    let already = data.idempotent;
    let credit = if success {
        data.reward_amount.max(DEFAULT_REWARD)
    } else {
        0
    };
    let message = if success {
        format!("领取成功，+{} 额度", data.reward_amount)
    } else if already {
        "今天已签到".to_string()
    } else {
        "签到未成功".to_string()
    };
    Ok(ClaimReport {
        ok: true,
        http_status: 200,
        endpoint: CLAIM_ENDPOINT,
        domain: DOMAIN.to_string(),
        success,
        already,
        credit,
        message: message.clone(),
        data: raw,
        attempts: vec![Attempt {
            endpoint: CLAIM_ENDPOINT,
            domain: DOMAIN.to_string(),
            http_status: 200,
            code: Some(0),
            message,
        }],
    })
}

pub async fn login(client: &Client, cookie: &str) -> Result<(String, Credential)> {
    protocol::login(client, cookie).await
}

/// 活动赠送额度余额（用于列表展示 remaining）。
///
/// 豆包没有公开的「总积分」查询接口：额度接口只覆盖活动赠送额度，且实测
/// 经常返回 `login invalid`。取不到时返回 `None`，列表显示「N 个账号」，
/// 不再误报「总剩余 0」。
pub async fn credits(
    client: &Client,
    credential: &Credential,
) -> Result<crate::providers::workbuddy::model::Credits> {
    protocol::credits(client, credential).await
}

/// 额度余额 + 到期明细（积分明细页用）。
pub async fn credits_detail(
    client: &Client,
    credential: &Credential,
) -> Result<(
    crate::providers::workbuddy::model::Credits,
    Vec<model::QuotaExpiry>,
)> {
    protocol::credits_detail(client, credential).await
}

/// 在登录窗页面里取昵称/豆包号的 JS 脚本（见 `protocol::profile_probe_script`）。
pub fn profile_probe_script() -> String {
    protocol::profile_probe_script()
}

/// 从页面回传的 title 解析昵称/豆包号。
pub fn parse_profile_title(title: &str) -> Option<Result<model::ProfileData>> {
    protocol::parse_profile_title(title)
}

/// 用一条已登录的 Cookie 验证，返回账号 id 与凭证。
pub async fn login_account(client: &Client, cookie: &str) -> Result<(String, Credential)> {
    login(client, cookie).await
}

fn reward_from_card(card: &model::LandingCard) -> Option<i64> {
    let title = &card.title;
    let digits: String = title.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse().ok().filter(|value| *value > 0)
}

/// 从 Cookie 解析豆包 user_id（供命令层建账号）。
pub fn uid_from_cookie(cookie: &str) -> String {
    protocol::uid_from_cookie(cookie)
}

/// `StatusReport.data` 可能为空；提供一个便于日志/排查的原始体。
pub fn raw_data(report: &StatusReport) -> &Value {
    &report.data
}

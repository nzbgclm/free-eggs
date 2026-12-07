//! 商汤小浣熊（Raccoon）供应商。
//!
//! 「每日登录送积分」：桌面端启动后调一次 grant 接口，服务端按天幂等。
//! 复用 WorkBuddy 的 `CheckinStatus` / `StatusReport` / `ClaimReport` 形状，
//! UI 不需要新分支。

pub mod auth;
pub mod model;
pub mod protocol;

use anyhow::Result;
use reqwest::Client;
use serde_json::Value;

use crate::model::Account;
use crate::providers::workbuddy::model::{
    Attempt, CheckinStatus, ClaimReport, Credits, StatusReport,
};

use model::Credential;

const DOMAIN: &str = "raccoon";
const STATUS_ENDPOINT: &str = "raccoon/balance";
const CLAIM_ENDPOINT: &str = "raccoon/grant";

/// 今天「每日积分发放」的入账金额；没有则返回 `None`。
/// `created_at` 是 RFC3339（`2026-11-30T09:38:57+08:00`），按前缀比较日期即可。
fn today_daily_reward(bills: &model::BillsData) -> Option<f64> {
    let today = crate::schedule::today();
    bills
        .items
        .iter()
        .find(|item| {
            item.event_name.contains("每日积分发放")
                && item.points > 0.0
                && item.created_at.starts_with(&today)
        })
        .map(|item| item.points)
}

/// 「签到」= 每日登录积分发放。
/// 判断依据是余额里的 `daily_points`（今天还剩多少每日积分）：服务端今天发过
/// 流水只用来取今天的实际入账金额；取不到就用 `daily_points` 兜底。
pub async fn status(
    client: &Client,
    _account: &Account,
    credential: &Credential,
) -> Result<StatusReport> {
    let balance = protocol::balance(client, credential).await?;
    let reward = match protocol::bills(client, credential).await {
        Ok(bills) => today_daily_reward(&bills),
        Err(_) => None,
    };
    let daily_points = balance.daily_points.max(0.0);
    let checked_in = daily_points > 0.0;
    let today_credit = match reward {
        Some(points) => points.round() as i64,
        None if checked_in => daily_points.round() as i64,
        None => 0,
    };
    let parsed = CheckinStatus {
        active: true,
        checked_in,
        streak_days: 0,
        daily_credit: reward
            .unwrap_or(protocol::DAILY_REWARD)
            .max(daily_points)
            .round() as i64,
        today_credit,
        total_credits: balance.available_points as i64,
        start_time: String::new(),
        end_time: String::new(),
        theme_name: "小浣熊".to_string(),
        activity_name: "小浣熊每日登录积分".to_string(),
    };
    Ok(StatusReport {
        ok: true,
        http_status: 200,
        endpoint: STATUS_ENDPOINT,
        domain: DOMAIN.to_string(),
        parsed,
        data: serde_json::to_value(&balance).unwrap_or(Value::Null),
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
    let (data, raw) = protocol::grant(client, credential).await?;
    let success = data.granted;
    let already = !data.granted;
    let credit = if success {
        protocol::DAILY_REWARD as i64
    } else {
        0
    };
    let message = if success {
        format!("领取成功，+{credit} 积分")
    } else {
        "今天已经领过了".to_string()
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

/// 积分余额（用于列表展示 remaining）。
pub async fn credits(client: &Client, credential: &Credential) -> Result<Credits> {
    let balance = protocol::balance(client, credential).await?;
    Ok(Credits {
        remaining: balance.available_points,
        total: balance
            .total_chargeable_points
            .max(balance.available_points),
    })
}

/// 收入流水里的到期明细（积分明细页用）。
pub async fn income_bills(
    client: &Client,
    credential: &Credential,
) -> Result<Vec<model::BillItem>> {
    let data = protocol::income_bills(client, credential).await?;
    Ok(data.items)
}

/// 用一条 access token 验证并生成凭证。
pub async fn login(client: &Client, access_token: &str) -> Result<(String, Credential)> {
    protocol::login(client, access_token).await
}

//! CodeArts（华为云）供应商。
//!
//! 签到活动在「活动福利」里（campaign type = USER_LOGIN），协议是
//! `GET /v1/ops/delivery` + `POST /v1/ops/claim` + `POST /v1/ops/confirm`。
//! 复用 WorkBuddy 的 `CheckinStatus` / `StatusReport` / `ClaimReport` 形状，
//! 让上层命令与 UI 不用为每家写一套展示逻辑；缺失字段（连续天数、累计积分）
//! 填 0，UI 由 `capabilities.shows_streak/shows_credit` 决定是否展示。

pub mod auth;
pub mod model;
pub mod protocol;

use anyhow::{Result, anyhow};
use reqwest::Client;
use serde_json::{Value, json};

use crate::model::Account;
use crate::providers::workbuddy::model::{Attempt, CheckinStatus, ClaimReport, StatusReport};

use model::{Credential, DeliveryItem};

const DOMAIN: &str = "codearts";
const STATUS_ENDPOINT: &str = "codearts/delivery";
const CLAIM_ENDPOINT: &str = "codearts/claim";

pub async fn status(
    client: &Client,
    _account: &Account,
    credential: &Credential,
) -> Result<StatusReport> {
    let (data, raw) = protocol::delivery(client, credential).await?;
    let item = daily_item(&data.items).ok_or_else(|| anyhow!("delivery 里没有每日签到活动"))?;
    let parsed = snapshot(item);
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
    let (data, delivery_raw) = protocol::delivery(client, credential).await?;
    let item = daily_item(&data.items)
        .ok_or_else(|| anyhow!("delivery 里没有每日签到活动"))?
        .clone();

    if is_checked(item.status.as_deref()) {
        return Ok(ClaimReport {
            ok: true,
            http_status: 200,
            endpoint: CLAIM_ENDPOINT,
            domain: DOMAIN.to_string(),
            success: false,
            already: true,
            credit: 0,
            message: "今天已签到".to_string(),
            data: delivery_raw,
            attempts: vec![Attempt {
                endpoint: STATUS_ENDPOINT,
                domain: DOMAIN.to_string(),
                http_status: 200,
                code: Some(0),
                message: "already checked".to_string(),
            }],
        });
    }

    let (http_status, claim_value) = protocol::claim(client, credential, item.campaign_id).await?;
    let code = claim_value
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let message = protocol::message_of(&claim_value);
    if code != 0 {
        let already = message.contains("已领取")
            || message.contains("已签到")
            || message.to_ascii_lowercase().contains("already");
        return Ok(ClaimReport {
            ok: false,
            http_status,
            endpoint: CLAIM_ENDPOINT,
            domain: DOMAIN.to_string(),
            success: false,
            already,
            credit: 0,
            message,
            data: json!({ "delivery": delivery_raw, "claim": claim_value }),
            attempts: vec![Attempt {
                endpoint: CLAIM_ENDPOINT,
                domain: DOMAIN.to_string(),
                http_status,
                code: Some(code),
                message: protocol::message_of(&claim_value),
            }],
        });
    }

    let benefit_id = claim_value
        .get("data")
        .and_then(|data| data.get("userBenefitId").or_else(|| data.get("id")))
        .and_then(Value::as_i64)
        .or(item.user_benefit_id);

    let mut confirm_value = Value::Null;
    let mut confirm_note = String::new();
    if let Some(benefit_id) = benefit_id {
        match protocol::confirm(client, credential, benefit_id).await {
            Ok((_, value)) => {
                let confirm_code = value.get("code").and_then(Value::as_i64).unwrap_or(-1);
                if confirm_code != 0 {
                    confirm_note = format!("；确认接口返回 code={confirm_code}");
                }
                confirm_value = value;
            }
            Err(error) => confirm_note = format!("；确认接口失败：{error}"),
        }
    }

    let credit = item
        .benefit_amount
        .or_else(|| {
            claim_value
                .get("data")
                .and_then(|data| data.get("credit").or_else(|| data.get("benefitAmount")))
                .and_then(Value::as_i64)
        })
        .unwrap_or(0);
    Ok(ClaimReport {
        ok: true,
        http_status,
        endpoint: CLAIM_ENDPOINT,
        domain: DOMAIN.to_string(),
        success: true,
        already: false,
        credit,
        message: format!("已领取 {credit} 积分{confirm_note}"),
        data: json!({
            "delivery": delivery_raw,
            "claim": claim_value,
            "confirm": confirm_value,
        }),
        attempts: vec![Attempt {
            endpoint: CLAIM_ENDPOINT,
            domain: DOMAIN.to_string(),
            http_status,
            code: Some(0),
            message: "OK".to_string(),
        }],
    })
}

fn daily_item(items: &[DeliveryItem]) -> Option<&DeliveryItem> {
    items
        .iter()
        .find(|item| item.kind == protocol::DAILY_KIND)
        .or_else(|| {
            items
                .iter()
                .find(|item| item.title.contains("签到") && item.benefit_amount.is_some())
        })
}

fn is_checked(status: Option<&str>) -> bool {
    // CONSUMED = 积分已到账并被使用（客户端把「今日已领」映射到这一档）。
    matches!(
        status,
        Some("CONFIRMED") | Some("CLAIMED") | Some("CONSUMED")
    )
}

fn snapshot(item: &DeliveryItem) -> CheckinStatus {
    let checked = is_checked(item.status.as_deref());
    CheckinStatus {
        active: checked || item.claimable || matches!(item.status.as_deref(), Some("ELIGIBLE")),
        checked_in: checked,
        streak_days: 0,
        daily_credit: item.benefit_amount.unwrap_or(0),
        today_credit: item.benefit_amount.unwrap_or(0),
        total_credits: 0,
        start_time: item
            .extra
            .as_ref()
            .and_then(|extra| extra.start_time.as_ref())
            .map(format_time)
            .unwrap_or_default(),
        end_time: item
            .extra
            .as_ref()
            .and_then(|extra| extra.end_time.as_ref())
            .map(format_time)
            .unwrap_or_default(),
        theme_name: "活动福利".to_string(),
        activity_name: item.title.clone(),
    }
}

/// extra 里可能是毫秒时间戳，也可能是 ISO 字符串。
fn format_time(value: &Value) -> String {
    if let Some(millis) = value.as_i64()
        && let Some(datetime) = chrono::DateTime::from_timestamp_millis(millis)
    {
        let offset = chrono::FixedOffset::east_opt(8 * 3600).expect("UTC+8 合法");
        return datetime
            .with_timezone(&offset)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
    }
    value.as_str().unwrap_or_default().to_string()
}

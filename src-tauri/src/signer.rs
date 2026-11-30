//! 批量签到执行器：并发闸门 + 幂等判定 + JSONL 日志。
//!
//! 账号先查一次 status：已签直接记为 `already`，活动未开记 `inactive`，
//! 否则才发 claim。这样重跑、补跑、多触发点都是幂等的。

use std::sync::Arc;

use anyhow::{Context, Result};
use serde::Serialize;
use tokio::sync::Semaphore;

use crate::log;
use crate::model::Account;
use crate::net;
use crate::providers::workbuddy::auth::now_ms;
use crate::providers::workbuddy::model::{ClaimReport, StatusReport};
use crate::providers::{self, ProviderCredential};
use crate::schedule::{self, Slot};
use crate::store;

/// 单个账号的最终状态。前端/日志只用这一层语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignOutcome {
    Success,
    Already,
    Inactive,
    AuthExpired,
    RateLimited,
    NetworkError,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
pub struct SignResult {
    pub provider: String,
    pub uid: String,
    pub nickname: String,
    pub outcome: SignOutcome,
    pub credit: i64,
    pub message: String,
    pub at: i64,
}

/// 跑一轮：所有启用的账号。返回每个账号的结果，并逐条写 `sign_log.jsonl`。
pub async fn run(concurrency: usize) -> Result<Vec<SignResult>> {
    run_slot(concurrency, None).await
}

/// 按 launchd 触发档跑：只处理这一档该跑的账号（`None` 表示不筛）。
pub async fn run_slot(concurrency: usize, slot: Option<Slot>) -> Result<Vec<SignResult>> {
    let date = schedule::today();
    let accounts: Vec<Account> = store::load_accounts()?
        .into_iter()
        .filter(|account| account.enabled)
        .filter(|account| slot.is_none_or(|slot| schedule::due(&account.uid, &date, slot)))
        .collect();
    if accounts.is_empty() {
        return Ok(Vec::new());
    }

    let http = net::http_client()?;
    let permits = Arc::new(Semaphore::new(concurrency.max(1)));
    let mut handles = Vec::with_capacity(accounts.len());
    for account in accounts {
        let http = http.clone();
        let permits = Arc::clone(&permits);
        handles.push(tokio::spawn(async move {
            let _permit = permits.acquire_owned().await.expect("semaphore 不应关闭");
            sign_one(&http, account).await
        }));
    }

    let mut results = Vec::new();
    for handle in handles {
        let result = handle.await.context("签到任务异常退出")??;
        // 日志失败不应打断整轮签到，但要把原因带在结果里。
        // 同一天已经记过成功/已签的账号，不再重复写「今日已签」。
        let duplicate = result.outcome == SignOutcome::Already
            && log::handled_today(&result.provider, &result.uid);
        if !duplicate && let Err(err) = append_log(&result) {
            eprintln!("写签到日志失败：{err:#}");
        }
        results.push(result);
    }
    Ok(results)
}

async fn sign_one(http: &reqwest::Client, account: Account) -> Result<SignResult> {
    let provider = account.provider;
    let mut result = SignResult {
        provider: provider.as_str().to_string(),
        uid: account.uid.clone(),
        nickname: account.nickname.clone(),
        outcome: SignOutcome::Failed,
        credit: 0,
        message: String::new(),
        at: now_ms(),
    };

    let credential = match store::load_credential(provider, &account.uid) {
        Ok(credential) => credential,
        Err(_) => {
            result.outcome = SignOutcome::AuthExpired;
            result.message = "本地没有凭证，需要重新授权".to_string();
            return Ok(result);
        }
    };

    let credential = match credential {
        ProviderCredential::WorkBuddy(workbuddy) if workbuddy.token_expires_at <= now_ms() => {
            result.outcome = SignOutcome::AuthExpired;
            result.message = "授权已过期，需要重新授权".to_string();
            return Ok(result);
        }
        ProviderCredential::Raccoon(raccoon) => {
            match providers::raccoon::auth::ensure_valid(http, &account.uid, &raccoon).await {
                Ok(fresh) => {
                    store::save_credential(
                        provider,
                        &account.uid,
                        &ProviderCredential::Raccoon(fresh.clone()),
                    )?;
                    ProviderCredential::Raccoon(fresh)
                }
                Err(_) => {
                    result.outcome = SignOutcome::AuthExpired;
                    result.message = "小浣熊授权已过期，需要重新授权".to_string();
                    return Ok(result);
                }
            }
        }
        ProviderCredential::CodeArts(codearts) => {
            match providers::codearts::auth::ensure_valid(http, &account.uid, &codearts).await {
                Ok(fresh) => {
                    store::save_credential(
                        provider,
                        &account.uid,
                        &ProviderCredential::CodeArts(fresh.clone()),
                    )?;
                    ProviderCredential::CodeArts(fresh)
                }
                Err(_) => {
                    result.outcome = SignOutcome::AuthExpired;
                    result.message = "CodeArts 授权已过期，需要重新授权".to_string();
                    return Ok(result);
                }
            }
        }
        other => other,
    };

    let status = match providers::status(http, &account, &credential).await {
        Ok(status) => status,
        Err(err) => {
            result.outcome = SignOutcome::NetworkError;
            result.message = format!("{err:#}");
            return Ok(result);
        }
    };
    if status.http_status == 401 {
        result.outcome = SignOutcome::AuthExpired;
        result.message = "授权已失效".to_string();
        return Ok(result);
    }
    if !status.ok {
        result.outcome = SignOutcome::Failed;
        result.message = status_message(&status);
        return Ok(result);
    }
    if let Some(outcome) = decide_status(&status) {
        result.outcome = outcome;
        result.message = status_message(&status);
        return Ok(result);
    }

    let claim = match providers::claim(http, &account, &credential).await {
        Ok(claim) => claim,
        Err(err) => {
            result.outcome = SignOutcome::NetworkError;
            result.message = format!("{err:#}");
            return Ok(result);
        }
    };
    result.outcome = decide_claim(&claim);
    result.credit = claim.credit;
    result.message = claim.message;
    Ok(result)
}

/// `None` 表示需要继续走 claim。
fn decide_status(status: &StatusReport) -> Option<SignOutcome> {
    if !status.parsed.active {
        return Some(SignOutcome::Inactive);
    }
    if status.parsed.checked_in {
        return Some(SignOutcome::Already);
    }
    None
}

fn decide_claim(claim: &ClaimReport) -> SignOutcome {
    if claim.http_status == 401 {
        return SignOutcome::AuthExpired;
    }
    if claim.http_status == 429 {
        return SignOutcome::RateLimited;
    }
    if claim.already {
        return SignOutcome::Already;
    }
    if claim.success {
        return SignOutcome::Success;
    }
    SignOutcome::Failed
}

fn status_message(status: &StatusReport) -> String {
    if status.parsed.checked_in {
        if status.parsed.today_credit > 0 {
            format!("今日已签到，+{} 积分", status.parsed.today_credit)
        } else {
            "今日已签到".to_string()
        }
    } else if !status.parsed.active {
        "活动未开放".to_string()
    } else {
        format!("HTTP {}，{}", status.http_status, status.endpoint)
    }
}

fn append_log(result: &SignResult) -> Result<()> {
    log::append(
        &log::sign_log_path(),
        &serde_json::to_value(result).context("序列化签到结果失败")?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::Provider;
    use crate::providers::workbuddy::model::CheckinStatus;
    use serde_json::json;

    fn status(active: bool, checked_in: bool) -> StatusReport {
        StatusReport {
            ok: true,
            http_status: 200,
            endpoint: "v2/checkin-activity-status",
            domain: "www.codebuddy.cn".to_string(),
            parsed: CheckinStatus {
                active,
                checked_in,
                streak_days: 1,
                daily_credit: 100,
                today_credit: 100,
                total_credits: 100,
                start_time: String::new(),
                end_time: String::new(),
                theme_name: String::new(),
                activity_name: String::new(),
            },
            data: json!({}),
            attempts: Vec::new(),
        }
    }

    fn claim(success: bool, already: bool, credit: i64, http: u16) -> ClaimReport {
        ClaimReport {
            ok: http == 200,
            http_status: http,
            endpoint: "v2/daily-checkin",
            domain: "www.codebuddy.cn".to_string(),
            success,
            already,
            credit,
            message: String::new(),
            data: json!({}),
            attempts: Vec::new(),
        }
    }

    #[test]
    fn checked_in_status_short_circuits_to_already() {
        assert_eq!(
            decide_status(&status(true, true)),
            Some(SignOutcome::Already)
        );
    }

    #[test]
    fn inactive_status_does_not_claim() {
        assert_eq!(
            decide_status(&status(false, false)),
            Some(SignOutcome::Inactive)
        );
    }

    #[test]
    fn active_unchecked_status_needs_claim() {
        assert_eq!(decide_status(&status(true, false)), None);
    }

    #[test]
    fn claim_outcomes_map_to_states() {
        assert_eq!(
            decide_claim(&claim(true, false, 100, 200)),
            SignOutcome::Success
        );
        assert_eq!(
            decide_claim(&claim(false, true, 0, 400)),
            SignOutcome::Already
        );
        assert_eq!(
            decide_claim(&claim(false, false, 0, 401)),
            SignOutcome::AuthExpired
        );
        assert_eq!(
            decide_claim(&claim(false, false, 0, 429)),
            SignOutcome::RateLimited
        );
        assert_eq!(
            decide_claim(&claim(false, false, 0, 500)),
            SignOutcome::Failed
        );
    }

    #[test]
    fn provider_string_is_serialized_as_wire_name() {
        assert_eq!(Provider::WorkBuddy.as_str(), "workbuddy");
        assert_eq!(Provider::CodeArts.as_str(), "codearts");
    }
}

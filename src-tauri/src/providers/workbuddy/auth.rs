//! 浏览器授权流程（F2）：申请 state → 用户登录 → 轮询 token → 取 profile →
//! 写本机凭证文件 + upsert 账号。
//!
//! 未完成的会话持久化在 `auth_pending.json`，App 重启后可以继续轮询。
//! 任何返回值都不包含 token 原文。

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};

use crate::model::{Account, AuthProgress, Origin, PendingAuth, StartAuth};
use crate::net::http_client;
use crate::providers::{Provider, ProviderCredential};
use crate::store;

use super::model::{AuthGrant, AuthPoll, Profile};
use super::protocol as client;

/// 一次授权会话的有效期：10 分钟（01 §F2）。
pub const AUTH_TTL_MS: i64 = 10 * 60 * 1000;

/// 进程内的授权会话状态。启动时从 `auth_pending.json` 恢复。
#[derive(Default)]
pub struct AuthManager {
    pending: Mutex<Option<PendingAuth>>,
    /// 「重新授权」时期望的 uid；登录成别的号就拒绝保存（不做换号）。
    expected_uid: Mutex<Option<String>>,
}

impl AuthManager {
    pub fn load() -> Self {
        let pending = store::load_pending_auth().ok().flatten();
        Self {
            pending: Mutex::new(pending),
            expected_uid: Mutex::new(None),
        }
    }

    pub fn snapshot(&self) -> Option<PendingAuth> {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 先落盘再更新内存；落盘失败就不进入等待状态。
    pub fn save(&self, pending: PendingAuth) -> Result<()> {
        store::save_pending_auth(&pending)?;
        *self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(pending.clone());
        Ok(())
    }

    pub fn clear(&self) {
        let _ = store::clear_pending_auth();
        *self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .expected_uid
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    fn set_expected_uid(&self, uid: Option<String>) {
        *self
            .expected_uid
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = uid;
    }

    fn expected_uid(&self) -> Option<String> {
        self.expected_uid
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 超时的会话直接作废（state 多半已被服务端消费）。
    pub fn expire_if_stale(&self) -> bool {
        let stale = self
            .snapshot()
            .map(|p| now_ms().saturating_sub(p.created_at) >= AUTH_TTL_MS)
            .unwrap_or(false);
        if stale {
            self.clear();
        }
        stale
    }

    /// 供前端恢复弹窗用；过期的顺手清掉。
    pub fn resume_start(&self) -> Option<StartAuth> {
        self.snapshot().map(|p| StartAuth {
            state: p.state,
            auth_url: p.auth_url,
            created_at: p.created_at,
            resumed: true,
            opened: false,
        })
    }
}

/// 发起一次授权（或复用仍然有效的旧会话）。不负责打开浏览器。
pub async fn begin(manager: &AuthManager, expected_uid: Option<String>) -> Result<StartAuth> {
    manager.expire_if_stale();
    manager.set_expected_uid(expected_uid);

    if let Some(start) = manager.resume_start() {
        return Ok(start);
    }

    let http = http_client()?;
    let session = client::begin_auth(&http).await?;
    let created_at = now_ms();
    let pending = PendingAuth {
        provider: Provider::WorkBuddy,
        state: session.state.clone(),
        auth_url: session.auth_url.clone(),
        created_at,
    };
    manager.save(pending)?;

    Ok(StartAuth {
        state: session.state,
        auth_url: session.auth_url,
        created_at,
        resumed: false,
        opened: false,
    })
}

/// 轮询一次。前端每 2s 调一次；超时由这里统一判定。
pub async fn poll(manager: &AuthManager) -> Result<AuthProgress> {
    let Some(pending) = manager.snapshot() else {
        return Ok(AuthProgress::Idle);
    };
    if pending.provider != Provider::WorkBuddy {
        return Ok(AuthProgress::Failed {
            http_status: 0,
            message: "当前授权会话不属于 WorkBuddy".to_string(),
        });
    }
    if now_ms().saturating_sub(pending.created_at) >= AUTH_TTL_MS {
        manager.clear();
        return Ok(AuthProgress::Expired);
    }

    let http = http_client()?;
    match client::poll_auth(&http, &pending.state).await? {
        AuthPoll::Pending { http_status, code } => Ok(AuthProgress::Pending { http_status, code }),
        AuthPoll::Failed {
            http_status,
            message,
        } => Ok(AuthProgress::Failed {
            http_status,
            message,
        }),
        AuthPoll::Grant(grant) => finish(manager, &http, &pending, grant).await,
    }
}

async fn finish(
    manager: &AuthManager,
    http: &reqwest::Client,
    pending: &PendingAuth,
    grant: AuthGrant,
) -> Result<AuthProgress> {
    // 拿到 token 后 profile 一般都能取到；失败重试一次，再失败退回 token 自带的 uid。
    let mut profile = Profile::default();
    for attempt in 0..2 {
        match client::fetch_profile(http, &grant.credential, Some(&pending.state)).await {
            Ok((fetched, _raw)) => {
                profile = fetched;
                break;
            }
            Err(_) if attempt == 0 => {
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            }
            Err(_) => {}
        }
    }

    let uid = profile
        .uid
        .clone()
        .or_else(|| grant.uid.clone())
        .ok_or_else(|| {
            // state 已被消费，避免前端继续空轮询。
            manager.clear();
            anyhow!("授权成功但没拿到 uid，请重新发起授权")
        })?;

    let existing = store::find_account(Provider::WorkBuddy, &uid)?;

    // 「重新授权」必须登录同一个号，否则拒绝保存，避免无意的换号。
    if let Some(expected) = manager.expected_uid()
        && expected != uid
    {
        manager.clear();
        return Err(anyhow!(
            "登录的账号与要重新授权的账号不一致，未保存任何凭证。请确认浏览器登录的是同一个账号。"
        ));
    }
    let domain = profile
        .domain
        .clone()
        .or_else(|| grant.domain.clone())
        .or_else(|| client::domain_from_auth_url(&pending.auth_url))
        .or_else(|| existing.as_ref().map(|a| a.domain.clone()))
        .unwrap_or_default();

    let nickname = profile
        .nickname
        .clone()
        .or_else(|| grant.nickname.clone())
        .or_else(|| existing.as_ref().map(|a| a.nickname.clone()))
        .unwrap_or_default();

    let now = now_ms();
    let account = Account {
        uid: uid.clone(),
        nickname,
        uin: profile.uin.clone().or_else(|| {
            existing
                .as_ref()
                .and_then(|a| a.uin.clone())
                .filter(|s| !s.is_empty())
        }),
        domain,
        provider: Provider::WorkBuddy,
        enabled: existing.as_ref().map(|a| a.enabled).unwrap_or(true),
        note: existing.as_ref().and_then(|a| a.note.clone()),
        origin: Origin::BrowserAuth,
        created_at: existing.as_ref().map(|a| a.created_at).unwrap_or(now),
        last_refresh_at: Some(now),
        token_expires_at: Some(grant.credential.token_expires_at),
        refresh_expires_at: Some(grant.credential.refresh_expires_at),
    };

    // 顺序很重要：凭证先落本机文件，失败就整次授权失败，不留半套账号。
    store::save_credential(
        Provider::WorkBuddy,
        &uid,
        &ProviderCredential::WorkBuddy(grant.credential.clone()),
    )?;
    store::upsert_account(account.clone())?;
    manager.clear();

    Ok(AuthProgress::Done { account })
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

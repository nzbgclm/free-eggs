//! 前端可调用命令（M1：账号管理 + 浏览器授权）。
//!
//! 规则：命令层不做协议拼接、不打印 token；网络细节全部在 `wb::client`。

use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::store;
use crate::wb::auth::{self, AuthManager};
use crate::wb::model::{AccountView, AuthProgress, StartAuth};

/// 统一错误结构，前端按 `kind` 分类展示。
#[derive(Debug, Serialize)]
pub struct CommandError {
    pub kind: String,
    pub message: String,
}

impl CommandError {
    fn new(kind: &str, message: impl Into<String>) -> Self {
        Self {
            kind: kind.to_string(),
            message: message.into(),
        }
    }
}

impl From<anyhow::Error> for CommandError {
    fn from(err: anyhow::Error) -> Self {
        let message = format!("{err:#}");
        let kind = if message.contains("Keychain") {
            "keychain"
        } else if message.contains("HTTP") || message.contains("GET ") || message.contains("POST ")
        {
            "network"
        } else {
            "error"
        };
        CommandError::new(kind, message)
    }
}

fn not_found(message: &str) -> CommandError {
    CommandError::new("not_found", message)
}

// ---------- 列表 ----------

#[tauri::command]
pub fn list_accounts() -> Result<Vec<AccountView>, CommandError> {
    let mut accounts = store::load_accounts()?;
    accounts.sort_by_key(|a| a.created_at);
    Ok(accounts
        .into_iter()
        .map(|account| AccountView {
            has_credential: account.token_expires_at.is_some(),
            account,
        })
        .collect())
}

// ---------- 授权 ----------

/// App 启动时前端调用：有未完成（且未超时）的会话就恢复弹窗。
#[tauri::command]
pub fn pending_auth(manager: State<'_, AuthManager>) -> Option<StartAuth> {
    if manager.expire_if_stale() {
        return None;
    }
    manager.resume_start()
}

/// 发起授权；1 秒内返回 authUrl 并尝试唤起浏览器。
#[tauri::command]
pub async fn begin_add_account(
    app: AppHandle,
    manager: State<'_, AuthManager>,
    expected_uid: Option<String>,
) -> Result<StartAuth, CommandError> {
    let mut start = auth::begin(manager.inner(), expected_uid).await?;
    if !start.resumed {
        // 自动打开失败不致命：前端仍会展示链接与「打开浏览器」按钮。
        start.opened = app
            .opener()
            .open_url(start.auth_url.clone(), None::<&str>)
            .is_ok();
    }
    Ok(start)
}

/// 前端每 2s 调一次；完成后账号已写入本地。
#[tauri::command]
pub async fn poll_add_account(
    manager: State<'_, AuthManager>,
) -> Result<AuthProgress, CommandError> {
    Ok(auth::poll(manager.inner()).await?)
}

#[tauri::command]
pub fn cancel_add_account(manager: State<'_, AuthManager>) {
    manager.clear();
}

/// 只允许打开当前 pending 会话自己的 authUrl，避免变成任意 URL 打开器。
#[tauri::command]
pub fn open_pending_auth(
    app: AppHandle,
    manager: State<'_, AuthManager>,
) -> Result<(), CommandError> {
    let Some(pending) = manager.snapshot() else {
        return Err(not_found("没有进行中的授权会话"));
    };
    app.opener()
        .open_url(pending.auth_url, None::<&str>)
        .map_err(|e| CommandError::new("open_failed", format!("打开浏览器失败: {e}")))
}

// ---------- 账号操作 ----------

#[tauri::command]
pub fn delete_account(uid: String) -> Result<(), CommandError> {
    // 先删 Keychain：删不掉就保留账号，让用户重试，不留「无主 token」。
    store::delete_credential(&uid)?;
    if !store::remove_account(&uid)? {
        return Err(not_found("账号不存在"));
    }
    Ok(())
}

#[tauri::command]
pub fn set_account_enabled(uid: String, enabled: bool) -> Result<(), CommandError> {
    if !store::set_account_enabled(&uid, enabled)? {
        return Err(not_found("账号不存在"));
    }
    Ok(())
}

#[tauri::command]
pub fn set_account_note(uid: String, note: Option<String>) -> Result<(), CommandError> {
    let note = note.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if !store::set_account_note(&uid, note)? {
        return Err(not_found("账号不存在"));
    }
    Ok(())
}

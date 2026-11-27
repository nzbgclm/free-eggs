//! 前端可调用命令（M1：账号管理 + 浏览器授权）。
//!
//! 规则：命令层不做协议拼接、不打印 token；协议细节在各家的
//! `providers/<id>/protocol.rs`，这里只通过 `providers` 分派。

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

use crate::model::{Account, AccountView, AuthProgress, StartAuth};
use crate::net;
use crate::providers::{
    self, Provider, ProviderCredential,
    codearts::auth::AuthManager as CodeArtsAuth,
    workbuddy::auth::{self, AuthManager},
};
use crate::schedule;
use crate::signer::{self, SignResult};
use crate::store;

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
        let kind =
            if message.contains("HTTP") || message.contains("GET ") || message.contains("POST ") {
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
    codearts: State<'_, CodeArtsAuth>,
    provider: Option<String>,
    expected_uid: Option<String>,
) -> Result<StartAuth, CommandError> {
    let provider = match provider.as_deref() {
        None | Some("") => Provider::WorkBuddy,
        Some(value) => Provider::parse(value)
            .ok_or_else(|| CommandError::new("unsupported", "未知的供应商"))?,
    };
    let mut start = match provider {
        Provider::WorkBuddy => auth::begin(manager.inner(), expected_uid).await?,
        Provider::CodeArts => codearts.inner().begin().await?,
    };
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
    codearts: State<'_, CodeArtsAuth>,
    provider: Option<String>,
) -> Result<AuthProgress, CommandError> {
    match provider.as_deref() {
        Some("codearts") => Ok(codearts.inner().poll().await?),
        _ => Ok(auth::poll(manager.inner()).await?),
    }
}

#[tauri::command]
pub fn cancel_add_account(manager: State<'_, AuthManager>, codearts: State<'_, CodeArtsAuth>) {
    manager.clear();
    codearts.cancel();
}

/// 只允许打开当前 pending 会话自己的 authUrl，避免变成任意 URL 打开器。
#[tauri::command]
pub async fn open_settings(app: AppHandle) -> Result<(), CommandError> {
    open_settings_window(&app)
}

/// 打开（或聚焦）设置窗口；托盘菜单也走这里。
pub(crate) fn open_settings_window(app: &AppHandle) -> Result<(), CommandError> {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }
    let builder = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
        .title("设置")
        .inner_size(820.0, 600.0)
        .min_inner_size(820.0, 600.0)
        .max_inner_size(820.0, 600.0)
        .resizable(false)
        // 先隐藏，等页面加载完成再显示，避免窗口出现时的白屏闪烁。
        .visible(false)
        .on_page_load(|win, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                let _ = win.show();
                let _ = win.set_focus();
            }
        });
    // maximizable 仅桌面端可用，iOS 上不提供。
    // center/maximizable 仅桌面端可用，iOS 上不提供。
    #[cfg(desktop)]
    let builder = builder.center().maximizable(false);
    let _window = builder.build().map_err(|err| CommandError {
        kind: "window".into(),
        message: format!("打开设置窗口失败：{err}"),
    })?;
    Ok(())
}

#[tauri::command]
pub fn open_pending_auth(
    app: AppHandle,
    manager: State<'_, AuthManager>,
    codearts: State<'_, CodeArtsAuth>,
    provider: Option<String>,
) -> Result<(), CommandError> {
    let url = if provider.as_deref() == Some("codearts") {
        codearts.inner().pending_url()
    } else {
        manager.snapshot().map(|pending| pending.auth_url)
    };
    let Some(url) = url else {
        return Err(not_found("没有进行中的授权会话"));
    };
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| CommandError::new("open_failed", format!("打开浏览器失败: {e}")))
}

// ---------- 账号操作 ----------

#[tauri::command]
pub fn delete_account(uid: String) -> Result<(), CommandError> {
    let account = store::find_account_by_uid(&uid)?.ok_or_else(|| not_found("账号不存在"))?;
    // 先删本地凭证：删不掉就保留账号，让用户重试，不留「无主 token」。
    store::delete_credential(account.provider, &uid)?;
    if !store::remove_account(account.provider, &uid)? {
        return Err(not_found("账号不存在"));
    }
    Ok(())
}

#[tauri::command]
pub fn set_account_enabled(uid: String, enabled: bool) -> Result<(), CommandError> {
    let account = store::find_account_by_uid(&uid)?.ok_or_else(|| not_found("账号不存在"))?;
    if !store::set_account_enabled(account.provider, &uid, enabled)? {
        return Err(not_found("账号不存在"));
    }
    Ok(())
}

#[tauri::command]
pub fn set_account_note(uid: String, note: Option<String>) -> Result<(), CommandError> {
    let note = note.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let account = store::find_account_by_uid(&uid)?.ok_or_else(|| not_found("账号不存在"))?;
    if !store::set_account_note(account.provider, &uid, note)? {
        return Err(not_found("账号不存在"));
    }
    Ok(())
}

// ---------- 签到状态 / 领取 ----------

/// 状态查询结果（UI 视图；协议字段映射在 client 层完成）。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckinView {
    pub active: bool,
    pub checked_in: bool,
    pub streak_days: i64,
    pub daily_credit: i64,
    pub today_credit: i64,
    pub total_credits: i64,
    pub activity_name: String,
    pub start_time: String,
    pub end_time: String,
    pub http_status: u16,
    /// CodeArts 套餐积分剩余；WorkBuddy 或查询失败为 None。
    pub remaining_credits: Option<f64>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimOutcome {
    Success,
    Already,
    Inactive,
    AuthExpired,
    RateLimited,
    Failed,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimResult {
    pub outcome: ClaimOutcome,
    pub credit: i64,
    pub message: String,
    pub http_status: u16,
}

async fn load_checked_account(uid: &str) -> Result<(Account, ProviderCredential), CommandError> {
    let mut account =
        store::find_account_by_uid(uid)?.ok_or_else(|| not_found("本地没有这个账号"))?;
    if !account.enabled {
        return Err(CommandError::new("disabled", "账号已停用"));
    }
    let credential = store::load_credential(account.provider, uid)
        .map_err(|_| CommandError::new("auth_expired", "本地没有这个账号的凭证，请重新授权"))?;
    if let ProviderCredential::WorkBuddy(workbuddy) = &credential
        && workbuddy.token_expires_at <= auth::now_ms()
    {
        return Err(CommandError::new("auth_expired", "授权已过期，请重新授权"));
    }
    // CodeArts 的临时 AK/SK 只有 1 小时，命中续期窗口时先刷新再发业务请求。
    let credential = match credential {
        ProviderCredential::CodeArts(codearts) => {
            let http = net::http_client()?;
            match crate::providers::codearts::auth::ensure_valid(&http, uid, &codearts).await {
                Ok(fresh) => {
                    // 续期成功后同步账号里的过期时间，列表就不会误显示“已过期”。
                    account.token_expires_at = Some(fresh.expires_at);
                    store::upsert_account(account.clone())?;
                    ProviderCredential::CodeArts(fresh)
                }
                Err(_) => {
                    return Err(CommandError::new(
                        "auth_expired",
                        "CodeArts 授权已过期，请重新授权",
                    ));
                }
            }
        }
        other => other,
    };
    Ok((account, credential))
}

#[tauri::command]
pub async fn checkin_status(uid: String) -> Result<CheckinView, CommandError> {
    let (account, credential) = load_checked_account(&uid).await?;
    let http = net::http_client()?;
    let report = providers::status(&http, &account, &credential).await?;
    if report.http_status == 401 {
        return Err(CommandError::new("auth_expired", "授权已失效，请重新授权"));
    }
    if !report.ok {
        let message = report
            .attempts
            .last()
            .map(|attempt| attempt.message.clone())
            .unwrap_or_else(|| "签到状态查询失败".to_string());
        return Err(CommandError::new("biz", message));
    }
    let parsed = report.parsed;
    let remaining_credits = match (&account.provider, &credential) {
        (Provider::WorkBuddy, ProviderCredential::WorkBuddy(cred)) => {
            providers::workbuddy::protocol::credits(&http, &account.to_meta(), cred)
                .await
                .ok()
                .map(|credits| credits.remaining)
        }
        (Provider::CodeArts, ProviderCredential::CodeArts(cred)) => {
            providers::codearts::protocol::credits(&http, cred)
                .await
                .ok()
                .and_then(|(credits, _)| credits.remaining)
        }
        _ => None,
    };
    Ok(CheckinView {
        active: parsed.active,
        checked_in: parsed.checked_in,
        streak_days: parsed.streak_days,
        daily_credit: parsed.daily_credit,
        today_credit: parsed.today_credit,
        total_credits: parsed.total_credits,
        activity_name: parsed.activity_name,
        start_time: parsed.start_time,
        end_time: parsed.end_time,
        http_status: report.http_status,
        remaining_credits,
    })
}

#[tauri::command]
pub async fn claim_checkin(uid: String) -> Result<ClaimResult, CommandError> {
    let (account, credential) = load_checked_account(&uid).await?;
    let http = net::http_client()?;
    let report = providers::claim(&http, &account, &credential).await?;

    let outcome = if report.success {
        ClaimOutcome::Success
    } else if report.already {
        ClaimOutcome::Already
    } else if report.http_status == 401 {
        ClaimOutcome::AuthExpired
    } else if report.http_status == 429 {
        ClaimOutcome::RateLimited
    } else {
        ClaimOutcome::Failed
    };
    let message = if !report.message.is_empty() {
        report.message.clone()
    } else {
        report
            .attempts
            .last()
            .map(|attempt| attempt.message.clone())
            .unwrap_or_default()
    };

    Ok(ClaimResult {
        outcome,
        credit: report.credit,
        message,
        http_status: report.http_status,
    })
}

// ---------- 批量签到 ----------

/// 一键签到：对所有启用账号跑一轮，行为与 headless 完全一致。
#[tauri::command]
pub async fn claim_all(app: AppHandle) -> Result<Vec<SignResult>, CommandError> {
    let results = signer::run(3).await.map_err(CommandError::from)?;
    notify_batch(&app, &results);
    Ok(results)
}

/// 批量结束后发一条系统通知；未授权或被拒绝时静默失败。
pub(crate) fn notify_batch(app: &AppHandle, results: &[SignResult]) {
    let success = results
        .iter()
        .filter(|result| result.outcome == signer::SignOutcome::Success)
        .count();
    let already = results
        .iter()
        .filter(|result| result.outcome == signer::SignOutcome::Already)
        .count();
    let failed = results.len().saturating_sub(success + already);
    let mut body = format!("成功 {success} · 已签 {already}");
    if failed > 0 {
        body.push_str(&format!(" · 失败 {failed}"));
    }
    let _ = app
        .notification()
        .builder()
        .title("FreeEggs 签到完成")
        .body(body)
        .show();
}

// ---------- 调度与日志（M2） ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleStatus {
    pub installed: bool,
    pub plist_path: String,
    pub program: String,
    pub triggers: Vec<String>,
}

fn schedule_status_now() -> Result<ScheduleStatus, CommandError> {
    let program =
        std::env::current_exe().map_err(|err| CommandError::new("error", err.to_string()))?;
    Ok(ScheduleStatus {
        installed: schedule::is_installed(),
        plist_path: schedule::plist_path().display().to_string(),
        program: program.display().to_string(),
        triggers: ["06:00", "07:30", "09:00"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    })
}

#[tauri::command]
pub fn schedule_status() -> Result<ScheduleStatus, CommandError> {
    schedule_status_now()
}

/// 安装/更新 LaunchAgent；ProgramArguments 指向当前进程的可执行文件。
#[tauri::command]
pub fn install_schedule() -> Result<ScheduleStatus, CommandError> {
    let program =
        std::env::current_exe().map_err(|err| CommandError::new("error", err.to_string()))?;
    schedule::install(&program).map_err(CommandError::from)?;
    schedule_status_now()
}

#[tauri::command]
pub fn uninstall_schedule() -> Result<ScheduleStatus, CommandError> {
    schedule::uninstall().map_err(CommandError::from)?;
    schedule_status_now()
}

/// 最近的签到日志（新→旧），已脱敏；解析失败的行直接跳过。
#[tauri::command]
pub fn list_sign_logs(limit: usize) -> Result<Vec<Value>, CommandError> {
    let limit = limit.clamp(1, 500);
    let path = crate::log::sign_log_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|err| CommandError::new("error", err.to_string()))?;
    // 同一账号同一天只保留一条：成功的优先，否则保留第一次「今日已签」。
    let mut rows: Vec<Value> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for row in text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    {
        let key = (
            row.get("provider").and_then(Value::as_str),
            row.get("uid").and_then(Value::as_str),
            crate::log::entry_day(&row),
        );
        let (Some(provider), Some(uid), Some(day)) = key else {
            rows.push(row);
            continue;
        };
        let key = format!("{provider}:{uid}:{day}");
        let success = row.get("outcome").and_then(Value::as_str) == Some("success");
        match index.get(&key) {
            Some(&at) => {
                let existing = rows[at].get("outcome").and_then(Value::as_str) == Some("success");
                if success && !existing {
                    rows[at] = row;
                }
            }
            None => {
                index.insert(key, rows.len());
                rows.push(row);
            }
        }
    }
    let start = rows.len().saturating_sub(limit);
    Ok(rows.split_off(start))
}

//! 前端可调用命令（M1：账号管理 + 浏览器授权）。
//!
//! 规则：命令层不做协议拼接、不打印 token；协议细节在各家的
//! `providers/<id>/protocol.rs`，这里只通过 `providers` 分派。

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

use crate::model::{Account, AccountView, AuthProgress, Origin, StartAuth};
use crate::net;
use crate::providers::{
    self, Provider, ProviderCredential,
    codearts::auth::AuthManager as CodeArtsAuth,
    raccoon::auth::AuthManager as RaccoonAuth,
    workbuddy::auth::{self, AuthManager},
    workbuddy::model::{Credential, TravelClaim, TravelOverview, TravelStatus},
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
        let kind = if message.contains("登录已过期") {
            "auth_expired"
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
            // 豆包凭证没有过期时间；其他供应商仍以 token 过期时间判断。
            has_credential: account.token_expires_at.is_some()
                || account.provider == Provider::Doubao,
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
    raccoon: State<'_, RaccoonAuth>,
    provider: Option<String>,
    expected_uid: Option<String>,
    switch_account: Option<bool>,
) -> Result<StartAuth, CommandError> {
    let switch_account = switch_account.unwrap_or(false);
    let provider = match provider.as_deref() {
        None | Some("") => Provider::WorkBuddy,
        Some(value) => Provider::parse(value)
            .ok_or_else(|| CommandError::new("unsupported", "未知的供应商"))?,
    };
    let mut start = match provider {
        Provider::WorkBuddy => auth::begin(manager.inner(), expected_uid).await?,
        Provider::CodeArts => codearts.inner().begin(switch_account).await?,
        Provider::Doubao => {
            return Err(CommandError::new(
                "unsupported",
                "豆包使用 Cookie 授权，请粘贴 Cookie 添加",
            ));
        }
        Provider::Raccoon => raccoon.inner().begin(switch_account).await?,
    };
    // iOS 上应用内 WebView 登录完既没有导航条也没有返回手势，用户出不来；
    // 统一交给系统浏览器（自带返回），完成后再回来点「已登录，继续」。
    let auto_open = !cfg!(target_os = "ios");
    if !start.resumed && auto_open {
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
    raccoon: State<'_, RaccoonAuth>,
    provider: Option<String>,
) -> Result<AuthProgress, CommandError> {
    match provider.as_deref() {
        Some("codearts") => Ok(codearts.inner().poll().await?),
        Some("raccoon") => Ok(raccoon.inner().poll().await?),
        _ => Ok(auth::poll(manager.inner()).await?),
    }
}

#[tauri::command]
pub fn cancel_add_account(
    manager: State<'_, AuthManager>,
    codearts: State<'_, CodeArtsAuth>,
    raccoon: State<'_, RaccoonAuth>,
) {
    manager.clear();
    codearts.cancel();
    raccoon.cancel();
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
    raccoon: State<'_, RaccoonAuth>,
    provider: Option<String>,
) -> Result<(), CommandError> {
    let url = match provider.as_deref() {
        Some("codearts") => codearts.inner().pending_url(),
        Some("raccoon") => raccoon.inner().pending_url(),
        _ => manager.snapshot().map(|pending| pending.auth_url),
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
        // 小浣熊的 access token 有过期时间，命中续期窗口时先换新 token。
        ProviderCredential::Raccoon(raccoon) => {
            let http = net::http_client()?;
            match crate::providers::raccoon::auth::ensure_valid(&http, uid, &raccoon).await {
                Ok(fresh) => {
                    account.token_expires_at = Some(fresh.expires_at);
                    store::upsert_account(account.clone())?;
                    ProviderCredential::Raccoon(fresh)
                }
                Err(_) => {
                    return Err(CommandError::new(
                        "auth_expired",
                        "小浣熊授权已过期，请重新授权",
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
        // 豆包没有可靠的总积分接口；额度接口只覆盖活动赠送额度且常返回
        // login invalid。这里只在拿到正数时才展示，避免误报「总剩余 0」。
        (Provider::Doubao, ProviderCredential::Doubao(cred)) => {
            providers::doubao::credits(&http, cred)
                .await
                .ok()
                .map(|credits| credits.remaining)
                .filter(|remaining| *remaining > 0.0)
        }
        (Provider::Raccoon, ProviderCredential::Raccoon(cred)) => {
            providers::raccoon::credits(&http, cred)
                .await
                .ok()
                .map(|credits| credits.remaining)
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

// ---------- 积分明细 ----------

/// 一笔即将到期的额度/积分。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditExpiryView {
    /// 分组名，如「活动赠送额度」。
    pub title: String,
    /// Unix 毫秒。
    pub expire_at: i64,
    /// 到期会失效的积分；供应商没给数量时为 None。
    pub amount: Option<f64>,
}

/// 一个账号的积分明细：剩余 + 到期列表。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditDetailView {
    pub provider: Provider,
    pub uid: String,
    pub nickname: String,
    /// 接口拿不到余额时为 None（显示「—」而不是误报 0）。
    pub remaining: Option<f64>,
    /// 到期明细；目前只有豆包接口返回，其他家为空。
    pub expiring: Vec<CreditExpiryView>,
    /// 查询失败的说明；成功为 None。
    pub error: Option<String>,
}

/// 积分明细页：逐启用账号查余额与到期日。
///
/// 某个账号查询失败不影响其他账号——失败的那条带 `error` 字段返回，
/// 前端显示「查询失败」而不是整页空白。
#[tauri::command]
pub async fn credits_overview() -> Result<Vec<CreditDetailView>, CommandError> {
    let accounts = store::load_accounts()?;
    let http = net::http_client()?;
    let mut details = Vec::new();
    for account in accounts.into_iter().filter(|account| account.enabled) {
        let credential = match store::load_credential(account.provider, &account.uid) {
            Ok(credential) => credential,
            Err(_) => {
                details.push(CreditDetailView {
                    provider: account.provider,
                    uid: account.uid.clone(),
                    nickname: account.nickname.clone(),
                    remaining: None,
                    expiring: Vec::new(),
                    error: Some("本地没有凭证".to_string()),
                });
                continue;
            }
        };
        let result: Result<(Option<f64>, Vec<CreditExpiryView>), String> = async {
            match (&account.provider, &credential) {
                (Provider::WorkBuddy, ProviderCredential::WorkBuddy(cred)) => {
                    let credits =
                        providers::workbuddy::protocol::credits(&http, &account.to_meta(), cred)
                            .await?;
                    // 到期信息是 best-effort：失败不影响余额展示。
                    let expiring = providers::workbuddy::package_expiries(
                        &http,
                        &account.to_meta(),
                        cred,
                    )
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|entry| CreditExpiryView {
                        title: entry.title,
                        expire_at: entry.expire_at,
                        amount: Some(entry.amount),
                    })
                    .collect();
                    Ok((Some(credits.remaining), expiring))
                }
                (Provider::CodeArts, ProviderCredential::CodeArts(cred)) => {
                    let (credits, _) = providers::codearts::protocol::credits(&http, cred).await?;
                    Ok((credits.remaining, Vec::new()))
                }
                (Provider::Doubao, ProviderCredential::Doubao(cred)) => {
                    let (credits, expiring) =
                        providers::doubao::credits_detail(&http, cred).await?;
                    let expiring = expiring
                        .into_iter()
                        .map(|entry| CreditExpiryView {
                            title: entry.title,
                            expire_at: entry.expire_at,
                            amount: entry.amount,
                        })
                        .collect();
                    Ok((Some(credits.remaining).filter(|r| *r > 0.0), expiring))
                }
                (Provider::Raccoon, ProviderCredential::Raccoon(cred)) => {
                    let credits = providers::raccoon::credits(&http, cred).await?;
                    let items = providers::raccoon::income_bills(&http, cred).await?;
                    // expire_at 是 ISO 8601 带时区字符串，转成毫秒；解析失败就跳过。
                    let expiring = items
                        .iter()
                        .filter(|item| !item.expire_at.is_empty())
                        .filter_map(|item| {
                            chrono::DateTime::parse_from_rfc3339(&item.expire_at)
                                .ok()
                                .map(|t| CreditExpiryView {
                                    title: item.event_name.clone(),
                                    expire_at: t.timestamp_millis(),
                                    amount: Some(item.points as f64),
                                })
                        })
                        .collect();
                    Ok((Some(credits.remaining), expiring))
                }
                _ => Ok((None, Vec::new())),
            }
        }
        .await
        .map_err(|err: anyhow::Error| format!("{err:#}"));
        let (remaining, expiring, error) = match result {
            Ok((remaining, expiring)) => (remaining, expiring, None),
            Err(message) => (None, Vec::new(), Some(message)),
        };
        details.push(CreditDetailView {
            provider: account.provider,
            uid: account.uid.clone(),
            nickname: account.nickname.clone(),
            remaining,
            expiring,
            error,
        });
    }
    Ok(details)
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

// ---------- WorkBuddy 宠物旅行 ----------

fn travel_error(err: anyhow::Error) -> CommandError {
    let message = format!("{err:#}");
    let kind = if message.contains("401") || message.contains("授权已失效") {
        "auth_expired"
    } else {
        "biz"
    };
    CommandError::new(kind, message)
}

fn workbuddy_credential(
    account: &Account,
    credential: ProviderCredential,
) -> Result<Credential, CommandError> {
    match (account.provider, credential) {
        (Provider::WorkBuddy, ProviderCredential::WorkBuddy(cred)) => Ok(cred),
        _ => Err(CommandError::new(
            "unsupported",
            "宠物旅行目前只支持 WorkBuddy 账号",
        )),
    }
}

#[tauri::command]
pub async fn workbuddy_travel_overview(uid: String) -> Result<TravelOverview, CommandError> {
    let (account, credential) = load_checked_account(&uid).await?;
    let cred = workbuddy_credential(&account, credential)?;
    let meta = account.to_meta();
    let http = net::http_client()?;
    let (status, config) = tokio::join!(
        providers::workbuddy::protocol::travel_status(&http, &meta, &cred),
        providers::workbuddy::protocol::travel_config(&http, &meta, &cred)
    );
    let status = status.map_err(travel_error)?;
    let config = config.map_err(travel_error)?;
    let buddy = providers::workbuddy::protocol::travel_buddy(&http, &meta, &cred)
        .await
        .ok()
        .flatten();
    let records = providers::workbuddy::protocol::travel_records(&http, &meta, &cred, 1, 20)
        .await
        .map(|page| page.records)
        .unwrap_or_default();
    Ok(TravelOverview {
        buddy,
        status,
        config,
        records,
    })
}

#[tauri::command]
pub async fn workbuddy_travel_depart(
    uid: String,
    location_id: i64,
) -> Result<TravelStatus, CommandError> {
    let (account, credential) = load_checked_account(&uid).await?;
    let cred = workbuddy_credential(&account, credential)?;
    let meta = account.to_meta();
    let http = net::http_client()?;
    providers::workbuddy::protocol::travel_depart(&http, &meta, &cred, location_id)
        .await
        .map_err(travel_error)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TravelDepartResult {
    pub uid: String,
    pub nickname: String,
    pub outcome: String,
    pub location: String,
    pub arrive_at: i64,
    pub reward_credit: f64,
    /// 本次顺带领取到的旅行奖励积分（0 表示没有可领的）。
    pub claimed_credit: f64,
    pub message: String,
}

/// 一键把今天还没出发的 WorkBuddy 宠物都派出去；逐个账号容错。
#[tauri::command]
pub async fn workbuddy_travel_depart_all() -> Result<Vec<TravelDepartResult>, CommandError> {
    let accounts = store::load_accounts()?;
    let http = net::http_client()?;
    let now = auth::now_ms();
    let mut results = Vec::new();
    let mut index = 0usize;

    for account in accounts
        .into_iter()
        .filter(|account| account.provider == Provider::WorkBuddy && account.enabled)
    {
        let uid = account.uid.clone();
        let nickname = account.nickname.clone();
        let mut result = TravelDepartResult {
            uid: uid.clone(),
            nickname,
            outcome: "skipped".into(),
            location: String::new(),
            arrive_at: 0,
            reward_credit: 0.0,
            claimed_credit: 0.0,
            message: String::new(),
        };

        let credential = match store::load_credential(Provider::WorkBuddy, &uid) {
            Ok(ProviderCredential::WorkBuddy(credential)) => credential,
            _ => {
                result.message = "本地没有凭证，请重新授权".into();
                results.push(result);
                continue;
            }
        };
        if credential.token_expires_at <= now {
            result.message = "授权已过期，请重新授权".into();
            results.push(result);
            continue;
        }

        let meta = account.to_meta();
        let status =
            match providers::workbuddy::protocol::travel_status(&http, &meta, &credential).await {
                Ok(status) => status,
                Err(err) => {
                    result.message = format!("{err:#}");
                    results.push(result);
                    continue;
                }
            };
        // 宠物旅行归来时先领奖励，领完继续往下走，顺带把它重新派出去。
        let mut status = status;
        if status.state == "arrived" {
            match providers::workbuddy::protocol::travel_claim(&http, &meta, &credential).await {
                Ok(claim) => {
                    result.claimed_credit = claim.credit;
                    result.message = format!("已领取旅行奖励 +{}", claim.credit);
                    // 领取后重新读一次状态，确认已回到 idle 再决定是否出发。
                    match providers::workbuddy::protocol::travel_status(&http, &meta, &credential)
                        .await
                    {
                        Ok(refreshed) => status = refreshed,
                        Err(err) => {
                            result.message = format!("已领取旅行奖励，但刷新状态失败：{err:#}");
                            results.push(result);
                            continue;
                        }
                    }
                }
                Err(err) => {
                    result.message = format!("旅行已归来，领取奖励失败：{err:#}");
                    results.push(result);
                    continue;
                }
            }
        }
        if status.state != "idle" {
            result.message = "正在旅行中".into();
            results.push(result);
            continue;
        }
        if status.daily_limit_reached {
            result.message = "今天已经旅行过了".into();
            results.push(result);
            continue;
        }

        let config =
            match providers::workbuddy::protocol::travel_config(&http, &meta, &credential).await {
                Ok(config) if !config.locations.is_empty() => config,
                Ok(_) => {
                    result.message = "没有可去的目的地".into();
                    results.push(result);
                    continue;
                }
                Err(err) => {
                    result.message = format!("{err:#}");
                    results.push(result);
                    continue;
                }
            };

        // 轮流选目的地，避免所有账号都去同一个地方。
        let place = &config.locations[index % config.locations.len()];
        index += 1;
        match providers::workbuddy::protocol::travel_depart(&http, &meta, &credential, place.id)
            .await
        {
            Ok(status) => {
                result.outcome = "departed".into();
                result.location = status
                    .location
                    .as_ref()
                    .map(|location| location.name.clone())
                    .unwrap_or_else(|| place.name.clone());
                result.arrive_at = status.arrive_at;
                result.reward_credit = status.reward_credit;
                // 刚领过奖励的，把「已领 + 已派出」一起告诉用户。
                if result.claimed_credit > 0.0 {
                    result.message = format!(
                        "已领取旅行奖励 +{}，已重新出发去{}",
                        result.claimed_credit, result.location
                    );
                }
            }
            Err(err) => {
                result.outcome = "failed".into();
                result.message = format!("{err:#}");
            }
        }
        results.push(result);
    }

    Ok(results)
}

#[tauri::command]
pub async fn workbuddy_travel_claim(uid: String) -> Result<TravelClaim, CommandError> {
    let (account, credential) = load_checked_account(&uid).await?;
    let cred = workbuddy_credential(&account, credential)?;
    let meta = account.to_meta();
    let http = net::http_client()?;
    providers::workbuddy::protocol::travel_claim(&http, &meta, &cred)
        .await
        .map_err(travel_error)
}

// ---------- 豆包 Cookie 授权 ----------

/// 用一条已登录的豆包 Cookie 验证并添加账号。
#[tauri::command]
pub async fn add_doubao_account(cookie: String) -> Result<AccountView, CommandError> {
    register_doubao_account(&cookie, None).await
}

/// 在登录窗页面里取昵称/豆包号。
///
/// 注入脚本调 `profile/self`（页面自动带 msToken），把结果写进 `document.title`，
/// 这里轮询 `window.title()` 读取。最多等约 6 秒；取不到就返回 `None`，
/// 让调用方退回「豆包 <uid 后 6 位>」。
async fn probe_doubao_nickname(window: &tauri::WebviewWindow) -> Option<String> {
    let script = providers::doubao::profile_probe_script();
    // 先清掉上一轮可能残留的回传 cookie。
    let _ = window.eval("document.cookie = '__fe_profile=; path=/; max-age=0';");
    if window.eval(&script).is_err() {
        return None;
    }
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let cookies = match window.cookies() {
            Ok(cookies) => cookies,
            Err(_) => continue,
        };
        let payload = cookies
            .iter()
            .find(|cookie| cookie.name() == "__fe_profile")
            .map(|cookie| cookie.value().to_string());
        let Some(payload) = payload else { continue };
        let decoded = percent_decode(&payload);
        if let Some(result) = providers::doubao::parse_profile_title(&decoded) {
            match result {
                Ok(profile) => {
                    let nickname = profile.display_nickname();
                    doubao_log(&format!("profile ok: nickname={nickname:?}"));
                    return nickname;
                }
                Err(err) => {
                    doubao_log(&format!("profile error: {err}"));
                    return None;
                }
            }
        }
    }
    doubao_log("profile timeout");
    None
}

/// 解码 JS `encodeURIComponent` 写进 cookie 的值（只处理 %XX，够用）。
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) async fn register_doubao_account(
    cookie: &str,
    nickname: Option<String>,
) -> Result<AccountView, CommandError> {
    let http = net::http_client()?;
    let (uid, credential) = providers::doubao::login(&http, cookie).await?;
    let now = auth::now_ms();
    let existing = store::find_account(Provider::Doubao, &uid)?;
    let nickname = existing
        .as_ref()
        .map(|account| account.nickname.clone())
        .or(nickname)
        .unwrap_or_else(|| {
            let suffix: String = uid
                .chars()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!("豆包 {suffix}")
        });
    let account = Account {
        uid: uid.clone(),
        nickname,
        uin: None,
        domain: "doubao".to_string(),
        provider: Provider::Doubao,
        enabled: true,
        note: existing.as_ref().and_then(|account| account.note.clone()),
        origin: Origin::BrowserAuth,
        created_at: existing
            .as_ref()
            .map(|account| account.created_at)
            .unwrap_or(now),
        last_refresh_at: Some(now),
        token_expires_at: None,
        refresh_expires_at: None,
    };
    store::save_credential(
        Provider::Doubao,
        &uid,
        &ProviderCredential::Doubao(credential),
    )?;
    store::upsert_account(account.clone())?;
    Ok(AccountView {
        has_credential: true,
        account,
    })
}

// ---------- 商汤小浣熊 access token 授权 ----------

/// 用一条已登录的小浣熊 access token 验证并添加账号。
#[tauri::command]
pub async fn add_raccoon_account(access_token: String) -> Result<AccountView, CommandError> {
    register_raccoon_account(&access_token).await
}

pub(crate) async fn register_raccoon_account(
    access_token: &str,
) -> Result<AccountView, CommandError> {
    let http = net::http_client()?;
    let (uid, credential) = providers::raccoon::login(&http, access_token).await?;
    let now = auth::now_ms();
    let existing = store::find_account(Provider::Raccoon, &uid)?;
    let nickname = existing
        .as_ref()
        .map(|account| account.nickname.clone())
        .unwrap_or_else(|| {
            let suffix: String = uid
                .chars()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!("小浣熊 {suffix}")
        });
    let account = Account {
        uid: uid.clone(),
        nickname,
        uin: None,
        domain: "raccoon".to_string(),
        provider: Provider::Raccoon,
        enabled: true,
        note: existing.as_ref().and_then(|account| account.note.clone()),
        origin: Origin::BrowserAuth,
        created_at: existing
            .as_ref()
            .map(|account| account.created_at)
            .unwrap_or(now),
        last_refresh_at: Some(now),
        token_expires_at: Some(credential.expires_at),
        refresh_expires_at: None,
    };
    store::save_credential(
        Provider::Raccoon,
        &uid,
        &ProviderCredential::Raccoon(credential),
    )?;
    store::upsert_account(account.clone())?;
    Ok(AccountView {
        has_credential: true,
        account,
    })
}

static DOUBAO_LOGIN_ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn doubao_log(message: &str) {
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("/tmp/freeeggs-doubao.log")
    {
        let _ = writeln!(file, "{message}");
    }
}

/// 打开豆包登录窗口；登录态出现 Cookie 后自动建账号并关闭窗口。
///
/// 每次打开都用一个**全新的数据目录**（`doubao-login-<attempt>`），这样上一个
/// 豆包账号的 Cookie 不会带过来——否则再点「添加」会直接落到已登录状态，加不了
/// 第二个账号。用完即删。
///
/// 窗口 label 每次带 attempt 后缀（`doubao-login-<attempt>`），避免旧窗口异步
/// 关闭期间 label 还没释放、新窗口创建失败（"a webview with label already
/// exists"）。
#[tauri::command]
pub fn open_doubao_login(app: AppHandle) -> Result<(), CommandError> {
    use std::sync::atomic::Ordering;
    // 每次点击都开新会话：旧窗口关掉、旧轮询任务凭 attempt 号自动失效，
    // 避免“重新打开”后还被上一轮的失败事件覆盖。
    let attempt = DOUBAO_LOGIN_ATTEMPT.fetch_add(1, Ordering::SeqCst) + 1;
    doubao_log(&format!("open: attempt={attempt} fresh profile"));
    // 关掉所有上一轮的豆包登录窗（label 带 attempt 后缀，可能不止一个残留）。
    for (label, window) in app.webview_windows() {
        if label.starts_with("doubao-login") {
            let _ = window.close();
        }
    }
    let label = format!("doubao-login-{attempt}");
    let mut opened = None;
    let mut last_error = String::new();
    for _ in 0..6 {
        let url: tauri::Url = "https://www.doubao.com/chat/"
            .parse()
            .map_err(|err| CommandError::new("window", format!("无效的豆包地址：{err}")))?;
        // iOS 用手机版网页：布局在手机屏上完整可操作，登录后同样下发
        // `sessionid` / `multi_sids`。桌面端用桌面 UA，保持原有网页版登录。
        #[cfg(target_os = "ios")]
        let user_agent = providers::doubao::protocol::mobile_user_agent();
        #[cfg(not(target_os = "ios"))]
        let user_agent = providers::doubao::protocol::desktop_user_agent();
        #[cfg(desktop)]
        let mut builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(url))
            .title("登录豆包")
            .inner_size(460.0, 720.0)
            .min_inner_size(360.0, 600.0)
            .user_agent(user_agent);
        // iOS 的窗口铺满整个屏幕（不写死尺寸，不同机型屏幕不一样），
        // 手机版页面自然按屏幕宽度布局；注入安全区脚本，避免顶部按钮被状态栏压住。
        #[cfg(not(desktop))]
        let builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(url))
            .title("登录豆包")
            .user_agent(user_agent)
            .initialization_script(providers::doubao::protocol::SAFE_AREA_SCRIPT);

        // 桌面端用独立数据目录隔离 Cookie；iOS 不支持 data_directory，靠
        // non-persistent 数据存储 + 打开后清 Cookie 兜底。
        #[cfg(desktop)]
        {
            let profile = doubao_profile_dir(attempt);
            builder = builder.data_directory(profile);
        }
        match builder.build() {
            Ok(window) => {
                opened = Some(window);
                break;
            }
            Err(err) => {
                last_error = err.to_string();
                // 旧窗口的关闭是异步的；等事件循环回收 label 后再试，避免
                // "a webview with label `doubao-login` already exists"。
                std::thread::sleep(std::time::Duration::from_millis(180));
            }
        }
    }
    let window = opened.ok_or_else(|| {
        CommandError::new("window", format!("打开豆包登录窗口失败：{last_error}"))
    })?;
    let app2 = app.clone();
    let profile = doubao_profile_dir(attempt);
    let window_label = label.clone();
    tauri::async_runtime::spawn(async move {
        // 无痕模式在 macOS 上仍可能复用 WKWebView 的 Cookie 存储；
        // 先删掉豆包域的 Cookie 再刷新，保证每次都是未登录的登录页。
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        // 窗口可能已被用户关掉（或已被新一轮替换），先确认它还在。
        if app2.get_webview_window(&window_label).is_none() {
            return;
        }
        let _ = window.show();
        let _ = window.set_focus();
        // iOS 没有独立数据目录，打开后把豆包域 Cookie 清掉再刷新，
        // 尽量让页面回到未登录态（页面已开始加载，偶尔会晚一步）。
        #[cfg(target_os = "ios")]
        {
            if let Ok(cookies) = window.cookies() {
                for cookie in cookies {
                    let domain = cookie.domain().unwrap_or_default();
                    if domain.contains("doubao.com") {
                        let _ = window.delete_cookie(cookie);
                    }
                }
                let _ = window.eval("location.reload()");
            }
        }
        let mut warned_existing = false;
        for _ in 0..200 {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            if DOUBAO_LOGIN_ATTEMPT.load(Ordering::SeqCst) != attempt {
                return;
            }
            if app2.get_webview_window(&window_label).is_none() {
                doubao_log("window gone");
                let _ = app2.emit("doubao-login-failed", "登录窗口已关闭");
                return;
            }
            let cookies = match window.cookies() {
                Ok(cookies) => cookies,
                Err(err) => {
                    doubao_log(&format!("cookie error: {err}"));
                    continue;
                }
            };
            doubao_log(&format!(
                "cookies={} names={:?}",
                cookies.len(),
                cookies
                    .iter()
                    .map(|cookie| cookie.name())
                    .collect::<Vec<_>>()
            ));
            let has_session = cookies.iter().any(|cookie| cookie.name() == "sessionid");
            let has_sids = cookies.iter().any(|cookie| cookie.name() == "multi_sids");
            if !has_session || !has_sids {
                continue;
            }
            let header = cookies
                .iter()
                .filter(|cookie| {
                    cookie
                        .domain()
                        .is_none_or(|domain| domain.contains("doubao.com"))
                })
                .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
                .collect::<Vec<_>>()
                .join("; ");
            // iOS 上没有 data_directory，WebView 会沿用上一个账号的 Cookie。
            // 如果当前 Cookie 属于已经添加过的账号，就别急着"完成"——继续等
            // 用户在这个窗口里换成另一个账号登录。
            if let Some(uid) = providers::doubao::protocol::account_uid(&header) {
                let already = store::find_account(Provider::Doubao, &uid)
                    .ok()
                    .flatten()
                    .is_some();
                if already {
                    if !warned_existing {
                        doubao_log(&format!("existing account {uid}, waiting for switch"));
                        let _ = app2.emit(
                            "doubao-login-existing",
                            "当前是已添加过的豆包账号，请在窗口里退出登录后换另一个账号登录。",
                        );
                        warned_existing = true;
                    }
                    continue;
                }
            }
            doubao_log("register start");
            // 趁登录窗还在，先在页面上下文里取昵称/豆包号（profile/self 需要
            // 前端生成的 msToken，Rust 侧拿 Cookie 直接请求会 710010202）。
            let nickname = probe_doubao_nickname(&window).await;
            match register_doubao_account(&header, nickname).await {
                Ok(view) => {
                    doubao_log(&format!("register ok: {}", view.account.uid));
                    if DOUBAO_LOGIN_ATTEMPT.load(Ordering::SeqCst) == attempt {
                        let _ = app2.emit("doubao-added", &view);
                    }
                }
                Err(err) => {
                    doubao_log(&format!("register error: {}", err.message));
                    if DOUBAO_LOGIN_ATTEMPT.load(Ordering::SeqCst) == attempt {
                        let _ = app2.emit("doubao-login-failed", err.message);
                    }
                }
            }
            let _ = window.close();
            cleanup_doubao_profile(&profile);
            return;
        }
        if DOUBAO_LOGIN_ATTEMPT.load(Ordering::SeqCst) == attempt {
            let _ = app2.emit("doubao-login-failed", "登录超时，请重试");
        }
        let _ = window.close();
        cleanup_doubao_profile(&profile);
    });
    Ok(())
}

/// 每次豆包登录用的独立 WebView 数据目录；用完删除，避免累积。
fn doubao_profile_dir(attempt: u64) -> std::path::PathBuf {
    std::env::temp_dir()
        .join("freeeggs")
        .join(format!("doubao-login-{attempt}"))
}

fn cleanup_doubao_profile(dir: &std::path::Path) {
    if dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// 前端据此决定授权流程的分支（iOS 没有可用的本地回调端口，见下）。
#[tauri::command]
pub fn is_ios() -> bool {
    cfg!(target_os = "ios")
}

/// 关闭豆包登录窗口（取消）。
#[tauri::command]
pub fn close_doubao_login(app: AppHandle) -> Result<(), CommandError> {
    use std::sync::atomic::Ordering;
    DOUBAO_LOGIN_ATTEMPT.fetch_add(1, Ordering::SeqCst);
    for (label, window) in app.webview_windows() {
        if label.starts_with("doubao-login") {
            let _ = window.close();
        }
    }
    Ok(())
}

/// 关闭豆包登录窗口并回到主界面（iOS 上登录窗铺满屏幕，需要一个明确的出口）。
#[tauri::command]
pub fn close_doubao_login_and_back(app: AppHandle) -> Result<(), CommandError> {
    use std::sync::atomic::Ordering;
    DOUBAO_LOGIN_ATTEMPT.fetch_add(1, Ordering::SeqCst);
    // 先关窗再切主窗口：iOS 上被盖住的窗口调用 show/set_focus 不一定生效，
    // 关掉最上层窗口后主界面自然回到前台。
    for (label, window) in app.webview_windows() {
        if label.starts_with("doubao-login") {
            let _ = window.close();
        }
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.show();
        let _ = main.set_focus();
    }
    let _ = app.emit("doubao-login-failed", "已取消豆包登录");
    Ok(())
}

/// 关闭豆包登录窗口（不切主窗口）。供登录窗内注入的「‹ 返回」按钮通过
/// `window.close()` 无法使用时兜底调用。
#[tauri::command]
pub fn close_doubao_login_window(app: AppHandle) -> Result<(), CommandError> {
    use std::sync::atomic::Ordering;
    DOUBAO_LOGIN_ATTEMPT.fetch_add(1, Ordering::SeqCst);
    for (label, window) in app.webview_windows() {
        if label.starts_with("doubao-login") {
            let _ = window.close();
        }
    }
    let _ = app.emit("doubao-login-failed", "已取消豆包登录");
    Ok(())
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

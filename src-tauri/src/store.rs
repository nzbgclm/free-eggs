//! 本地持久化：
//! - 账号元数据 → `~/Library/Application Support/app.wbcheckin/accounts.json`（**不含 token**）
//! - 授权中间态 → 同目录 `auth_pending.json`（state / authUrl / 时间，不含 token）
//! - 凭证 → 同目录 `credentials.json`（本机 0600；按 uid 存 map，**不进日志/不打印**）
//!
//! 所有写文件都是「同目录临时文件 + rename + 0600」，避免半截 JSON。
//! v1 单进程，账号文件用一把进程内互斥锁串行化读改写。

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use anyhow::{Context, Result, anyhow};
use keyring::Entry;
use serde::Serialize;

use crate::model::{Account, Origin, PendingAuth};
use crate::providers::workbuddy::model::{AccountMeta, Credential};

/// 旧版 Keychain 服务名；只在一次性迁移时读取。
const LEGACY_KEYCHAIN_SERVICE: &str = "app.wbcheckin.credentials";
const LEGACY_KEYCHAIN_PREFIX: &str = "workbuddy:";

pub const CREDENTIALS_FILE: &str = "credentials.json";

/// 与 `tauri.conf.json` 的 identifier 保持一致。
const APP_IDENTIFIER: &str = "app.wbcheckin";
/// 仅测试/调试用：覆盖数据目录。
const DATA_DIR_ENV: &str = "WBCHECKIN_DATA_DIR";

static STORE_LOCK: Mutex<()> = Mutex::new(());
static CRED_LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    // 单进程内只有短临界区；即使前面有 panic 中毒，也继续用（数据要么完整要么未写）。
    STORE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------- 凭证（本机文件） ----------

type CredentialMap = BTreeMap<String, Credential>;

fn cred_lock() -> MutexGuard<'static, ()> {
    CRED_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn credentials_path() -> PathBuf {
    data_dir().join(CREDENTIALS_FILE)
}

fn read_credentials() -> Result<CredentialMap> {
    Ok(read_json(&credentials_path())?.unwrap_or_default())
}

fn write_credentials(map: &CredentialMap) -> Result<()> {
    write_private_json(&credentials_path(), map)
}

pub fn save_credential(uid: &str, credential: &Credential) -> Result<()> {
    let _guard = cred_lock();
    let mut map = read_credentials()?;
    map.insert(uid.to_string(), credential.clone());
    write_credentials(&map)
}

pub fn load_credential(uid: &str) -> Result<Credential> {
    let _guard = cred_lock();
    read_credentials()?
        .get(uid)
        .cloned()
        .ok_or_else(|| anyhow!("本地没有 uid={uid} 的凭证，请重新授权"))
}

pub fn delete_credential(uid: &str) -> Result<()> {
    let _guard = cred_lock();
    let mut map = read_credentials()?;
    if map.remove(uid).is_some() {
        write_credentials(&map)?;
    }
    Ok(())
}

// ---------- 旧版 Keychain 一次性迁移 ----------

fn legacy_entry(uid: &str) -> Result<Entry> {
    Entry::new(
        LEGACY_KEYCHAIN_SERVICE,
        &format!("{LEGACY_KEYCHAIN_PREFIX}{uid}"),
    )
    .map_err(|e| anyhow!("Keychain 初始化失败: {e}"))
}

fn legacy_load(uid: &str) -> Result<Credential> {
    let payload = legacy_entry(uid)?
        .get_password()
        .map_err(|e| anyhow!("Keychain 读取失败: {e}"))?;
    serde_json::from_str(&payload).context("Keychain 中的凭证格式不正确")
}

fn legacy_delete(uid: &str) {
    if let Ok(entry) = legacy_entry(uid) {
        let _ = entry.delete_credential();
    }
}

/// 首次启动时把旧版 Keychain 里的凭证搬到本机文件；之后完全不再碰 Keychain。
/// 迁移失败（用户拒绝授权 / 无 Keychain）也会写一个空文件，避免反复弹窗。
fn migrate_legacy_credentials() -> Result<()> {
    if credentials_path().exists() {
        return Ok(());
    }
    let uids = account_uids_for_migration();
    let mut map = CredentialMap::new();
    for uid in uids {
        if let Ok(credential) = legacy_load(&uid) {
            map.insert(uid.clone(), credential);
            legacy_delete(&uid);
        }
    }
    let _guard = cred_lock();
    write_credentials(&map)
}

fn account_uids_for_migration() -> Vec<String> {
    if let Ok(Some(accounts)) = read_json::<Vec<Account>>(&accounts_path()) {
        return accounts.into_iter().map(|account| account.uid).collect();
    }
    match fs::read_to_string(probe_accounts_path()) {
        Ok(text) => serde_json::from_str::<Vec<serde_json::Value>>(&text)
            .map(|values| {
                values
                    .into_iter()
                    .filter_map(|value| {
                        value
                            .get("uid")
                            .and_then(|uid| uid.as_str())
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

fn probe_accounts_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(".local")
        .join("probe-accounts.json")
}

// ---------- 路径 ----------

pub fn data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var(DATA_DIR_ENV)
        && !custom.trim().is_empty()
    {
        return PathBuf::from(custom);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    Path::new(&home)
        .join("Library")
        .join("Application Support")
        .join(APP_IDENTIFIER)
}

pub fn accounts_path() -> PathBuf {
    data_dir().join("accounts.json")
}

pub fn auth_pending_path() -> PathBuf {
    data_dir().join("auth_pending.json")
}

// ---------- 文件原子写 ----------

fn write_private_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("路径没有父目录: {}", path.display()))?;
    fs::create_dir_all(dir).with_context(|| format!("创建 {} 失败", dir.display()))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).ok();

    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(value).context("序列化 JSON 失败")?;

    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .with_context(|| format!("打开 {} 失败", tmp.display()))?;
        file.write_all(text.as_bytes())
            .with_context(|| format!("写入 {} 失败", tmp.display()))?;
        file.sync_all().ok();
    }
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).ok();
    fs::rename(&tmp, path)
        .with_context(|| format!("替换 {} 失败（临时文件 {}）", path.display(), tmp.display()))?;
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("解析 {} 失败", path.display()))
            .map(Some),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("读取 {} 失败", path.display())),
    }
}

// ---------- accounts.json ----------

pub fn load_accounts() -> Result<Vec<Account>> {
    // 顺序：先把旧 Keychain 凭证迁到本机文件，M0 账号迁移才能读到过期时间。
    migrate_legacy_credentials()?;
    migrate_probe_accounts()?;
    Ok(read_json::<Vec<Account>>(&accounts_path())?.unwrap_or_default())
}

pub fn find_account(uid: &str) -> Result<Option<Account>> {
    Ok(load_accounts()?.into_iter().find(|a| a.uid == uid))
}

/// 按 uid upsert。保留原有的 created_at / origin / enabled / note，
/// 避免重新授权把用户设置覆盖掉。
pub fn upsert_account(mut account: Account) -> Result<()> {
    let _guard = lock();
    let mut accounts = load_accounts()?;
    match accounts.iter().position(|a| a.uid == account.uid) {
        Some(pos) => {
            let old = &accounts[pos];
            account.created_at = old.created_at;
            account.origin = old.origin;
            account.enabled = old.enabled;
            if account.note.is_none() {
                account.note = old.note.clone();
            }
            accounts[pos] = account;
        }
        None => accounts.push(account),
    }
    write_private_json(&accounts_path(), &accounts)
}

pub fn remove_account(uid: &str) -> Result<bool> {
    let _guard = lock();
    let mut accounts = load_accounts()?;
    let before = accounts.len();
    accounts.retain(|a| a.uid != uid);
    if accounts.len() == before {
        return Ok(false);
    }
    write_private_json(&accounts_path(), &accounts)?;
    Ok(true)
}

pub fn set_account_enabled(uid: &str, enabled: bool) -> Result<bool> {
    let _guard = lock();
    let mut accounts = load_accounts()?;
    let Some(account) = accounts.iter_mut().find(|a| a.uid == uid) else {
        return Ok(false);
    };
    account.enabled = enabled;
    write_private_json(&accounts_path(), &accounts)?;
    Ok(true)
}

pub fn set_account_note(uid: &str, note: Option<String>) -> Result<bool> {
    let _guard = lock();
    let mut accounts = load_accounts()?;
    let Some(account) = accounts.iter_mut().find(|a| a.uid == uid) else {
        return Ok(false);
    };
    account.note = note;
    write_private_json(&accounts_path(), &accounts)?;
    Ok(true)
}

/// M0 阶段账号存在项目内 `.local/probe-accounts.json`。首次启动时一次性
/// 迁移到正式位置；把本机凭证文件里的过期时间也补上（读不到就留空）。
fn migrate_probe_accounts() -> Result<()> {
    let target = accounts_path();
    if target.exists() {
        return Ok(());
    }
    let Ok(text) = fs::read_to_string(probe_accounts_path()) else {
        return Ok(());
    };
    let Ok(metas) = serde_json::from_str::<Vec<AccountMeta>>(&text) else {
        return Ok(());
    };
    if metas.is_empty() {
        return Ok(());
    }
    let accounts: Vec<Account> = metas.into_iter().map(account_from_meta).collect();
    write_private_json(&target, &accounts)
}

fn account_from_meta(meta: AccountMeta) -> Account {
    let credential = load_credential(&meta.uid).ok();
    Account {
        uid: meta.uid,
        nickname: meta.nickname,
        uin: meta.uin,
        domain: meta.domain,
        provider: "workbuddy".to_string(),
        enabled: true,
        note: None,
        origin: Origin::BrowserAuth,
        created_at: meta.updated_at,
        last_refresh_at: None,
        token_expires_at: credential.as_ref().map(|c| c.token_expires_at),
        refresh_expires_at: credential.as_ref().map(|c| c.refresh_expires_at),
    }
}

// ---------- auth_pending.json ----------

pub fn load_pending_auth() -> Result<Option<PendingAuth>> {
    read_json(&auth_pending_path())
}

pub fn save_pending_auth(pending: &PendingAuth) -> Result<()> {
    write_private_json(&auth_pending_path(), pending)
}

pub fn clear_pending_auth() -> Result<()> {
    match fs::remove_file(auth_pending_path()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).context("删除 auth_pending.json 失败"),
    }
}

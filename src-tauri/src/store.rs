//! 本地持久化：
//! - 账号元数据 → `~/Library/Application Support/app.freeeggs/accounts.json`（**不含 token**）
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
use std::sync::{Mutex, MutexGuard, OnceLock};

use anyhow::{Context, Result, anyhow};
use keyring::Entry;
use serde::Serialize;
use serde_json::{Value, json};

use crate::model::{Account, Origin, PendingAuth};
use crate::providers::Provider;
use crate::providers::ProviderCredential;
use crate::providers::workbuddy::model::{AccountMeta, Credential};

/// 旧版 Keychain 服务名；只在一次性迁移时读取。
const LEGACY_KEYCHAIN_SERVICE: &str = "app.wbcheckin.credentials";
const LEGACY_KEYCHAIN_PREFIX: &str = "workbuddy:";

pub const CREDENTIALS_FILE: &str = "credentials.json";

/// 与 `tauri.conf.json` 的 identifier 保持一致。
const APP_IDENTIFIER: &str = "app.freeeggs";
/// 旧版本的数据目录；首次访问新目录时一次性迁移。
const LEGACY_APP_IDENTIFIER: &str = "app.wbcheckin";
/// 仅测试/调试用：覆盖数据目录。
const DATA_DIR_ENV: &str = "FREEEGGS_DATA_DIR";

static STORE_LOCK: Mutex<()> = Mutex::new(());
static CRED_LOCK: Mutex<()> = Mutex::new(());
/// 凭证 schema 迁移单独一把锁：迁移必须在 `CRED_LOCK` 之前完成，
/// 避免与读写凭证互相等待。
static MIGRATE_LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    // 单进程内只有短临界区；即使前面有 panic 中毒，也继续用（数据要么完整要么未写）。
    STORE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------- 凭证（本机文件） ----------

/// 凭证文件里的 key 是 `<provider>:<account id>`，跨供应商不会撞。
type CredentialMap = BTreeMap<String, ProviderCredential>;

fn cred_lock() -> MutexGuard<'static, ()> {
    CRED_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn credentials_path() -> PathBuf {
    data_dir().join(CREDENTIALS_FILE)
}

fn credential_key(provider: Provider, uid: &str) -> String {
    format!("{}:{uid}", provider.as_str())
}

fn read_credentials() -> Result<CredentialMap> {
    Ok(read_json(&credentials_path())?.unwrap_or_default())
}

/// 旧版文件是 `{ "<uid>": {access_token, …} }`；P1 起改成
/// `{ "<provider>:<uid>": {provider, secret} }`。改结构前先备份原文件。
fn migrate_credential_schema() -> Result<()> {
    let _guard = MIGRATE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = credentials_path();
    let Some(Value::Object(map)) = read_json::<Value>(&path)? else {
        return Ok(());
    };
    let stale = map
        .iter()
        .any(|(key, value)| !key.contains(':') || value.get("provider").is_none());
    if !stale {
        return Ok(());
    }

    let backup = path.with_file_name(format!("{CREDENTIALS_FILE}.pre-provider.bak"));
    if !backup.exists() {
        fs::copy(&path, &backup).with_context(|| format!("备份 {} 失败", path.display()))?;
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).ok();
    }

    let mut migrated = serde_json::Map::with_capacity(map.len());
    for (key, value) in map {
        if key.contains(':') && value.get("provider").is_some() {
            migrated.insert(key, value);
            continue;
        }
        let uid = key.rsplit(':').next().unwrap_or(key.as_str()).to_string();
        migrated.insert(
            credential_key(Provider::WorkBuddy, &uid),
            json!({ "provider": "workbuddy", "secret": value }),
        );
    }
    write_private_json(&path, &Value::Object(migrated))
}

fn write_credentials(map: &CredentialMap) -> Result<()> {
    write_private_json(&credentials_path(), map)
}

pub fn save_credential(
    provider: Provider,
    uid: &str,
    credential: &ProviderCredential,
) -> Result<()> {
    migrate_credential_schema()?;
    let _guard = cred_lock();
    let mut map = read_credentials()?;
    map.insert(credential_key(provider, uid), credential.clone());
    write_credentials(&map)
}

pub fn load_credential(provider: Provider, uid: &str) -> Result<ProviderCredential> {
    migrate_credential_schema()?;
    let _guard = cred_lock();
    read_credentials()?
        .get(&credential_key(provider, uid))
        .cloned()
        .ok_or_else(|| {
            anyhow!(
                "本地没有 {} 账号 {uid} 的凭证，请重新授权",
                provider.as_str()
            )
        })
}

pub fn delete_credential(provider: Provider, uid: &str) -> Result<()> {
    migrate_credential_schema()?;
    let _guard = cred_lock();
    let mut map = read_credentials()?;
    if map.remove(&credential_key(provider, uid)).is_some() {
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
            map.insert(
                credential_key(Provider::WorkBuddy, &uid),
                ProviderCredential::WorkBuddy(credential),
            );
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

fn support_dir(identifier: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    Path::new(&home)
        .join("Library")
        .join("Application Support")
        .join(identifier)
}

/// 改名后首次启动：把旧 `app.wbcheckin` 目录里的文件补到新目录，避免丢账号与凭证。
/// 只在进程内尝试一次；任何失败都只提示，不阻塞后续读写。
fn migrate_legacy_data_dir(new_dir: &Path) {
    static MIGRATED: OnceLock<()> = OnceLock::new();
    MIGRATED.get_or_init(|| {
        let old_dir = support_dir(LEGACY_APP_IDENTIFIER);
        if old_dir == new_dir || !old_dir.exists() {
            return;
        }
        // 新目录已经有账号文件就不碰，避免覆盖用户后来重新授权的数据。
        if new_dir.join("accounts.json").exists() {
            return;
        }
        match copy_missing_files(&old_dir, new_dir) {
            Ok(0) => {}
            Ok(count) => eprintln!("已从 {} 迁移 {count} 个数据文件", old_dir.display()),
            Err(err) => eprintln!("迁移旧数据目录失败：{err:#}"),
        }
    });
}

/// 逐个文件复制，目标已存在则跳过；目录 0700，文件 0600。
fn copy_missing_files(old_dir: &Path, new_dir: &Path) -> Result<usize> {
    fs::create_dir_all(new_dir).with_context(|| format!("创建 {} 失败", new_dir.display()))?;
    fs::set_permissions(new_dir, fs::Permissions::from_mode(0o700)).ok();
    let mut copied = 0;
    for entry in
        fs::read_dir(old_dir).with_context(|| format!("读取 {} 失败", old_dir.display()))?
    {
        let entry = entry?;
        let source = entry.path();
        if !source.is_file() {
            continue;
        }
        let target = new_dir.join(entry.file_name());
        if target.exists() {
            continue;
        }
        fs::copy(&source, &target).with_context(|| format!("复制 {} 失败", source.display()))?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).ok();
        copied += 1;
    }
    Ok(copied)
}

pub fn data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var(DATA_DIR_ENV)
        && !custom.trim().is_empty()
    {
        return PathBuf::from(custom);
    }
    let dir = support_dir(APP_IDENTIFIER);
    migrate_legacy_data_dir(&dir);
    dir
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
    // 顺序：先把凭证 schema 升级/旧 Keychain 迁移做完，后面的账号迁移才能读到过期时间。
    migrate_credential_schema()?;
    migrate_legacy_credentials()?;
    migrate_probe_accounts()?;
    Ok(read_json::<Vec<Account>>(&accounts_path())?.unwrap_or_default())
}

pub fn find_account(provider: Provider, uid: &str) -> Result<Option<Account>> {
    Ok(load_accounts()?
        .into_iter()
        .find(|a| a.provider == provider && a.uid == uid))
}

/// 命令层仍以 uid 定位（UI 尚未带供应商）；uid 在实际数据里唯一。
pub fn find_account_by_uid(uid: &str) -> Result<Option<Account>> {
    Ok(load_accounts()?.into_iter().find(|a| a.uid == uid))
}

/// 按 (provider, uid) upsert。保留原有的 created_at / origin / enabled / note，
/// 避免重新授权把用户设置覆盖掉。
pub fn upsert_account(mut account: Account) -> Result<()> {
    let _guard = lock();
    let mut accounts = load_accounts()?;
    match accounts
        .iter()
        .position(|a| a.provider == account.provider && a.uid == account.uid)
    {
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

pub fn remove_account(provider: Provider, uid: &str) -> Result<bool> {
    let _guard = lock();
    let mut accounts = load_accounts()?;
    let before = accounts.len();
    accounts.retain(|a| !(a.provider == provider && a.uid == uid));
    if accounts.len() == before {
        return Ok(false);
    }
    write_private_json(&accounts_path(), &accounts)?;
    Ok(true)
}

pub fn set_account_enabled(provider: Provider, uid: &str, enabled: bool) -> Result<bool> {
    let _guard = lock();
    let mut accounts = load_accounts()?;
    let Some(account) = accounts
        .iter_mut()
        .find(|a| a.provider == provider && a.uid == uid)
    else {
        return Ok(false);
    };
    account.enabled = enabled;
    write_private_json(&accounts_path(), &accounts)?;
    Ok(true)
}

pub fn set_account_note(provider: Provider, uid: &str, note: Option<String>) -> Result<bool> {
    let _guard = lock();
    let mut accounts = load_accounts()?;
    let Some(account) = accounts
        .iter_mut()
        .find(|a| a.provider == provider && a.uid == uid)
    else {
        return Ok(false);
    };
    account.note = note;
    write_private_json(&accounts_path(), &accounts)?;
    Ok(true)
}

/// M0 阶段账号存在项目内 `.local/probe-accounts.json`。首次启动时一次性
/// 迁移到正式位置；把本机凭证文件里的过期时间也补上（读不到就留空）。
fn migrate_probe_accounts() -> Result<()> {
    // 只迁移开发机上的 M0 探测账号；iOS 上不存在这个路径。
    if cfg!(not(desktop)) {
        return Ok(());
    }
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
    let credential = load_credential(Provider::WorkBuddy, &meta.uid).ok();
    let (token_expires_at, refresh_expires_at) = match credential {
        Some(ProviderCredential::WorkBuddy(credential)) => (
            Some(credential.token_expires_at),
            Some(credential.refresh_expires_at),
        ),
        Some(ProviderCredential::CodeArts(_))
        | Some(ProviderCredential::Doubao(_))
        | Some(ProviderCredential::Raccoon(_))
        | None => (None, None),
    };
    Account {
        uid: meta.uid,
        nickname: meta.nickname,
        uin: meta.uin,
        domain: meta.domain,
        provider: Provider::WorkBuddy,
        enabled: true,
        note: None,
        origin: Origin::BrowserAuth,
        created_at: meta.updated_at,
        last_refresh_at: None,
        token_expires_at,
        refresh_expires_at,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("freeeggs-store-test-{nanos}"))
    }

    #[test]
    fn copies_legacy_data_files_without_overwriting() {
        let base = temp_dir();
        let old = base.join("old");
        let new = base.join("new");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("accounts.json"), "{}").unwrap();
        fs::write(old.join("credentials.json"), "{}").unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join("accounts.json"), "newer").unwrap();

        let copied = copy_missing_files(&old, &new).unwrap();
        assert_eq!(copied, 1, "只应补缺失的 credentials.json");
        assert_eq!(
            fs::read_to_string(new.join("accounts.json")).unwrap(),
            "newer"
        );
        assert!(new.join("credentials.json").exists());
        let _ = fs::remove_dir_all(&base);
    }

    /// 旧版 `{uid: {token...}}` 必须升级成 `{provider:uid: {provider, secret}}`，
    /// 并留下原文件备份。
    #[test]
    fn migrates_flat_credentials() {
        let dir = temp_dir();
        fs::create_dir_all(&dir).unwrap();
        // SAFETY: 只有一个测试读这个变量，且测试结束后清理。
        unsafe { std::env::set_var(DATA_DIR_ENV, &dir) };

        let old = json!({
            "uid-1": {
                "access_token": "a",
                "refresh_token": "r",
                "token_expires_at": 1,
                "refresh_expires_at": 2
            }
        });
        write_private_json(&credentials_path(), &old).unwrap();

        migrate_credential_schema().unwrap();
        let map = read_credentials().unwrap();
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("workbuddy:uid-1"));
        assert!(
            credentials_path()
                .with_file_name(format!("{CREDENTIALS_FILE}.pre-provider.bak"))
                .exists()
        );

        unsafe { std::env::remove_var(DATA_DIR_ENV) };
        let _ = fs::remove_dir_all(&dir);
    }
}

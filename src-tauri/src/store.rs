//! M0 最小持久化：
//! - 凭证 → macOS Keychain（service `app.wbcheckin.credentials`，account `workbuddy:<uid>`）
//! - 账号元数据 → `.local/probe-accounts.json`（**不含 token**）
//!
//! M1 会替换为正式的 `accounts.json`（原子写 + 更完整的字段）。

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use keyring::Entry;

use crate::wb::model::{AccountMeta, Credential};

pub const KEYCHAIN_SERVICE: &str = "app.wbcheckin.credentials";
const KEYCHAIN_ACCOUNT_PREFIX: &str = "workbuddy:";

fn keychain_entry(uid: &str) -> Result<Entry> {
    Entry::new(KEYCHAIN_SERVICE, &format!("{KEYCHAIN_ACCOUNT_PREFIX}{uid}"))
        .map_err(|e| anyhow!("Keychain 初始化失败: {e}"))
}

pub fn save_credential(uid: &str, credential: &Credential) -> Result<()> {
    let payload = serde_json::to_string(credential).context("序列化凭证失败")?;
    keychain_entry(uid)?
        .set_password(&payload)
        .map_err(|e| anyhow!("Keychain 写入失败: {e}"))
}

pub fn load_credential(uid: &str) -> Result<Credential> {
    let payload = keychain_entry(uid)?
        .get_password()
        .map_err(|e| anyhow!("Keychain 读取失败: {e}"))?;
    serde_json::from_str(&payload).context("Keychain 中的凭证格式不正确")
}

pub fn delete_credential(uid: &str) -> Result<()> {
    keychain_entry(uid)?
        .delete_credential()
        .map_err(|e| anyhow!("Keychain 删除失败: {e}"))
}

fn data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(".local")
}

fn accounts_path() -> PathBuf {
    data_dir().join("probe-accounts.json")
}

pub fn load_accounts() -> Result<Vec<AccountMeta>> {
    let path = accounts_path();
    match fs::read_to_string(&path) {
        Ok(text) => {
            serde_json::from_str(&text).with_context(|| format!("解析 {} 失败", path.display()))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err).with_context(|| format!("读取 {} 失败", path.display())),
    }
}

pub fn find_account(uid: &str) -> Result<Option<AccountMeta>> {
    Ok(load_accounts()?.into_iter().find(|a| a.uid == uid))
}

pub fn upsert_account(meta: &AccountMeta) -> Result<()> {
    let mut accounts = load_accounts()?;
    match accounts.iter_mut().find(|a| a.uid == meta.uid) {
        Some(slot) => *slot = meta.clone(),
        None => accounts.push(meta.clone()),
    }
    save_accounts(&accounts)
}

fn save_accounts(accounts: &[AccountMeta]) -> Result<()> {
    let dir = data_dir();
    fs::create_dir_all(&dir).with_context(|| format!("创建 {} 失败", dir.display()))?;

    let path = accounts_path();
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(accounts).context("序列化账号元数据失败")?;

    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .with_context(|| format!("打开 {} 失败", tmp.display()))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).ok();
    fs::rename(&tmp, &path).with_context(|| format!("替换 {} 失败", path.display()))?;
    Ok(())
}

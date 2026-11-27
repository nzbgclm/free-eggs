//! 结构化日志：JSONL 追加写 + 脱敏。任何进入日志的 JSON 都先过 [`redact_json`]。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{Local, TimeZone};
use serde_json::Value;

use crate::model::mask;

/// 需要脱敏的字段名片段（小写匹配）。
const SECRET_HINTS: [&str; 8] = [
    "token",
    "secret",
    "password",
    "cookie",
    "authorization",
    "access_key",
    "private_key",
    "credential",
];

pub fn sign_log_path() -> PathBuf {
    crate::store::data_dir().join("sign_log.jsonl")
}

/// 今天是否已有该账号的成功/已签记录：避免每次手动跑都追加一条重复的「今日已签」。
pub fn handled_today(provider: &str, uid: &str) -> bool {
    let Ok(text) = fs::read_to_string(sign_log_path()) else {
        return false;
    };
    let today = Local::now().date_naive();
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|row| {
            row.get("provider").and_then(Value::as_str) == Some(provider)
                && row.get("uid").and_then(Value::as_str) == Some(uid)
                && matches!(
                    row.get("outcome").and_then(Value::as_str),
                    Some("success" | "already")
                )
                && row
                    .get("at")
                    .and_then(Value::as_i64)
                    .and_then(|ms| Local.timestamp_millis_opt(ms).single())
                    .is_some_and(|dt| dt.date_naive() == today)
        })
}

/// 日志行所属的本地日期（用于按「账号/天」折叠）。
pub fn entry_day(value: &Value) -> Option<String> {
    let ms = value.get("at").and_then(Value::as_i64)?;
    let dt = Local.timestamp_millis_opt(ms).single()?;
    Some(dt.format("%Y-%m-%d").to_string())
}

/// 递归脱敏：键名命中敏感词的值只保留前 4 后 4；嵌套数组/对象同样处理。
pub fn redact_json(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                let lowered = key.to_ascii_lowercase();
                if SECRET_HINTS.iter().any(|hint| lowered.contains(hint)) {
                    if let Value::String(secret) = item {
                        *secret = mask(secret);
                    } else {
                        *item = Value::String("<redacted>".to_string());
                    }
                } else {
                    redact_json(item);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_json(item);
            }
        }
        _ => {}
    }
}

/// 追加一行 JSON；文件不存在时以 0600 创建。
pub fn append(path: &Path, value: &Value) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("创建目录失败：{}", dir.display()))?;
    }
    let mut sanitized = value.clone();
    redact_json(&mut sanitized);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("打开日志失败：{}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    let line = serde_json::to_string(&sanitized)?;
    writeln!(file, "{line}").with_context(|| format!("写入日志失败：{}", path.display()))?;
    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_secrets_but_keeps_other_fields() {
        let first = format!("fixture-token-{}", 1);
        let second = format!("fixture-refresh-{}", 2);
        let third = format!("fixture-cookie-{}", 3);
        let mut value = json!({
            "uid": "u-1",
            "access_token": first,
            "nested": {"refreshToken": second, "streak": 3},
            "items": [{"cookie": third}]
        });
        redact_json(&mut value);
        assert_eq!(value["uid"], "u-1");
        assert_eq!(value["access_token"], mask(&format!("fixture-token-{}", 1)));
        assert_eq!(
            value["nested"]["refreshToken"],
            mask(&format!("fixture-refresh-{}", 2))
        );
        assert_eq!(value["nested"]["streak"], 3);
        assert_eq!(
            value["items"][0]["cookie"],
            mask(&format!("fixture-cookie-{}", 3))
        );
    }

    #[test]
    fn redacts_non_string_secret_as_placeholder() {
        let mut value = json!({"securityToken": 12345});
        redact_json(&mut value);
        assert_eq!(value["securityToken"], "<redacted>");
    }

    #[test]
    fn appends_jsonl_lines() {
        let dir = std::env::temp_dir().join(format!("wb-log-test-{}", std::process::id()));
        let path = dir.join("sign_log.jsonl");
        let _ = fs::remove_dir_all(&dir);
        let secret = format!("fixture-access-{}", 9);
        append(&path, &json!({"uid": "u-1", "access_token": secret})).unwrap();
        append(&path, &json!({"uid": "u-2"})).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains(&mask(&format!("fixture-access-{}", 9))));
        assert!(!lines[0].contains("fixture-access-9"));
        let _ = fs::remove_dir_all(&dir);
    }
}

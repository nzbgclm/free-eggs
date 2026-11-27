//! 定时调度：错峰偏移与 LaunchAgent 的生成 / 安装 / 卸载。
//!
//! 这里不驻留、不 sleep：launchd 在 06:00 / 07:30 / 09:00 各唤醒进程一次，
//! `--headless-run` 分支再按 [`offset_minutes`] 判断这一档该跑哪些账号。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

/// LaunchAgent 的 label，同时也是 plist 文件名。
pub const LABEL: &str = "app.freeeggs.daily";
/// 旧 label：安装/卸载时顺手清掉，避免两个 LaunchAgent 同时存在。
pub const LEGACY_LABEL: &str = "app.wbcheckin.daily";
/// 每日三个触发点（时, 分）：主跑、补跑、兜底。
pub const TRIGGERS: [(u32, u32); 3] = [(6, 0), (7, 30), (9, 0)];
/// 06:00 窗口内偏移的分钟数上限（06:00–08:00）。
pub const SPAN_MIN: u32 = 120;
/// 06:00 这档的偏移上界：小于它的账号在首档执行，其余在 07:30 档。
pub const FIRST_SLOT_END: u32 = 90;

/// 一次 launchd 触发属于哪一档。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// 06:00：只跑偏移 < 90 的账号。
    First,
    /// 07:30：跑偏移 >= 90 的账号。
    Second,
    /// 09:00：兜底，所有未签账号都跑。
    Third,
}

/// FNV-1a 32 位散列：跨进程、跨重启稳定，用来做纯函数式错峰。
pub fn fnv1a(s: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in s.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// 窗口内偏移分钟：0..span_min，同一 uid 同一天恒定。
pub fn offset_minutes(uid: &str, date: &str, span_min: u32) -> u32 {
    debug_assert!(span_min > 0);
    fnv1a(&format!("{uid}|{date}")) % span_min
}

/// 今天是否应由 06:00 这一档执行（其余留给 07:30 / 09:00）。
pub fn in_first_slot(uid: &str, date: &str) -> bool {
    offset_minutes(uid, date, SPAN_MIN) < FIRST_SLOT_END
}

/// 当前这一档是否轮到该账号。第三档强制补跑，不筛。
pub fn due(uid: &str, date: &str, slot: Slot) -> bool {
    let offset = offset_minutes(uid, date, SPAN_MIN);
    match slot {
        Slot::First => offset < FIRST_SLOT_END,
        Slot::Second => offset >= FIRST_SLOT_END,
        Slot::Third => true,
    }
}

/// 按本地时间判断当前是哪一档：09:00 前两档，之后兜底。
pub fn current_slot() -> Slot {
    use chrono::Timelike;
    let now = chrono::Local::now();
    let minutes = now.hour() * 60 + now.minute();
    if minutes < 7 * 60 + 30 {
        Slot::First
    } else if minutes < 9 * 60 {
        Slot::Second
    } else {
        Slot::Third
    }
}

/// 本地日期，格式 `2026-11-27`（launchd 不传日期，进程自己算）。
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// `~/Library/LaunchAgents/app.freeeggs.daily.plist`
pub fn plist_path() -> PathBuf {
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"))
}

fn agents_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join("Library/LaunchAgents")
}

/// 旧 label 的 plist：改名后残留时顺手清掉，避免两个任务同时唤醒。
fn legacy_plist_path() -> PathBuf {
    agents_dir().join(format!("{LEGACY_LABEL}.plist"))
}

fn remove_legacy_agent() {
    let path = legacy_plist_path();
    if !path.exists() {
        return;
    }
    let domain = format!("gui/{}", uid());
    let _ = Command::new("launchctl")
        .args(["bootout", &domain, &path.to_string_lossy()])
        .output();
    let _ = fs::remove_file(&path);
}

/// 生成 plist。`program` 一般指 `/Applications/FreeEggs.app/Contents/MacOS/freeeggs`。
pub fn render_plist(program: &Path) -> String {
    let mut intervals = String::new();
    for (hour, minute) in TRIGGERS {
        intervals.push_str(&format!(
            "    <dict><key>Hour</key><integer>{hour}</integer><key>Minute</key><integer>{minute}</integer></dict>\n"
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{program}</string>
    <string>--headless-run</string>
  </array>
  <key>StartCalendarInterval</key>
  <array>
{intervals}  </array>
  <key>RunAtLoad</key><false/>
  <key>StandardOutPath</key><string>/tmp/freeeggs.out.log</string>
  <key>StandardErrorPath</key><string>/tmp/freeeggs.err.log</string>
</dict>
</plist>
"#,
        program = program.display()
    )
}

/// 安装或更新 LaunchAgent：先 bootout 旧的，再写文件、bootstrap。
///
/// 必须先写文件再 bootstrap；写失败时不要动已加载的旧任务。
pub fn install(program: &Path) -> Result<PathBuf> {
    remove_legacy_agent();
    if !program.is_absolute() {
        bail!(
            "launchd 需要可执行文件的绝对路径，收到 {}",
            program.display()
        );
    }
    let path = plist_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("创建目录失败：{}", dir.display()))?;
    }
    fs::write(&path, render_plist(program))
        .with_context(|| format!("写入失败：{}", path.display()))?;

    let domain = format!("gui/{}", uid());
    // 旧任务可能不存在，bootout 失败不算错误。
    let _ = Command::new("launchctl")
        .args(["bootout", &domain, &path.to_string_lossy()])
        .output();
    let output = Command::new("launchctl")
        .args(["bootstrap", &domain, &path.to_string_lossy()])
        .output()
        .context("执行 launchctl bootstrap 失败")?;
    if !output.status.success() {
        bail!(
            "launchctl bootstrap 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(path)
}

/// 卸载 LaunchAgent（任务不存在也视为成功）。
pub fn uninstall() -> Result<()> {
    remove_legacy_agent();
    let path = plist_path();
    let domain = format!("gui/{}", uid());
    let _ = Command::new("launchctl")
        .args(["bootout", &domain, &path.to_string_lossy()])
        .output();
    if path.exists() {
        fs::remove_file(&path).with_context(|| format!("删除失败：{}", path.display()))?;
    }
    Ok(())
}

pub fn is_installed() -> bool {
    plist_path().exists()
}

fn uid() -> u32 {
    // 不引入 libc；用 `id -u` 拿当前用户。
    Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(501)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_matches_reference() {
        assert_eq!(fnv1a(""), 0x811c_9dc5);
        assert_eq!(fnv1a("a"), 0xe40c_292c);
        assert_eq!(fnv1a("uid-1|2026-11-27"), fnv1a("uid-1|2026-11-27"));
    }

    #[test]
    fn offset_is_stable_per_day_and_moves_across_days() {
        let first = offset_minutes("uid-1", "2026-11-27", SPAN_MIN);
        assert_eq!(first, offset_minutes("uid-1", "2026-11-27", SPAN_MIN));
        assert!(first < SPAN_MIN);
        let another_day = offset_minutes("uid-1", "2026-11-28", SPAN_MIN);
        assert_ne!(first, another_day);
    }

    #[test]
    fn accounts_spread_across_the_window() {
        let offsets: std::collections::BTreeSet<u32> = (0..50)
            .map(|i| {
                offset_minutes(
                    &format!("01234567-89ab-cdef-0123-{i:012}"),
                    "2026-11-27",
                    SPAN_MIN,
                )
            })
            .collect();
        assert!(
            offsets.len() > 10,
            "50 个账号只散到 {} 个时间点",
            offsets.len()
        );
        assert!(offsets.iter().all(|offset| *offset < SPAN_MIN));
    }

    #[test]
    fn first_slot_boundary() {
        // 找到一个 offset 恰为 90 的 uid，确认边界归到第二档。
        let uid = (0..10_000)
            .map(|i| format!("boundary-{i}"))
            .find(|uid| offset_minutes(uid, "2026-11-27", SPAN_MIN) == FIRST_SLOT_END)
            .expect("找不到边界 uid");
        assert!(!in_first_slot(&uid, "2026-11-27"));
        let uid = (0..10_000)
            .map(|i| format!("boundary-{i}"))
            .find(|uid| offset_minutes(uid, "2026-11-27", SPAN_MIN) == FIRST_SLOT_END - 1)
            .expect("找不到边界 uid");
        assert!(in_first_slot(&uid, "2026-11-27"));
    }

    #[test]
    fn slots_partition_the_window_and_third_covers_all() {
        let early = (0..10_000)
            .map(|i| format!("early-{i}"))
            .find(|uid| due(uid, "2026-11-27", Slot::First))
            .unwrap();
        assert!(!due(&early, "2026-11-27", Slot::Second));
        let late = (0..10_000)
            .map(|i| format!("late-{i}"))
            .find(|uid| due(uid, "2026-11-27", Slot::Second))
            .unwrap();
        assert!(!due(&late, "2026-11-27", Slot::First));
        assert!(due(&late, "2026-11-27", Slot::Third));
    }

    #[test]
    fn plist_contains_three_triggers_and_headless_arg() {
        let xml = render_plist(Path::new(
            "/Applications/FreeEggs.app/Contents/MacOS/freeeggs",
        ));
        assert!(xml.contains("<string>app.freeeggs.daily</string>"));
        assert!(xml.contains("<string>--headless-run</string>"));
        assert!(xml.contains("<key>Hour</key><integer>6</integer>"));
        assert!(xml.contains("<key>Hour</key><integer>7</integer>"));
        assert!(xml.contains("<key>Minute</key><integer>30</integer>"));
        assert!(xml.contains("<key>Hour</key><integer>9</integer>"));
        assert!(xml.contains("<key>RunAtLoad</key><false/>"));
    }

    #[test]
    fn install_rejects_relative_program() {
        let err = install(Path::new("freeeggs")).unwrap_err();
        assert!(err.to_string().contains("绝对路径"));
    }
}

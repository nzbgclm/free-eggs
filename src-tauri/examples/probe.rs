//! M0 协议验证 CLI（不涉及 UI）。
//!
//! 用法（在项目根目录）：
//!   cargo run --manifest-path src-tauri/Cargo.toml --example probe -- auth
//!   cargo run --manifest-path src-tauri/Cargo.toml --example probe -- status <uid>
//!   cargo run --manifest-path src-tauri/Cargo.toml --example probe -- claim <uid>
//!
//! 本文件不写任何 URL / header 名 / 响应字段名——全部来自
//! `providers/workbuddy`（协议字面量在它的 `protocol.rs`）。
//! 输出中的 token 一律打码；凭证只写本机 0600 文件。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use free_eggs_lib::model::{Account, Origin, mask};
use free_eggs_lib::net;
use free_eggs_lib::providers::workbuddy as client;
use free_eggs_lib::providers::workbuddy::model::{
    AuthPoll, AuthSession, CheckinStatus, ClaimReport, Profile, StatusReport,
};
use free_eggs_lib::providers::{self, Provider, ProviderCredential};
use free_eggs_lib::providers::{codearts, doubao, raccoon};
use free_eggs_lib::store;
use serde_json::Value;

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const POLL_TIMEOUT: Duration = Duration::from_secs(600);

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("错误: {err:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("auth") => {
            let no_open = args.iter().any(|a| a == "--no-open");
            let resume_state = args
                .iter()
                .position(|a| a == "--state")
                .and_then(|i| args.get(i + 1))
                .cloned();
            let raw = args.iter().any(|a| a == "--raw");
            cmd_auth(no_open, resume_state, raw).await
        }
        Some("status") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe status <uid> [--legacy]"))?;
            cmd_status(uid, args.iter().any(|a| a == "--legacy")).await
        }
        Some("credits") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe credits <uid>"))?;
            cmd_credits(uid).await
        }
        Some("travel") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe travel <uid>"))?;
            cmd_travel(uid).await
        }
        Some("travel-depart") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe travel-depart <uid> <location_id>"))?;
            let location_id: i64 = args
                .get(2)
                .ok_or_else(|| anyhow!("用法: probe travel-depart <uid> <location_id>"))?
                .parse()
                .context("location_id 必须是整数")?;
            cmd_travel_depart(uid, location_id).await
        }
        Some("travel-depart-all") => cmd_travel_depart_all().await,
        Some("travel-claim") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe travel-claim <uid>"))?;
            cmd_travel_claim(uid).await
        }
        Some("claim") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe claim <uid> [--legacy]"))?;
            cmd_claim(uid, args.iter().any(|a| a == "--legacy")).await
        }
        Some("codearts-auth") => {
            let no_open = args.iter().any(|a| a == "--no-open");
            cmd_codearts_auth(no_open).await
        }
        Some("codearts-status") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe codearts-status <uid>"))?;
            cmd_codearts_status(uid).await
        }
        Some("codearts-claim") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe codearts-claim <uid>"))?;
            cmd_codearts_claim(uid).await
        }
        Some("codearts-credits") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe codearts-credits <uid>"))?;
            cmd_codearts_credits(uid).await
        }
        Some("codearts-balance") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe codearts-balance <uid>"))?;
            cmd_codearts_balance(uid).await
        }
        Some("doubao-login") => {
            let path = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe doubao-login <cookie-file>"))?;
            cmd_doubao_login(path).await
        }
        Some("doubao-status") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe doubao-status <uid>"))?;
            cmd_doubao_status(uid).await
        }
        Some("doubao-credits") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe doubao-credits <uid>"))?;
            cmd_doubao_credits(uid).await
        }
        Some("raccoon-login") => {
            let path = args
                .get(1)
                .map(String::as_str)
                .ok_or_else(|| anyhow!("用法: probe raccoon-login <token-file>"))?;
            cmd_raccoon_login(path).await
        }
        Some("raccoon-status") => {
            let uid = args
                .get(1)
                .map(String::as_str)
                .ok_or_else(|| anyhow!("用法: probe raccoon-status <uid>"))?;
            cmd_raccoon_status(uid).await
        }
        Some("raccoon-credits") => {
            let uid = args
                .get(1)
                .map(String::as_str)
                .ok_or_else(|| anyhow!("用法: probe raccoon-credits <uid>"))?;
            cmd_raccoon_credits(uid).await
        }
        Some("raccoon-claim") => {
            let uid = args
                .get(1)
                .map(String::as_str)
                .ok_or_else(|| anyhow!("用法: probe raccoon-claim <uid>"))?;
            cmd_raccoon_claim(uid).await
        }
        Some("wb-expiry") => {
            let uid = args
                .get(1)
                .map(String::as_str)
                .ok_or_else(|| anyhow!("用法: probe wb-expiry <uid>"))?;
            cmd_wb_expiry(uid).await
        }
        Some("doubao-claim") => {
            let uid = args
                .get(1)
                .ok_or_else(|| anyhow!("用法: probe doubao-claim <uid>"))?;
            cmd_doubao_claim(uid).await
        }
        _ => {
            print_usage();
            Ok(())
        }
    }
}

fn print_usage() {
    println!("M0 协议验证 CLI");
    println!("  auth [--no-open] [--state <state>] [--raw]");
    println!("                     申请 state → 浏览器登录 → 轮询 token → 打印 profile");
    println!("                     --state 用于复用上一次未完成的授权（不重新申请）");
    println!("                     --raw 额外打印 profile 原始响应（默认只打印摘要，避免 PII）");
    println!("  status <uid> [--legacy]   查询签到状态，打印 data 全字段");
    println!("  travel <uid>              查询宠物旅行状态/目的地/记录");
    println!("  travel-depart <uid> <id>  派出宠物到指定目的地");
    println!("  travel-claim <uid>        领取已归来的旅行奖励");
    println!("  travel-depart-all         一键派出所有可出发的 WorkBuddy 宠物");
    println!("  claim <uid> [--legacy]    领取今日签到积分，打印 data 全字段");
    println!("  credits <uid>             查询 WorkBuddy 剩余积分");
    println!("  （--legacy 强制使用无 /v2 的旧路径，仅 M0 §10 第 3 项验证用）");
    println!();
    println!("CodeArts（华为云）:");
    println!("  codearts-auth [--no-open]       打开华为云登录页 → 本地回调 → 保存凭证");
    println!("  codearts-status <uid>           查询「每日签到」活动");
    println!("  codearts-claim <uid>            领取 + 确认（未签到账号才有效）");
    println!("  codearts-balance <uid>          查询令牌余额（used / total / remaining）");
    println!("  codearts-credits <uid>          查询套餐积分剩余");
    println!();
    println!("豆包（Doubao）:");
    println!("  doubao-login <cookie-file>      用 Cookie（0600 文件）验证并保存账号");
    println!("  doubao-status <uid>             查询今日签到状态");
    println!("  doubao-credits <uid>            查询活动赠送额度余额");
    println!("  doubao-claim <uid>              领取 200 额度（按天幂等）");
    println!("  raccoon-login <token-file>      用 access token（0600 文件）验证并保存账号");
    println!("  raccoon-status <uid>            查询小浣熊积分状态");
    println!("  raccoon-credits <uid>           查询小浣熊积分余额");
    println!("  raccoon-claim <uid>             领取每日登录积分（按天幂等）");
}

// ---------- auth ----------

async fn cmd_auth(no_open: bool, resume_state: Option<String>, show_raw: bool) -> Result<()> {
    let http = client::http_client()?;

    let session = match resume_state {
        Some(state) => {
            println!("[1/4] 复用已有 state: {state}（不重新申请授权）");
            AuthSession {
                state,
                auth_url: String::new(),
            }
        }
        None => {
            println!("[1/4] 申请授权 state ...");
            let session = client::begin_auth(&http).await.context("申请 state 失败")?;
            println!("  state: {}", session.state);
            println!("  authUrl:");
            println!("    {}", session.auth_url);

            if no_open {
                println!("  --no-open：请手动在浏览器打开上面的地址");
            } else {
                match std::process::Command::new("open")
                    .arg(&session.auth_url)
                    .status()
                {
                    Ok(status) if status.success() => println!("  已用默认浏览器打开授权页"),
                    Ok(status) => println!("  自动打开返回 {status}，请手动复制上面的地址"),
                    Err(err) => println!("  自动打开失败（{err}），请手动复制上面的地址"),
                }
            }
            session
        }
    };

    println!("[2/4] 等待浏览器登录完成（每 2s 轮询，最多 10 分钟）...");
    let started = std::time::Instant::now();
    let mut polls = 0u32;
    let mut last_note = String::new();

    let grant = loop {
        if started.elapsed() >= POLL_TIMEOUT {
            bail!("轮询超时（10 分钟），请重新运行 probe auth");
        }
        polls += 1;
        match client::poll_auth(&http, &session.state).await? {
            AuthPoll::Pending { http_status, code } => {
                let note = match code {
                    Some(code) => format!("pending（HTTP {http_status}，code={code}）"),
                    None => format!("pending（HTTP {http_status}）"),
                };
                if note != last_note {
                    println!("  · {note}  已轮询 {polls} 次");
                    last_note = note;
                }
            }
            AuthPoll::Grant(grant) => break grant,
            AuthPoll::Failed {
                http_status,
                message,
            } => {
                let note = format!("HTTP {http_status}: {message}");
                if note != last_note {
                    println!("  · 非预期响应：{note}（继续轮询）");
                    last_note = note;
                }
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    println!(
        "[3/4] 已拿到 token（access 打码: {}）",
        mask(&grant.credential.access_token)
    );

    println!("[4/4] 获取 profile ...");
    let (profile, raw_profile) =
        match client::fetch_profile(&http, &grant.credential, Some(&session.state)).await {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("  ! profile 获取失败：{err:#}");
                (Profile::default(), Value::Null)
            }
        };

    let uid = profile
        .uid
        .clone()
        .or_else(|| grant.uid.clone())
        .ok_or_else(|| anyhow!("profile 与 token 都没有给出 uid，无法保存；请把上面的输出发我"))?;
    let nickname = profile
        .nickname
        .clone()
        .or_else(|| grant.nickname.clone())
        .unwrap_or_default();
    let domain = profile
        .domain
        .clone()
        .or_else(|| grant.domain.clone())
        .or_else(|| client::domain_from_auth_url(&session.auth_url))
        .unwrap_or_default();

    println!(
        "  profile 摘要: nickname={nickname} domain={} uin={:?} type={:?}",
        if domain.is_empty() {
            "（未返回）"
        } else {
            domain.as_str()
        },
        profile.uin,
        profile.account_type
    );
    if show_raw && !raw_profile.is_null() {
        println!("  --- profile 原始响应（已打码，保存前；含账号 PII，--raw 才打印）---");
        println!("{}", pretty(&client::redact(&raw_profile)));
    }

    let existing = store::find_account(Provider::WorkBuddy, &uid)?;
    let account = Account {
        uid: uid.clone(),
        nickname: nickname.clone(),
        domain: domain.clone(),
        uin: profile.uin.clone(),
        provider: Provider::WorkBuddy,
        enabled: existing.as_ref().map(|a| a.enabled).unwrap_or(true),
        note: existing.as_ref().and_then(|a| a.note.clone()),
        origin: Origin::BrowserAuth,
        created_at: existing
            .as_ref()
            .map(|a| a.created_at)
            .unwrap_or_else(now_ms),
        last_refresh_at: Some(now_ms()),
        token_expires_at: Some(grant.credential.token_expires_at),
        refresh_expires_at: Some(grant.credential.refresh_expires_at),
    };

    println!(
        "  将写入本机凭证文件（{}）",
        store::credentials_path().display()
    );
    store::save_credential(
        Provider::WorkBuddy,
        &uid,
        &ProviderCredential::WorkBuddy(grant.credential.clone()),
    )?;
    store::upsert_account(account)?;

    let cred = &grant.credential;
    println!();
    println!("=== 授权成功 ===");
    println!("uid        : {uid}");
    println!("nickname   : {nickname}");
    println!(
        "domain     : {}",
        if domain.is_empty() {
            "（响应未给出；status 将按默认域依次探测）"
        } else {
            &domain
        }
    );
    if let Some(uin) = &profile.uin {
        println!("uin        : {uin}");
    }
    if let Some(kind) = &profile.account_type {
        println!("accountType: {kind}");
    }
    println!(
        "accessToken: {}  （过期时间 {}，约 {} 天）",
        mask(&cred.access_token),
        fmt_epoch_ms(cred.token_expires_at),
        days_left(cred.token_expires_at)
    );
    println!(
        "refreshToken: {}  （过期时间 {}，约 {} 天）",
        mask(&cred.refresh_token),
        fmt_epoch_ms(cred.refresh_expires_at),
        days_left(cred.refresh_expires_at)
    );
    println!();
    println!("下一步：");
    println!("  probe status {uid}");
    println!("  probe claim {uid}");

    Ok(())
}

// ---------- CodeArts ----------

async fn cmd_codearts_auth(no_open: bool) -> Result<()> {
    let manager = codearts::auth::AuthManager::new()?;
    // probe 只在本地调试用：默认仍按「浏览器已是同一账号」的普通授权跑。
    let start = manager
        .begin(false)
        .await
        .context("启动 CodeArts 登录失败")?;

    println!("[1/3] 华为云登录地址：");
    println!("    {}", start.auth_url);
    if no_open {
        println!("  --no-open：请手动在浏览器打开上面的地址");
    } else {
        match std::process::Command::new("open")
            .arg(&start.auth_url)
            .status()
        {
            Ok(status) if status.success() => println!("  已用默认浏览器打开华为云登录页"),
            Ok(status) => println!("  自动打开返回 {status}，请手动复制上面的地址"),
            Err(err) => println!("  自动打开失败（{err}），请手动复制上面的地址"),
        }
    }

    println!("[2/3] 等待浏览器登录完成（每 2s 轮询，最多 10 分钟）...");
    let started = std::time::Instant::now();
    let mut last = String::new();
    loop {
        if started.elapsed() >= POLL_TIMEOUT {
            bail!("等待登录超时（10 分钟），请重新运行 probe codearts-auth");
        }
        match manager.poll().await? {
            free_eggs_lib::model::AuthProgress::Pending { .. } => {
                if last != "pending" {
                    println!("  · 等待用户在浏览器完成登录 ...");
                    last = "pending".to_string();
                }
            }
            free_eggs_lib::model::AuthProgress::Done { account } => {
                println!("[3/3] 授权成功");
                println!("uid        : {}", account.uid);
                println!("nickname   : {}", account.nickname);
                if let Some(expires_at) = account.token_expires_at {
                    println!(
                        "凭证过期   : {}（约 {} 天后需要续期）",
                        fmt_epoch_ms(expires_at),
                        days_left(expires_at)
                    );
                }
                println!("凭证文件   : {}", store::credentials_path().display());
                println!();
                println!("下一步：");
                println!("  probe codearts-status {}", account.uid);
                return Ok(());
            }
            free_eggs_lib::model::AuthProgress::Expired => {
                bail!("登录会话已过期，请重新运行 probe codearts-auth");
            }
            free_eggs_lib::model::AuthProgress::Failed {
                http_status,
                message,
            } => {
                bail!("登录失败（HTTP {http_status}）：{message}");
            }
            free_eggs_lib::model::AuthProgress::Idle => {
                bail!("登录状态丢失，请重新运行 probe codearts-auth");
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn cmd_codearts_status(uid: &str) -> Result<()> {
    let account = store::find_account(Provider::CodeArts, uid)?.ok_or_else(|| {
        anyhow!("本地没有 codearts uid={uid} 的账号；请先运行 `probe codearts-auth`")
    })?;
    let http = net::http_client()?;
    let credential = load_codearts_credential(uid)?;
    let credential = codearts::auth::ensure_valid(&http, uid, &credential).await?;

    let report = providers::status(&http, &account, &ProviderCredential::CodeArts(credential))
        .await
        .context("调用 CodeArts 状态接口失败")?;

    println!(
        "=== codearts status ===\nHTTP {}  endpoint={}  domain={}  ok={}",
        report.http_status, report.endpoint, report.domain, report.ok
    );
    print_attempts(&report);
    println!("--- data 全字段（已打码）---");
    println!("{}", pretty(&client::redact(&report.data)));
    println!("--- 解析摘要 ---");
    print_status_summary(&report);
    Ok(())
}

async fn cmd_codearts_credits(uid: &str) -> Result<()> {
    store::find_account(Provider::CodeArts, uid)?.ok_or_else(|| {
        anyhow!("本地没有 codearts uid={uid} 的账号；请先运行 `probe codearts-auth`")
    })?;
    let http = net::http_client()?;
    let credential = load_codearts_credential(uid)?;
    let credential = codearts::auth::ensure_valid(&http, uid, &credential).await?;
    let (credits, raw) = codearts::protocol::credits(&http, &credential)
        .await
        .context("调用 CodeArts 套餐统计接口失败")?;
    println!("=== codearts credits ===");
    println!(
        "remaining={:?} used={:?} total={:?} package={:?}",
        credits.remaining, credits.used, credits.total, credits.package
    );
    println!("--- 原始响应（已打码）---");
    println!("{}", pretty(&client::redact(&raw)));
    Ok(())
}

async fn cmd_codearts_balance(uid: &str) -> Result<()> {
    store::find_account(Provider::CodeArts, uid)?.ok_or_else(|| {
        anyhow!("本地没有 codearts uid={uid} 的账号；请先运行 `probe codearts-auth`")
    })?;
    let http = net::http_client()?;
    let credential = load_codearts_credential(uid)?;
    let credential = codearts::auth::ensure_valid(&http, uid, &credential).await?;
    let (balance, raw) = codearts::protocol::balance(&http, &credential)
        .await
        .context("调用 CodeArts 余额接口失败")?;
    println!("=== codearts balance ===");
    println!(
        "used={:?} total={:?} remaining={:?}",
        balance.used, balance.total, balance.remaining
    );
    println!("--- 原始响应（已打码）---");
    println!("{}", pretty(&client::redact(&raw)));
    Ok(())
}

async fn cmd_codearts_claim(uid: &str) -> Result<()> {
    let account = store::find_account(Provider::CodeArts, uid)?.ok_or_else(|| {
        anyhow!("本地没有 codearts uid={uid} 的账号；请先运行 `probe codearts-auth`")
    })?;
    let http = net::http_client()?;
    let credential = load_codearts_credential(uid)?;
    let credential = codearts::auth::ensure_valid(&http, uid, &credential).await?;

    let report = providers::claim(&http, &account, &ProviderCredential::CodeArts(credential))
        .await
        .context("调用 CodeArts 领取接口失败")?;

    println!(
        "=== codearts claim ===\nHTTP {}  endpoint={}  domain={}  ok={}",
        report.http_status, report.endpoint, report.domain, report.ok
    );
    print_attempts_claim(&report);
    print_claim_summary(&report);
    println!("--- data 全字段（已打码）---");
    println!("{}", pretty(&client::redact(&report.data)));
    Ok(())
}

fn load_codearts_credential(uid: &str) -> Result<codearts::model::Credential> {
    match store::load_credential(Provider::CodeArts, uid).context("读取本机凭证失败")? {
        ProviderCredential::CodeArts(credential) => Ok(credential),
        ProviderCredential::WorkBuddy(_)
        | ProviderCredential::Doubao(_)
        | ProviderCredential::Raccoon(_) => {
            bail!("本地凭证类型不是 CodeArts")
        }
    }
}

// ---------- status ----------

async fn cmd_status(uid: &str, legacy: bool) -> Result<()> {
    let account = load_account(uid)?;
    let meta = account.to_meta();
    let credential = load_credential(uid)?;
    let http = client::http_client()?;

    let report = if legacy {
        client::status_legacy(&http, &meta, &credential).await
    } else {
        client::status(&http, &meta, &credential).await
    }
    .context("调用状态接口失败")?;

    println!(
        "=== status 结果 ===\nHTTP {}  endpoint={}  domain={}  ok={}",
        report.http_status, report.endpoint, report.domain, report.ok
    );
    print_attempts(&report);
    println!("--- data 全字段（已打码）---");
    println!("{}", pretty(&client::redact(&report.data)));
    println!("--- 解析摘要 ---");
    print_status_summary(&report);
    Ok(())
}

fn print_status_summary(report: &StatusReport) {
    let s: &CheckinStatus = &report.parsed;
    println!(
        "active={} checked_in={} streak_days={}",
        s.active, s.checked_in, s.streak_days
    );
    println!(
        "daily_credit={} today_credit={} total_credits={}",
        s.daily_credit, s.today_credit, s.total_credits
    );
    println!(
        "activity={:?} theme={:?} window={:?} ~ {:?}",
        s.activity_name, s.theme_name, s.start_time, s.end_time
    );
}

// ---------- claim ----------

async fn cmd_credits(uid: &str) -> Result<()> {
    let account = load_account(uid)?;
    let credential = load_credential(uid)?;
    let http = net::http_client()?;
    let credits = client::protocol::credits(&http, &account.to_meta(), &credential)
        .await
        .context("调用 WorkBuddy 积分接口失败")?;
    println!(
        "=== workbuddy credits ===\nremaining={} total={}",
        credits.remaining, credits.total
    );
    Ok(())
}

async fn cmd_claim(uid: &str, legacy: bool) -> Result<()> {
    let account = load_account(uid)?;
    let meta = account.to_meta();
    let credential = load_credential(uid)?;
    let http = client::http_client()?;

    let report = if legacy {
        client::claim_legacy(&http, &meta, &credential).await
    } else {
        client::claim(&http, &meta, &credential).await
    }
    .context("调用领取接口失败")?;

    println!(
        "=== claim 结果 ===\nHTTP {}  endpoint={}  domain={}  ok={}",
        report.http_status, report.endpoint, report.domain, report.ok
    );
    print_attempts_claim(&report);
    print_claim_summary(&report);
    println!("--- data 全字段（已打码）---");
    println!("{}", pretty(&client::redact(&report.data)));
    Ok(())
}

fn print_claim_summary(report: &ClaimReport) {
    println!(
        "success={} already={} credit={}",
        report.success, report.already, report.credit
    );
    println!("message={}", report.message);
    if report.success {
        println!("=> 本次领取成功，credit={}", report.credit);
    } else if report.already {
        println!("=> 业务判定为「今天已领取过」（不是 HTTP 错误）");
    } else {
        println!("=> 领取失败，请看上面的 HTTP / code / msg");
    }
}

// ---------- 豆包 ----------

async fn cmd_doubao_login(path: &str) -> Result<()> {
    let cookie =
        std::fs::read_to_string(path).with_context(|| format!("读取 Cookie 文件失败：{path}"))?;
    let http = net::http_client()?;
    let (uid, credential) = doubao::login(&http, &cookie)
        .await
        .context("豆包 Cookie 验证失败")?;
    let now = now_ms();
    let existing = store::find_account(Provider::Doubao, &uid)?;
    let suffix: String = uid
        .chars()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let account = Account {
        uid: uid.clone(),
        nickname: existing
            .as_ref()
            .map(|a| a.nickname.clone())
            .unwrap_or_else(|| format!("豆包 {suffix}")),
        uin: None,
        domain: "doubao".to_string(),
        provider: Provider::Doubao,
        enabled: existing.as_ref().map(|a| a.enabled).unwrap_or(true),
        note: existing.as_ref().and_then(|a| a.note.clone()),
        origin: Origin::BrowserAuth,
        created_at: existing.as_ref().map(|a| a.created_at).unwrap_or(now),
        last_refresh_at: Some(now),
        token_expires_at: None,
        refresh_expires_at: None,
    };
    store::save_credential(
        Provider::Doubao,
        &uid,
        &ProviderCredential::Doubao(credential.clone()),
    )?;
    store::upsert_account(account)?;
    println!("=== doubao login ===\nuid={uid}");
    println!("凭证（已打码）: {credential:?}");
    println!("已保存到 {}", store::credentials_path().display());
    println!("下一步: probe doubao-status {uid}");
    Ok(())
}

async fn cmd_doubao_status(uid: &str) -> Result<()> {
    let account = store::find_account(Provider::Doubao, uid)?
        .ok_or_else(|| anyhow!("本地没有 doubao uid={uid} 的账号；请先运行 probe doubao-login"))?;
    let http = net::http_client()?;
    let credential = load_doubao_credential(uid)?;
    let report = providers::status(&http, &account, &ProviderCredential::Doubao(credential))
        .await
        .context("调用豆包状态接口失败")?;
    println!(
        "=== doubao status ===\nHTTP {}  endpoint={}  domain={}  ok={}",
        report.http_status, report.endpoint, report.domain, report.ok
    );
    print_attempts(&report);
    println!("--- data 全字段（已打码）---");
    println!("{}", pretty(&client::redact(&report.data)));
    println!("--- 解析摘要 ---");
    print_status_summary(&report);
    Ok(())
}

async fn cmd_doubao_credits(uid: &str) -> Result<()> {
    let http = net::http_client()?;
    let credential = load_doubao_credential(uid)?;
    let credits = doubao::protocol::credits(&http, &credential)
        .await
        .context("查询豆包额度失败")?;
    println!(
        "=== doubao credits ===\nremaining={} total={}",
        credits.remaining, credits.total
    );
    Ok(())
}

async fn cmd_doubao_claim(uid: &str) -> Result<()> {
    let account = store::find_account(Provider::Doubao, uid)?
        .ok_or_else(|| anyhow!("本地没有 doubao uid={uid} 的账号；请先运行 probe doubao-login"))?;
    let http = net::http_client()?;
    let credential = load_doubao_credential(uid)?;
    let report = providers::claim(&http, &account, &ProviderCredential::Doubao(credential))
        .await
        .context("调用豆包领取接口失败")?;
    println!(
        "=== doubao claim ===\nHTTP {}  endpoint={}  domain={}  ok={}",
        report.http_status, report.endpoint, report.domain, report.ok
    );
    print_attempts_claim(&report);
    print_claim_summary(&report);
    println!("--- data 全字段（已打码）---");
    println!("{}", pretty(&client::redact(&report.data)));
    Ok(())
}

// ---------- 商汤小浣熊 ----------

async fn cmd_raccoon_login(path: &str) -> Result<()> {
    let token =
        std::fs::read_to_string(path).with_context(|| format!("读取 token 文件失败：{path}"))?;
    let http = net::http_client()?;
    let (uid, credential) = raccoon::login(&http, &token)
        .await
        .context("小浣熊 access token 验证失败")?;
    let now = now_ms();
    let existing = store::find_account(Provider::Raccoon, &uid)?;
    let suffix: String = uid
        .chars()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let account = Account {
        uid: uid.clone(),
        nickname: existing
            .as_ref()
            .map(|a| a.nickname.clone())
            .unwrap_or_else(|| format!("小浣熊 {suffix}")),
        uin: None,
        domain: "raccoon".to_string(),
        provider: Provider::Raccoon,
        enabled: existing.as_ref().map(|a| a.enabled).unwrap_or(true),
        note: existing.as_ref().and_then(|a| a.note.clone()),
        origin: Origin::BrowserAuth,
        created_at: existing.as_ref().map(|a| a.created_at).unwrap_or(now),
        last_refresh_at: Some(now),
        token_expires_at: Some(credential.expires_at),
        refresh_expires_at: None,
    };
    store::save_credential(
        Provider::Raccoon,
        &uid,
        &ProviderCredential::Raccoon(credential.clone()),
    )?;
    store::upsert_account(account)?;
    println!("=== raccoon login ===\nuid={uid}");
    println!("凭证（已打码）: {credential:?}");
    println!("已保存到 {}", store::credentials_path().display());
    println!("下一步: probe raccoon-status {uid}");
    Ok(())
}

async fn cmd_raccoon_status(uid: &str) -> Result<()> {
    let account = store::find_account(Provider::Raccoon, uid)?.ok_or_else(|| {
        anyhow!("本地没有 raccoon uid={uid} 的账号；请先运行 probe raccoon-login")
    })?;
    let http = net::http_client()?;
    let credential = load_raccoon_credential(uid)?;
    let report = providers::status(&http, &account, &ProviderCredential::Raccoon(credential))
        .await
        .context("调用小浣熊状态接口失败")?;
    println!(
        "=== raccoon status ===\nHTTP {}  endpoint={}  domain={}  ok={}",
        report.http_status, report.endpoint, report.domain, report.ok
    );
    print_attempts(&report);
    println!("--- data 全字段（已打码）---");
    println!("{}", pretty(&client::redact(&report.data)));
    println!("--- 解析摘要 ---");
    print_status_summary(&report);
    Ok(())
}

async fn cmd_raccoon_credits(uid: &str) -> Result<()> {
    let http = net::http_client()?;
    let credential = load_raccoon_credential(uid)?;
    let credits = raccoon::credits(&http, &credential)
        .await
        .context("查询小浣熊积分失败")?;
    println!(
        "=== raccoon credits ===\nremaining={} total={}",
        credits.remaining, credits.total
    );
    Ok(())
}

async fn cmd_raccoon_claim(uid: &str) -> Result<()> {
    let account = store::find_account(Provider::Raccoon, uid)?.ok_or_else(|| {
        anyhow!("本地没有 raccoon uid={uid} 的账号；请先运行 probe raccoon-login")
    })?;
    let http = net::http_client()?;
    let credential = load_raccoon_credential(uid)?;
    let report = providers::claim(&http, &account, &ProviderCredential::Raccoon(credential))
        .await
        .context("调用小浣熊领取接口失败")?;
    println!(
        "=== raccoon claim ===\nHTTP {}  endpoint={}  domain={}  ok={}",
        report.http_status, report.endpoint, report.domain, report.ok
    );
    print_attempts_claim(&report);
    print_claim_summary(&report);
    println!("--- data 全字段（已打码）---");
    println!("{}", pretty(&client::redact(&report.data)));
    Ok(())
}

fn load_raccoon_credential(uid: &str) -> Result<raccoon::model::Credential> {
    match store::load_credential(Provider::Raccoon, uid).context("读取本机凭证失败")? {
        ProviderCredential::Raccoon(credential) => Ok(credential),
        _ => bail!("本地凭证类型不是小浣熊"),
    }
}

async fn cmd_wb_expiry(uid: &str) -> Result<()> {
    let account = store::find_account(Provider::WorkBuddy, uid)?
        .ok_or_else(|| anyhow!("本地没有 workbuddy uid={uid} 的账号"))?;
    let http = net::http_client()?;
    let credential = match store::load_credential(Provider::WorkBuddy, uid)? {
        ProviderCredential::WorkBuddy(c) => c,
        _ => bail!("本地凭证类型不是 WorkBuddy"),
    };
    let credits = providers::workbuddy::protocol::credits(&http, &account.to_meta(), &credential)
        .await
        .context("查询 WorkBuddy 余额失败")?;
    println!("余额 remaining={} total={}", credits.remaining, credits.total);
    let expiries =
        providers::workbuddy::package_expiries(&http, &account.to_meta(), &credential).await?;
    println!("到期条目 {} 个:", expiries.len());
    for e in &expiries {
        use chrono::TimeZone;
        let dt = chrono::Local
            .timestamp_millis_opt(e.expire_at)
            .single()
            .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| e.expire_at.to_string());
        println!("  {} → {}", e.title, dt);
    }
    Ok(())
}

fn load_doubao_credential(uid: &str) -> Result<doubao::model::Credential> {
    match store::load_credential(Provider::Doubao, uid).context("读取本机凭证失败")? {
        ProviderCredential::Doubao(credential) => Ok(credential),
        _ => bail!("本地凭证类型不是豆包"),
    }
}

// ---------- 共用 ----------

fn print_attempts(report: &StatusReport) {
    println!("--- 尝试过的请求 ---");
    for a in &report.attempts {
        println!(
            "  {:<28} domain={:<18} http={} code={:?} msg={}",
            a.endpoint, a.domain, a.http_status, a.code, a.message
        );
    }
}

fn print_attempts_claim(report: &ClaimReport) {
    println!("--- 尝试过的请求 ---");
    for a in &report.attempts {
        println!(
            "  {:<28} domain={:<18} http={} code={:?} msg={}",
            a.endpoint, a.domain, a.http_status, a.code, a.message
        );
    }
}

async fn cmd_travel(uid: &str) -> Result<()> {
    let account = load_account(uid)?;
    let meta = account.to_meta();
    let credential = load_credential(uid)?;
    let http = client::http_client()?;

    let status = client::travel_status(&http, &meta, &credential)
        .await
        .context("查询宠物旅行状态失败")?;
    println!(
        "state={} daily_limit_reached={} location={} depart_at={} arrive_at={} server_now={} duration_hours={} reward_credit={}",
        status.state,
        status.daily_limit_reached,
        status
            .location
            .as_ref()
            .map(|l| l.name.as_str())
            .unwrap_or("-"),
        status.depart_at,
        status.arrive_at,
        status.server_now,
        status.duration_hours,
        status.reward_credit
    );

    let buddy = client::travel_buddy(&http, &meta, &credential).await?;
    if let Some(buddy) = buddy {
        println!(
            "buddy={} rarity={} soul={}",
            buddy.name, buddy.rarity, buddy.soul_desc
        );
    }

    let config = client::travel_config(&http, &meta, &credential)
        .await
        .context("查询旅行目的地失败")?;
    println!("--- 目的地 ---");
    for place in &config.locations {
        println!(
            "id={} {} ({}) {}h~{}h +{}~{}",
            place.id,
            place.name,
            place.code,
            place.duration_hours_min,
            place.duration_hours_max,
            place.reward_credit_min,
            place.reward_credit_max
        );
    }

    let records = client::travel_records(&http, &meta, &credential, 1, 10).await?;
    println!("--- 记录（{} 条）---", records.records.len());
    for record in &records.records {
        println!(
            "id={} location={} depart_at={} arrive_at={} credit={}",
            record.id,
            record
                .location
                .as_ref()
                .map(|l| l.name.as_str())
                .unwrap_or("-"),
            record.depart_at,
            record.arrive_at,
            record.reward_credit
        );
    }
    Ok(())
}

async fn cmd_travel_depart_all() -> Result<()> {
    let results = free_eggs_lib::commands::workbuddy_travel_depart_all()
        .await
        .map_err(|err| anyhow!("{}", err.message))?;
    if results.is_empty() {
        println!("没有可出发的 WorkBuddy 账号");
        return Ok(());
    }
    for result in results {
        println!(
            "{} ({}) {} {}{}",
            result.nickname,
            result.uid,
            result.outcome,
            if result.location.is_empty() {
                String::new()
            } else {
                format!("→ {} ", result.location)
            },
            result.message
        );
    }
    Ok(())
}

async fn cmd_travel_depart(uid: &str, location_id: i64) -> Result<()> {
    let account = load_account(uid)?;
    let meta = account.to_meta();
    let credential = load_credential(uid)?;
    let http = client::http_client()?;
    let status = client::travel_depart(&http, &meta, &credential, location_id)
        .await
        .context("派出宠物失败")?;
    println!(
        "已派出：state={} location={} arrive_at={} server_now={}",
        status.state,
        status
            .location
            .as_ref()
            .map(|l| l.name.as_str())
            .unwrap_or("-"),
        status.arrive_at,
        status.server_now
    );
    Ok(())
}

async fn cmd_travel_claim(uid: &str) -> Result<()> {
    let account = load_account(uid)?;
    let meta = account.to_meta();
    let credential = load_credential(uid)?;
    let http = client::http_client()?;
    let claim = client::travel_claim(&http, &meta, &credential)
        .await
        .context("领取旅行奖励失败")?;
    println!("credit={} message={}", claim.credit, claim.message);
    println!("{}", pretty(&client::redact(&claim.data)));
    Ok(())
}

fn load_account(uid: &str) -> Result<Account> {
    store::find_account(Provider::WorkBuddy, uid)?
        .ok_or_else(|| anyhow!("本地没有 uid={uid} 的元数据；请先运行 `probe auth` 完成授权"))
}

fn load_credential(uid: &str) -> Result<free_eggs_lib::providers::workbuddy::model::Credential> {
    match store::load_credential(Provider::WorkBuddy, uid).context("读取本机凭证失败")? {
        ProviderCredential::WorkBuddy(credential) => Ok(credential),
        ProviderCredential::CodeArts(_)
        | ProviderCredential::Doubao(_)
        | ProviderCredential::Raccoon(_) => {
            bail!("本地凭证类型不是 WorkBuddy")
        }
    }
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn days_left(epoch_ms: i64) -> i64 {
    ((epoch_ms - now_ms()) / 86_400_000).max(0)
}

/// 仅用于展示；时间戳本身不是敏感信息。
fn fmt_epoch_ms(epoch_ms: i64) -> String {
    format!("{}ms", epoch_ms)
}

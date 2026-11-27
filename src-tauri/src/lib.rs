pub mod commands;
pub mod log;
pub mod model;
pub mod net;
pub mod providers;
pub mod schedule;
pub mod signer;
pub mod store;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // launchd 触发：不建窗口、不初始化 WebView，跑完即退出。
    if std::env::args().any(|arg| arg == "--headless-run") {
        run_headless();
        return;
    }

    let codearts_auth =
        providers::codearts::auth::AuthManager::new().expect("初始化 CodeArts 授权管理器失败");
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        // 授权会话在启动时从 auth_pending.json 恢复（F2 跨重启）。
        .manage(providers::workbuddy::auth::AuthManager::load())
        .manage(codearts_auth)
        .setup(|app| {
            // iOS 沙盒里没有 ~/Library/Application Support，数据目录由系统注入。
            #[cfg(target_os = "ios")]
            {
                use tauri::Manager;
                if let Ok(dir) = app.path().app_data_dir() {
                    std::env::set_var("FREEEGGS_DATA_DIR", dir);
                }
            }
            let _ = app;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_accounts,
            commands::pending_auth,
            commands::begin_add_account,
            commands::poll_add_account,
            commands::cancel_add_account,
            commands::open_pending_auth,
            commands::delete_account,
            commands::set_account_enabled,
            commands::set_account_note,
            commands::checkin_status,
            commands::claim_checkin,
            commands::claim_all,
            commands::schedule_status,
            commands::install_schedule,
            commands::uninstall_schedule,
            commands::list_sign_logs,
            commands::open_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// 无界面执行一轮签到。输出只含数量与状态，不打印任何凭据。
fn run_headless() {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("创建 tokio runtime 失败：{err}");
            return;
        }
    };
    let slot = schedule::current_slot();
    println!("headless 触发档：{slot:?}");
    match runtime.block_on(signer::run_slot(3, Some(slot))) {
        Ok(results) => {
            let mut counts = std::collections::BTreeMap::new();
            for result in &results {
                *counts.entry(result.outcome).or_insert(0usize) += 1;
            }
            println!("本轮处理 {} 个账号：{counts:?}", results.len());
        }
        Err(err) => eprintln!("headless 执行失败：{err:#}"),
    }
}

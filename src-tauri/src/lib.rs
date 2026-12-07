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

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init());
    // 自启动只存在于桌面端；iOS 由系统管理，没有登录项概念。
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_autostart::init(
        tauri_plugin_autostart::MacosLauncher::LaunchAgent,
        None,
    ));
    builder
        .setup(|app| {
            use tauri::Manager;
            // iOS 沙盒里没有 ~/Library/Application Support，数据目录由系统注入。
            #[cfg(target_os = "ios")]
            {
                if let Ok(dir) = app.path().app_data_dir() {
                    // setup 阶段尚未创建 worker 线程；iOS 没有 launchd，靠这里注入沙盒数据目录。
                    unsafe { std::env::set_var("FREEEGGS_DATA_DIR", dir) };
                }
            }
            // 数据目录确定后再恢复授权会话（iOS 的目录来自 setup）。
            app.manage(providers::workbuddy::auth::AuthManager::load());
            app.manage(
                providers::codearts::auth::AuthManager::new()
                    .expect("初始化 CodeArts 授权管理器失败"),
            );
            app.manage(
                providers::raccoon::auth::AuthManager::new().expect("初始化小浣熊授权管理器失败"),
            );
            #[cfg(desktop)]
            {
                setup_tray(app)?;
                // 菜单栏 App：关闭主窗口只是隐藏，进程留在托盘；退出走托盘菜单。
                if let Some(window) = app.get_webview_window("main") {
                    let target = window.clone();
                    window.on_window_event(move |event| {
                        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                            api.prevent_close();
                            let _ = target.hide();
                        }
                    });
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
            commands::workbuddy_travel_overview,
            commands::workbuddy_travel_depart,
            commands::workbuddy_travel_depart_all,
            commands::workbuddy_travel_claim,
            commands::add_doubao_account,
            commands::add_raccoon_account,
            commands::open_doubao_login,
            commands::close_doubao_login,
            commands::close_doubao_login_and_back,
            commands::close_doubao_login_window,
            commands::is_ios,
            commands::claim_all,
            commands::credits_overview,
            commands::schedule_status,
            commands::install_schedule,
            commands::uninstall_schedule,
            commands::list_sign_logs,
            commands::open_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// 菜单栏图标：打开主窗口 / 一键签到 / 设置 / 退出。
#[cfg(desktop)]
fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::Emitter;
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let open_item = MenuItem::with_id(app, "open", "打开 Free Eggs", true, None::<&str>)?;
    let claim_item = MenuItem::with_id(app, "claim", "一键签到", true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "settings", "设置…", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 Free Eggs", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open_item, &claim_item, &settings_item, &quit_item])?;

    let mut tray = TrayIconBuilder::new()
        .tooltip("Free Eggs")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "claim" => {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    match signer::run(3).await {
                        Ok(results) => {
                            commands::notify_batch(&handle, &results);
                            let mut success = 0usize;
                            let mut already = 0usize;
                            for result in &results {
                                match result.outcome {
                                    signer::SignOutcome::Success => success += 1,
                                    signer::SignOutcome::Already => already += 1,
                                    _ => {}
                                }
                            }
                            let _ = handle.emit(
                                "sign-all-done",
                                serde_json::json!({
                                    "total": results.len(),
                                    "success": success,
                                    "already": already,
                                }),
                            );
                        }
                        Err(err) => {
                            eprintln!("托盘一键签到失败：{err:#}");
                        }
                    }
                });
            }
            "settings" => {
                if let Err(err) = commands::open_settings_window(app) {
                    eprintln!("打开设置窗口失败：{}", err.message);
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

#[cfg(desktop)]
fn show_main_window(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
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

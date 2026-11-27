pub mod commands;
pub mod model;
pub mod net;
pub mod providers;
pub mod store;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let codearts_auth = providers::codearts::auth::AuthManager::new()
        .expect("初始化 CodeArts 授权管理器失败");
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        // 授权会话在启动时从 auth_pending.json 恢复（F2 跨重启）。
        .manage(providers::workbuddy::auth::AuthManager::load())
        .manage(codearts_auth)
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

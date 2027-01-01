mod ai;
mod commands;
mod crypto;
mod driver;
mod error;
mod mcp;
mod navicat;
mod portable;
mod scheduler;
mod storage;
mod workspace_bundle;

use std::sync::Arc;

use tauri::{WebviewUrl, WebviewWindowBuilder};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

use crate::crypto::LocalVault;
use crate::driver::manager::ConnectionManager;
use crate::driver::transfer::TransferManager;
use crate::mcp::McpServerManager;
use crate::portable::PortablePaths;
use crate::scheduler::TaskScheduler;
use crate::storage::LocalStorage;

pub struct AppState {
    pub paths: PortablePaths,
    pub vault: Arc<LocalVault>,
    pub storage: Arc<LocalStorage>,
    pub connections: ConnectionManager,
    pub transfers: TransferManager,
    pub mcp: McpServerManager,
    pub scheduler: TaskScheduler,
    _log_guard: WorkerGuard,
}

fn init_logging(paths: &PortablePaths) -> WorkerGuard {
    let file_appender = tracing_appender::rolling::daily(&paths.logs_dir, "dbcat.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(non_blocking)
        .with_ansi(false)
        .try_init();

    guard
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let paths = PortablePaths::resolve().expect("Failed to resolve portable data directory");
    paths
        .ensure_dirs()
        .expect("Failed to create portable data directories");
    crate::driver::tunnel::init_known_hosts_path(paths.root.join("ssh_known_hosts.json"));

    let log_guard = init_logging(&paths);
    tracing::info!(
        data_dir = %paths.root.display(),
        webview_dir = %paths.webview_dir.display(),
        is_debug = paths.is_debug,
        "Starting DbCat in portable mode"
    );

    let vault = Arc::new(
        LocalVault::load_or_create(&paths.key_path).expect("Failed to initialize local vault"),
    );
    let storage = Arc::new(
        LocalStorage::open(&paths.db_path).expect("Failed to initialize local SQLite storage"),
    );
    let connections = ConnectionManager::new();
    let transfers = TransferManager::new();
    let mcp = McpServerManager::new(vault.clone(), storage.clone(), connections.clone());
    let scheduler_enabled = storage
        .get_setting(crate::scheduler::SETTING_SCHEDULER_ENABLED)
        .ok()
        .flatten()
        .map(|v| v != "false" && v != "0")
        .unwrap_or(true);
    let scheduler = TaskScheduler::new(scheduler_enabled);
    let mcp_for_setup = mcp.clone();
    let vault_for_setup = vault.clone();

    let webview_dir = paths.webview_dir.clone();
    let app_state = AppState {
        paths,
        vault,
        storage,
        connections,
        transfers,
        mcp,
        scheduler,
        _log_guard: log_guard,
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            commands::get_runtime_info,
            commands::get_vault_status,
            commands::unlock_vault,
            commands::enable_master_password,
            commands::change_master_password,
            commands::disable_master_password,
            commands::lock_vault,
            commands::list_ssh_known_hosts,
            commands::remove_ssh_known_host,
            commands::clear_ssh_known_hosts,
            commands::get_settings,
            commands::set_setting,
            commands::list_connection_groups,
            commands::save_connection_group,
            commands::delete_connection_group,
            commands::move_connection_to_group,
            commands::list_connections,
            commands::save_connection,
            commands::delete_connection,
            commands::test_connection,
            commands::connect_connection,
            commands::disconnect_connection,
            commands::list_databases,
            commands::list_schemas,
            commands::list_database_objects,
            commands::list_table_columns,
            commands::list_table_indexes,
            commands::get_table_ddl,
            commands::get_object_definition,
            commands::browse_table,
            commands::preview_table_mutations,
            commands::apply_table_mutations,
            commands::get_table_design,
            commands::preview_table_design_ddl,
            commands::apply_table_design,
            commands::table_maintenance,
            commands::analyze_sql_risks,
            commands::execute_sql,
            commands::cancel_query,
            commands::list_query_history,
            commands::clear_query_history,
            commands::export_table,
            commands::export_query,
            commands::export_database_sql,
            commands::preview_import_file,
            commands::import_table_data,
            commands::import_sql_file,
            commands::cancel_transfer,
            commands::preview_ncx_file,
            commands::import_ncx_connections,
            commands::list_snippets,
            commands::save_snippet,
            commands::delete_snippet,
            commands::explain_sql,
            commands::list_processlist,
            commands::kill_session,
            commands::redis_list_databases,
            commands::redis_scan_keys,
            commands::redis_get_key,
            commands::redis_set_string,
            commands::redis_create_key,
            commands::redis_delete_keys,
            commands::redis_rename_key,
            commands::redis_update_ttl,
            commands::redis_mutate_collection,
            commands::redis_flush_db,
            commands::redis_execute_command,
            commands::redis_get_server_info,
            commands::compare_schemas,
            commands::apply_schema_diff,
            commands::inspect_table_keys,
            commands::compare_table_data,
            commands::preview_data_sync_sql,
            commands::apply_data_sync,
            commands::get_er_diagram,
            commands::save_er_export_file,
            commands::infer_mock_rules,
            commands::preview_mock_data,
            commands::generate_mock_data,
            commands::get_mcp_status,
            commands::get_mcp_token,
            commands::update_mcp_config,
            commands::start_mcp_server,
            commands::stop_mcp_server,
            commands::rotate_mcp_token,
            commands::list_mcp_audit_logs,
            commands::clear_mcp_audit_logs,
            commands::list_mcp_oauth_grants,
            commands::revoke_mcp_oauth_grant,
            commands::revoke_all_mcp_oauth_grants,
            commands::list_ai_profiles,
            commands::save_ai_profile,
            commands::delete_ai_profile,
            commands::test_ai_profile,
            commands::run_ai_assist,
            commands::create_database,
            commands::drop_database,
            commands::create_schema,
            commands::drop_schema,
            commands::mongo_find_documents,
            commands::mongo_insert_document,
            commands::mongo_update_document,
            commands::mongo_delete_documents,
            commands::mongo_create_collection,
            commands::mongo_drop_collection,
            commands::mongo_aggregate,
            commands::mongo_run_command,
            commands::clickhouse_table_stats,
            commands::mongo_create_index,
            commands::mongo_drop_index,
            commands::mongo_export_collection,
            commands::mongo_import_collection,
            commands::list_task_profiles,
            commands::save_task_profile,
            commands::delete_task_profile,
            commands::list_task_runs,
            commands::clear_task_runs,
            commands::run_task_profile,
            commands::list_task_schedules,
            commands::save_task_schedule,
            commands::delete_task_schedule,
            commands::preview_cron_schedule,
            commands::get_scheduler_status,
            commands::set_scheduler_enabled,
            commands::apply_task_retention,
            commands::list_db_users,
            commands::list_db_user_grants,
            commands::preview_user_management_sql,
            commands::apply_user_management,
            commands::export_workspace_bundle,
            commands::preview_workspace_bundle,
            commands::import_workspace_bundle,
            commands::read_sql_file,
            commands::write_sql_file,
            commands::search_database_objects,
            commands::transfer_data_direct,
            commands::get_server_metrics,
            commands::get_server_diagnostics,
        ])
        .setup(move |app| {
            // Programmatically create the main window so WebView2 user data is strictly
            // isolated inside <data_dir>/webview instead of %LOCALAPPDATA%.
            let mut main_window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("DbCat")
                    .inner_size(1280.0, 820.0)
                    .min_inner_size(960.0, 620.0)
                    .data_directory(webview_dir.clone());
            if let Some(icon) = app.default_window_icon() {
                main_window = main_window.icon(icon.clone())?;
            }
            main_window.build()?;

            if !vault_for_setup.status().is_locked && mcp_for_setup.get_saved_config().auto_start {
                let m = mcp_for_setup.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = m.start().await {
                        tracing::warn!(error = %err, "Failed to auto-start MCP server");
                    }
                });
            }
            crate::scheduler::TaskScheduler::spawn_loop(app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running DbCat");
}

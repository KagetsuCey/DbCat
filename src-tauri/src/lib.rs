mod commands;
mod crypto;
mod driver;
mod error;
mod portable;
mod storage;

use tauri::{WebviewUrl, WebviewWindowBuilder};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

use crate::crypto::LocalVault;
use crate::portable::PortablePaths;
use crate::storage::LocalStorage;

pub struct AppState {
    pub paths: PortablePaths,
    #[allow(dead_code)]
    pub vault: LocalVault,
    pub storage: LocalStorage,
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

    let log_guard = init_logging(&paths);
    tracing::info!(
        data_dir = %paths.root.display(),
        webview_dir = %paths.webview_dir.display(),
        is_debug = paths.is_debug,
        "Starting DbCat in portable mode"
    );

    let vault =
        LocalVault::load_or_create(&paths.key_path).expect("Failed to initialize local vault");
    let storage =
        LocalStorage::open(&paths.db_path).expect("Failed to initialize local SQLite storage");

    let webview_dir = paths.webview_dir.clone();
    let app_state = AppState {
        paths,
        vault,
        storage,
        _log_guard: log_guard,
    };

    tauri::Builder::default()
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            commands::get_runtime_info,
            commands::get_settings,
            commands::set_setting,
            commands::list_connections,
        ])
        .setup(move |app| {
            // Programmatically create the main window so WebView2 user data is strictly
            // isolated inside <data_dir>/webview instead of %LOCALAPPDATA%.
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("DbCat")
                .inner_size(1280.0, 820.0)
                .min_inner_size(960.0, 620.0)
                .data_directory(webview_dir.clone())
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running DbCat");
}

use std::collections::HashMap;

use serde::Serialize;
use tauri::State;

use crate::driver::DbType;
use crate::error::AppError;
use crate::storage::ConnectionSummary;
use crate::AppState;

#[derive(Debug, Serialize)]
pub struct RuntimeInfo {
    pub app_version: String,
    pub data_dir: String,
    pub webview_dir: String,
    pub logs_dir: String,
    pub is_debug: bool,
    pub platform: String,
    pub arch: String,
    pub encryption_mode: String,
    pub supported_drivers: Vec<String>,
}

#[tauri::command]
pub fn get_runtime_info(state: State<'_, AppState>) -> RuntimeInfo {
    RuntimeInfo {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        data_dir: state.paths.root.to_string_lossy().into_owned(),
        webview_dir: state.paths.webview_dir.to_string_lossy().into_owned(),
        logs_dir: state.paths.logs_dir.to_string_lossy().into_owned(),
        is_debug: state.paths.is_debug,
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        encryption_mode: "portable (ChaCha20-Poly1305)".to_string(),
        supported_drivers: vec![
            DbType::Mysql.display_name().to_string(),
            DbType::Mariadb.display_name().to_string(),
        ],
    }
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<HashMap<String, String>, AppError> {
    state.storage.get_all_settings()
}

#[tauri::command]
pub fn set_setting(
    state: State<'_, AppState>,
    key: String,
    value: String,
) -> Result<(), AppError> {
    state.storage.set_setting(&key, &value)
}

#[tauri::command]
pub fn list_connections(state: State<'_, AppState>) -> Result<Vec<ConnectionSummary>, AppError> {
    state.storage.list_connections()
}

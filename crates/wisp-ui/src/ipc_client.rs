//! Named Pipe IPC client with graceful `wisp.toml` fallback when `wisp.exe` is offline.

use std::path::Path;

use wisp_core::WispConfig;
use wisp_core::ipc::{DaemonStatus, IpcRequest, IpcResponse, win32_pipe};

pub enum ApplyOutcome {
    Live(Box<DaemonStatus>),
    SavedOffline,
}

/// Fetches live daemon telemetry & configuration if `wisp.exe` is running.
#[must_use]
pub fn query_status() -> Option<Box<DaemonStatus>> {
    match win32_pipe::send_request(&IpcRequest::GetStatus) {
        Ok(IpcResponse::Status { status }) => Some(status),
        _ => None,
    }
}

/// Applies `config` live over Named Pipe IPC, falling back to atomic `wisp.toml` persistence.
pub fn apply_config(config: &WispConfig, config_path: &Path) -> Result<ApplyOutcome, String> {
    config.validate().map_err(|e| e.to_string())?;
    match win32_pipe::send_request(&IpcRequest::ApplyConfig {
        config: Box::new(config.clone()),
    }) {
        Ok(IpcResponse::Status { status }) => Ok(ApplyOutcome::Live(status)),
        Ok(IpcResponse::Error { message }) => Err(message),
        _ => {
            config.save_atomic(config_path).map_err(|e| e.to_string())?;
            Ok(ApplyOutcome::SavedOffline)
        }
    }
}

pub fn toggle_pause() -> Option<Box<DaemonStatus>> {
    match win32_pipe::send_request(&IpcRequest::TogglePause) {
        Ok(IpcResponse::Status { status }) => Some(status),
        _ => None,
    }
}

pub fn reset_defaults(config_path: &Path) -> Result<ApplyOutcome, String> {
    match win32_pipe::send_request(&IpcRequest::ResetDefaults) {
        Ok(IpcResponse::Status { status }) => Ok(ApplyOutcome::Live(status)),
        Ok(IpcResponse::Error { message }) => Err(message),
        _ => {
            let def = WispConfig::default();
            def.save_atomic(config_path).map_err(|e| e.to_string())?;
            Ok(ApplyOutcome::SavedOffline)
        }
    }
}

pub fn restart_daemon() -> Result<(), String> {
    match win32_pipe::send_request(&IpcRequest::RestartDaemon) {
        Ok(IpcResponse::Error { message }) => Err(message),
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    }
}

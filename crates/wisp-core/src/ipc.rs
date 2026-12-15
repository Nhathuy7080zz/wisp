//! Bidirectional Named Pipe IPC protocol between `wisp.exe` (daemon) and `wisp-ui.exe` (settings).
//!
//! Wire framing: 4-byte little-endian `u32` byte length (capped at `MAX_FRAME_BYTES`) followed by
//! UTF-8 TOML-serialized `IpcRequest` or `IpcResponse`.

use serde::{Deserialize, Serialize};

use crate::WispConfig;

/// Named Pipe endpoint hosted by `wisp.exe` for live configuration and telemetry queries.
pub const PIPE_NAME: &str = r"\\.\pipe\wisp-daemon-v1";

/// Window class of the `wisp-ui.exe` settings window (the daemon focuses it instead of starting a
/// second copy).
pub const UI_WINDOW_CLASS: &str = "WispFluentControlCenter";

/// Maximum permitted IPC message payload size (256 KiB).
pub const MAX_FRAME_BYTES: usize = 256 * 1024;

/// Summary of one physical monitor reported by `wisp.exe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorStatusInfo {
    pub index: usize,
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
}

/// On-demand runtime telemetry and configuration snapshot returned by `wisp.exe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub pid: u32,
    pub version: String,
    pub uptime_secs: u64,
    pub paused: bool,
    pub pause_reason: Option<String>,
    pub cpu_percent: f32,
    pub working_set_mb: f32,
    pub private_mb: f32,
    pub current_fps: f32,
    pub active_wallpaper_monitors: u32,
    pub monitors: Vec<MonitorStatusInfo>,
    pub taskbar_autohide: bool,
    pub volume_hook_installed: bool,
    pub config_path: String,
    pub log_path: String,
    pub config: WispConfig,
}

/// Request sent from `wisp-ui.exe` to `wisp.exe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IpcRequest {
    Ping,
    GetStatus,
    ApplyConfig { config: Box<WispConfig> },
    TogglePause,
    SetManualPaused { paused: bool },
    ReloadConfig,
    ResetDefaults,
    RestartDaemon,
}

/// Response returned from `wisp.exe` to `wisp-ui.exe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok,
    Status { status: Box<DaemonStatus> },
    Error { message: String },
}

/// Encodes a serde value into a 4-byte little-endian length-prefixed UTF-8 TOML frame.
pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let text = toml::to_string(value).map_err(|e| format!("IPC serialize error: {e}"))?;
    let bytes = text.as_bytes();
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(format!(
            "IPC payload too large ({} > {MAX_FRAME_BYTES} bytes)",
            bytes.len()
        ));
    }
    let mut out = Vec::with_capacity(4 + bytes.len());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(out)
}

/// Decodes a UTF-8 TOML payload (after stripping its 4-byte length header).
pub fn decode_payload<T: for<'de> Deserialize<'de>>(payload: &[u8]) -> Result<T, String> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(format!(
            "IPC payload exceeds max size ({} > {MAX_FRAME_BYTES})",
            payload.len()
        ));
    }
    let text = std::str::from_utf8(payload).map_err(|e| format!("IPC UTF-8 error: {e}"))?;
    toml::from_str(text).map_err(|e| format!("IPC deserialize error: {e}"))
}

#[cfg(all(windows, feature = "win32"))]
pub mod win32_pipe {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_SHARE_NONE, FlushFileBuffers, OPEN_EXISTING, ReadFile, WriteFile,
    };
    use windows::Win32::System::Pipes::WaitNamedPipeW;
    use windows::core::PCWSTR;

    use super::{
        IpcRequest, IpcResponse, MAX_FRAME_BYTES, PIPE_NAME, decode_payload, encode_frame,
    };
    use crate::win32::{OwnedHandle, wide_null};

    /// Writes `buf` completely to a Win32 pipe `HANDLE`.
    pub fn write_all(handle: HANDLE, mut buf: &[u8]) -> Result<(), String> {
        while !buf.is_empty() {
            let mut written: u32 = 0;
            // SAFETY: `handle` is a valid open pipe handle and `buf` is readable for `buf.len()`.
            unsafe { WriteFile(handle, Some(buf), Some(&raw mut written), None) }
                .map_err(|e| format!("WriteFile failed: {e}"))?;
            if written == 0 {
                return Err("WriteFile wrote 0 bytes".to_string());
            }
            buf = &buf[written as usize..];
        }
        Ok(())
    }

    /// Reads exactly `buf.len()` bytes from a Win32 pipe `HANDLE`.
    pub fn read_exact(handle: HANDLE, mut buf: &mut [u8]) -> Result<(), String> {
        while !buf.is_empty() {
            let mut read_n: u32 = 0;
            // SAFETY: `handle` is a valid open pipe handle and `buf` is writable for `buf.len()`.
            unsafe { ReadFile(handle, Some(buf), Some(&raw mut read_n), None) }
                .map_err(|e| format!("ReadFile failed: {e}"))?;
            if read_n == 0 {
                return Err("unexpected EOF on IPC pipe".to_string());
            }
            let (_, rest) = buf.split_at_mut(read_n as usize);
            buf = rest;
        }
        Ok(())
    }

    /// Reads one length-prefixed TOML message from `handle`.
    pub fn read_message<T: for<'de> serde::Deserialize<'de>>(handle: HANDLE) -> Result<T, String> {
        let mut len_buf = [0u8; 4];
        read_exact(handle, &mut len_buf)?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if len == 0 || len > MAX_FRAME_BYTES {
            return Err(format!("invalid IPC frame length: {len}"));
        }
        let mut payload = vec![0u8; len];
        read_exact(handle, &mut payload)?;
        decode_payload(&payload)
    }

    /// Writes one length-prefixed TOML message to `handle` and flushes.
    pub fn write_message<T: serde::Serialize>(handle: HANDLE, value: &T) -> Result<(), String> {
        let frame = encode_frame(value)?;
        write_all(handle, &frame)?;
        // SAFETY: Flushes buffered pipe bytes cleanly before peer reads/disconnects.
        let _ = unsafe { FlushFileBuffers(handle) };
        Ok(())
    }

    /// Connects to `\\.\pipe\wisp-daemon-v1`, sends `request`, and returns the daemon's `IpcResponse`.
    pub fn send_request(request: &IpcRequest) -> Result<IpcResponse, String> {
        let wide_name = wide_null(PIPE_NAME);
        // SAFETY: Waits briefly if all pipe instances are momentarily busy.
        let _ = unsafe { WaitNamedPipeW(PCWSTR(wide_name.as_ptr()), 1500) };

        // SAFETY: Opens client connection to the local daemon Named Pipe; closed via OwnedHandle.
        let raw = unsafe {
            CreateFileW(
                PCWSTR(wide_name.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .map_err(|e| format!("daemon IPC unavailable ({e})"))?;

        let handle = OwnedHandle::new(raw)
            .ok_or_else(|| "CreateFileW returned invalid pipe handle".to_string())?;
        write_message(handle.raw(), request)?;
        read_message(handle.raw())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_request_and_response_frame_round_trip() {
        let req = IpcRequest::ApplyConfig {
            config: Box::new(WispConfig::default()),
        };
        let frame = encode_frame(&req).unwrap();
        let len = u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize;
        assert_eq!(len, frame.len() - 4);
        let decoded: IpcRequest = decode_payload(&frame[4..]).unwrap();
        assert_eq!(decoded, req);

        let resp = IpcResponse::Status {
            status: Box::new(DaemonStatus {
                pid: 4242,
                version: "0.1.0".to_string(),
                uptime_secs: 120,
                paused: true,
                pause_reason: Some("borderless fullscreen (game.exe)".to_string()),
                cpu_percent: 0.45,
                working_set_mb: 28.5,
                private_mb: 112.0,
                current_fps: 60.0,
                active_wallpaper_monitors: 1,
                monitors: vec![MonitorStatusInfo {
                    index: 0,
                    name: r"\\.\DISPLAY1".to_string(),
                    width: 1920,
                    height: 1080,
                    is_primary: true,
                }],
                taskbar_autohide: true,
                volume_hook_installed: false,
                config_path: r"C:\Users\test\AppData\Roaming\wisp\wisp.toml".to_string(),
                log_path: r"C:\Users\test\AppData\Local\wisp\wisp.log".to_string(),
                config: WispConfig::default(),
            }),
        };
        let rframe = encode_frame(&resp).unwrap();
        let rdecoded: IpcResponse = decode_payload(&rframe[4..]).unwrap();
        assert_eq!(rdecoded, resp);
    }

    #[test]
    fn rejects_oversized_ipc_payload() {
        let huge = vec![b'a'; MAX_FRAME_BYTES + 1];
        assert!(decode_payload::<IpcRequest>(&huge).is_err());
    }
}

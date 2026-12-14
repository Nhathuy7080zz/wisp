use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::PCWSTR;
use wisp_core::win32::{OwnedHandle, wide_null};

const MUTEX_NAME: &str = "Local\\WispDesktopDaemon_SingleInstance_v1";

/// Ensures only one `wisp.exe` daemon runs per Windows user session.
pub struct SingleInstanceGuard {
    _handle: OwnedHandle,
}

impl SingleInstanceGuard {
    pub fn acquire(name_override: Option<&str>) -> Result<Self> {
        let wide = wide_null(name_override.unwrap_or(MUTEX_NAME));
        // SAFETY: `wide` is a NUL-terminated UTF-16 string; CreateMutexW returns an owned kernel handle.
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }
            .context("CreateMutexW failed")?;

        // SAFETY: GetLastError reads the calling thread's error state immediately after CreateMutexW.
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let owned = OwnedHandle::new(handle).context("CreateMutexW returned invalid handle")?;

        if already_exists {
            bail!("another instance of wisp is already running in this session");
        }

        Ok(Self { _handle: owned })
    }
}

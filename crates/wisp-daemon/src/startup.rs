use std::path::Path;

use tracing::{debug, warn};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegSetValueExW,
};
use windows::core::PCWSTR;
use wisp_core::win32::wide_null;

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "Wisp";

struct OwnedHkey(HKEY);

impl Drop for OwnedHkey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes registry handle opened via RegOpenKeyExW.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

/// Synchronizes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Wisp` cleanly (never touches HKLM).
pub fn sync_start_with_windows(enabled: bool, config_path: &Path) {
    let subkey = wide_null(RUN_SUBKEY);
    let value_name = wide_null(RUN_VALUE_NAME);
    let mut raw_key = HKEY::default();

    // SAFETY: Opens current user's Run key with KEY_SET_VALUE permission only.
    let open_res = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_SET_VALUE,
            &raw mut raw_key,
        )
    };
    if open_res.is_err() {
        warn!("could not open HKCU Run registry key: {open_res:?}");
        return;
    }
    let key = OwnedHkey(raw_key);

    if enabled {
        let Ok(exe_path) = std::env::current_exe() else {
            return;
        };
        let cmd = format!(
            "\"{}\" --config \"{}\"",
            exe_path.display(),
            config_path.display()
        );
        let wide_cmd = wide_null(&cmd);
        let byte_len = wide_cmd.len() * std::mem::size_of::<u16>();
        // SAFETY: `wide_cmd` is NUL-terminated UTF-16 matching `REG_SZ` and `byte_len`.
        let bytes = unsafe { std::slice::from_raw_parts(wide_cmd.as_ptr().cast::<u8>(), byte_len) };
        let res = unsafe {
            RegSetValueExW(
                key.0,
                PCWSTR(value_name.as_ptr()),
                Some(0),
                REG_SZ,
                Some(bytes),
            )
        };
        if res.is_err() {
            warn!("RegSetValueExW(Run\\Wisp) failed: {res:?}");
        } else {
            debug!(cmd, "enabled Start with Windows in HKCU Run");
        }
    } else {
        // SAFETY: Removes `Wisp` value from HKCU Run if present (ERROR_FILE_NOT_FOUND is benign).
        let _ = unsafe { RegDeleteValueW(key.0, PCWSTR(value_name.as_ptr())) };
        debug!("ensured Start with Windows is disabled in HKCU Run");
    }
}

use tracing::{debug, warn};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_VALUE_TYPE, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_ALWAYSONTOP, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, HWND_BROADCAST, SW_HIDE, SW_SHOW, SendNotifyMessageW, ShowWindow,
    WM_SETTINGCHANGE,
};
use windows::core::PCWSTR;
use wisp_core::win32::wide_null;

use crate::journal::RegistrySnapshot;

const EXPLORER_ADVANCED_KEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced";

/// RAII wrapper for an open Win32 registry `HKEY`.
struct OwnedHkey(HKEY);

impl Drop for OwnedHkey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes an HKEY opened by RegOpenKeyExW exactly once on Drop.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

fn open_explorer_advanced(
    access: windows::Win32::System::Registry::REG_SAM_FLAGS,
) -> Option<OwnedHkey> {
    let subkey = wide_null(EXPLORER_ADVANCED_KEY);
    let mut hkey = HKEY::default();
    // SAFETY: Opens HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced.
    let err = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            access,
            &raw mut hkey,
        )
    };
    if err.is_ok() && !hkey.is_invalid() {
        Some(OwnedHkey(hkey))
    } else {
        None
    }
}

/// Reads the current taskbar `AppBar` state (`ABS_AUTOHIDE | ABS_ALWAYSONTOP`).
#[must_use]
pub fn get_appbar_state() -> u32 {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    // SAFETY: `abd.cbSize` matches `sizeof(APPBARDATA)`.
    unsafe { SHAppBarMessage(ABM_GETSTATE, &raw mut abd) as u32 }
}

/// Sets the taskbar `AppBar` `ABS_AUTOHIDE` bit while preserving `ABS_ALWAYSONTOP` (and any base flags).
pub fn set_appbar_autohide(autohide: bool, base_state: u32) {
    let preserved = base_state & !ABS_AUTOHIDE;
    let next_state = if autohide {
        preserved | ABS_AUTOHIDE
    } else {
        preserved | ABS_ALWAYSONTOP
    };
    set_appbar_raw_state(next_state);
}

/// Directly restores a previously captured `AppBar` state bitmask.
pub fn set_appbar_raw_state(raw_state: u32) {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        lParam: LPARAM(raw_state as isize),
        ..Default::default()
    };
    // SAFETY: Documented Shell AppBar API (`ABM_SETSTATE`) — zero explorer memory tampering.
    let _ = unsafe { SHAppBarMessage(ABM_SETSTATE, &raw mut abd) };
    debug!(raw_state, "applied SHAppBarMessage(ABM_SETSTATE)");
}

/// Shows or hides BOTH the primary `Shell_TrayWnd` and all secondary `Shell_SecondaryTrayWnd` bars.
pub fn set_all_taskbars_visible(visible: bool) {
    let cmd = if visible { SW_SHOW } else { SW_HIDE };

    let primary_cls = wide_null("Shell_TrayWnd");
    // SAFETY: Queries primary taskbar HWND.
    if let Ok(primary) = unsafe { FindWindowW(PCWSTR(primary_cls.as_ptr()), PCWSTR::null()) }
        && !primary.0.is_null()
    {
        // SAFETY: ShowWindow on top-level taskbar window is a safe standard Win32 call.
        let _ = unsafe { ShowWindow(primary, cmd) };
    }

    let secondary_cls = wide_null("Shell_SecondaryTrayWnd");
    let mut prev: Option<HWND> = None;
    loop {
        // SAFETY: Iterates sibling `Shell_SecondaryTrayWnd` handles.
        let found =
            unsafe { FindWindowExW(None, prev, PCWSTR(secondary_cls.as_ptr()), PCWSTR::null()) };
        match found {
            Ok(hwnd) if !hwnd.0.is_null() => {
                // SAFETY: Safe ShowWindow toggle on secondary taskbar.
                let _ = unsafe { ShowWindow(hwnd, cmd) };
                prev = Some(hwnd);
            }
            _ => break,
        }
    }
    debug!(visible, "updated taskbar visibility across all monitors");
}

/// Reads an HKCU `Explorer\Advanced` `REG_DWORD` value as a `RegistrySnapshot`.
#[must_use]
pub fn read_explorer_advanced_dword(value_name: &str) -> RegistrySnapshot {
    let Some(key) = open_explorer_advanced(KEY_READ) else {
        return RegistrySnapshot::Missing;
    };
    let name = wide_null(value_name);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;

    // SAFETY: `data` is a 4-byte aligned u32 buffer with exact size `size`.
    let res = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            Some(&raw mut value_type),
            Some((&raw mut data).cast()),
            Some(&raw mut size),
        )
    };

    if res.is_ok() && value_type == REG_DWORD {
        RegistrySnapshot::Dword(data)
    } else {
        RegistrySnapshot::Missing
    }
}

/// Writes an HKCU `Explorer\Advanced` `REG_DWORD` value.
pub fn write_explorer_advanced_dword(value_name: &str, value: u32) -> bool {
    let Some(key) = open_explorer_advanced(KEY_SET_VALUE) else {
        warn!(
            value_name,
            "failed to open HKCU Explorer\\Advanced for writing"
        );
        return false;
    };
    let name = wide_null(value_name);
    let bytes = value.to_le_bytes();
    // SAFETY: `bytes` is a 4-byte slice matching REG_DWORD.
    let ok = unsafe {
        RegSetValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            Some(0),
            REG_DWORD,
            Some(&bytes),
        )
    }
    .is_ok();
    debug!(value_name, value, ok, "wrote HKCU Explorer\\Advanced DWORD");
    ok
}

/// Restores a previously snapshotted HKCU `Explorer\Advanced` value (deleting if it did not exist).
pub fn restore_explorer_advanced_dword(value_name: &str, snapshot: RegistrySnapshot) {
    match snapshot {
        RegistrySnapshot::Dword(val) => {
            let _ = write_explorer_advanced_dword(value_name, val);
        }
        RegistrySnapshot::Missing => {
            if let Some(key) = open_explorer_advanced(KEY_SET_VALUE) {
                let name = wide_null(value_name);
                // SAFETY: Deletes only a value that did not exist before `wisp` created it.
                let _ = unsafe { RegDeleteValueW(key.0, PCWSTR(name.as_ptr())) };
            }
        }
    }
}

/// Broadcasts `WM_SETTINGCHANGE("TraySettings")` asynchronously so `explorer.exe` applies
/// taskbar alignment / clock-seconds changes live without restarting.
pub fn broadcast_tray_settings_changed() {
    let param = wide_null("TraySettings");
    // SAFETY: SendNotifyMessageW broadcasts without risking deadlocks on hung windows.
    let _ = unsafe {
        SendNotifyMessageW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(param.as_ptr() as isize),
        )
    };
}

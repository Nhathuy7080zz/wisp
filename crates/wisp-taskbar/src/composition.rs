use std::ffi::c_void;
use std::sync::OnceLock;

use tracing::debug;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE, DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{
    SendNotifyMessageW, WM_DWMCOMPOSITIONCHANGED, WM_THEMECHANGED,
};
use windows::core::{BOOL, PCSTR, PCWSTR};
use wisp_core::win32::wide_null;

use crate::resolver::{AccentPolicyKind, ResolvedAccent};

const WCA_ACCENT_POLICY: u32 = 19;

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

fn resolve_swca() -> Option<SetWindowCompositionAttributeFn> {
    static FN_PTR: OnceLock<Option<SetWindowCompositionAttributeFn>> = OnceLock::new();
    *FN_PTR.get_or_init(|| {
        let user32 = wide_null("user32.dll");
        // SAFETY: user32.dll is always loaded in GUI processes; GetProcAddress looks up the exported symbol.
        let module = unsafe { GetModuleHandleW(PCWSTR(user32.as_ptr())) }.ok()?;
        let proc = unsafe {
            GetProcAddress(
                module,
                PCSTR(c"SetWindowCompositionAttribute".as_ptr().cast()),
            )
        }?;
        // SAFETY: `SetWindowCompositionAttribute` in user32.dll matches the documented ABI signature.
        let func: SetWindowCompositionAttributeFn = unsafe { std::mem::transmute(proc) };
        Some(func)
    })
}

/// Applies the resolved accent policy and optional DWM border hiding to a taskbar `HWND`.
/// Note: Stays 100% out-of-process (no `explorer.exe` injection). On Windows 11 24H2+, XAML
/// taskbar surfaces may partially overlay the Win32 frame when explorer repaints; the event
/// engine re-applies reactively without touching explorer's address space.
#[must_use]
pub fn apply_accent(hwnd: HWND, accent: ResolvedAccent) -> bool {
    let Some(swca) = resolve_swca() else {
        return false;
    };

    let mut policy = AccentPolicy {
        accent_state: accent.accent_state as u32,
        accent_flags: accent.accent_flags,
        gradient_color: accent.gradient_color_abgr,
        animation_id: 0,
    };

    let mut data = WindowCompositionAttribData {
        attrib: WCA_ACCENT_POLICY,
        pv_data: (&raw mut policy).cast(),
        cb_data: std::mem::size_of::<AccentPolicy>(),
    };

    // SAFETY: `data` points to a valid `AccentPolicy` of exact size for the duration of the call.
    let ok = unsafe { swca(hwnd, &raw mut data) }.as_bool();

    let border_color = if accent.hide_border {
        DWMWA_COLOR_NONE
    } else {
        DWMWA_COLOR_DEFAULT
    };
    // SAFETY: `border_color` is a 4-byte u32 matching `DWMWA_BORDER_COLOR`.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const border_color).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };

    ok
}

/// Restores a taskbar `HWND` to stock Windows appearance cleanly on exit or disable.
pub fn restore_taskbar(hwnd: HWND) {
    let _ = apply_accent(
        hwnd,
        ResolvedAccent {
            accent_state: AccentPolicyKind::Disabled,
            accent_flags: 0,
            gradient_color_abgr: 0,
            hide_border: false,
        },
    );

    // Notify shell/DWM to repaint stock taskbar backdrop cleanly without blocking.
    // SAFETY: SendNotifyMessageW posts asynchronously for cross-process windows so it cannot deadlock.
    unsafe {
        let _ = SendNotifyMessageW(hwnd, WM_THEMECHANGED, WPARAM(0), LPARAM(0));
        let _ = SendNotifyMessageW(hwnd, WM_DWMCOMPOSITIONCHANGED, WPARAM(0), LPARAM(0));
    }
    debug!(hwnd = ?hwnd.0, "restored taskbar appearance to stock state");
}

use crate::config::UiLanguage;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RPC_E_CHANGED_MODE};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::Com::{COINIT, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, UnhookWinEvent};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DestroyMenu, DestroyWindow, HHOOK, HICON, HMENU, UnhookWindowsHookEx,
};

/// Primary language id of `LANG_VIETNAMESE` (`winnt.h`).
const LANG_VIETNAMESE: u16 = 0x2A;

/// Enables `PerMonitorV2` DPI awareness for the calling process.
/// Must be invoked at the very start of `main()` before creating any window or querying `GetWindowRect`
/// so Win32 window rects match physical `MSLLHOOKSTRUCT.pt` screen coordinates at all DPI scales.
#[must_use]
pub fn enable_per_monitor_dpi_awareness() -> bool {
    // SAFETY: Process-wide DPI awareness context setting; safe to call once at process startup.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.is_ok()
}

/// The Windows display language as a UI language: Vietnamese when Windows itself is displayed in
/// Vietnamese, English for anything else. This is the language chosen under Settings > Time &
/// language > Windows display language, not the first entry of the preferred-languages list.
#[must_use]
pub fn system_ui_language() -> UiLanguage {
    // SAFETY: No arguments; returns the LANGID of the user's display language.
    let langid = unsafe { GetUserDefaultUILanguage() };
    if langid & 0x3FF == LANG_VIETNAMESE {
        UiLanguage::Vi
    } else {
        UiLanguage::En
    }
}

/// Encodes a Rust `&str` into a NUL-terminated UTF-16 buffer for Win32 `W` APIs.
#[must_use]
pub fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// RAII guard for COM initialization on the current thread.
/// Calls `CoUninitialize` on `Drop` only when `CoInitializeEx` succeeded (`S_OK` or `S_FALSE`).
pub struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub fn init(coinit: COINIT) -> windows::core::Result<Self> {
        // SAFETY: CoInitializeEx initializes the COM apartment for the calling thread.
        let hr = unsafe { CoInitializeEx(None, coinit) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            // Apartment already initialized with a different concurrency model; do not call CoUninitialize.
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(windows::core::Error::from_hresult(hr))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Matches a successful CoInitializeEx call on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// RAII wrapper for a Win32 kernel `HANDLE`.
pub struct OwnedHandle(HANDLE);

// SAFETY: Win32 kernel handles (events, timers, mutexes, process/file handles) are
// process-wide opaque table indices safe to send and share across threads; CloseHandle
// runs exactly once on Drop.
unsafe impl Send for OwnedHandle {}
// SAFETY: Shared references only pass the opaque kernel handle value to thread-safe Win32 APIs.
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    /// Takes ownership of a valid, non-null Win32 `HANDLE`.
    #[must_use]
    pub fn new(handle: HANDLE) -> Option<Self> {
        if handle.is_invalid() {
            None
        } else {
            Some(Self(handle))
        }
    }

    #[must_use]
    pub const fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is an owned, valid kernel handle closed exactly once on Drop.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// RAII wrapper for a Win32 `HWND` owned by the current thread.
pub struct OwnedHwnd(HWND);

impl OwnedHwnd {
    #[must_use]
    pub fn new(hwnd: HWND) -> Option<Self> {
        if hwnd.0.is_null() {
            None
        } else {
            Some(Self(hwnd))
        }
    }

    #[must_use]
    pub const fn raw(&self) -> HWND {
        self.0
    }
}

impl Drop for OwnedHwnd {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `self.0` is an owned window handle; DestroyWindow is safe if still valid.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }
}

/// RAII wrapper for a Win32 `HMENU`.
pub struct OwnedHmenu(HMENU);

impl OwnedHmenu {
    #[must_use]
    pub fn new(hmenu: HMENU) -> Option<Self> {
        if hmenu.0.is_null() {
            None
        } else {
            Some(Self(hmenu))
        }
    }

    #[must_use]
    pub const fn raw(&self) -> HMENU {
        self.0
    }
}

impl Drop for OwnedHmenu {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `self.0` is an owned menu handle destroyed once on Drop.
            let _ = unsafe { DestroyMenu(self.0) };
        }
    }
}

/// RAII wrapper for a Win32 `HICON`.
pub struct OwnedHicon(HICON);

impl OwnedHicon {
    #[must_use]
    pub fn new(hicon: HICON) -> Option<Self> {
        if hicon.0.is_null() {
            None
        } else {
            Some(Self(hicon))
        }
    }

    #[must_use]
    pub const fn raw(&self) -> HICON {
        self.0
    }
}

impl Drop for OwnedHicon {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `self.0` is an owned icon handle destroyed once on Drop.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }
}

/// RAII wrapper for a Win32 `HWINEVENTHOOK`. Must be dropped on the installing thread.
pub struct WinEventHookGuard(HWINEVENTHOOK);

impl WinEventHookGuard {
    #[must_use]
    pub fn new(hook: HWINEVENTHOOK) -> Option<Self> {
        if hook.0.is_null() {
            None
        } else {
            Some(Self(hook))
        }
    }

    #[must_use]
    pub const fn raw(&self) -> HWINEVENTHOOK {
        self.0
    }
}

impl Drop for WinEventHookGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: UnhookWinEvent unregisters the owned hook handle on Drop.
            let _ = unsafe { UnhookWinEvent(self.0) };
        }
    }
}

/// RAII wrapper for a Win32 `HHOOK` (`WH_MOUSE_LL`, etc.). Must be dropped on the installing thread.
pub struct WindowsHookGuard(HHOOK);

impl WindowsHookGuard {
    #[must_use]
    pub fn new(hook: HHOOK) -> Option<Self> {
        if hook.0.is_null() {
            None
        } else {
            Some(Self(hook))
        }
    }

    #[must_use]
    pub const fn raw(&self) -> HHOOK {
        self.0
    }
}

impl Drop for WindowsHookGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: UnhookWindowsHookEx unregisters the owned hook handle on Drop.
            let _ = unsafe { UnhookWindowsHookEx(self.0) };
        }
    }
}

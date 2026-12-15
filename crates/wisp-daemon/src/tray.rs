use anyhow::{Context, Result};
use tracing::{debug, warn};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, GetCursorPos, HICON, HMENU, IMAGE_ICON, LR_DEFAULTCOLOR,
    LoadImageW, MENU_ITEM_FLAGS, MF_GRAYED, MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXSMICON,
    SetForegroundWindow, SetMenuDefaultItem, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON,
    TrackPopupMenuEx, WM_NULL,
};
use windows::core::PCWSTR;
use wisp_core::win32::{OwnedHicon, OwnedHmenu, wide_null};
use wisp_core::{PauseReason, PauseState, UiLanguage};

pub const TRAY_ICON_ID: u32 = 1;
pub const CMD_TOGGLE_PAUSE: usize = 1001;
pub const CMD_RELOAD_CONFIG: usize = 1002;
pub const CMD_OPEN_SETTINGS: usize = 1003;
pub const CMD_EXIT: usize = 1004;

/// Icon resource ids embedded by `build.rs`.
const IDI_TRAY_RUNNING: u16 = 2;
const IDI_TRAY_PAUSED: u16 = 3;

/// RAII System Tray icon registered via `Shell_NotifyIconW`.
/// Automatically removes itself from the notification area on `Drop`.
pub struct TrayIcon {
    hwnd: HWND,
    callback_msg: u32,
    running_icon: OwnedHicon,
    paused_icon: OwnedHicon,
    added: bool,
}

impl TrayIcon {
    pub fn new(
        hwnd: HWND,
        callback_msg: u32,
        lang: UiLanguage,
        state: &PauseState,
    ) -> Result<Self> {
        let mut tray = Self {
            hwnd,
            callback_msg,
            running_icon: load_tray_icon(IDI_TRAY_RUNNING)?,
            paused_icon: load_tray_icon(IDI_TRAY_PAUSED)?,
            added: false,
        };
        tray.add(lang, state);
        Ok(tray)
    }

    /// Registers (or re-registers after `TaskbarCreated`) the icon in the notification area.
    pub fn add(&mut self, lang: UiLanguage, state: &PauseState) {
        let nid = self.build_nid(lang, state);
        // SAFETY: `nid` is a properly sized and initialized NOTIFYICONDATAW struct.
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &raw const nid) }.as_bool();
        if ok {
            self.added = true;
            debug!("system tray icon added");
        } else {
            warn!("Shell_NotifyIconW(NIM_ADD) returned false (shell may still be restarting)");
        }
    }

    /// Shows the live pause state: dimmed icon while paused, tooltip with the reason.
    pub fn refresh(&self, lang: UiLanguage, state: &PauseState) {
        if !self.added {
            return;
        }
        let nid = self.build_nid(lang, state);
        // SAFETY: `nid` is valid and `self.hwnd` owns the registered tray icon.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const nid) };
    }

    fn build_nid(&self, lang: UiLanguage, state: &PauseState) -> NOTIFYICONDATAW {
        let icon = if state.is_paused() {
            &self.paused_icon
        } else {
            &self.running_icon
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: self.callback_msg,
            hIcon: icon.raw(),
            ..Default::default()
        };

        let utf16: Vec<u16> = tooltip(lang, state).encode_utf16().collect();
        let copy_len = utf16.len().min(nid.szTip.len().saturating_sub(1));
        nid.szTip[..copy_len].copy_from_slice(&utf16[..copy_len]);
        nid.szTip[copy_len] = 0;
        nid
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_ICON_ID,
                ..Default::default()
            };
            // SAFETY: Removes our registered icon from the Windows notification area.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &raw const nid) };
            self.added = false;
        }
    }
}

/// Displays the tray context menu at the cursor. A free function on purpose: the menu runs a
/// modal loop that dispatches other messages, so callers must not hold controller state borrows.
pub fn show_context_menu(hwnd: HWND, lang: UiLanguage, state: &PauseState) -> Result<()> {
    let text = TrayText::get(lang);
    // SAFETY: CreatePopupMenu allocates an HMENU owned by `OwnedHmenu`.
    let raw_menu = unsafe { CreatePopupMenu() }.context("CreatePopupMenu failed")?;
    let menu = OwnedHmenu::new(raw_menu).context("CreatePopupMenu returned null")?;

    let pause_label = if state.is_paused() {
        text.resume
    } else {
        text.pause
    };
    append_item(menu.raw(), MF_STRING | MF_GRAYED, 0, &tooltip(lang, state));
    append_separator(menu.raw());
    append_item(menu.raw(), MF_STRING, CMD_TOGGLE_PAUSE, pause_label);
    append_item(menu.raw(), MF_STRING, CMD_OPEN_SETTINGS, text.settings);
    append_item(menu.raw(), MF_STRING, CMD_RELOAD_CONFIG, text.reload);
    append_separator(menu.raw());
    append_item(menu.raw(), MF_STRING, CMD_EXIT, text.exit);
    // Bold "Settings": it is what a double-click does.
    // SAFETY: `menu` is a valid popup menu that contains CMD_OPEN_SETTINGS.
    let _ = unsafe { SetMenuDefaultItem(menu.raw(), CMD_OPEN_SETTINGS as u32, 0) };

    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid mutable pointer to POINT.
    let _ = unsafe { GetCursorPos(&raw mut pt) };

    // SAFETY: Required by Win32 Shell_NotifyIcon docs so clicking outside dismisses the menu.
    let _ = unsafe { SetForegroundWindow(hwnd) };
    // SAFETY: `menu` and `hwnd` are valid; the call returns after the menu closes.
    let _ = unsafe {
        TrackPopupMenuEx(
            menu.raw(),
            (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        )
    };
    // SAFETY: Posts WM_NULL per TrackPopupMenuEx docs to ensure clean menu dismissal.
    let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
    Ok(())
}

/// Splits tray left clicks into a single click (toggle pause) and a double click (open
/// settings). The single click only fires once the double-click time has passed without a
/// second click, so a double click never pauses the wallpaper first.
///
/// The shell sends `DOWN, UP` for one click and `DOWN, UP, DBLCLK, UP` for a double click.
#[derive(Debug, Default)]
pub struct TrayClickTracker {
    single_pending: bool,
    swallow_next_up: bool,
}

impl TrayClickTracker {
    pub const fn on_button_down(&mut self) {
        self.swallow_next_up = false;
    }

    /// Returns `true` when the caller should (re)arm the single-click timer.
    pub const fn on_button_up(&mut self) -> bool {
        if self.swallow_next_up {
            self.swallow_next_up = false;
            return false;
        }
        self.single_pending = true;
        true
    }

    /// The caller kills the single-click timer and opens the settings window.
    pub const fn on_double_click(&mut self) {
        self.single_pending = false;
        self.swallow_next_up = true;
    }

    /// Returns `true` when the single click should now toggle pause.
    pub const fn on_timer(&mut self) -> bool {
        let fire = self.single_pending;
        self.single_pending = false;
        fire
    }
}

struct TrayText {
    running: &'static str,
    paused: &'static str,
    pause: &'static str,
    resume: &'static str,
    settings: &'static str,
    reload: &'static str,
    exit: &'static str,
}

impl TrayText {
    const fn get(lang: UiLanguage) -> &'static Self {
        match lang {
            UiLanguage::Vi => &Self {
                running: "Đang chạy",
                paused: "Tạm dừng",
                pause: "Tạm dừng",
                resume: "Tiếp tục",
                settings: "Cài đặt…",
                reload: "Tải lại cấu hình",
                exit: "Thoát",
            },
            UiLanguage::En => &Self {
                running: "Running",
                paused: "Paused",
                pause: "Pause",
                resume: "Resume",
                settings: "Settings…",
                reload: "Reload config",
                exit: "Exit",
            },
        }
    }
}

/// Tooltip and menu header, e.g. `wisp — Tạm dừng (cửa sổ phóng to: game.exe)`.
pub fn tooltip(lang: UiLanguage, state: &PauseState) -> String {
    let text = TrayText::get(lang);
    match state {
        PauseState::Running => format!("wisp — {}", text.running),
        PauseState::Paused(reason) => {
            format!("wisp — {} ({})", text.paused, pause_reason(lang, reason))
        }
    }
}

fn pause_reason(lang: UiLanguage, reason: &PauseReason) -> String {
    match lang {
        UiLanguage::En => reason.to_string(),
        UiLanguage::Vi => match reason {
            PauseReason::Manual => "thủ công".to_string(),
            PauseReason::LockScreen => "đã khóa máy".to_string(),
            PauseReason::DisplayOff => "màn hình tắt".to_string(),
            PauseReason::FullscreenExclusive => "ứng dụng toàn màn hình".to_string(),
            PauseReason::BorderlessFullscreen { process_name } => {
                format!("toàn màn hình: {process_name}")
            }
            PauseReason::MaximizedWindow { process_name } => {
                format!("cửa sổ phóng to: {process_name}")
            }
            PauseReason::WindowsCoverScreen => "cửa sổ phủ kín màn hình".to_string(),
            PauseReason::ProcessRule { process_name } => format!("quy tắc: {process_name}"),
            PauseReason::BatterySaver => "tiết kiệm pin".to_string(),
        },
    }
}

/// Loads an embedded tray icon at the small-icon size for the system DPI.
fn load_tray_icon(resource_id: u16) -> Result<OwnedHicon> {
    // SAFETY: `None` returns this executable's module, which carries the icon resources.
    let module = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW failed")?;
    // SAFETY: Neither call has preconditions; they read the system DPI and metric.
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) };
    // SAFETY: An integer resource id is passed as MAKEINTRESOURCE (id in the pointer's low word).
    // The returned icon is not LR_SHARED, so `OwnedHicon` destroys it.
    let handle = unsafe {
        LoadImageW(
            Some(module.into()),
            PCWSTR(usize::from(resource_id) as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    }
    .with_context(|| format!("LoadImageW(icon {resource_id}) failed"))?;
    OwnedHicon::new(HICON(handle.0)).context("LoadImageW returned a null icon")
}

fn append_item(menu: HMENU, flags: MENU_ITEM_FLAGS, id: usize, label: &str) {
    let wide = wide_null(label);
    // SAFETY: `menu` is valid and `wide` is a NUL-terminated UTF-16 string.
    let _ = unsafe { AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr())) };
}

fn append_separator(menu: HMENU) {
    // SAFETY: `menu` is valid; separator items ignore the text parameter.
    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_click_fires_only_after_the_timer() {
        let mut clicks = TrayClickTracker::default();
        clicks.on_button_down();
        assert!(clicks.on_button_up(), "arms the single-click timer");
        assert!(clicks.on_timer(), "timer expiry toggles pause");
        assert!(!clicks.on_timer(), "fires once");
    }

    #[test]
    fn double_click_never_toggles_pause() {
        let mut clicks = TrayClickTracker::default();
        clicks.on_button_down();
        assert!(clicks.on_button_up());
        clicks.on_double_click();
        assert!(!clicks.on_button_up(), "the up after DBLCLK is swallowed");
        assert!(!clicks.on_timer(), "a stale timer tick does nothing");

        clicks.on_button_down();
        assert!(clicks.on_button_up(), "the next click works normally");
    }

    #[test]
    fn tooltip_follows_language_and_reason() {
        let paused = PauseState::Paused(PauseReason::MaximizedWindow {
            process_name: "game.exe".to_string(),
        });
        assert_eq!(
            tooltip(UiLanguage::Vi, &paused),
            "wisp — Tạm dừng (cửa sổ phóng to: game.exe)"
        );
        assert_eq!(
            tooltip(UiLanguage::En, &PauseState::Running),
            "wisp — Running"
        );
    }
}

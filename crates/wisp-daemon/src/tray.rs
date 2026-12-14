use anyhow::{Context, Result};
use tracing::{debug, warn};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, GetDC, ReleaseDC,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, GetCursorPos, ICONINFO, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, PostMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_NULL,
};
use windows::core::PCWSTR;
use wisp_core::PauseState;
use wisp_core::win32::{OwnedHicon, OwnedHmenu, wide_null};

pub const TRAY_ICON_ID: u32 = 1;
pub const CMD_TOGGLE_PAUSE: usize = 1001;
pub const CMD_RELOAD_CONFIG: usize = 1002;
pub const CMD_OPEN_SETTINGS: usize = 1003;
pub const CMD_EXIT: usize = 1004;

/// RAII System Tray icon registered via `Shell_NotifyIconW`.
/// Automatically removes itself from the notification area on `Drop`.
pub struct TrayIcon {
    hwnd: HWND,
    callback_msg: u32,
    icon: OwnedHicon,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, callback_msg: u32, tooltip: &str) -> Result<Self> {
        let icon = create_wisp_icon().context("failed to create wisp tray icon")?;
        let mut tray = Self {
            hwnd,
            callback_msg,
            icon,
            added: false,
        };
        tray.add(tooltip);
        Ok(tray)
    }

    /// Registers (or re-registers after `TaskbarCreated`) the icon in the notification area.
    pub fn add(&mut self, tooltip: &str) {
        let nid = self.build_nid(tooltip);
        // SAFETY: `nid` is a properly sized and initialized NOTIFYICONDATAW struct.
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &raw const nid) }.as_bool();
        if ok {
            self.added = true;
            debug!("system tray icon added");
        } else {
            warn!("Shell_NotifyIconW(NIM_ADD) returned false (shell may still be restarting)");
        }
    }

    /// Updates the tray hover tooltip to reflect the live pause/running state.
    pub fn update_tooltip(&self, tooltip: &str) {
        if !self.added {
            return;
        }
        let nid = self.build_nid(tooltip);
        // SAFETY: `nid` is valid and `self.hwnd` owns the registered tray icon.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const nid) };
    }

    /// Displays the context menu at the current cursor position.
    pub fn show_context_menu(&self, pause_state: &PauseState) -> Result<()> {
        // SAFETY: CreatePopupMenu allocates an HMENU owned by `OwnedHmenu`.
        let raw_menu = unsafe { CreatePopupMenu() }.context("CreatePopupMenu failed")?;
        let menu = OwnedHmenu::new(raw_menu).context("CreatePopupMenu returned null")?;

        let status_label = match pause_state {
            PauseState::Running => "wisp — Running".to_string(),
            PauseState::Paused(reason) => format!("wisp — Paused ({reason})"),
        };
        let pause_label = if pause_state.is_paused() {
            "Resume"
        } else {
            "Pause"
        };

        append_item(menu.raw(), MF_STRING | MF_GRAYED, 0, &status_label);
        append_separator(menu.raw());
        append_item(menu.raw(), MF_STRING, CMD_TOGGLE_PAUSE, pause_label);
        append_item(menu.raw(), MF_STRING, CMD_RELOAD_CONFIG, "Reload Config");
        append_item(menu.raw(), MF_STRING, CMD_OPEN_SETTINGS, "Settings...");
        append_separator(menu.raw());
        append_item(menu.raw(), MF_STRING, CMD_EXIT, "Exit");

        let mut pt = POINT::default();
        // SAFETY: `pt` is a valid mutable pointer to POINT.
        let _ = unsafe { GetCursorPos(&raw mut pt) };

        // SAFETY: Required by Win32 Shell_NotifyIcon docs so clicking outside dismisses the menu.
        let _ = unsafe { SetForegroundWindow(self.hwnd) };
        let _ = unsafe {
            TrackPopupMenuEx(
                menu.raw(),
                (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            )
        };
        // SAFETY: Posts WM_NULL per TrackPopupMenuEx docs to ensure clean menu dismissal.
        let _ = unsafe { PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
        Ok(())
    }

    fn build_nid(&self, tooltip: &str) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: self.callback_msg,
            hIcon: self.icon.raw(),
            ..Default::default()
        };

        let utf16: Vec<u16> = tooltip.encode_utf16().collect();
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

fn append_item(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
    id: usize,
    label: &str,
) {
    let wide = wide_null(label);
    // SAFETY: `menu` is valid and `wide` is a NUL-terminated UTF-16 string.
    let _ = unsafe { AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr())) };
}

fn append_separator(menu: windows::Win32::UI::WindowsAndMessaging::HMENU) {
    // SAFETY: `menu` is valid; separator items ignore the text parameter.
    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
}

/// Procedurally creates a crisp 16x16 cyan-glow wisp orb icon in memory (zero external `.ico` file required).
fn create_wisp_icon() -> Result<OwnedHicon> {
    const SIZE: i32 = 16;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    // SAFETY: GetDC(None) retrieves the screen DC, always paired with ReleaseDC.
    let hdc = unsafe { GetDC(None) };
    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: CreateDIBSection allocates a 16x16 32bpp BGRA DIB and writes its pixel pointer to `bits_ptr`.
    let color_bmp = unsafe {
        CreateDIBSection(
            Some(hdc),
            &raw const bmi,
            DIB_RGB_COLORS,
            &raw mut bits_ptr,
            None,
            0,
        )
    }
    .context("CreateDIBSection failed")?;
    // SAFETY: Matches GetDC(None) above.
    unsafe { ReleaseDC(None, hdc) };

    if !bits_ptr.is_null() {
        // SAFETY: `bits_ptr` points to SIZE * SIZE u32 BGRA pixels allocated by CreateDIBSection.
        let pixels = unsafe {
            std::slice::from_raw_parts_mut(bits_ptr.cast::<u32>(), (SIZE * SIZE) as usize)
        };
        let center = (SIZE as f32 - 1.0) / 2.0;
        let radius = 6.5_f32;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let dx = x as f32 - center;
                let dy = y as f32 - center;
                let dist = (dx * dx + dy * dy).sqrt();
                let pixel = if dist <= radius {
                    let falloff = (1.0 - dist / radius).clamp(0.0, 1.0);
                    let alpha = ((falloff * 1.4).clamp(0.0, 1.0) * 255.0) as u32;
                    let red = (90.0 + falloff * 155.0) as u32;
                    let green = (190.0 + falloff * 65.0) as u32;
                    let blue = 255_u32;
                    (alpha << 24) | (red << 16) | (green << 8) | blue
                } else {
                    0
                };
                pixels[(y * SIZE + x) as usize] = pixel;
            }
        }
    }

    let mask_bytes = [0u8; 32];
    // SAFETY: CreateBitmap allocates a 1bpp 16x16 mask bitmap.
    let mask_bmp = unsafe { CreateBitmap(SIZE, SIZE, 1, 1, Some(mask_bytes.as_ptr().cast())) };

    let icon_info = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };

    // SAFETY: `icon_info` contains valid color and mask HBITMAPs; both bitmaps are deleted right after.
    let icon_result = unsafe { CreateIconIndirect(&raw const icon_info) };
    // SAFETY: Release temporary GDI bitmaps immediately so zero GDI handles leak.
    unsafe {
        let _ = DeleteObject(color_bmp.into());
        let _ = DeleteObject(mask_bmp.into());
    }

    let hicon = icon_result.context("CreateIconIndirect failed")?;
    OwnedHicon::new(hicon).context("CreateIconIndirect returned null HICON")
}

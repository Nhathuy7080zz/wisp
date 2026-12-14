use tracing::{debug, info, warn};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW, RDW_ALLCHILDREN,
    RDW_ERASE, RDW_INVALIDATE, RedrawWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, EnumWindows, FindWindowExW, FindWindowW, GWL_EXSTYLE,
    GetSystemMetrics, GetWindowLongW, HTTRANSPARENT, MA_NOACTIVATE, RegisterClassW,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SMTO_NORMAL, SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER,
    SPIF_SENDCHANGE, SWP_NOACTIVATE, SendMessageTimeoutW, SetWindowPos, SystemParametersInfoW,
    WM_MOUSEACTIVATE, WM_NCHITTEST, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_DISABLED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR};
use wisp_core::win32::{OwnedHwnd, wide_null};
use wisp_core::{MonitorInfo, Rect};

use crate::error::WallpaperError;

const HOST_WINDOW_CLASS: &str = "WispWallpaperHostWindow";
const WM_SPAWN_WORKERW: u32 = 0x052C;

/// Detected Windows desktop layering architecture (thread-safe HWND integers).
#[derive(Debug, Clone, Copy)]
pub enum DesktopAttachmentMode {
    /// Windows 11 24H2+ Raised Desktop (`Progman` has `WS_EX_NOREDIRECTIONBITMAP`;
    /// `SHELLDLL_DefView` is a direct child of `Progman`).
    Win11RaisedDesktop {
        progman: usize,
        shell_def_view: usize,
    },
    /// Classic Windows 10 / Windows 11 <= 23H2 (`WorkerW` spawned behind `SHELLDLL_DefView`).
    ClassicWorkerW { workerw: usize },
}

impl DesktopAttachmentMode {
    #[must_use]
    pub const fn parent_hwnd(self) -> HWND {
        let raw = match self {
            Self::Win11RaisedDesktop { progman, .. } => progman,
            Self::ClassicWorkerW { workerw } => workerw,
        };
        HWND(raw as *mut core::ffi::c_void)
    }
}

/// Discovers the proper desktop background container on both Win10/Win11 <=23H2 and Win11 24H2+.
pub fn discover_desktop_host() -> Result<DesktopAttachmentMode, WallpaperError> {
    let progman_cls = wide_null("Progman");
    // SAFETY: Queries the Windows shell desktop root window `Progman`.
    let progman = unsafe { FindWindowW(PCWSTR(progman_cls.as_ptr()), PCWSTR::null()) }
        .map_err(|e| WallpaperError::DesktopHost(format!("FindWindowW(Progman) failed: {e}")))?;
    if progman.0.is_null() {
        return Err(WallpaperError::DesktopHost(
            "Progman window handle is null".to_string(),
        ));
    }

    // Trigger Windows desktop wallpaper layer creation (0x052C).
    let mut timeout_result: usize = 0;
    // SAFETY: Undocumented shell trigger widely used by Lively/Wallpaper Engine with safe 1s timeout.
    unsafe {
        let _ = SendMessageTimeoutW(
            progman,
            WM_SPAWN_WORKERW,
            WPARAM(0x000D),
            LPARAM(0x0001),
            SMTO_NORMAL,
            1000,
            Some(&raw mut timeout_result),
        );
        let _ = SendMessageTimeoutW(
            progman,
            WM_SPAWN_WORKERW,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL,
            1000,
            Some(&raw mut timeout_result),
        );
    }

    let defview_cls = wide_null("SHELLDLL_DefView");
    // SAFETY: Checks whether Progman has WS_EX_NOREDIRECTIONBITMAP (Win11 24H2+ Raised Desktop).
    let progman_ex = unsafe { GetWindowLongW(progman, GWL_EXSTYLE) } as u32;
    let is_raised_desktop = (progman_ex & WS_EX_NOREDIRECTIONBITMAP.0) != 0;

    if is_raised_desktop {
        // SAFETY: Finds SHELLDLL_DefView child directly under Progman on Win11 24H2+.
        if let Ok(defview) = unsafe {
            FindWindowExW(
                Some(progman),
                None,
                PCWSTR(defview_cls.as_ptr()),
                PCWSTR::null(),
            )
        } && !defview.0.is_null()
        {
            info!("detected Windows 11 24H2+ Raised Desktop (Progman + SHELLDLL_DefView)");
            return Ok(DesktopAttachmentMode::Win11RaisedDesktop {
                progman: progman.0 as usize,
                shell_def_view: defview.0 as usize,
            });
        }
    }

    // Classic Win10 / Win11 <=23H2 path: locate sibling WorkerW behind SHELLDLL_DefView.
    let mut workerw = HWND::default();
    let workerw_ptr = (&raw mut workerw) as isize;
    // SAFETY: Synchronous EnumWindows traversal writing to stack-local `workerw`.
    let _ = unsafe { EnumWindows(Some(find_classic_workerw_proc), LPARAM(workerw_ptr)) };
    if !workerw.0.is_null() {
        info!("detected classic WorkerW desktop host");
        return Ok(DesktopAttachmentMode::ClassicWorkerW {
            workerw: workerw.0 as usize,
        });
    }

    // Final fallback if SHELLDLL_DefView sits inside Progman without WS_EX_NOREDIRECTIONBITMAP.
    // SAFETY: Queries SHELLDLL_DefView under Progman.
    if let Ok(defview) = unsafe {
        FindWindowExW(
            Some(progman),
            None,
            PCWSTR(defview_cls.as_ptr()),
            PCWSTR::null(),
        )
    } && !defview.0.is_null()
    {
        warn!("falling back to Progman child layering beneath SHELLDLL_DefView");
        return Ok(DesktopAttachmentMode::Win11RaisedDesktop {
            progman: progman.0 as usize,
            shell_def_view: defview.0 as usize,
        });
    }

    Err(WallpaperError::DesktopHost(
        "could not locate WorkerW or Progman SHELLDLL_DefView desktop layer".to_string(),
    ))
}

unsafe extern "system" fn find_classic_workerw_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let defview_cls = wide_null("SHELLDLL_DefView");
    // SAFETY: Searches each top-level window for a SHELLDLL_DefView child.
    let has_defview = unsafe {
        FindWindowExW(
            Some(hwnd),
            None,
            PCWSTR(defview_cls.as_ptr()),
            PCWSTR::null(),
        )
    }
    .is_ok_and(|h| !h.0.is_null());

    if has_defview {
        let workerw_cls = wide_null("WorkerW");
        // SAFETY: Finds the background WorkerW directly after the WorkerW hosting SHELLDLL_DefView.
        if let Ok(target) = unsafe {
            FindWindowExW(
                None,
                Some(hwnd),
                PCWSTR(workerw_cls.as_ptr()),
                PCWSTR::null(),
            )
        } && !target.0.is_null()
        {
            // SAFETY: `lparam` points to the stack-local `HWND` in `discover_desktop_host`.
            unsafe {
                *(lparam.0 as *mut HWND) = target;
            }
            return BOOL(0);
        }
    }
    BOOL(1)
}

/// Owned DirectComposition-ready child window embedded behind desktop icons.
pub struct WallpaperHostWindow {
    hwnd: OwnedHwnd,
    mode: DesktopAttachmentMode,
    relative_rect: Rect,
}

impl WallpaperHostWindow {
    /// Creates a `WS_CHILD | WS_VISIBLE` window with `WS_EX_NOREDIRECTIONBITMAP` directly parented
    /// to the discovered desktop host so `IDCompositionDevice::CreateTargetForHwnd` binds cleanly.
    pub fn create(
        mode: DesktopAttachmentMode,
        relative_rect: Rect,
    ) -> Result<Self, WallpaperError> {
        let class_name = wide_null(HOST_WINDOW_CLASS);
        // SAFETY: Current module HINSTANCE.
        let hinstance = unsafe { GetModuleHandleW(None) }
            .map_err(|e| WallpaperError::win("GetModuleHandleW", e))?;

        let wnd_class = WNDCLASSW {
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        // SAFETY: Registers host window class (idempotent if already registered).
        let _ = unsafe { RegisterClassW(&raw const wnd_class) };

        let ex_style =
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW;
        let style = WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_DISABLED;

        // SAFETY: Creates a child window directly inside `Progman` or `WorkerW` with DComp-compatible ex-style.
        let raw_hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(class_name.as_ptr()),
                style,
                relative_rect.left,
                relative_rect.top,
                relative_rect.width().max(1),
                relative_rect.height().max(1),
                Some(mode.parent_hwnd()),
                None,
                Some(hinstance.into()),
                None,
            )
        }
        .map_err(|e| WallpaperError::win("CreateWindowExW(WallpaperHost)", e))?;

        let hwnd = OwnedHwnd::new(raw_hwnd)
            .ok_or_else(|| WallpaperError::DesktopHost("CreateWindowExW returned null".into()))?;

        let host = Self {
            hwnd,
            mode,
            relative_rect,
        };
        host.assert_z_order();
        debug!(
            rect = ?host.relative_rect,
            "created desktop wallpaper host child window"
        );
        Ok(host)
    }

    #[must_use]
    pub const fn hwnd(&self) -> HWND {
        self.hwnd.raw()
    }

    #[must_use]
    pub fn width(&self) -> u32 {
        self.relative_rect.width().max(1) as u32
    }

    #[must_use]
    pub fn height(&self) -> u32 {
        self.relative_rect.height().max(1) as u32
    }

    /// Ensures our wallpaper window sits strictly beneath `SHELLDLL_DefView` (desktop icons)
    /// on Windows 11 24H2+ Raised Desktop.
    pub fn assert_z_order(&self) {
        if let DesktopAttachmentMode::Win11RaisedDesktop { shell_def_view, .. } = self.mode {
            let defview = HWND(shell_def_view as *mut core::ffi::c_void);
            // SAFETY: Places `self.hwnd` immediately after `shell_def_view` in Z-order without activating
            // or emitting SWP_SHOWWINDOW (which can interfere with Auto-Hide taskbar edge detection).
            let _ = unsafe {
                SetWindowPos(
                    self.hwnd.raw(),
                    Some(defview),
                    self.relative_rect.left,
                    self.relative_rect.top,
                    self.relative_rect.width().max(1),
                    self.relative_rect.height().max(1),
                    SWP_NOACTIVATE,
                )
            };
        }
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // SAFETY: Standard Win32 default window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Enumerates all active display monitors and returns `(monitors, (virtual_left, virtual_top))`.
#[must_use]
pub fn enumerate_monitors() -> (Vec<MonitorInfo>, (i32, i32)) {
    // SAFETY: GetSystemMetrics queries virtual desktop origin safely.
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };

    let mut monitors: Vec<MonitorInfo> = Vec::new();
    let ptr = (&raw mut monitors) as isize;
    // SAFETY: Synchronous EnumDisplayMonitors invocation while `monitors` is alive on this stack.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(enum_monitors_proc), LPARAM(ptr)) };
    (monitors, (vx, vy))
}

unsafe extern "system" fn enum_monitors_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    // SAFETY: `lparam` points to the stack-local `Vec<MonitorInfo>` in `enumerate_monitors`.
    let monitors = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` is properly sized MONITORINFOEXW passed via base pointer cast.
    if unsafe { GetMonitorInfoW(hmon, (&raw mut info.monitorInfo).cast()) }.as_bool() {
        let m = info.monitorInfo.rcMonitor;
        let w = info.monitorInfo.rcWork;
        let name_end = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let name = String::from_utf16_lossy(&info.szDevice[..name_end]);
        let is_primary = (info.monitorInfo.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY = 1
        monitors.push(MonitorInfo {
            index: monitors.len(),
            name,
            bounds: Rect::new(m.left, m.top, m.right, m.bottom),
            work_area: Rect::new(w.left, w.top, w.right, w.bottom),
            is_primary,
        });
    }
    BOOL(1)
}

/// Forces Windows to repaint the user's static desktop wallpaper cleanly after `wisp` stops.
pub fn restore_desktop_wallpaper() {
    let mut path_buf = [0u16; 512];
    // SAFETY: Reads the current desktop wallpaper path into `path_buf`.
    let got_path = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            path_buf.len() as u32,
            Some(path_buf.as_mut_ptr().cast()),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();

    if got_path && path_buf[0] != 0 {
        // SAFETY: Re-applies the user's existing static wallpaper path to clear any stale frame.
        let _ = unsafe {
            SystemParametersInfoW(
                SPI_SETDESKWALLPAPER,
                0,
                Some(path_buf.as_mut_ptr().cast()),
                SPIF_SENDCHANGE,
            )
        };
    }

    let progman_cls = wide_null("Progman");
    // SAFETY: Invalidates Progman to repaint desktop icons and static wallpaper cleanly.
    if let Ok(progman) = unsafe { FindWindowW(PCWSTR(progman_cls.as_ptr()), PCWSTR::null()) }
        && !progman.0.is_null()
    {
        let _ = unsafe {
            RedrawWindow(
                Some(progman),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
            )
        };
    }
}

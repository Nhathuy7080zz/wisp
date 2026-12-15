#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod dialogs;
mod i18n;
mod ipc_client;
mod renderer;
mod theme;
mod thumbnails;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FONT_CHARSET,
    FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, HBRUSH, HDC, HFONT, HGDIOBJ,
    InvalidateRect, PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, ES_AUTOHSCROLL, GWL_WNDPROC, GWLP_USERDATA, GetClientRect, GetMessageW,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, HICON, IDC_ARROW, IDC_HAND,
    IMAGE_ICON, KillTimer, LR_DEFAULTCOLOR, LoadCursorW, LoadImageW, MINMAXINFO, MSG,
    PostQuitMessage, RegisterClassExW, SM_CXICON, SM_CXSMICON, SW_SHOW, SYSTEM_METRICS_INDEX,
    SendMessageW, SetCursor, SetTimer, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CTLCOLOREDIT, WM_DESTROY,
    WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WM_SETFONT, WM_SIZE,
    WM_TIMER, WNDCLASSEXW, WNDPROC, WS_BORDER, WS_CHILD, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
    WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR};
use wisp_core::WispConfig;
use wisp_core::win32::{ComGuard, OwnedHicon, OwnedHwnd, wide_null};

use crate::app::{DipRect, ProcessListTarget, UiAction, UiState};
use crate::i18n::{Screen, t};
use crate::renderer::UiRenderer;
use crate::theme::{INITIAL_HEIGHT, INITIAL_WIDTH, MIN_HEIGHT, MIN_WIDTH};
use crate::thumbnails::ThumbnailWorker;

const UI_CLASS_NAME: &str = wisp_core::ipc::UI_WINDOW_CLASS;
/// App icon resource id embedded by `build.rs`.
const IDI_APP: u16 = 1;
const WM_APP_THUMB_READY: u32 = WM_APP + 101;
const WM_APP_EDIT_COMMIT: u32 = WM_APP + 102;
const WM_APP_EDIT_CANCEL: u32 = WM_APP + 103;
const TIMER_TELEMETRY_ID: usize = 1;
const DWMSBT_MAINWINDOW: DWM_SYSTEMBACKDROP_TYPE = DWM_SYSTEMBACKDROP_TYPE(2);

#[derive(Debug, PartialEq, Eq)]
struct UiCli {
    config_path: PathBuf,
    capture_screens: Option<PathBuf>,
}

fn parse_cli<I: IntoIterator<Item = String>>(args: I) -> Result<UiCli> {
    let mut config_path: Option<PathBuf> = None;
    let mut capture_screens: Option<PathBuf> = None;

    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--config" => {
                let value = iter.next().context("--config requires a file path")?;
                config_path = Some(PathBuf::from(value));
            }
            "--capture-screens" => {
                let value = iter
                    .next()
                    .context("--capture-screens requires an output directory")?;
                capture_screens = Some(PathBuf::from(value));
            }
            "--help" | "-h" => {
                println!(
                    "wisp-ui {} — On-demand Windows 11 Mica Control Center for wisp\n\n\
                     USAGE:\n    wisp-ui [--config <PATH>] [--capture-screens <DIR>]",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            other => bail!("unknown argument: {other}"),
        }
    }

    Ok(UiCli {
        config_path: config_path.unwrap_or_else(WispConfig::default_config_path),
        capture_screens,
    })
}

struct WindowRuntime {
    hwnd: HWND,
    dpi: f32,
    width_px: u32,
    height_px: u32,
    state: UiState,
    renderer: UiRenderer,
    thumb_worker: ThumbnailWorker,
    edit_hwnd: Option<HWND>,
    edit_orig_proc: WNDPROC,
    edit_brush: HBRUSH,
    edit_font: HFONT,
}

impl WindowRuntime {
    fn request_repaint(&self) {
        // SAFETY: Invalidates client area to trigger WM_PAINT cleanly.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 * 96.0 / self.dpi.max(96.0)
    }

    fn dip_to_px(&self, dip: f32) -> i32 {
        (dip * self.dpi.max(96.0) / 96.0).round() as i32
    }

    fn enqueue_library_thumbnails(&self) {
        for p in self.state.library_videos() {
            self.thumb_worker.ensure_thumbnail(Path::new(&p));
        }
    }

    fn close_inline_edit(&mut self) {
        if let Some(eh) = self.edit_hwnd.take() {
            // SAFETY: Destroys temporary child EDIT control cleanly.
            let _ = unsafe { DestroyWindow(eh) };
        }
        self.state.editing_process_list = None;
    }

    fn open_inline_edit(&mut self, target: ProcessListTarget, anchor_dip: DipRect) {
        self.close_inline_edit();
        self.state.editing_process_list = Some(target);

        let edit_cls = wide_null("EDIT");
        let empty = wide_null("");
        let x = self.dip_to_px(anchor_dip.left - 220.0);
        let y = self.dip_to_px(anchor_dip.top);
        let w = self.dip_to_px(210.0);
        let h = self.dip_to_px(28.0);

        // SAFETY: Creates native child EDIT control for crisp Vietnamese IME & clipboard support.
        if let Ok(eh) = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(edit_cls.as_ptr()),
                PCWSTR(empty.as_ptr()),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_BORDER
                    | WS_TABSTOP
                    | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                x,
                y,
                w,
                h,
                Some(self.hwnd),
                None,
                None,
                None,
            )
        } {
            // SAFETY: Subclasses child EDIT control so Enter commits and Escape cancels cleanly.
            unsafe {
                let _ = SendMessageW(
                    eh,
                    WM_SETFONT,
                    Some(WPARAM(self.edit_font.0 as usize)),
                    Some(LPARAM(1)),
                );
                SetWindowLongPtrW(eh, GWLP_USERDATA, self.hwnd.0 as isize);
                let prev =
                    SetWindowLongPtrW(eh, GWL_WNDPROC, edit_subclass_proc as *const () as isize);
                self.edit_orig_proc = std::mem::transmute::<isize, WNDPROC>(prev);
                let _ = SetFocus(Some(eh));
            }
            self.edit_hwnd = Some(eh);
        }
    }

    fn read_and_commit_inline_edit(&mut self) {
        let Some(eh) = self.edit_hwnd else {
            return;
        };
        // SAFETY: Reads UTF-16 text from valid child EDIT control.
        let len = unsafe { GetWindowTextLengthW(eh) };
        let mut text = String::new();
        if len > 0 {
            let mut buf = vec![0u16; (len as usize) + 1];
            let copied = unsafe { GetWindowTextW(eh, &mut buf) };
            if copied > 0 {
                text = String::from_utf16_lossy(&buf[..copied as usize]);
            }
        }
        self.close_inline_edit();
        self.state.commit_process_entry(&text);
        self.request_repaint();
    }

    fn handle_action(&mut self, action: UiAction, hit_rect: DipRect, click_x_dip: f32) {
        if !matches!(action, UiAction::StartAddProcess(_)) && self.edit_hwnd.is_some() {
            self.close_inline_edit();
        }

        match action {
            UiAction::SelectScreen(screen) => {
                self.state.screen = screen;
                self.state.scroll_y = 0.0;
                if screen == Screen::Wallpapers {
                    self.enqueue_library_thumbnails();
                } else if screen == Screen::Dashboard {
                    self.state.poll_telemetry();
                }
            }
            UiAction::TogglePause => {
                if let Some(st) = ipc_client::toggle_pause() {
                    self.state.daemon_connected = true;
                    self.state.status = Some(st);
                } else {
                    let msg = t(self.state.lang(), "daemon_offline").to_string();
                    self.state.set_toast(msg, true);
                }
            }
            UiAction::ToggleWallpaper => {
                self.state.config.wallpaper.enabled = !self.state.config.wallpaper.enabled;
                self.state.persist_and_apply();
            }
            UiAction::ToggleTaskbar => {
                self.state.config.taskbar.enabled = !self.state.config.taskbar.enabled;
                self.state.persist_and_apply();
            }
            UiAction::ToggleVolume => {
                self.state.config.volume.enabled = !self.state.config.volume.enabled;
                self.state.persist_and_apply();
            }
            UiAction::ToggleTweaks => {
                self.state.config.tweaks.enabled = !self.state.config.tweaks.enabled;
                self.state.persist_and_apply();
            }
            UiAction::SelectMonitor(mon) => {
                self.state.selected_monitor = mon;
            }
            UiAction::ClearMonitorOverride(mon_idx) => {
                self.state
                    .config
                    .wallpaper
                    .monitors
                    .retain(|m| m.monitor_index != mon_idx);
                self.state.persist_and_apply();
            }
            UiAction::AddVideoFile => {
                if let Some(path) = dialogs::pick_video_file(self.hwnd) {
                    let s = path.to_string_lossy().to_string();
                    self.state.set_wallpaper_for_selection(s);
                    self.enqueue_library_thumbnails();
                }
            }
            UiAction::AddVideoFolder => {
                if let Some(folder) = dialogs::pick_folder(self.hwnd) {
                    self.state.add_dropped_paths(&[folder]);
                    self.enqueue_library_thumbnails();
                }
            }
            UiAction::SelectWallpaper(path) => {
                self.state.set_wallpaper_for_selection(path);
            }
            UiAction::RemoveWallpaper(path) => {
                self.state.remove_wallpaper_from_library(&path);
            }
            UiAction::SetScaleMode(mode) => {
                self.state.set_scale_for_selection(mode);
            }
            UiAction::SetMaxFps(fps) => {
                self.state.config.wallpaper.max_fps = fps;
                self.state.persist_and_apply();
            }
            UiAction::ToggleHideBorder => {
                self.state.config.taskbar.hide_border = !self.state.config.taskbar.hide_border;
                self.state.persist_and_apply();
            }
            UiAction::SelectTaskbarContext(ctx) => {
                self.state.selected_tb_context = ctx;
            }
            UiAction::SetTaskbarStyle(style) => {
                let ctx = self.state.selected_tb_context;
                self.state.taskbar_appearance_mut(ctx).style = style;
                self.state.persist_and_apply();
            }
            UiAction::SetTaskbarSwatch(hex_rgb) => {
                self.state.apply_swatch(&hex_rgb);
            }
            UiAction::ToggleShape => {
                let shape = &mut self.state.config.taskbar.shape;
                shape.enabled = !shape.enabled;
                self.state.persist_and_apply();
            }
            UiAction::ToggleShapeDynamic => {
                let shape = &mut self.state.config.taskbar.shape;
                shape.dynamic = !shape.dynamic;
                self.state.persist_and_apply();
            }
            UiAction::ToggleShapeTray => {
                let shape = &mut self.state.config.taskbar.shape;
                shape.show_tray = !shape.show_tray;
                self.state.persist_and_apply();
            }
            UiAction::ToggleShapeFillMaximized => {
                let shape = &mut self.state.config.taskbar.shape;
                shape.fill_on_maximize = !shape.fill_on_maximize;
                self.state.persist_and_apply();
            }
            UiAction::ToggleVolumeUnmute => {
                self.state.config.volume.unmute_on_scroll_up =
                    !self.state.config.volume.unmute_on_scroll_up;
                self.state.persist_and_apply();
            }
            UiAction::ToggleVolumeUnhook => {
                self.state.config.volume.unhook_when_paused =
                    !self.state.config.volume.unhook_when_paused;
                self.state.persist_and_apply();
            }
            UiAction::ToggleSmartAutohide => {
                if self.state.config.tweaks.enabled {
                    self.state.config.tweaks.smart_autohide =
                        !self.state.config.tweaks.smart_autohide;
                    self.state.persist_and_apply();
                }
            }
            UiAction::ToggleHideTaskbar => {
                if self.state.config.tweaks.enabled {
                    self.state.config.tweaks.hide_taskbar = !self.state.config.tweaks.hide_taskbar;
                    self.state.persist_and_apply();
                }
            }
            UiAction::SetTaskbarAlignment(align) => {
                if self.state.config.tweaks.enabled {
                    self.state.config.tweaks.taskbar_alignment = align;
                    self.state.persist_and_apply();
                }
            }
            UiAction::SetShowSeconds(val) => {
                if self.state.config.tweaks.enabled {
                    self.state.config.tweaks.show_seconds_in_clock = val;
                    self.state.persist_and_apply();
                }
            }
            UiAction::TogglePauseMaster => {
                self.state.config.pause.enabled = !self.state.config.pause.enabled;
                self.state.persist_and_apply();
            }
            UiAction::TogglePauseFullscreen => {
                if self.state.config.pause.enabled {
                    self.state.config.pause.pause_on_fullscreen =
                        !self.state.config.pause.pause_on_fullscreen;
                    self.state.persist_and_apply();
                }
            }
            UiAction::TogglePauseBorderless => {
                if self.state.config.pause.enabled {
                    self.state.config.pause.pause_on_borderless =
                        !self.state.config.pause.pause_on_borderless;
                    self.state.persist_and_apply();
                }
            }
            UiAction::TogglePauseMaximized => {
                if self.state.config.pause.enabled {
                    self.state.config.pause.pause_on_maximized =
                        !self.state.config.pause.pause_on_maximized;
                    self.state.persist_and_apply();
                }
            }
            UiAction::TogglePauseLock => {
                if self.state.config.pause.enabled {
                    self.state.config.pause.pause_on_lock_screen =
                        !self.state.config.pause.pause_on_lock_screen;
                    self.state.persist_and_apply();
                }
            }
            UiAction::TogglePauseDisplayOff => {
                if self.state.config.pause.enabled {
                    self.state.config.pause.pause_on_display_off =
                        !self.state.config.pause.pause_on_display_off;
                    self.state.persist_and_apply();
                }
            }
            UiAction::TogglePauseBattery => {
                if self.state.config.pause.enabled {
                    self.state.config.pause.pause_on_battery_saver =
                        !self.state.config.pause.pause_on_battery_saver;
                    self.state.persist_and_apply();
                }
            }
            UiAction::StartAddProcess(target) => {
                self.open_inline_edit(target, hit_rect);
            }
            UiAction::RemoveProcess(target, idx) => {
                let list = match target {
                    ProcessListTarget::AlwaysPause => {
                        &mut self.state.config.pause.always_pause_processes
                    }
                    ProcessListTarget::Ignore => &mut self.state.config.pause.ignore_processes,
                };
                if idx < list.len() {
                    list.remove(idx);
                    self.state.persist_and_apply();
                }
            }
            UiAction::ToggleStartWithWindows => {
                self.state.config.general.start_with_windows =
                    !self.state.config.general.start_with_windows;
                self.state.persist_and_apply();
            }
            UiAction::SetLanguage(pref) => {
                self.state.config.general.language = pref;
                self.state.persist_and_apply();
                let title = wide_null(window_title(self.state.lang()));
                // SAFETY: Updates top-level window title bar text cleanly.
                let _ = unsafe { SetWindowTextW(self.hwnd, PCWSTR(title.as_ptr())) };
            }
            UiAction::ToggleLogging => {
                self.state.config.logging.enabled = !self.state.config.logging.enabled;
                self.state.persist_and_apply();
            }
            UiAction::OpenConfigFolder => {
                let dir = self
                    .state
                    .config_path
                    .parent()
                    .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
                let _ = std::fs::create_dir_all(&dir);
                dialogs::open_in_shell(&dir);
            }
            UiAction::OpenLogFile => {
                if self.state.log_path.exists() {
                    dialogs::open_in_shell(&self.state.log_path);
                } else if let Some(parent) = self.state.log_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                    dialogs::open_in_shell(parent);
                }
            }
            UiAction::ResetDefaults => match ipc_client::reset_defaults(&self.state.config_path) {
                Ok(ipc_client::ApplyOutcome::Live(st)) => {
                    self.state.config = st.config.clone();
                    self.state.status = Some(st);
                    self.state.daemon_connected = true;
                    let msg = t(self.state.lang(), "toast_reset").to_string();
                    self.state.set_toast(msg, false);
                }
                Ok(ipc_client::ApplyOutcome::SavedOffline) => {
                    self.state.config = WispConfig::default();
                    let msg = t(self.state.lang(), "toast_reset").to_string();
                    self.state.set_toast(msg, false);
                }
                Err(e) => self.state.set_toast(e, true),
            },
            UiAction::RestartDaemon => match ipc_client::restart_daemon() {
                Ok(()) => {
                    let msg = t(self.state.lang(), "toast_restarted").to_string();
                    self.state.set_toast(msg, false);
                }
                Err(e) => self.state.set_toast(e, true),
            },
            UiAction::Slider(kind) => {
                self.state.active_slider = Some((kind, hit_rect));
                // SAFETY: Captures pointer until WM_LBUTTONUP for smooth slider dragging.
                unsafe { SetCapture(self.hwnd) };
                let ratio =
                    ((click_x_dip - hit_rect.left) / hit_rect.width().max(1.0)).clamp(0.0, 1.0);
                let _ = self.state.update_slider_normalized(kind, ratio);
            }
        }

        self.request_repaint();
    }
}

impl Drop for WindowRuntime {
    fn drop(&mut self) {
        self.close_inline_edit();
        if !self.edit_brush.is_invalid() {
            // SAFETY: Releases GDI solid brush created in `run_window`.
            let _ = unsafe { DeleteObject(HGDIOBJ(self.edit_brush.0)) };
        }
        if !self.edit_font.is_invalid() {
            // SAFETY: Releases GDI font created in `run_window`.
            let _ = unsafe { DeleteObject(HGDIOBJ(self.edit_font.0)) };
        }
    }
}

fn main() -> Result<()> {
    let _ = wisp_core::win32::enable_per_monitor_dpi_awareness();
    let cli = parse_cli(std::env::args())?;
    let _com = ComGuard::init(COINIT_APARTMENTTHREADED).context("CoInitializeEx failed")?;

    if let Some(out_dir) = cli.capture_screens {
        let mut state = UiState::for_screenshot_preview(cli.config_path);
        // Generate cached thumbnails synchronously once if missing so screenshot 02 shows real previews!
        let worker = ThumbnailWorker::start(HWND::default(), 0);
        for v in state.library_videos() {
            worker.ensure_thumbnail(Path::new(&v));
        }
        drop(worker);
        let mut renderer = UiRenderer::new()?;
        renderer.capture_all_screens(
            &out_dir,
            INITIAL_WIDTH as u32,
            INITIAL_HEIGHT as u32,
            &mut state,
        )?;
        return Ok(());
    }

    run_window(cli.config_path)
}

/// Loads the embedded app icon (resource ID 1) at the given system-metric size for the system DPI.
fn load_app_icon(
    hinstance: windows::Win32::Foundation::HMODULE,
    metric: SYSTEM_METRICS_INDEX,
) -> Option<OwnedHicon> {
    // SAFETY: Reads the system DPI and the matching icon metric; no preconditions.
    let size = unsafe { GetSystemMetricsForDpi(metric, GetDpiForSystem()) };
    // SAFETY: MAKEINTRESOURCE(1) passes the integer id in the pointer's low word; the icon is not
    // LR_SHARED, so `OwnedHicon` destroys it.
    let handle = unsafe {
        LoadImageW(
            Some(hinstance.into()),
            PCWSTR(usize::from(IDI_APP) as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    }
    .ok()?;
    OwnedHicon::new(HICON(handle.0))
}

const fn window_title(lang: wisp_core::UiLanguage) -> &'static str {
    match lang {
        wisp_core::UiLanguage::Vi => "wisp — Trung tâm điều khiển",
        wisp_core::UiLanguage::En => "wisp — Control Center",
    }
}

fn run_window(config_path: PathBuf) -> Result<()> {
    let class_name = wide_null(UI_CLASS_NAME);
    // SAFETY: Queries current executable module handle.
    let hinstance = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW failed")?;
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    // Title bar / Alt-Tab icons from the embedded app icon (build.rs, ID 1). Kept alive until
    // the window is gone.
    let big_icon = load_app_icon(hinstance, SM_CXICON);
    let small_icon = load_app_icon(hinstance, SM_CXSMICON);

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(main_wnd_proc),
        hInstance: hinstance.into(),
        hIcon: big_icon.as_ref().map_or_default(OwnedHicon::raw),
        hIconSm: small_icon.as_ref().map_or_default(OwnedHicon::raw),
        hCursor: cursor,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Registers main window class cleanly.
    let _ = unsafe { RegisterClassExW(&raw const wc) };

    let state = UiState::load(config_path);
    let title = wide_null(window_title(state.lang()));

    // SAFETY: Creates main Fluent Mica window cleanly.
    let raw_hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            INITIAL_WIDTH,
            INITIAL_HEIGHT,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    }
    .context("CreateWindowExW(wisp-ui) failed")?;
    let owned_hwnd = OwnedHwnd::new(raw_hwnd).context("CreateWindowExW returned null HWND")?;
    let hwnd = owned_hwnd.raw();

    apply_win11_mica_chrome(hwnd);

    // SAFETY: Enables file & folder drag-and-drop onto the Settings window.
    unsafe { DragAcceptFiles(hwnd, true) };

    let mut client_rect = RECT::default();
    // SAFETY: Queries initial client size in physical pixels.
    let _ = unsafe { GetClientRect(hwnd, &raw mut client_rect) };
    let width_px = (client_rect.right - client_rect.left).max(1) as u32;
    let height_px = (client_rect.bottom - client_rect.top).max(1) as u32;

    let renderer = UiRenderer::new()?;
    let thumb_worker = ThumbnailWorker::start(hwnd, WM_APP_THUMB_READY);

    // Dark-mode brush & font for inline process-name EDIT box.
    // SAFETY: Creates GDI brush and Segoe UI font owned by WindowRuntime.
    let edit_brush = unsafe { CreateSolidBrush(COLORREF(0x0018_120F)) };
    let font_face = wide_null("Consolas");
    let edit_font = unsafe {
        CreateFontW(
            -14,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            FONT_CHARSET(1),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5),
            0,
            PCWSTR(font_face.as_ptr()),
        )
    };

    let runtime = Box::new(RefCell::new(WindowRuntime {
        hwnd,
        dpi: 96.0,
        width_px,
        height_px,
        state,
        renderer,
        thumb_worker,
        edit_hwnd: None,
        edit_orig_proc: None,
        edit_brush,
        edit_font,
    }));
    runtime.borrow().enqueue_library_thumbnails();

    let runtime_ptr = Box::into_raw(runtime);
    // SAFETY: `runtime_ptr` remains valid until after GetMessageW loop terminates below.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, runtime_ptr as isize);
        let _ = SetTimer(Some(hwnd), TIMER_TELEMETRY_ID, 1000, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    let mut msg = MSG::default();
    loop {
        // SAFETY: Standard blocking Win32 UI message loop.
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: Translates keyboard/IME input and dispatches messages.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }

    // SAFETY: Message loop has exited; detach GWLP_USERDATA and drop runtime cleanly.
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_TELEMETRY_ID);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(runtime_ptr));
    }
    drop(owned_hwnd);
    Ok(())
}

fn apply_win11_mica_chrome(hwnd: HWND) {
    let dark = BOOL(1);
    let corner = DWMWCP_ROUND;
    let backdrop = DWMSBT_MAINWINDOW;
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    // SAFETY: Applies Windows 11 dark titlebar, rounded corners, and Mica backdrop gracefully
    // (silently ignored on older Windows 10 builds).
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            std::mem::size_of_val(&corner) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw const backdrop).cast(),
            std::mem::size_of_val(&backdrop) as u32,
        );
        let _ = DwmExtendFrameIntoClientArea(hwnd, &raw const margins);
    }
}

fn point_from_lparam(lparam: LPARAM) -> (i32, i32) {
    let x = i32::from((lparam.0 & 0xFFFF) as i16);
    let y = i32::from(((lparam.0 >> 16) & 0xFFFF) as i16);
    (x, y)
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Reads parent HWND stored in GWLP_USERDATA during `open_inline_edit`.
    let parent_raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    let parent = HWND(parent_raw as *mut core::ffi::c_void);

    if msg == WM_KEYDOWN {
        let vk = wparam.0 as u16;
        if vk == VK_RETURN.0 {
            // SAFETY: Notifies parent window to commit text cleanly.
            let _ = unsafe { SendMessageW(parent, WM_APP_EDIT_COMMIT, None, None) };
            return LRESULT(0);
        }
        if vk == VK_ESCAPE.0 {
            // SAFETY: Notifies parent window to cancel text entry cleanly.
            let _ = unsafe { SendMessageW(parent, WM_APP_EDIT_CANCEL, None, None) };
            return LRESULT(0);
        }
    }

    // Look up original EDIT WndProc stored on the parent's runtime.
    let orig = if parent.0.is_null() {
        None
    } else {
        let rt_ptr =
            unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const RefCell<WindowRuntime>;
        if rt_ptr.is_null() {
            None
        } else {
            unsafe { &*rt_ptr }
                .try_borrow()
                .ok()
                .and_then(|r| r.edit_orig_proc)
        }
    };

    // SAFETY: Delegates all other messages to the original Win32 EDIT window procedure.
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_GETMINMAXINFO && lparam.0 != 0 {
        // SAFETY: `lparam` points to valid MINMAXINFO for WM_GETMINMAXINFO.
        let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        mmi.ptMinTrackSize = POINT {
            x: MIN_WIDTH,
            y: MIN_HEIGHT,
        };
        return LRESULT(0);
    }

    // SAFETY: GWLP_USERDATA stores 0 or a valid `*const RefCell<WindowRuntime>` on this thread.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<WindowRuntime>;
    if !ptr.is_null() {
        // SAFETY: Valid for the duration of the message loop on this thread.
        let cell = unsafe { &*ptr };

        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE => {
                let w = (lparam.0 & 0xFFFF) as u32;
                let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                if let Ok(mut rt) = cell.try_borrow_mut() {
                    let nw = w.max(1);
                    let nh = h.max(1);
                    rt.width_px = nw;
                    rt.height_px = nh;
                    rt.renderer.resize(nw, nh);
                    rt.request_repaint();
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let new_dpi = (wparam.0 & 0xFFFF) as f32;
                if let Ok(mut rt) = cell.try_borrow_mut() {
                    rt.dpi = new_dpi.max(96.0);
                    rt.request_repaint();
                }
                return LRESULT(0);
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: Standard Win32 BeginPaint / EndPaint cycle wrapping Direct2D render.
                unsafe {
                    let _ = BeginPaint(hwnd, &raw mut ps);
                }
                if let Ok(mut rt) = cell.try_borrow_mut() {
                    let (w, h, dpi) = (rt.width_px, rt.height_px, rt.dpi);
                    let WindowRuntime {
                        state, renderer, ..
                    } = &mut *rt;
                    let _ = renderer.render_hwnd(hwnd, w, h, dpi, state);
                }
                unsafe {
                    let _ = EndPaint(hwnd, &raw const ps);
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let (px, py) = point_from_lparam(lparam);
                if let Ok(mut rt) = cell.try_borrow_mut() {
                    let x = rt.px_to_dip(px);
                    let y = rt.px_to_dip(py);
                    if let Some((kind, track)) = rt.state.active_slider {
                        let ratio = ((x - track.left) / track.width().max(1.0)).clamp(0.0, 1.0);
                        if rt.state.update_slider_normalized(kind, ratio) {
                            rt.request_repaint();
                        }
                    } else {
                        let next_hover = rt.state.hits.iter().position(|h| h.rect.contains(x, y));
                        if next_hover != rt.state.hovered_index {
                            rt.state.hovered_index = next_hover;
                            rt.request_repaint();
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) == 1 {
                    let over = cell
                        .try_borrow()
                        .is_ok_and(|rt| rt.state.hovered_index.is_some());
                    let cursor_id = if over { IDC_HAND } else { IDC_ARROW };
                    // SAFETY: Loads standard system hand/arrow cursor cleanly.
                    if let Ok(c) = unsafe { LoadCursorW(None, cursor_id) } {
                        unsafe { SetCursor(Some(c)) };
                        return LRESULT(1);
                    }
                }
            }
            WM_LBUTTONDOWN => {
                let (px, py) = point_from_lparam(lparam);
                let hit = cell.try_borrow().ok().and_then(|rt| {
                    let x = rt.px_to_dip(px);
                    let y = rt.px_to_dip(py);
                    rt.state
                        .hits
                        .iter()
                        .find(|h| h.rect.contains(x, y))
                        .map(|h| (h.action.clone(), h.rect, x))
                });
                if let Some((action, rect, click_x)) = hit {
                    if let Ok(mut rt) = cell.try_borrow_mut() {
                        rt.handle_action(action, rect, click_x);
                    }
                } else if let Ok(mut rt) = cell.try_borrow_mut()
                    && rt.edit_hwnd.is_some()
                {
                    rt.close_inline_edit();
                    rt.request_repaint();
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                if let Ok(mut rt) = cell.try_borrow_mut()
                    && let Some((kind, _)) = rt.state.active_slider.take()
                {
                    // SAFETY: Releases capture paired with SetCapture in Slider click.
                    let _ = unsafe { ReleaseCapture() };
                    let _ = kind;
                    rt.state.persist_and_apply();
                    rt.request_repaint();
                }
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                if let Ok(mut rt) = cell.try_borrow_mut() {
                    let step = -(f32::from(delta) / 120.0) * 48.0;
                    rt.state.scroll_y =
                        (rt.state.scroll_y + step).clamp(0.0, rt.state.max_scroll_y);
                    rt.request_repaint();
                }
                return LRESULT(0);
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut core::ffi::c_void);
                // SAFETY: Queries dropped file count and paths from HDROP, then calls DragFinish.
                let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
                let mut paths = Vec::with_capacity(count as usize);
                for idx in 0..count {
                    let len = unsafe { DragQueryFileW(hdrop, idx, None) };
                    if len > 0 {
                        let mut buf = vec![0u16; (len as usize) + 1];
                        let copied = unsafe { DragQueryFileW(hdrop, idx, Some(&mut buf)) };
                        if copied > 0 {
                            paths.push(PathBuf::from(String::from_utf16_lossy(
                                &buf[..copied as usize],
                            )));
                        }
                    }
                }
                unsafe { DragFinish(hdrop) };

                if !paths.is_empty()
                    && let Ok(mut rt) = cell.try_borrow_mut()
                {
                    rt.state.screen = Screen::Wallpapers;
                    rt.state.add_dropped_paths(&paths);
                    rt.enqueue_library_thumbnails();
                    rt.request_repaint();
                }
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TIMER_TELEMETRY_ID => {
                if let Ok(mut rt) = cell.try_borrow_mut() {
                    let had_toast = rt.state.toast_until.is_some();
                    if rt.state.screen == Screen::Dashboard {
                        rt.state.poll_telemetry();
                        rt.request_repaint();
                    } else if had_toast && rt.state.active_toast().is_none() {
                        rt.state.toast_until = None;
                        rt.state.toast_text = None;
                        rt.request_repaint();
                    }
                }
                return LRESULT(0);
            }
            WM_APP_THUMB_READY => {
                if let Ok(mut rt) = cell.try_borrow_mut() {
                    rt.renderer.clear_thumbnail_cache();
                    rt.request_repaint();
                }
                return LRESULT(0);
            }
            WM_APP_EDIT_COMMIT => {
                if let Ok(mut rt) = cell.try_borrow_mut() {
                    rt.read_and_commit_inline_edit();
                }
                return LRESULT(0);
            }
            WM_APP_EDIT_CANCEL => {
                if let Ok(mut rt) = cell.try_borrow_mut() {
                    rt.close_inline_edit();
                    rt.request_repaint();
                }
                return LRESULT(0);
            }
            WM_CTLCOLOREDIT => {
                if let Ok(rt) = cell.try_borrow() {
                    let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                    // SAFETY: Styles inline EDIT control with dark background and crisp light text.
                    unsafe {
                        SetTextColor(hdc, COLORREF(0x00F9_F5F3));
                        SetBkColor(hdc, COLORREF(0x0018_120F));
                    }
                    return LRESULT(rt.edit_brush.0 as isize);
                }
            }
            WM_DESTROY => {
                // SAFETY: Exits `wisp-ui.exe` completely, releasing 100% of RAM/GPU immediately.
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            _ => {}
        }
    }

    // SAFETY: Standard fallback window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ui_cli_flags() {
        let cli = parse_cli([
            "wisp-ui".to_string(),
            "--config".to_string(),
            "my.toml".to_string(),
            "--capture-screens".to_string(),
            "out_dir".to_string(),
        ])
        .unwrap();
        assert_eq!(cli.config_path, PathBuf::from("my.toml"));
        assert_eq!(cli.capture_screens, Some(PathBuf::from("out_dir")));
        assert!(parse_cli(["wisp-ui".to_string(), "--unknown".to_string()]).is_err());
    }
}

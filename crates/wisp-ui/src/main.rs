#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! On-demand separate-process native Win32 Settings UI for `wisp`.
//!
//! Zero Chromium/Electron/WebView2. Launches on demand from the tray menu, writes `wisp.toml`
//! atomically (triggering hot-reload in `wisp.exe`), and exits completely to free 100% RAM.

use std::cell::RefCell;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DeleteObject,
    FF_DONTCARE, FW_NORMAL, HBRUSH, HFONT, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_GROUPBOX, BS_PUSHBUTTON,
    CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CBS_DROPDOWNLIST, CW_USEDEFAULT, CreateWindowExW,
    DefWindowProcW, DispatchMessageW, ES_AUTOHSCROLL, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, HMENU, IDC_ARROW, LoadCursorW,
    MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassW, SW_SHOW, SendMessageW, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY,
    WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{PCWSTR, PWSTR};
use wisp_core::win32::{OwnedHwnd, wide_null};
use wisp_core::{ScaleMode, TaskbarStyle, WispConfig};

const UI_WINDOW_CLASS: &str = "WispSettingsNativeWindow";
const WM_APP_SMOKE_QUIT: u32 = WM_APP + 1;

const ID_WALLPAPER_ENABLE: isize = 101;
const ID_WALLPAPER_PATH: isize = 102;
const ID_WALLPAPER_BROWSE: isize = 103;
const ID_WALLPAPER_SCALE: isize = 104;

const ID_TASKBAR_ENABLE: isize = 201;
const ID_TASKBAR_HIDE_BORDER: isize = 202;
const ID_TASKBAR_DESKTOP_STYLE: isize = 203;
const ID_TASKBAR_DESKTOP_COLOR: isize = 204;
const ID_TASKBAR_MAX_STYLE: isize = 205;
const ID_TASKBAR_MAX_COLOR: isize = 206;

const ID_VOLUME_ENABLE: isize = 301;
const ID_VOLUME_STEP: isize = 302;
const ID_VOLUME_UNHOOK: isize = 303;

const ID_PAUSE_ENABLE: isize = 401;
const ID_PAUSE_FULLSCREEN: isize = 402;
const ID_PAUSE_LOCK: isize = 403;
const ID_PAUSE_BATTERY: isize = 404;

const ID_TWEAKS_ENABLE: isize = 501;
const ID_TWEAKS_AUTOHIDE: isize = 502;
const ID_TWEAKS_HIDE_TB: isize = 503;

const ID_BTN_SAVE: isize = 901;
const ID_BTN_CLOSE: isize = 902;

const STYLES: [(&str, TaskbarStyle); 5] = [
    ("clear", TaskbarStyle::Clear),
    ("blur", TaskbarStyle::Blur),
    ("acrylic", TaskbarStyle::Acrylic),
    ("opaque", TaskbarStyle::Opaque),
    ("normal", TaskbarStyle::Normal),
];

const SCALES: [(&str, ScaleMode); 3] = [
    ("fill", ScaleMode::Fill),
    ("fit", ScaleMode::Fit),
    ("stretch", ScaleMode::Stretch),
];

struct OwnedHfont(HFONT);
impl Drop for OwnedHfont {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Deletes the owned HFONT created by CreateFontW.
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
}

struct OwnedHbrush(HBRUSH);
impl Drop for OwnedHbrush {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Deletes the owned HBRUSH created by CreateSolidBrush.
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
}

struct UiControls {
    wp_enable: HWND,
    wp_path: HWND,
    wp_scale: HWND,
    tb_enable: HWND,
    tb_hide_border: HWND,
    tb_desktop_style: HWND,
    tb_desktop_color: HWND,
    tb_max_style: HWND,
    tb_max_color: HWND,
    vol_enable: HWND,
    vol_step: HWND,
    vol_unhook: HWND,
    pause_enable: HWND,
    pause_fullscreen: HWND,
    pause_lock: HWND,
    pause_battery: HWND,
    tweaks_enable: HWND,
    tweaks_autohide: HWND,
    tweaks_hide_tb: HWND,
}

struct UiState {
    config_path: PathBuf,
    config: WispConfig,
    controls: UiControls,
}

struct CliArgs {
    config_path: PathBuf,
    smoke_test: bool,
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<CliArgs> {
    let mut config_path: Option<PathBuf> = None;
    let mut smoke_test = false;

    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--config" => {
                let value = iter.next().context("--config requires a path")?;
                config_path = Some(PathBuf::from(value));
            }
            "--smoke-test" => smoke_test = true,
            "--help" | "-h" => {
                println!(
                    "wisp-ui {} — Native Win32 Settings editor for wisp\n\n\
                     USAGE:\n    wisp-ui [--config <PATH>] [--smoke-test]",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            other => bail!("unknown argument: {other}"),
        }
    }

    Ok(CliArgs {
        config_path: config_path.unwrap_or_else(WispConfig::default_config_path),
        smoke_test,
    })
}

fn main() -> Result<()> {
    let _ = wisp_core::win32::enable_per_monitor_dpi_awareness();
    let cli = parse_args(std::env::args())?;
    let config = WispConfig::load_or_default(&cli.config_path)
        .with_context(|| format!("failed to load '{}'", cli.config_path.display()))?;

    run_settings_window(cli.config_path, config, cli.smoke_test)
}

fn run_settings_window(config_path: PathBuf, config: WispConfig, smoke_test: bool) -> Result<()> {
    let class_name = wide_null(UI_WINDOW_CLASS);
    let title = wide_null("wisp — Settings");

    // SAFETY: Retrieves current executable HINSTANCE.
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .context("GetModuleHandleW failed")?
        .into();

    // SAFETY: Creates a clean light system window background brush and Segoe UI font.
    let bg_brush = OwnedHbrush(unsafe { CreateSolidBrush(COLORREF(0x00F5_F5F5)) });
    let font_face = wide_null("Segoe UI");
    let ui_font = OwnedHfont(unsafe {
        CreateFontW(
            -14,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            windows::Win32::Graphics::Gdi::CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            u32::from(DEFAULT_PITCH.0 | FF_DONTCARE.0),
            PCWSTR(font_face.as_ptr()),
        )
    });

    // SAFETY: Loads the standard arrow cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let wnd_class = WNDCLASSW {
        lpfnWndProc: Some(ui_wnd_proc),
        hInstance: hinstance,
        hCursor: cursor,
        hbrBackground: bg_brush.0,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Registers settings window class with static WndProc.
    let _ = unsafe { RegisterClassW(&raw const wnd_class) };

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    // SAFETY: Creates the standalone settings window.
    let raw_hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            560,
            555,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .context("CreateWindowExW failed for settings window")?;
    let hwnd = OwnedHwnd::new(raw_hwnd).context("CreateWindowExW returned null HWND")?;

    let controls = build_controls(hwnd.raw(), hinstance, ui_font.0, &config)?;
    let state = Box::new(RefCell::new(UiState {
        config_path,
        config,
        controls,
    }));
    let state_ptr = Box::into_raw(state);
    // SAFETY: `state_ptr` stays valid until after GetMessageW finishes and GWLP_USERDATA is cleared.
    unsafe { SetWindowLongPtrW(hwnd.raw(), GWLP_USERDATA, state_ptr as isize) };

    if smoke_test {
        // SAFETY: Posts immediate close in headless smoke-test mode.
        let _ = unsafe { PostMessageW(Some(hwnd.raw()), WM_APP_SMOKE_QUIT, WPARAM(0), LPARAM(0)) };
    } else {
        // SAFETY: Shows the settings window to the user.
        let _ = unsafe { ShowWindow(hwnd.raw(), SW_SHOW) };
    }

    let mut msg = MSG::default();
    loop {
        // SAFETY: Standard blocking Win32 message loop.
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: Standard Win32 keyboard/command dispatch.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }

    // SAFETY: Message loop has exited; detach pointer and reclaim Box before dropping HWND/GDI.
    unsafe {
        SetWindowLongPtrW(hwnd.raw(), GWLP_USERDATA, 0);
        drop(Box::from_raw(state_ptr));
    }
    drop(hwnd);
    drop(ui_font);
    drop(bg_brush);
    Ok(())
}

fn build_controls(
    parent: HWND,
    hinstance: HINSTANCE,
    font: HFONT,
    cfg: &WispConfig,
) -> Result<UiControls> {
    // 1. Wallpaper group
    create_group(
        parent,
        hinstance,
        font,
        "Live Wallpaper (Hardware Video-Only, Zero Audio)",
        14,
        10,
        515,
        110,
    )?;
    let wp_enable = create_checkbox(
        parent,
        hinstance,
        font,
        "Enable video wallpaper",
        28,
        34,
        200,
        22,
        ID_WALLPAPER_ENABLE,
        cfg.wallpaper.enabled,
    )?;
    create_label(parent, hinstance, font, "Scale:", 280, 36, 46, 20)?;
    let wp_scale = create_combo(
        parent,
        hinstance,
        font,
        330,
        32,
        120,
        110,
        ID_WALLPAPER_SCALE,
        &SCALES.map(|(n, _)| n),
        scale_to_index(cfg.wallpaper.scale),
    )?;
    create_label(parent, hinstance, font, "Video:", 28, 68, 48, 20)?;
    let wp_path = create_edit(
        parent,
        hinstance,
        font,
        &cfg.wallpaper.video_path,
        80,
        64,
        345,
        24,
        ID_WALLPAPER_PATH,
    )?;
    create_button(
        parent,
        hinstance,
        font,
        "Browse...",
        432,
        63,
        82,
        26,
        ID_WALLPAPER_BROWSE,
        false,
    )?;

    // 2. Taskbar group
    create_group(
        parent,
        hinstance,
        font,
        "Taskbar Appearance (Event-Driven)",
        14,
        128,
        515,
        112,
    )?;
    let tb_enable = create_checkbox(
        parent,
        hinstance,
        font,
        "Enable taskbar effects",
        28,
        150,
        190,
        22,
        ID_TASKBAR_ENABLE,
        cfg.taskbar.enabled,
    )?;
    let tb_hide_border = create_checkbox(
        parent,
        hinstance,
        font,
        "Hide taskbar border",
        240,
        150,
        180,
        22,
        ID_TASKBAR_HIDE_BORDER,
        cfg.taskbar.hide_border,
    )?;
    create_label(parent, hinstance, font, "Desktop:", 28, 182, 68, 20)?;
    let tb_desktop_style = create_combo(
        parent,
        hinstance,
        font,
        100,
        178,
        105,
        130,
        ID_TASKBAR_DESKTOP_STYLE,
        &STYLES.map(|(n, _)| n),
        style_to_index(cfg.taskbar.desktop.style),
    )?;
    let tb_desktop_color = create_edit(
        parent,
        hinstance,
        font,
        &cfg.taskbar.desktop.color,
        212,
        178,
        105,
        24,
        ID_TASKBAR_DESKTOP_COLOR,
    )?;
    create_label(parent, hinstance, font, "Maximized:", 28, 210, 68, 20)?;
    let tb_max_style = create_combo(
        parent,
        hinstance,
        font,
        100,
        206,
        105,
        130,
        ID_TASKBAR_MAX_STYLE,
        &STYLES.map(|(n, _)| n),
        style_to_index(cfg.taskbar.maximized_window.style),
    )?;
    let tb_max_color = create_edit(
        parent,
        hinstance,
        font,
        &cfg.taskbar.maximized_window.color,
        212,
        206,
        105,
        24,
        ID_TASKBAR_MAX_COLOR,
    )?;

    // 3. Volume group
    create_group(
        parent,
        hinstance,
        font,
        "Taskbar Scroll-to-Volume (Core Audio)",
        14,
        248,
        515,
        66,
    )?;
    let vol_enable = create_checkbox(
        parent,
        hinstance,
        font,
        "Enable scroll volume",
        28,
        274,
        160,
        22,
        ID_VOLUME_ENABLE,
        cfg.volume.enabled,
    )?;
    create_label(parent, hinstance, font, "Step (%):", 200, 276, 60, 20)?;
    let vol_step = create_edit(
        parent,
        hinstance,
        font,
        &format!("{:.1}", cfg.volume.step_percent),
        264,
        272,
        55,
        24,
        ID_VOLUME_STEP,
    )?;
    let vol_unhook = create_checkbox(
        parent,
        hinstance,
        font,
        "Unhook in games",
        336,
        274,
        170,
        22,
        ID_VOLUME_UNHOOK,
        cfg.volume.unhook_when_paused,
    )?;

    // 4. Pause group
    create_group(
        parent,
        hinstance,
        font,
        "Absolute Auto-Pause (0% CPU/GPU)",
        14,
        322,
        515,
        76,
    )?;
    let pause_enable = create_checkbox(
        parent,
        hinstance,
        font,
        "Enable auto-pause",
        28,
        344,
        160,
        22,
        ID_PAUSE_ENABLE,
        cfg.pause.enabled,
    )?;
    let pause_fullscreen = create_checkbox(
        parent,
        hinstance,
        font,
        "Pause on Fullscreen / Borderless",
        210,
        344,
        260,
        22,
        ID_PAUSE_FULLSCREEN,
        cfg.pause.pause_on_fullscreen || cfg.pause.pause_on_borderless,
    )?;
    let pause_lock = create_checkbox(
        parent,
        hinstance,
        font,
        "Pause on Lock Screen",
        28,
        370,
        170,
        22,
        ID_PAUSE_LOCK,
        cfg.pause.pause_on_lock_screen,
    )?;
    let pause_battery = create_checkbox(
        parent,
        hinstance,
        font,
        "Pause on Battery Saver",
        210,
        370,
        200,
        22,
        ID_PAUSE_BATTERY,
        cfg.pause.pause_on_battery_saver,
    )?;

    // 5. Safe Tweaks group
    create_group(
        parent,
        hinstance,
        font,
        "Safe Shell Tweaks (Opt-In, Clean Restore)",
        14,
        406,
        515,
        62,
    )?;
    let tweaks_enable = create_checkbox(
        parent,
        hinstance,
        font,
        "Enable tweaks",
        28,
        432,
        130,
        22,
        ID_TWEAKS_ENABLE,
        cfg.tweaks.enabled,
    )?;
    let tweaks_autohide = create_checkbox(
        parent,
        hinstance,
        font,
        "Smart Auto-Hide",
        175,
        432,
        145,
        22,
        ID_TWEAKS_AUTOHIDE,
        cfg.tweaks.smart_autohide,
    )?;
    let tweaks_hide_tb = create_checkbox(
        parent,
        hinstance,
        font,
        "Hide Taskbar",
        340,
        432,
        135,
        22,
        ID_TWEAKS_HIDE_TB,
        cfg.tweaks.hide_taskbar,
    )?;

    // 6. Action buttons
    create_button(
        parent,
        hinstance,
        font,
        "Save & Apply",
        308,
        478,
        110,
        30,
        ID_BTN_SAVE,
        true,
    )?;
    create_button(
        parent,
        hinstance,
        font,
        "Close",
        426,
        478,
        102,
        30,
        ID_BTN_CLOSE,
        false,
    )?;

    Ok(UiControls {
        wp_enable,
        wp_path,
        wp_scale,
        tb_enable,
        tb_hide_border,
        tb_desktop_style,
        tb_desktop_color,
        tb_max_style,
        tb_max_color,
        vol_enable,
        vol_step,
        vol_unhook,
        pause_enable,
        pause_fullscreen,
        pause_lock,
        pause_battery,
        tweaks_enable,
        tweaks_autohide,
        tweaks_hide_tb,
    })
}

unsafe extern "system" fn ui_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: GWLP_USERDATA stores 0 or a valid `*const RefCell<UiState>` owned by this thread.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<UiState>;

    match msg {
        WM_APP_SMOKE_QUIT | WM_CLOSE | WM_DESTROY => {
            // SAFETY: Ends the settings process message loop cleanly.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        WM_COMMAND if !ptr.is_null() => {
            let cmd = (wparam.0 & 0xFFFF) as isize;
            // SAFETY: `ptr` is valid for the duration of the window lifetime.
            let cell = unsafe { &*ptr };
            match cmd {
                ID_WALLPAPER_BROWSE => {
                    if let Some(chosen) = open_video_file_dialog(hwnd) {
                        let st = cell.borrow();
                        let wide = wide_null(&chosen);
                        // SAFETY: Sets the chosen video path into the Edit control.
                        let _ =
                            unsafe { SetWindowTextW(st.controls.wp_path, PCWSTR(wide.as_ptr())) };
                    }
                    return LRESULT(0);
                }
                ID_BTN_SAVE => {
                    let mut st = cell.borrow_mut();
                    match read_controls_into_config(&st.controls, &st.config) {
                        Ok(updated) => match updated.save_atomic(&st.config_path) {
                            Ok(()) => {
                                st.config = updated;
                                show_message(
                                    hwnd,
                                    "wisp — Saved",
                                    &format!(
                                        "Saved '{}' atomically.\nwisp daemon will hot-reload automatically.",
                                        st.config_path.display()
                                    ),
                                    false,
                                );
                            }
                            Err(err) => {
                                show_message(hwnd, "wisp — Save Error", &err.to_string(), true);
                            }
                        },
                        Err(err) => {
                            show_message(hwnd, "wisp — Validation Error", &err.to_string(), true);
                        }
                    }
                    return LRESULT(0);
                }
                ID_BTN_CLOSE => {
                    // SAFETY: Exits the settings process, freeing 100% of its RAM.
                    unsafe { PostQuitMessage(0) };
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        _ => {}
    }

    // SAFETY: Standard Win32 fallback window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn read_controls_into_config(ctrl: &UiControls, base: &WispConfig) -> Result<WispConfig> {
    let mut cfg = base.clone();

    cfg.wallpaper.enabled = is_checked(ctrl.wp_enable);
    cfg.wallpaper.video_path = read_text(ctrl.wp_path).trim().to_string();
    cfg.wallpaper.scale = index_to_scale(combo_sel(ctrl.wp_scale));

    cfg.taskbar.enabled = is_checked(ctrl.tb_enable);
    cfg.taskbar.hide_border = is_checked(ctrl.tb_hide_border);
    cfg.taskbar.desktop.style = index_to_style(combo_sel(ctrl.tb_desktop_style));
    cfg.taskbar.desktop.color = read_text(ctrl.tb_desktop_color).trim().to_string();
    cfg.taskbar.maximized_window.style = index_to_style(combo_sel(ctrl.tb_max_style));
    cfg.taskbar.maximized_window.color = read_text(ctrl.tb_max_color).trim().to_string();

    cfg.volume.enabled = is_checked(ctrl.vol_enable);
    let step_raw = read_text(ctrl.vol_step);
    cfg.volume.step_percent = step_raw
        .trim()
        .parse::<f32>()
        .with_context(|| format!("invalid volume step '{step_raw}'"))?;
    cfg.volume.unhook_when_paused = is_checked(ctrl.vol_unhook);

    cfg.pause.enabled = is_checked(ctrl.pause_enable);
    let pause_fs = is_checked(ctrl.pause_fullscreen);
    cfg.pause.pause_on_fullscreen = pause_fs;
    cfg.pause.pause_on_borderless = pause_fs;
    cfg.pause.pause_on_lock_screen = is_checked(ctrl.pause_lock);
    cfg.pause.pause_on_battery_saver = is_checked(ctrl.pause_battery);

    cfg.tweaks.enabled = is_checked(ctrl.tweaks_enable);
    cfg.tweaks.smart_autohide = is_checked(ctrl.tweaks_autohide);
    cfg.tweaks.hide_taskbar = is_checked(ctrl.tweaks_hide_tb);

    cfg.validate()?;
    Ok(cfg)
}

fn open_video_file_dialog(owner: HWND) -> Option<String> {
    let mut file_buf = [0u16; 512];
    let filter: Vec<u16> = "Video Files (*.mp4;*.mkv;*.webm;*.mov)\0*.mp4;*.mkv;*.webm;*.mov\0All Files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    // SAFETY: `ofn` holds valid UTF-16 filter and writable file buffer; OFN_NOCHANGEDIR preserves CWD.
    if unsafe { GetOpenFileNameW(&raw mut ofn) }.as_bool() {
        let len = file_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(file_buf.len());
        Some(String::from_utf16_lossy(&file_buf[..len]))
    } else {
        None
    }
}

fn show_message(owner: HWND, title: &str, body: &str, is_error: bool) {
    let t = wide_null(title);
    let b = wide_null(body);
    let flags = MB_OK
        | if is_error {
            MB_ICONERROR
        } else {
            MB_ICONINFORMATION
        };
    // SAFETY: Displays a standard Win32 message box owned by `owner`.
    unsafe {
        let _ = MessageBoxW(Some(owner), PCWSTR(b.as_ptr()), PCWSTR(t.as_ptr()), flags);
    }
}

#[allow(clippy::too_many_arguments)]
fn create_child(
    parent: HWND,
    hinstance: HINSTANCE,
    font: HFONT,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: isize,
) -> Result<HWND> {
    let cls = wide_null(class);
    let label_wide = wide_null(text);
    // SAFETY: Creates a child control belonging to `parent` (auto-destroyed when `parent` is destroyed).
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(cls.as_ptr()),
            PCWSTR(label_wide.as_ptr()),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w,
            h,
            Some(parent),
            Some(HMENU(id as *mut core::ffi::c_void)),
            Some(hinstance),
            None,
        )
    }
    .with_context(|| format!("failed to create child control '{class}'"))?;

    // SAFETY: Applies the UI font to the child control.
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
    }
    Ok(hwnd)
}

#[allow(clippy::too_many_arguments)]
fn create_group(
    parent: HWND,
    h: HINSTANCE,
    font: HFONT,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    ht: i32,
) -> Result<HWND> {
    create_child(
        parent,
        h,
        font,
        "BUTTON",
        text,
        WINDOW_STYLE(BS_GROUPBOX as u32),
        x,
        y,
        w,
        ht,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_label(
    parent: HWND,
    h: HINSTANCE,
    font: HFONT,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    ht: i32,
) -> Result<HWND> {
    create_child(
        parent,
        h,
        font,
        "STATIC",
        text,
        WINDOW_STYLE(0),
        x,
        y,
        w,
        ht,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_checkbox(
    parent: HWND,
    h: HINSTANCE,
    font: HFONT,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    ht: i32,
    id: isize,
    checked: bool,
) -> Result<HWND> {
    let hwnd = create_child(
        parent,
        h,
        font,
        "BUTTON",
        text,
        WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP,
        x,
        y,
        w,
        ht,
        id,
    )?;
    // SAFETY: Sets initial check state on the checkbox control.
    unsafe {
        let _ = SendMessageW(
            hwnd,
            BM_SETCHECK,
            Some(WPARAM(usize::from(checked))),
            Some(LPARAM(0)),
        );
    }
    Ok(hwnd)
}

#[allow(clippy::too_many_arguments)]
fn create_edit(
    parent: HWND,
    h: HINSTANCE,
    font: HFONT,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    ht: i32,
    id: isize,
) -> Result<HWND> {
    create_child(
        parent,
        h,
        font,
        "EDIT",
        text,
        WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
        x,
        y,
        w,
        ht,
        id,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_button(
    parent: HWND,
    h: HINSTANCE,
    font: HFONT,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    ht: i32,
    id: isize,
    default: bool,
) -> Result<HWND> {
    let bs = if default {
        BS_DEFPUSHBUTTON
    } else {
        BS_PUSHBUTTON
    };
    create_child(
        parent,
        h,
        font,
        "BUTTON",
        text,
        WINDOW_STYLE(bs as u32) | WS_TABSTOP,
        x,
        y,
        w,
        ht,
        id,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_combo(
    parent: HWND,
    h: HINSTANCE,
    font: HFONT,
    x: i32,
    y: i32,
    w: i32,
    ht: i32,
    id: isize,
    items: &[&str],
    selected: usize,
) -> Result<HWND> {
    let hwnd = create_child(
        parent,
        h,
        font,
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST as u32) | WS_TABSTOP,
        x,
        y,
        w,
        ht,
        id,
    )?;
    for item in items {
        let wide = wide_null(item);
        // SAFETY: Adds a NUL-terminated UTF-16 item string to the ComboBox.
        unsafe {
            let _ = SendMessageW(
                hwnd,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(wide.as_ptr() as isize)),
            );
        }
    }
    // SAFETY: Selects initial index in ComboBox.
    unsafe {
        let _ = SendMessageW(hwnd, CB_SETCURSEL, Some(WPARAM(selected)), Some(LPARAM(0)));
    }
    Ok(hwnd)
}

fn is_checked(hwnd: HWND) -> bool {
    // SAFETY: Queries checkbox state.
    unsafe { SendMessageW(hwnd, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))) }.0 == 1
}

fn combo_sel(hwnd: HWND) -> usize {
    // SAFETY: Queries active ComboBox selection index.
    let idx = unsafe { SendMessageW(hwnd, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0;
    usize::try_from(idx).unwrap_or(0)
}

fn read_text(hwnd: HWND) -> String {
    // SAFETY: Reads UTF-16 text length and contents from an Edit control.
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    // SAFETY: `buf` is sized to `len + 1` UTF-16 code units matching GetWindowTextLengthW.
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..copied.max(0) as usize])
}

fn style_to_index(style: TaskbarStyle) -> usize {
    STYLES.iter().position(|(_, s)| *s == style).unwrap_or(0)
}

fn index_to_style(idx: usize) -> TaskbarStyle {
    STYLES.get(idx).map_or(TaskbarStyle::Clear, |(_, s)| *s)
}

fn scale_to_index(scale: ScaleMode) -> usize {
    SCALES.iter().position(|(_, s)| *s == scale).unwrap_or(0)
}

fn index_to_scale(idx: usize) -> ScaleMode {
    SCALES.get(idx).map_or(ScaleMode::Fill, |(_, s)| *s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_style_and_scale_indices_bijectively() {
        for (_, style) in STYLES {
            assert_eq!(index_to_style(style_to_index(style)), style);
        }
        for (_, scale) in SCALES {
            assert_eq!(index_to_scale(scale_to_index(scale)), scale);
        }
    }

    #[test]
    fn parses_ui_cli_flags() {
        let args = parse_args([
            "wisp-ui".to_string(),
            "--config".to_string(),
            "test.toml".to_string(),
            "--smoke-test".to_string(),
        ])
        .unwrap();
        assert_eq!(args.config_path, PathBuf::from("test.toml"));
        assert!(args.smoke_test);
    }
}

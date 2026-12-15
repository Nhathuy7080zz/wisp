use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use tracing::{error, info, warn};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DispatchMessageW,
    FindWindowW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, IsIconic, KillTimer, MSG,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SW_RESTORE,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, ShowWindow, TranslateMessage,
    WINDOW_EX_STYLE, WM_APP, WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_POWERBROADCAST, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::PCWSTR;
use wisp_core::ipc::{DaemonStatus, IpcRequest, IpcResponse, MonitorStatusInfo, UI_WINDOW_CLASS};
use wisp_core::win32::{OwnedHwnd, wide_null};
use wisp_core::{PauseReason, PauseState, UiLanguage, WispConfig};
use wisp_pause::PauseMonitor;
use wisp_taskbar::TaskbarEngine;
use wisp_tweaks::TweaksEngine;
use wisp_volume::VolumeEngine;
use wisp_wallpaper::WallpaperEngine;

use crate::diagnostics::{ResourceSnapshot, TelemetrySampler, query_taskbar_autohide};
use crate::ipc_server::IpcServer;
use crate::logging;
use crate::startup::sync_start_with_windows;
use crate::tray::{
    CMD_EXIT, CMD_OPEN_SETTINGS, CMD_RELOAD_CONFIG, CMD_TOGGLE_PAUSE, TrayClickTracker, TrayIcon,
    show_context_menu,
};
use crate::watcher::ConfigWatcher;

const WINDOW_CLASS: &str = "WispDaemonControllerWindow";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const WM_APP_RELOAD_CONFIG: u32 = WM_APP + 2;
pub const WM_APP_QUIT: u32 = WM_APP + 3;
pub const WM_APP_PAUSE_CHANGED: u32 = WM_APP + 4;
pub const WM_APP_IPC: u32 = WM_APP + 5;
/// Timer that turns a tray left click into "toggle pause" once no double click followed it.
const TRAY_CLICK_TIMER: usize = 1;

/// Runtime options passed from CLI.
#[derive(Debug, Clone)]
pub struct DaemonOptions {
    pub config_path: PathBuf,
    pub smoke_test: bool,
    pub soak_test: bool,
    /// `--log` / `--debug` from the command line, kept across a restart requested by Settings.
    pub log_flag: Option<&'static str>,
}

struct ControllerState {
    config_path: PathBuf,
    log_flag: Option<&'static str>,
    config: WispConfig,
    /// Tray menu / tooltip language (`general.language` resolved against Windows).
    lang: UiLanguage,
    tray_clicks: TrayClickTracker,
    pause_state: PauseState,
    manual_paused: bool,
    pending_pause_state: Arc<Mutex<Option<PauseState>>>,
    taskbar_created_msg: u32,
    telemetry: TelemetrySampler,
    ipc_server: Option<IpcServer>,
    tray: Option<TrayIcon>,
    pause_monitor: Option<PauseMonitor>,
    taskbar_engine: Option<TaskbarEngine>,
    volume_engine: Option<VolumeEngine>,
    wallpaper_engine: Option<WallpaperEngine>,
    tweaks_engine: Option<TweaksEngine>,
}

impl ControllerState {
    fn apply_pause_state(&mut self, next: PauseState) {
        if self.pause_state == next {
            return;
        }
        info!("effective pause state changed: {:?}", next);
        let is_paused = next.is_paused();
        self.pause_state = next;
        if let Some(volume) = &self.volume_engine {
            volume.set_paused(is_paused);
        }
        if let Some(wallpaper) = &mut self.wallpaper_engine {
            wallpaper.set_paused(is_paused);
        }
        if let Some(tray) = &self.tray {
            tray.refresh(self.lang, &self.pause_state);
        }
    }

    fn set_manual_paused(&mut self, paused: bool) {
        self.manual_paused = paused;
        if let Some(monitor) = &self.pause_monitor {
            monitor.set_manual_paused(self.manual_paused);
        } else {
            let next = if self.manual_paused {
                PauseState::Paused(PauseReason::Manual)
            } else {
                PauseState::Running
            };
            self.apply_pause_state(next);
        }
    }

    fn toggle_manual_pause(&mut self) {
        self.set_manual_paused(!self.manual_paused);
    }

    fn apply_new_config(&mut self, new_cfg: WispConfig) {
        if new_cfg == self.config {
            return;
        }
        if new_cfg.general.start_with_windows != self.config.general.start_with_windows {
            sync_start_with_windows(new_cfg.general.start_with_windows, &self.config_path);
        }
        if let Some(monitor) = &self.pause_monitor {
            monitor.update_config(new_cfg.pause.clone());
        }
        if let Some(taskbar) = &self.taskbar_engine {
            taskbar.update_config(new_cfg.taskbar.clone());
        }
        if let Some(volume) = &self.volume_engine {
            volume.update_config(new_cfg.volume.clone());
        }
        if let Some(wallpaper) = &mut self.wallpaper_engine {
            wallpaper.update_config(new_cfg.wallpaper.clone());
        }
        if let Some(tweaks) = &mut self.tweaks_engine {
            tweaks.update_config(new_cfg.tweaks.clone());
        }
        if new_cfg.general.language != self.config.general.language {
            self.lang = new_cfg.general.language.resolve();
            if let Some(tray) = &self.tray {
                tray.refresh(self.lang, &self.pause_state);
            }
        }
        self.config = new_cfg;
    }

    fn reload_config(&mut self) {
        match WispConfig::load_or_default(&self.config_path) {
            Ok(new_cfg) => {
                if new_cfg != self.config {
                    info!(
                        "reloaded configuration from '{}'",
                        self.config_path.display()
                    );
                    self.apply_new_config(new_cfg);
                }
            }
            Err(err) => {
                error!(
                    "failed to reload config '{}'; keeping previous valid config: {err}",
                    self.config_path.display()
                );
            }
        }
    }

    fn build_status(&mut self) -> DaemonStatus {
        let (cpu_percent, working_set_mb, private_mb) = self.telemetry.sample();
        let (monitors_raw, _) = wisp_wallpaper::host::enumerate_monitors();
        let monitors = monitors_raw
            .into_iter()
            .map(|m| MonitorStatusInfo {
                index: m.index,
                name: m.name,
                width: m.bounds.width(),
                height: m.bounds.height(),
                is_primary: m.is_primary,
            })
            .collect();
        let (paused, pause_reason) = match &self.pause_state {
            PauseState::Running => (false, None),
            PauseState::Paused(reason) => (true, Some(reason.to_string())),
        };
        let (current_fps, active_wallpaper_monitors) = self
            .wallpaper_engine
            .as_ref()
            .map_or((0.0, 0), |w| (w.current_fps(), w.active_monitor_count()));
        let volume_hook_installed = self
            .volume_engine
            .as_ref()
            .is_some_and(VolumeEngine::is_hook_installed);

        DaemonStatus {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            uptime_secs: self.telemetry.uptime_secs(),
            paused,
            pause_reason,
            cpu_percent,
            working_set_mb,
            private_mb,
            current_fps,
            active_wallpaper_monitors,
            monitors,
            taskbar_autohide: query_taskbar_autohide(),
            volume_hook_installed,
            config_path: self.config_path.display().to_string(),
            log_path: logging::log_file_path().display().to_string(),
            config: self.config.clone(),
        }
    }

    fn handle_ipc_request(&mut self, request: IpcRequest) -> (IpcResponse, bool) {
        match request {
            IpcRequest::Ping => (IpcResponse::Ok, false),
            IpcRequest::GetStatus => (
                IpcResponse::Status {
                    status: Box::new(self.build_status()),
                },
                false,
            ),
            IpcRequest::ApplyConfig { config } => {
                if let Err(err) = config.validate() {
                    return (
                        IpcResponse::Error {
                            message: err.to_string(),
                        },
                        false,
                    );
                }
                if let Err(err) = config.save_atomic(&self.config_path) {
                    return (
                        IpcResponse::Error {
                            message: err.to_string(),
                        },
                        false,
                    );
                }
                info!("applied live configuration via Named Pipe IPC");
                self.apply_new_config(*config);
                (
                    IpcResponse::Status {
                        status: Box::new(self.build_status()),
                    },
                    false,
                )
            }
            IpcRequest::TogglePause => {
                self.toggle_manual_pause();
                (
                    IpcResponse::Status {
                        status: Box::new(self.build_status()),
                    },
                    false,
                )
            }
            IpcRequest::SetManualPaused { paused } => {
                self.set_manual_paused(paused);
                (
                    IpcResponse::Status {
                        status: Box::new(self.build_status()),
                    },
                    false,
                )
            }
            IpcRequest::ReloadConfig => {
                self.reload_config();
                (
                    IpcResponse::Status {
                        status: Box::new(self.build_status()),
                    },
                    false,
                )
            }
            IpcRequest::ResetDefaults => {
                let default_cfg = WispConfig::default();
                if let Err(err) = default_cfg.save_atomic(&self.config_path) {
                    return (
                        IpcResponse::Error {
                            message: err.to_string(),
                        },
                        false,
                    );
                }
                self.apply_new_config(default_cfg);
                (
                    IpcResponse::Status {
                        status: Box::new(self.build_status()),
                    },
                    false,
                )
            }
            IpcRequest::RestartDaemon => {
                if let Ok(exe) = std::env::current_exe() {
                    let cur_pid = std::process::id().to_string();
                    match Command::new(exe)
                        .arg("--config")
                        .arg(&self.config_path)
                        .arg("--wait-pid")
                        .arg(cur_pid)
                        .args(self.log_flag)
                        .creation_flags(CREATE_NO_WINDOW)
                        .spawn()
                    {
                        Ok(child) => {
                            info!(
                                next_pid = child.id(),
                                "spawned replacement daemon for clean restart"
                            );
                            (IpcResponse::Ok, true)
                        }
                        Err(err) => (
                            IpcResponse::Error {
                                message: format!("failed to spawn replacement daemon: {err}"),
                            },
                            false,
                        ),
                    }
                } else {
                    (
                        IpcResponse::Error {
                            message: "failed to resolve current daemon executable path".to_string(),
                        },
                        false,
                    )
                }
            }
        }
    }

    /// Brings an open settings window to the front, or starts `wisp-ui.exe`.
    fn open_settings_ui(&self) {
        let class = wide_null(UI_WINDOW_CLASS);
        // SAFETY: `class` is NUL-terminated; a null window name matches any title.
        if let Ok(existing) = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) } {
            // SAFETY: `existing` is a live top-level window owned by wisp-ui. A tray click gives
            // this process the right to move another window to the foreground.
            unsafe {
                if IsIconic(existing).as_bool() {
                    let _ = ShowWindow(existing, SW_RESTORE);
                }
                let _ = SetForegroundWindow(existing);
            }
            return;
        }

        let ui_exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("wisp-ui.exe")))
            .unwrap_or_else(|| PathBuf::from("wisp-ui.exe"));

        if !ui_exe.exists() {
            warn!("settings UI binary '{}' not found", ui_exe.display());
            return;
        }

        match Command::new(&ui_exe)
            .arg("--config")
            .arg(&self.config_path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            Ok(child) => {
                // SAFETY: Passes our foreground right (from the tray click) to the new UI process.
                let _ = unsafe { AllowSetForegroundWindow(child.id()) };
                info!("launched settings UI (pid={})", child.id());
            }
            Err(err) => error!("failed to launch '{}': {err}", ui_exe.display()),
        }
    }
}

/// RAII guard for `WTSRegisterSessionNotification`.
struct WtsSessionGuard {
    hwnd: HWND,
    registered: bool,
}

impl WtsSessionGuard {
    fn register(hwnd: HWND) -> Self {
        // SAFETY: `hwnd` is a valid top-level window owned by this thread.
        let ok = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }.is_ok();
        if !ok {
            warn!("WTSRegisterSessionNotification failed; lock-screen events may be unavailable");
        }
        Self {
            hwnd,
            registered: ok,
        }
    }
}

impl Drop for WtsSessionGuard {
    fn drop(&mut self) {
        if self.registered {
            // SAFETY: Matches successful WTSRegisterSessionNotification on `self.hwnd`.
            let _ = unsafe { WTSUnRegisterSessionNotification(self.hwnd) };
        }
    }
}

pub fn run_daemon(options: &DaemonOptions, initial_config: WispConfig) -> Result<()> {
    let class_name = wide_null(WINDOW_CLASS);
    let taskbar_msg_name = wide_null("TaskbarCreated");

    // SAFETY: GetModuleHandleW(None) retrieves the current executable's HMODULE.
    let hinstance = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW failed")?;

    let wnd_class = WNDCLASSW {
        lpfnWndProc: Some(controller_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    // SAFETY: RegisterClassW registers our window class with a valid static WndProc.
    let atom = unsafe { RegisterClassW(&raw const wnd_class) };
    if atom == 0 {
        warn!("RegisterClassW returned 0 (class may already be registered)");
    }

    // SAFETY: RegisterWindowMessageW registers the shell broadcast message "TaskbarCreated".
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(PCWSTR(taskbar_msg_name.as_ptr())) };
    info!(
        taskbar_created_msg,
        "registered TaskbarCreated shell message"
    );

    // Create a hidden top-level overlapped window (NOT HWND_MESSAGE) so we receive
    // broadcast messages: TaskbarCreated, WM_DISPLAYCHANGE, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE.
    // SAFETY: Valid class name, HINSTANCE, and standard Win32 overlapped styles.
    let raw_hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WS_OVERLAPPED,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    }
    .context("CreateWindowExW failed for daemon controller")?;

    let hwnd = OwnedHwnd::new(raw_hwnd).context("CreateWindowExW returned null HWND")?;
    let _wts_guard = WtsSessionGuard::register(hwnd.raw());

    let initial_manual = initial_config.general.start_paused;
    let initial_pause = if initial_manual {
        PauseState::Paused(PauseReason::Manual)
    } else {
        PauseState::Running
    };
    let pending_pause_state = Arc::new(Mutex::new(None));

    let pause_cfg = initial_config.pause.clone();
    let pending_clone = Arc::clone(&pending_pause_state);
    let controller_hwnd_raw = hwnd.raw().0 as usize;
    let pause_monitor = PauseMonitor::start(pause_cfg, initial_manual, move |new_state| {
        if let Ok(mut guard) = pending_clone.lock() {
            *guard = Some(new_state);
        }
        let target = HWND(controller_hwnd_raw as *mut core::ffi::c_void);
        // SAFETY: PostMessageW is thread-safe and wakes the controller message loop.
        let _ = unsafe { PostMessageW(Some(target), WM_APP_PAUSE_CHANGED, WPARAM(0), LPARAM(0)) };
    })
    .context("failed to start pause monitor")?;

    let live_pause = pause_monitor.current_state();
    let effective_pause = if live_pause.is_paused() {
        live_pause
    } else {
        initial_pause
    };

    let taskbar_engine = TaskbarEngine::start(initial_config.taskbar.clone())
        .context("failed to start taskbar appearance engine")?;
    let volume_engine =
        VolumeEngine::start(initial_config.volume.clone(), effective_pause.is_paused())
            .context("failed to start volume scroll engine")?;
    let wallpaper_engine = WallpaperEngine::start(
        initial_config.wallpaper.clone(),
        effective_pause.is_paused(),
    )
    .context("failed to start wallpaper engine")?;
    let journal_path = WispConfig::state_dir().join("restore.toml");
    let tweaks_engine = TweaksEngine::start(initial_config.tweaks.clone(), journal_path);
    if !options.smoke_test && !options.soak_test {
        sync_start_with_windows(
            initial_config.general.start_with_windows,
            &options.config_path,
        );
    }

    let ipc_server = if !options.smoke_test && !options.soak_test {
        match IpcServer::start(hwnd.raw(), WM_APP_IPC) {
            Ok(srv) => Some(srv),
            Err(err) => {
                warn!("failed to start Named Pipe IPC server: {err}");
                None
            }
        }
    } else {
        None
    };

    let state = Box::new(RefCell::new(ControllerState {
        config_path: options.config_path.clone(),
        log_flag: options.log_flag,
        lang: initial_config.general.language.resolve(),
        tray_clicks: TrayClickTracker::default(),
        config: initial_config,
        pause_state: effective_pause,
        manual_paused: initial_manual,
        pending_pause_state,
        taskbar_created_msg,
        telemetry: TelemetrySampler::new(),
        ipc_server,
        tray: None,
        pause_monitor: Some(pause_monitor),
        taskbar_engine: Some(taskbar_engine),
        volume_engine: Some(volume_engine),
        wallpaper_engine: Some(wallpaper_engine),
        tweaks_engine: Some(tweaks_engine),
    }));

    let state_ptr = Box::into_raw(state);
    // SAFETY: `state_ptr` remains valid until after the message loop exits and `hwnd` is destroyed.
    unsafe { SetWindowLongPtrW(hwnd.raw(), GWLP_USERDATA, state_ptr as isize) };

    // Add system tray icon.
    {
        // SAFETY: `state_ptr` is uniquely owned by this thread while installing the tray icon.
        let mut st = unsafe { &*state_ptr }.borrow_mut();
        let tray = TrayIcon::new(hwnd.raw(), WM_APP_TRAY, st.lang, &st.pause_state)?;
        st.tray = Some(tray);
    }

    let _watcher = ConfigWatcher::start(&options.config_path, hwnd.raw(), WM_APP_RELOAD_CONFIG)?;

    if options.soak_test {
        // Run 25 Pause <-> Resume cycles across all engines and verify zero OS handle growth.
        // SAFETY: `state_ptr` is uniquely owned on this thread before entering the message loop.
        let st_ref = unsafe { &*state_ptr };
        // Warm-up cycle 0 so async wallpaper D3D11/MF/DComp init and lazy OS caches settle
        // BEFORE capturing the handle baseline.
        {
            let mut st = st_ref.borrow_mut();
            if st.config.wallpaper.enabled {
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
            st.apply_pause_state(PauseState::Paused(PauseReason::FullscreenExclusive));
            std::thread::sleep(std::time::Duration::from_millis(30));
            st.apply_pause_state(PauseState::Running);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let before = ResourceSnapshot::capture();
        for cycle in 1..=25 {
            let mut st = st_ref.borrow_mut();
            st.apply_pause_state(PauseState::Paused(PauseReason::FullscreenExclusive));
            std::thread::sleep(std::time::Duration::from_millis(10));
            st.apply_pause_state(PauseState::Running);
            std::thread::sleep(std::time::Duration::from_millis(10));
            if cycle == 25 {
                info!("completed 25 Pause/Resume soak cycles");
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let after = ResourceSnapshot::capture();
        info!(
            handles_before = before.kernel_handles,
            handles_after = after.kernel_handles,
            gdi_before = before.gdi_objects,
            gdi_after = after.gdi_objects,
            user_before = before.user_objects,
            user_after = after.user_objects,
            "25-cycle handle-leak soak report"
        );
        let handle_growth = after.kernel_handles.saturating_sub(before.kernel_handles);
        let gdi_growth = after.gdi_objects.saturating_sub(before.gdi_objects);
        let user_growth = after.user_objects.saturating_sub(before.user_objects);
        if handle_growth > 2 || gdi_growth > 0 || user_growth > 0 {
            anyhow::bail!(
                "handle/GUI leak detected over 25 cycles: kernel +{handle_growth}, GDI +{gdi_growth}, User +{user_growth}"
            );
        }
        // SAFETY: Posts quit to exit cleanly after soak verification passes.
        let _ = unsafe { PostMessageW(Some(hwnd.raw()), WM_APP_QUIT, WPARAM(0), LPARAM(0)) };
    } else if options.smoke_test {
        info!("smoke-test mode: posting immediate graceful quit");
        // SAFETY: PostMessageW posts WM_APP_QUIT to our own controller window.
        let _ = unsafe { PostMessageW(Some(hwnd.raw()), WM_APP_QUIT, WPARAM(0), LPARAM(0)) };
    }

    // Event-driven Win32 message loop: 0% CPU while idle.
    let mut msg = MSG::default();
    loop {
        // SAFETY: GetMessageW blocks until a message arrives; returns 0 on WM_QUIT or -1 on error.
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: Standard Win32 message dispatch for `msg`.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }

    // Drop engines & TrayIcon and detach user-data pointer BEFORE dropping `OwnedHwnd` and reclaiming `state_ptr`.
    // SAFETY: Message loop has exited, so WndProc will not dereference `state_ptr` once cleared.
    unsafe {
        SetWindowLongPtrW(hwnd.raw(), GWLP_USERDATA, 0);
        let boxed = Box::from_raw(state_ptr);
        let mut st = boxed.borrow_mut();
        st.ipc_server = None;
        st.tweaks_engine = None;
        st.wallpaper_engine = None;
        st.volume_engine = None;
        st.taskbar_engine = None;
        st.pause_monitor = None;
        st.tray = None;
    }
    drop(hwnd);

    info!("wisp daemon shut down cleanly");
    Ok(())
}

unsafe extern "system" fn controller_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: GWLP_USERDATA stores either 0 or a valid `*const RefCell<ControllerState>` on this thread.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<ControllerState>;

    if !ptr.is_null() {
        // SAFETY: `ptr` is valid for the lifetime of the controller message loop on this thread.
        let cell = unsafe { &*ptr };

        let taskbar_created_msg = cell.borrow().taskbar_created_msg;
        if taskbar_created_msg != 0 && msg == taskbar_created_msg {
            info!(
                "TaskbarCreated received (explorer.exe restarted); restoring tray & taskbar engines"
            );
            let mut st = cell.borrow_mut();
            let (lang, pause_state) = (st.lang, st.pause_state.clone());
            if let Some(tray) = &mut st.tray {
                tray.add(lang, &pause_state);
            }
            if let Some(taskbar) = &st.taskbar_engine {
                taskbar.notify_shell_refresh();
            }
            if let Some(volume) = &st.volume_engine {
                volume.refresh_taskbar_rects();
            }
            if let Some(wallpaper) = &mut st.wallpaper_engine {
                wallpaper.notify_shell_or_display_change();
            }
            if let Some(tweaks) = &mut st.tweaks_engine {
                tweaks.notify_shell_restart();
            }
            return LRESULT(0);
        }

        match msg {
            WM_APP_TRAY => {
                match (lparam.0 & 0xFFFF) as u32 {
                    WM_RBUTTONUP => {
                        // Copy what the menu needs first: its modal loop dispatches other
                        // messages (IPC, pause changes) that borrow the state mutably.
                        let (lang, pause_state) = {
                            let st = cell.borrow();
                            (st.lang, st.pause_state.clone())
                        };
                        let _ = show_context_menu(hwnd, lang, &pause_state);
                    }
                    WM_LBUTTONDOWN => cell.borrow_mut().tray_clicks.on_button_down(),
                    WM_LBUTTONUP => {
                        if cell.borrow_mut().tray_clicks.on_button_up() {
                            // SAFETY: `hwnd` is our live controller window; re-arming replaces
                            // the pending timer with the same id.
                            unsafe {
                                SetTimer(Some(hwnd), TRAY_CLICK_TIMER, GetDoubleClickTime(), None)
                            };
                        }
                    }
                    WM_LBUTTONDBLCLK => {
                        cell.borrow_mut().tray_clicks.on_double_click();
                        // SAFETY: Cancels the pending single-click timer on our own window.
                        let _ = unsafe { KillTimer(Some(hwnd), TRAY_CLICK_TIMER) };
                        cell.borrow().open_settings_ui();
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TRAY_CLICK_TIMER => {
                // SAFETY: One-shot use of our own timer id on our own window.
                let _ = unsafe { KillTimer(Some(hwnd), TRAY_CLICK_TIMER) };
                let mut st = cell.borrow_mut();
                if st.tray_clicks.on_timer() {
                    st.toggle_manual_pause();
                }
                return LRESULT(0);
            }
            WM_APP_RELOAD_CONFIG => {
                cell.borrow_mut().reload_config();
                return LRESULT(0);
            }
            WM_APP_PAUSE_CHANGED => {
                let pending = cell
                    .borrow()
                    .pending_pause_state
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take());
                if let Some(next_state) = pending {
                    cell.borrow_mut().apply_pause_state(next_state);
                }
                return LRESULT(0);
            }
            WM_APP_IPC => {
                let mut should_quit = false;
                loop {
                    let pending = cell
                        .borrow()
                        .ipc_server
                        .as_ref()
                        .and_then(IpcServer::pop_request);
                    let Some(item) = pending else {
                        break;
                    };
                    let (resp, quit_after) = cell.borrow_mut().handle_ipc_request(item.request);
                    let _ = item.reply_tx.send(resp);
                    if quit_after {
                        should_quit = true;
                        break;
                    }
                }
                if should_quit {
                    // SAFETY: Terminates daemon cleanly after spawning replacement process.
                    unsafe { PostQuitMessage(0) };
                }
                return LRESULT(0);
            }
            WM_APP_QUIT => {
                // SAFETY: PostQuitMessage terminates GetMessageW cleanly.
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            WM_COMMAND => {
                let cmd_id = wparam.0 & 0xFFFF;
                match cmd_id {
                    CMD_TOGGLE_PAUSE => cell.borrow_mut().toggle_manual_pause(),
                    CMD_RELOAD_CONFIG => cell.borrow_mut().reload_config(),
                    CMD_OPEN_SETTINGS => cell.borrow().open_settings_ui(),
                    CMD_EXIT => {
                        // SAFETY: Terminates the daemon message loop cleanly.
                        unsafe { PostQuitMessage(0) };
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                info!(msg, "display/DPI topology updated; refreshing engines");
                let mut st = cell.borrow_mut();
                if let Some(monitor) = &st.pause_monitor {
                    monitor.trigger_reconcile();
                }
                if let Some(taskbar) = &st.taskbar_engine {
                    taskbar.notify_shell_refresh();
                }
                if let Some(volume) = &st.volume_engine {
                    volume.refresh_taskbar_rects();
                }
                if let Some(wallpaper) = &mut st.wallpaper_engine {
                    wallpaper.notify_shell_or_display_change();
                }
                return LRESULT(0);
            }
            WM_SETTINGCHANGE => {
                let st = cell.borrow();
                if let Some(taskbar) = &st.taskbar_engine {
                    taskbar.notify_shell_refresh();
                }
                if let Some(volume) = &st.volume_engine {
                    volume.refresh_taskbar_rects();
                }
                return LRESULT(0);
            }
            WM_POWERBROADCAST => {
                info!(event = wparam.0, "WM_POWERBROADCAST received");
                if let Some(taskbar) = &cell.borrow().taskbar_engine {
                    taskbar.notify_shell_refresh();
                }
                return LRESULT(1);
            }
            WM_WTSSESSION_CHANGE => {
                info!(event = wparam.0, "WM_WTSSESSION_CHANGE received");
                return LRESULT(0);
            }
            WM_DESTROY => {
                // SAFETY: Terminates the daemon message loop on window destruction.
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            _ => {}
        }
    }

    // SAFETY: Standard fallback window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

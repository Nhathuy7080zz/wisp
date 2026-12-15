use std::cell::RefCell;
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use tracing::{debug, info, warn};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    GetSystemPowerStatus, HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    SYSTEM_POWER_STATUS, UnregisterPowerSettingNotification,
};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::Shell::{
    QUNS_ACCEPTS_NOTIFICATIONS, QUNS_APP, QUNS_BUSY, QUNS_NOT_PRESENT, QUNS_PRESENTATION_MODE,
    QUNS_QUIET_TIME, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DispatchMessageW, EVENT_OBJECT_CLOAKED,
    EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW,
    GetForegroundWindow, GetMessageW, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, IsZoomed, MSG, OBJID_WINDOW, PBT_APMPOWERSTATUSCHANGE,
    PBT_POWERSETTINGCHANGE, PostMessageW, PostQuitMessage, REGISTER_NOTIFICATION_FLAGS,
    RegisterClassW, TranslateMessage, WINDOW_EX_STYLE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WNDCLASSW,
    WS_CAPTION, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_OVERLAPPED, WS_THICKFRAME,
    WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::{BOOL, PCWSTR, PWSTR};
use wisp_core::win32::{OwnedHandle, OwnedHwnd, WinEventHookGuard, wide_null};
use wisp_core::{PauseConfig, PauseReason, PauseState, Rect, rects_cover};

use crate::error::PauseError;
use crate::evaluator::{
    EnvironmentSnapshot, ForegroundWindowSnapshot, PauseStateTracker, UserNotificationKind,
    is_shell_window_class,
};

const MONITOR_WINDOW_CLASS: &str = "WispPauseMonitorWindow";
const WM_APP_UPDATE_CONFIG: u32 = WM_APP + 10;
const WM_APP_SET_MANUAL_PAUSE: u32 = WM_APP + 11;
const WM_APP_RECONCILE: u32 = WM_APP + 12;
const WM_APP_STOP: u32 = WM_APP + 13;
/// Slack for hairline seams between tiled windows. Snapped halves measured on Windows 11 touch
/// exactly, so this only absorbs rounding from third-party tiling tools.
const COVER_SLACK_PX: i32 = 2;

type PauseCallback = Box<dyn Fn(PauseState) + Send + 'static>;

struct ThreadContext {
    hwnd: HWND,
    config: PauseConfig,
    manual_paused: bool,
    session_locked: bool,
    display_off: bool,
    battery_saver: bool,
    tracker: PauseStateTracker,
    shared_state: Arc<Mutex<PauseState>>,
    pending_config: Arc<Mutex<Option<PauseConfig>>>,
    on_change: PauseCallback,
}

impl ThreadContext {
    fn reconcile(&mut self) {
        let foreground = query_foreground_window();
        // Enumerating every window costs more than the other checks, so only do it when the
        // answer can change the decision: a maximized foreground is already handled on its own.
        let desktop_covered = self.config.enabled
            && self.config.pause_on_maximized
            && foreground
                .as_ref()
                .is_some_and(|fg| fg.is_visible && !fg.is_minimized && !fg.is_maximized)
            && query_desktop_covered();
        let env = EnvironmentSnapshot {
            manual_paused: self.manual_paused,
            session_locked: self.session_locked,
            display_off: self.display_off,
            battery_saver: self.battery_saver,
            notification_state: query_notification_state(),
            foreground,
            desktop_covered,
        };

        if let Some(new_state) = self.tracker.update(&self.config, &env) {
            debug!(state = ?new_state, "pause monitor state transition");
            if let Ok(mut guard) = self.shared_state.lock() {
                *guard = new_state.clone();
            }
            (self.on_change)(new_state);
        }
    }
}

thread_local! {
    static MONITOR_CTX: RefCell<Option<ThreadContext>> = const { RefCell::new(None) };
}

struct WtsGuard {
    hwnd: HWND,
    registered: bool,
}

impl WtsGuard {
    fn register(hwnd: HWND) -> Self {
        // SAFETY: `hwnd` is a valid top-level window owned by the monitor thread.
        let registered =
            unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }.is_ok();
        Self { hwnd, registered }
    }
}

impl Drop for WtsGuard {
    fn drop(&mut self) {
        if self.registered {
            // SAFETY: Unregisters the session notification registered in `register`.
            let _ = unsafe { WTSUnRegisterSessionNotification(self.hwnd) };
        }
    }
}

struct PowerNotifyGuard(HPOWERNOTIFY);

impl PowerNotifyGuard {
    fn register_display_state(hwnd: HWND) -> Option<Self> {
        let guid = GUID_CONSOLE_DISPLAY_STATE;
        // SAFETY: `hwnd` is a valid window handle; `guid` is a valid stack GUID for the call duration.
        let handle = unsafe {
            RegisterPowerSettingNotification(
                windows::Win32::Foundation::HANDLE(hwnd.0),
                &raw const guid,
                REGISTER_NOTIFICATION_FLAGS(0),
            )
        }
        .ok()?;
        if handle.is_invalid() {
            None
        } else {
            Some(Self(handle))
        }
    }
}

impl Drop for PowerNotifyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Unregisters the valid HPOWERNOTIFY handle on Drop.
            let _ = unsafe { UnregisterPowerSettingNotification(self.0) };
        }
    }
}

/// Event-driven pause monitor running on its own Win32 `GetMessageW` thread.
/// Zero polling; unhooks all `WinEvents` and WTS/power notifications cleanly on `Drop`.
pub struct PauseMonitor {
    hwnd_raw: usize,
    shared_state: Arc<Mutex<PauseState>>,
    pending_config: Arc<Mutex<Option<PauseConfig>>>,
    thread: Option<JoinHandle<()>>,
}

impl PauseMonitor {
    pub fn start<F>(
        config: PauseConfig,
        initial_manual_paused: bool,
        on_change: F,
    ) -> Result<Self, PauseError>
    where
        F: Fn(PauseState) + Send + 'static,
    {
        let initial_state = if initial_manual_paused {
            PauseState::Paused(PauseReason::Manual)
        } else {
            PauseState::Running
        };
        let shared_state = Arc::new(Mutex::new(initial_state.clone()));
        let pending_config = Arc::new(Mutex::new(None));

        let shared_clone = Arc::clone(&shared_state);
        let pending_clone = Arc::clone(&pending_config);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<usize, String>>(1);

        let handle = thread::Builder::new()
            .name("wisp-pause-monitor".to_string())
            .spawn(move || {
                run_monitor_thread(
                    config,
                    initial_manual_paused,
                    initial_state,
                    shared_clone,
                    pending_clone,
                    Box::new(on_change),
                    &ready_tx,
                );
            })?;

        match ready_rx.recv() {
            Ok(Ok(hwnd_raw)) => Ok(Self {
                hwnd_raw,
                shared_state,
                pending_config,
                thread: Some(handle),
            }),
            Ok(Err(msg)) => {
                let _ = handle.join();
                Err(PauseError::Win32(msg))
            }
            Err(_) => {
                let _ = handle.join();
                Err(PauseError::Win32(
                    "pause monitor thread exited before signaling readiness".to_string(),
                ))
            }
        }
    }

    #[must_use]
    pub fn current_state(&self) -> PauseState {
        self.shared_state
            .lock()
            .map_or(PauseState::Running, |g| g.clone())
    }

    pub fn update_config(&self, config: PauseConfig) {
        if let Ok(mut guard) = self.pending_config.lock() {
            *guard = Some(config);
        }
        self.post_message(WM_APP_UPDATE_CONFIG, WPARAM(0));
    }

    pub fn set_manual_paused(&self, paused: bool) {
        self.post_message(WM_APP_SET_MANUAL_PAUSE, WPARAM(usize::from(paused)));
    }

    pub fn trigger_reconcile(&self) {
        self.post_message(WM_APP_RECONCILE, WPARAM(0));
    }

    fn post_message(&self, msg: u32, wparam: WPARAM) {
        let hwnd = HWND(self.hwnd_raw as *mut core::ffi::c_void);
        // SAFETY: PostMessageW is thread-safe; invalid HWND is safely ignored.
        let _ = unsafe { PostMessageW(Some(hwnd), msg, wparam, LPARAM(0)) };
    }
}

impl Drop for PauseMonitor {
    fn drop(&mut self) {
        self.post_message(WM_APP_STOP, WPARAM(0));
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn run_monitor_thread(
    config: PauseConfig,
    initial_manual_paused: bool,
    initial_state: PauseState,
    shared_state: Arc<Mutex<PauseState>>,
    pending_config: Arc<Mutex<Option<PauseConfig>>>,
    on_change: PauseCallback,
    ready_tx: &mpsc::SyncSender<Result<usize, String>>,
) {
    let class_name = wide_null(MONITOR_WINDOW_CLASS);
    // SAFETY: GetModuleHandleW(None) retrieves the current process module handle.
    let hinstance = match unsafe { GetModuleHandleW(None) } {
        Ok(h) => h,
        Err(err) => {
            let _ = ready_tx.send(Err(format!("GetModuleHandleW failed: {err}")));
            return;
        }
    };

    let wnd_class = WNDCLASSW {
        lpfnWndProc: Some(monitor_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Static WndProc and valid UTF-16 class name.
    let _ = unsafe { RegisterClassW(&raw const wnd_class) };

    // SAFETY: Creates a hidden top-level overlapped window on this thread to receive WTS/power broadcasts.
    let raw_hwnd = match unsafe {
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
    } {
        Ok(h) => h,
        Err(err) => {
            let _ = ready_tx.send(Err(format!("CreateWindowExW failed: {err}")));
            return;
        }
    };

    let Some(hwnd) = OwnedHwnd::new(raw_hwnd) else {
        let _ = ready_tx.send(Err("CreateWindowExW returned null HWND".to_string()));
        return;
    };

    let wts_guard = WtsGuard::register(hwnd.raw());
    let power_guard = PowerNotifyGuard::register_display_state(hwnd.raw());

    let hooks = install_win_event_hooks();
    debug!(
        hook_count = hooks.len(),
        "installed event-driven pause WinEvent hooks"
    );

    let ctx = ThreadContext {
        hwnd: hwnd.raw(),
        config,
        manual_paused: initial_manual_paused,
        session_locked: false,
        display_off: false,
        battery_saver: query_battery_saver(),
        tracker: PauseStateTracker::new(initial_state),
        shared_state,
        pending_config,
        on_change,
    };

    MONITOR_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        *borrow = Some(ctx);
        if let Some(c) = borrow.as_mut() {
            c.reconcile();
        }
    });

    let _ = ready_tx.send(Ok(hwnd.raw().0 as usize));

    let mut msg = MSG::default();
    loop {
        // SAFETY: Standard Win32 blocking message loop (0% idle CPU).
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: Standard Win32 dispatch on this thread.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }

    // Explicitly drop hooks and thread context on the installing thread before destroying HWND.
    drop(hooks);
    MONITOR_CTX.with(|slot| {
        *slot.borrow_mut() = None;
    });
    drop(power_guard);
    drop(wts_guard);
    drop(hwnd);
    info!("pause monitor thread stopped cleanly");
}

fn install_win_event_hooks() -> Vec<WinEventHookGuard> {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let ranges: &[(u32, u32)] = &[
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];

    let mut guards = Vec::with_capacity(ranges.len());
    for &(min, max) in ranges {
        // SAFETY: Out-of-context WinEvent hook installed and later unhooked on this exact thread.
        let hook = unsafe { SetWinEventHook(min, max, None, Some(win_event_proc), 0, 0, flags) };
        if let Some(guard) = WinEventHookGuard::new(hook) {
            guards.push(guard);
        } else {
            warn!(min, max, "SetWinEventHook returned null");
        }
    }
    guards
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    // Only care about top-level window objects, never child controls/carets/scrollbars.
    if id_object != OBJID_WINDOW.0 || id_child != 0 {
        return;
    }

    // For noisy events like LOCATIONCHANGE/SHOW/HIDE, ignore non-foreground windows immediately.
    if matches!(
        event,
        EVENT_OBJECT_LOCATIONCHANGE | EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE
    ) {
        // SAFETY: GetForegroundWindow is a safe read-only query.
        let fg = unsafe { GetForegroundWindow() };
        if hwnd != fg {
            return;
        }
    }

    MONITOR_CTX.with(|slot| {
        if let Ok(mut borrow) = slot.try_borrow_mut()
            && let Some(ctx) = borrow.as_mut()
        {
            ctx.reconcile();
        }
    });
}

unsafe extern "system" fn monitor_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_UPDATE_CONFIG => {
            MONITOR_CTX.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut()
                    && let Some(ctx) = borrow.as_mut()
                {
                    if let Ok(mut pending) = ctx.pending_config.lock()
                        && let Some(new_cfg) = pending.take()
                    {
                        ctx.config = new_cfg;
                    }
                    ctx.reconcile();
                }
            });
            return LRESULT(0);
        }
        WM_APP_SET_MANUAL_PAUSE => {
            let paused = wparam.0 != 0;
            MONITOR_CTX.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut()
                    && let Some(ctx) = borrow.as_mut()
                {
                    ctx.manual_paused = paused;
                    ctx.reconcile();
                }
            });
            return LRESULT(0);
        }
        WM_APP_RECONCILE => {
            MONITOR_CTX.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut()
                    && let Some(ctx) = borrow.as_mut()
                {
                    let _ = ctx.hwnd;
                    ctx.reconcile();
                }
            });
            return LRESULT(0);
        }
        WM_APP_STOP => {
            // SAFETY: Exits the monitor thread's GetMessageW loop cleanly.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        WM_WTSSESSION_CHANGE => {
            let event_code = wparam.0 as u32;
            let locked_update = match event_code {
                WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT => Some(true),
                WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT => Some(false),
                _ => None,
            };
            if let Some(is_locked) = locked_update {
                MONITOR_CTX.with(|slot| {
                    if let Ok(mut borrow) = slot.try_borrow_mut()
                        && let Some(ctx) = borrow.as_mut()
                    {
                        ctx.session_locked = is_locked;
                        ctx.reconcile();
                    }
                });
            }
            return LRESULT(0);
        }
        WM_POWERBROADCAST => {
            let event_code = wparam.0 as u32;
            if event_code == PBT_APMPOWERSTATUSCHANGE {
                let saver = query_battery_saver();
                MONITOR_CTX.with(|slot| {
                    if let Ok(mut borrow) = slot.try_borrow_mut()
                        && let Some(ctx) = borrow.as_mut()
                    {
                        ctx.battery_saver = saver;
                        ctx.reconcile();
                    }
                });
                return LRESULT(1);
            }
            if event_code == PBT_POWERSETTINGCHANGE && lparam.0 != 0 {
                // SAFETY: For PBT_POWERSETTINGCHANGE, lparam points to a valid POWERBROADCAST_SETTING.
                let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
                if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && setting.DataLength >= 1 {
                    let display_off = setting.Data[0] == 0;
                    MONITOR_CTX.with(|slot| {
                        if let Ok(mut borrow) = slot.try_borrow_mut()
                            && let Some(ctx) = borrow.as_mut()
                        {
                            ctx.display_off = display_off;
                            ctx.reconcile();
                        }
                    });
                }
                return LRESULT(1);
            }
        }
        _ => {}
    }

    // SAFETY: Standard fallback window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn query_battery_saver() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid mutable SYSTEM_POWER_STATUS struct.
    if unsafe { GetSystemPowerStatus(&raw mut status) }.is_ok() {
        status.SystemStatusFlag != 0
    } else {
        false
    }
}

fn query_notification_state() -> UserNotificationKind {
    // SAFETY: SHQueryUserNotificationState is a thread-safe Shell query.
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) if state == QUNS_RUNNING_D3D_FULL_SCREEN => {
            UserNotificationKind::RunningD3dFullScreen
        }
        Ok(state) if state == QUNS_BUSY => UserNotificationKind::Busy,
        Ok(state) if state == QUNS_PRESENTATION_MODE => UserNotificationKind::PresentationMode,
        Ok(state) if state == QUNS_NOT_PRESENT => UserNotificationKind::NotPresent,
        Ok(state) if state == QUNS_APP => UserNotificationKind::App,
        Ok(state) if state == QUNS_QUIET_TIME => UserNotificationKind::QuietTime,
        Ok(state) if state == QUNS_ACCEPTS_NOTIFICATIONS => {
            UserNotificationKind::AcceptsNotifications
        }
        _ => UserNotificationKind::AcceptsNotifications,
    }
}

fn query_foreground_window() -> Option<ForegroundWindowSnapshot> {
    // SAFETY: GetForegroundWindow is safe to call from any thread.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }

    // SAFETY: IsWindowVisible, IsIconic, IsZoomed, and GetWindowLongW safely inspect a window handle.
    let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    let is_minimized = unsafe { IsIconic(hwnd) }.as_bool();
    let is_maximized = unsafe { IsZoomed(hwnd) }.as_bool();
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    let has_window_chrome = (style & (WS_CAPTION.0 | WS_THICKFRAME.0)) != 0;

    let is_cloaked = query_cloaked(hwnd);
    let window_rect = query_window_rect(hwnd)?;
    let monitor_rect = query_monitor_info(hwnd).map(|info| rect_from(info.rcMonitor))?;
    let class_name = query_window_class(hwnd);
    let process_name = query_process_name(hwnd);

    Some(ForegroundWindowSnapshot {
        class_name,
        process_name,
        window_rect,
        monitor_rect,
        is_visible,
        is_minimized,
        is_cloaked,
        is_maximized,
        has_window_chrome,
    })
}

/// Whether the windows on the foreground window's monitor together hide its whole work area.
fn query_desktop_covered() -> bool {
    // SAFETY: GetForegroundWindow is safe to call from any thread.
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return false;
    }
    let Some(work_area) = query_monitor_info(fg).map(|info| rect_from(info.rcWork)) else {
        return false;
    };
    let mut scan = CoverScan {
        work_area,
        rects: Vec::new(),
    };
    // SAFETY: `collect_cover_rect` runs synchronously inside EnumWindows while `scan` is alive on this stack.
    let _ = unsafe { EnumWindows(Some(collect_cover_rect), LPARAM((&raw mut scan) as isize)) };
    rects_cover(work_area, &scan.rects, COVER_SLACK_PX)
}

struct CoverScan {
    work_area: Rect,
    rects: Vec<Rect>,
}

unsafe extern "system" fn collect_cover_rect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut CoverScan` passed synchronously by `query_desktop_covered`.
    let scan = unsafe { &mut *(lparam.0 as *mut CoverScan) };
    if let Some(rect) = covering_window_rect(hwnd)
        && rect.intersection_area(scan.work_area) > 0
    {
        scan.rects.push(rect);
    }
    BOOL(1)
}

/// Frame bounds of a window that hides what is behind it: visible, not minimized or cloaked,
/// with a caption or sizing border. Tool windows, click-through overlays and shell surfaces are
/// skipped because they are often transparent.
fn covering_window_rect(hwnd: HWND) -> Option<Rect> {
    // SAFETY: IsWindowVisible, IsIconic and GetWindowLongW only read state of `hwnd`.
    let (visible, minimized, style, ex_style) = unsafe {
        (
            IsWindowVisible(hwnd).as_bool(),
            IsIconic(hwnd).as_bool(),
            GetWindowLongW(hwnd, GWL_STYLE) as u32,
            GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
        )
    };
    let has_chrome = (style & (WS_CAPTION.0 | WS_THICKFRAME.0)) != 0;
    let see_through = (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0;
    if !visible || minimized || !has_chrome || see_through || query_cloaked(hwnd) {
        return None;
    }
    if is_shell_window_class(&query_window_class(hwnd)) {
        return None;
    }
    query_window_rect(hwnd)
}

fn query_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    // SAFETY: DwmGetWindowAttribute writes a 4-byte cloaked mask into `cloaked`.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
}

const fn rect_from(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

fn query_window_rect(hwnd: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    // Prefer DWM extended frame bounds (excludes invisible Win10/11 drop-shadow borders).
    // SAFETY: DwmGetWindowAttribute writes a RECT of exact size into `rect`.
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    // SAFETY: Fallback GetWindowRect writes bounding rect into `rect` when DWM attribute fails.
    let ok = ok || unsafe { GetWindowRect(hwnd, &raw mut rect) }.is_ok();

    if ok {
        Some(Rect::new(rect.left, rect.top, rect.right, rect.bottom))
    } else {
        None
    }
}

fn query_monitor_info(hwnd: HWND) -> Option<MONITORINFO> {
    // SAFETY: MonitorFromWindow returns the nearest HMONITOR for `hwnd`.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if hmon.0.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized to the exact size of MONITORINFO.
    unsafe { GetMonitorInfoW(hmon, &raw mut info) }
        .as_bool()
        .then_some(info)
}

fn query_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: `buf` is a writable UTF-16 slice passed to GetClassNameW.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len > 0 {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    }
}

fn query_process_name(hwnd: HWND) -> String {
    let mut pid: u32 = 0;
    // SAFETY: `pid` is a valid mutable u32 pointer.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
    if pid == 0 {
        return String::new();
    }

    // SAFETY: PROCESS_QUERY_LIMITED_INFORMATION works for unprivileged and elevated windows alike.
    let Ok(raw_handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return String::new();
    };
    let Some(handle) = OwnedHandle::new(raw_handle) else {
        return String::new();
    };

    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` has length `len` u16 elements and `handle` is an owned process handle.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle.raw(),
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &raw mut len,
        )
    }
    .is_ok();

    if !ok || len == 0 {
        return String::new();
    }

    let full = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&full)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&full)
        .to_string()
}

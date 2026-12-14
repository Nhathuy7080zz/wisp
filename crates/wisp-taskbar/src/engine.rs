use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use tracing::{debug, info, warn};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DispatchMessageW, EVENT_OBJECT_CLOAKED,
    EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_REORDER,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, EnumWindows, FindWindowExW, FindWindowW,
    GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindowLongW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, MSG, OBJID_WINDOW, PostMessageW,
    PostQuitMessage, RegisterClassW, TranslateMessage, WINDOW_EX_STYLE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WNDCLASSW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};
use windows::core::{BOOL, PCWSTR, PWSTR};
use wisp_core::TaskbarConfig;
use wisp_core::win32::{OwnedHandle, OwnedHwnd, WinEventHookGuard, wide_null};

use crate::composition::{apply_accent, restore_taskbar};
use crate::error::TaskbarError;
use crate::resolver::{
    AccentPolicyKind, MonitorWindowSummary, ResolvedAccent, ShellOverlayState, resolve_accent,
    resolve_taskbar_state,
};
use crate::tap_host::TapHost;

const ENGINE_WINDOW_CLASS: &str = "WispTaskbarEngineWindow";
const WM_APP_UPDATE_CONFIG: u32 = WM_APP + 20;
const WM_APP_SHELL_REFRESH: u32 = WM_APP + 21;
const WM_APP_STOP: u32 = WM_APP + 22;

struct TaskbarInstance {
    hwnd: HWND,
    monitor: HMONITOR,
    last_applied: Option<ResolvedAccent>,
}

struct EngineContext {
    config: TaskbarConfig,
    pending_config: Arc<Mutex<Option<TaskbarConfig>>>,
    taskbars: Vec<TaskbarInstance>,
    tap_host: Option<TapHost>,
}

impl EngineContext {
    fn refresh_taskbars(&mut self) {
        let discovered = enumerate_taskbars();
        let mut next = Vec::with_capacity(discovered.len());
        for (hwnd, monitor) in discovered {
            let previous = self
                .taskbars
                .iter()
                .find(|t| t.hwnd == hwnd)
                .and_then(|t| t.last_applied);
            next.push(TaskbarInstance {
                hwnd,
                monitor,
                last_applied: previous,
            });
        }
        self.taskbars = next;
    }

    fn restore_all(&mut self) {
        if let Some(tap) = &mut self.tap_host {
            tap.set_xaml_suppression(false, false);
        }
        for tb in &mut self.taskbars {
            restore_taskbar(tb.hwnd);
            tb.last_applied = None;
        }
    }

    fn reconcile(&mut self, force: bool) {
        if self.taskbars.is_empty() || force {
            self.refresh_taskbars();
        }
        if !self.config.enabled {
            self.restore_all();
            return;
        }

        if let (Some(tap), Some(primary)) = (&mut self.tap_host, self.taskbars.first()) {
            tap.ensure_attached(primary.hwnd);
        }

        let overlay = query_shell_overlay_state();
        let monitor_summaries = collect_monitor_window_summaries();

        let mut any_custom_backdrop = false;
        let mut any_hide_border = false;

        for tb in &mut self.taskbars {
            let summary = monitor_summaries
                .get(&(tb.monitor.0 as usize))
                .copied()
                .unwrap_or_default();
            let state = resolve_taskbar_state(summary, overlay);
            let accent = resolve_accent(&self.config, state);
            if accent.accent_state != AccentPolicyKind::Disabled {
                any_custom_backdrop = true;
            }
            if accent.hide_border {
                any_hide_border = true;
            }
            if (force || tb.last_applied != Some(accent)) && apply_accent(tb.hwnd, accent) {
                tb.last_applied = Some(accent);
            }
        }

        if let Some(tap) = &mut self.tap_host {
            tap.set_xaml_suppression(any_custom_backdrop, any_hide_border);
        }
    }
}

thread_local! {
    static TASKBAR_CTX: RefCell<Option<EngineContext>> = const { RefCell::new(None) };
}

/// Event-driven taskbar appearance engine running on its own `GetMessageW` thread.
pub struct TaskbarEngine {
    hwnd_raw: usize,
    pending_config: Arc<Mutex<Option<TaskbarConfig>>>,
    thread: Option<JoinHandle<()>>,
}

impl TaskbarEngine {
    pub fn start(config: TaskbarConfig) -> Result<Self, TaskbarError> {
        let pending_config = Arc::new(Mutex::new(None));
        let pending_clone = Arc::clone(&pending_config);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<usize, String>>(1);

        let handle = thread::Builder::new()
            .name("wisp-taskbar-engine".to_string())
            .spawn(move || {
                run_engine_thread(config, pending_clone, &ready_tx);
            })?;

        match ready_rx.recv() {
            Ok(Ok(hwnd_raw)) => Ok(Self {
                hwnd_raw,
                pending_config,
                thread: Some(handle),
            }),
            Ok(Err(msg)) => {
                let _ = handle.join();
                Err(TaskbarError::Win32(msg))
            }
            Err(_) => {
                let _ = handle.join();
                Err(TaskbarError::Win32(
                    "taskbar engine thread exited before readiness".to_string(),
                ))
            }
        }
    }

    pub fn update_config(&self, config: TaskbarConfig) {
        if let Ok(mut guard) = self.pending_config.lock() {
            *guard = Some(config);
        }
        self.post(WM_APP_UPDATE_CONFIG);
    }

    /// Forces taskbar rediscovery and re-application (called on `TaskbarCreated`, `WM_DISPLAYCHANGE`, `WM_POWERBROADCAST`).
    pub fn notify_shell_refresh(&self) {
        self.post(WM_APP_SHELL_REFRESH);
    }

    fn post(&self, msg: u32) {
        let hwnd = HWND(self.hwnd_raw as *mut core::ffi::c_void);
        // SAFETY: PostMessageW is thread-safe.
        let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for TaskbarEngine {
    fn drop(&mut self) {
        self.post(WM_APP_STOP);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn run_engine_thread(
    config: TaskbarConfig,
    pending_config: Arc<Mutex<Option<TaskbarConfig>>>,
    ready_tx: &mpsc::SyncSender<Result<usize, String>>,
) {
    let class_name = wide_null(ENGINE_WINDOW_CLASS);
    // SAFETY: Retrieves current process HMODULE.
    let hinstance = match unsafe { GetModuleHandleW(None) } {
        Ok(h) => h,
        Err(err) => {
            let _ = ready_tx.send(Err(format!("GetModuleHandleW failed: {err}")));
            return;
        }
    };

    let wnd_class = WNDCLASSW {
        lpfnWndProc: Some(engine_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Static WndProc and valid UTF-16 class name.
    let _ = unsafe { RegisterClassW(&raw const wnd_class) };

    // SAFETY: Creates a hidden message-receiving window owned by this thread.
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

    let hooks = install_hooks();
    debug!(hook_count = hooks.len(), "installed taskbar WinEvent hooks");

    let mut ctx = EngineContext {
        config,
        pending_config,
        taskbars: Vec::new(),
        tap_host: TapHost::create(),
    };
    ctx.reconcile(true);

    TASKBAR_CTX.with(|slot| {
        *slot.borrow_mut() = Some(ctx);
    });

    let _ = ready_tx.send(Ok(hwnd.raw().0 as usize));

    let mut msg = MSG::default();
    loop {
        // SAFETY: Blocking Win32 message loop (0% idle CPU).
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: Dispatches message to `engine_wnd_proc` or WinEvent hook callbacks.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }

    drop(hooks);
    TASKBAR_CTX.with(|slot| {
        if let Some(mut ctx) = slot.borrow_mut().take() {
            ctx.restore_all();
        }
    });
    drop(hwnd);
    info!("taskbar engine thread stopped and restored stock appearance");
}

fn install_hooks() -> Vec<WinEventHookGuard> {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let ranges: &[(u32, u32)] = &[
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_REORDER, EVENT_OBJECT_REORDER),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];

    let mut guards = Vec::with_capacity(ranges.len());
    for &(min, max) in ranges {
        // SAFETY: Out-of-context hook installed and later dropped on this exact thread.
        let hook = unsafe { SetWinEventHook(min, max, None, Some(win_event_proc), 0, 0, flags) };
        if let Some(guard) = WinEventHookGuard::new(hook) {
            guards.push(guard);
        } else {
            warn!(min, max, "taskbar SetWinEventHook returned null");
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
    if id_object != OBJID_WINDOW.0 || id_child != 0 {
        return;
    }

    // Handle async creation of `Shell_SecondaryTrayWnd` after `TaskbarCreated` or display plug-in.
    let mut force_refresh = false;
    if event == EVENT_OBJECT_CREATE {
        let class_name = query_window_class(hwnd);
        if class_name == "Shell_TrayWnd" || class_name == "Shell_SecondaryTrayWnd" {
            force_refresh = true;
        } else {
            return;
        }
    }

    if event == EVENT_OBJECT_LOCATIONCHANGE {
        // Only react to location changes on top-level zoomed/visible windows to stay lean.
        // SAFETY: Safe read-only Win32 window state checks.
        let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        if !visible {
            return;
        }
    }

    TASKBAR_CTX.with(|slot| {
        if let Ok(mut borrow) = slot.try_borrow_mut()
            && let Some(ctx) = borrow.as_mut()
        {
            ctx.reconcile(force_refresh);
        }
    });
}

unsafe extern "system" fn engine_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_UPDATE_CONFIG => {
            TASKBAR_CTX.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut()
                    && let Some(ctx) = borrow.as_mut()
                {
                    if let Ok(mut pending) = ctx.pending_config.lock()
                        && let Some(new_cfg) = pending.take()
                    {
                        ctx.config = new_cfg;
                    }
                    ctx.reconcile(true);
                }
            });
            return LRESULT(0);
        }
        WM_APP_SHELL_REFRESH => {
            TASKBAR_CTX.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut()
                    && let Some(ctx) = borrow.as_mut()
                {
                    if let Some(tap) = &mut ctx.tap_host {
                        tap.reset_attachment();
                    }
                    ctx.reconcile(true);
                }
            });
            return LRESULT(0);
        }
        WM_APP_STOP => {
            // SAFETY: Exits this thread's message loop cleanly.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }

    // SAFETY: Standard fallback window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn enumerate_taskbars() -> Vec<(HWND, HMONITOR)> {
    let mut result = Vec::new();
    let primary_cls = wide_null("Shell_TrayWnd");
    // SAFETY: FindWindowW queries the primary taskbar window handle.
    if let Ok(primary) = unsafe { FindWindowW(PCWSTR(primary_cls.as_ptr()), PCWSTR::null()) }
        && !primary.0.is_null()
    {
        // SAFETY: MonitorFromWindow returns the nearest monitor for `primary`.
        let mon = unsafe { MonitorFromWindow(primary, MONITOR_DEFAULTTONEAREST) };
        result.push((primary, mon));
    }

    let secondary_cls = wide_null("Shell_SecondaryTrayWnd");
    let mut prev: Option<HWND> = None;
    loop {
        // SAFETY: Iterates sibling `Shell_SecondaryTrayWnd` windows across secondary displays.
        let found =
            unsafe { FindWindowExW(None, prev, PCWSTR(secondary_cls.as_ptr()), PCWSTR::null()) };
        match found {
            Ok(hwnd) if !hwnd.0.is_null() => {
                // SAFETY: MonitorFromWindow returns the nearest monitor for `hwnd`.
                let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
                result.push((hwnd, mon));
                prev = Some(hwnd);
            }
            _ => break,
        }
    }
    result
}

fn collect_monitor_window_summaries() -> HashMap<usize, MonitorWindowSummary> {
    let mut map: HashMap<usize, MonitorWindowSummary> = HashMap::new();
    let ptr = (&raw mut map) as isize;
    // SAFETY: `enum_windows_proc` runs synchronously inside EnumWindows while `map` is alive on this stack.
    let _ = unsafe { EnumWindows(Some(enum_windows_proc), LPARAM(ptr)) };
    map
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut HashMap` pointer passed synchronously by `collect_monitor_window_summaries`.
    let map = unsafe { &mut *(lparam.0 as *mut HashMap<usize, MonitorWindowSummary>) };

    // SAFETY: Safe read-only Win32 window state checks.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
        return BOOL(1);
    }

    // Ignore tool windows (overlays, floating toolbars, tooltips).
    // SAFETY: GetWindowLongW reads the window's extended style bits.
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }

    let mut cloaked: u32 = 0;
    // SAFETY: Reads DWM cloaked attribute (virtual desktop / UWP suspended windows).
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
    {
        return BOOL(1);
    }

    let class_name = query_window_class(hwnd);
    if is_ignored_window_class(&class_name) {
        return BOOL(1);
    }

    // SAFETY: MonitorFromWindow identifies which display hosts `hwnd`.
    let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let entry = map.entry(mon.0 as usize).or_default();
    // SAFETY: IsZoomed checks whether the window is maximized.
    if unsafe { IsZoomed(hwnd) }.as_bool() {
        entry.has_maximized_window = true;
    } else {
        entry.has_normal_window = true;
    }

    BOOL(1)
}

fn is_ignored_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "ForegroundStaging"
            | "WispDaemonControllerWindow"
            | "WispPauseMonitorWindow"
            | "WispTaskbarEngineWindow"
            | "WispVolumeHookWindow"
            | "WispWallpaperHostWindow"
    )
}

fn query_shell_overlay_state() -> ShellOverlayState {
    let mut overlay = ShellOverlayState {
        battery_saver: query_battery_saver(),
        ..Default::default()
    };

    // SAFETY: GetForegroundWindow safely queries the active foreground window.
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return overlay;
    }

    let process = query_process_name(fg);
    let class = query_window_class(fg);

    if process.eq_ignore_ascii_case("StartMenuExperienceHost.exe") {
        overlay.start_opened = true;
    } else if process.eq_ignore_ascii_case("SearchHost.exe")
        || process.eq_ignore_ascii_case("SearchApp.exe")
    {
        overlay.search_opened = true;
    } else if class.eq_ignore_ascii_case("XamlExplorerHostIslandWindow")
        || class.eq_ignore_ascii_case("MultitaskingViewFrame")
    {
        overlay.task_view_opened = true;
    }

    overlay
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

fn query_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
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

    // SAFETY: PROCESS_QUERY_LIMITED_INFORMATION is safe for querying process image name.
    let Ok(raw_handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return String::new();
    };
    let Some(handle) = OwnedHandle::new(raw_handle) else {
        return String::new();
    };

    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` has capacity `len` u16 elements and `handle` is an owned process handle.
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

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, mpsc};
use std::thread::{self, JoinHandle};

use crossbeam_channel::Sender;
use tracing::{info, warn};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW,
    FindWindowExW, FindWindowW, GetMessageW, GetWindowRect, IsWindowVisible, MSG, MSLLHOOKSTRUCT,
    PostMessageW, PostQuitMessage, RegisterClassW, SetWindowsHookExW, TranslateMessage,
    WH_MOUSE_LL, WINDOW_EX_STYLE, WM_APP, WM_MOUSEWHEEL, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::PCWSTR;
use wisp_core::win32::{OwnedHwnd, WindowsHookGuard, wide_null};
use wisp_core::{Rect, VolumeConfig, is_taskbar_revealed};

use crate::audio::{AudioWorker, VolumeCommand};
use crate::error::VolumeError;
use crate::logic::WHEEL_DELTA;

const HOOK_WINDOW_CLASS: &str = "WispVolumeHookWindow";
const WM_APP_UPDATE_CONFIG: u32 = WM_APP + 30;
const WM_APP_SET_PAUSED: u32 = WM_APP + 31;
const WM_APP_REFRESH_RECTS: u32 = WM_APP + 32;
const WM_APP_STOP: u32 = WM_APP + 33;

#[derive(Debug, Clone, Copy)]
struct TaskbarHitTarget {
    hwnd_raw: usize,
    cached_rect: Rect,
    monitor_rect: Rect,
}

/// Global ultra-fast state accessed inside `WH_MOUSE_LL`.
/// Strictly non-blocking (`AtomicBool`, `AtomicI32`, `RwLock::try_read`, `crossbeam_channel::try_send`)
/// and ZERO COM calls.
struct HookShared {
    active: AtomicBool,
    autohide_enabled: AtomicBool,
    wheel_remainder: AtomicI32,
    taskbar_targets: RwLock<Vec<TaskbarHitTarget>>,
    audio_tx: RwLock<Option<Sender<VolumeCommand>>>,
}

fn hook_shared() -> &'static HookShared {
    static SHARED: OnceLock<HookShared> = OnceLock::new();
    SHARED.get_or_init(|| HookShared {
        active: AtomicBool::new(false),
        autohide_enabled: AtomicBool::new(false),
        wheel_remainder: AtomicI32::new(0),
        taskbar_targets: RwLock::new(Vec::new()),
        audio_tx: RwLock::new(None),
    })
}

/// Manages the dedicated `WH_MOUSE_LL` thread and the decoupled Core Audio worker thread.
/// Completely unhooks (`UnhookWindowsHookEx`) during fullscreen/game pause for 0 micro-stutter.
pub struct VolumeEngine {
    hwnd_raw: usize,
    pending_config: Arc<Mutex<Option<VolumeConfig>>>,
    hook_installed: Arc<AtomicBool>,
    hook_thread: Option<JoinHandle<()>>,
    audio_worker: Option<AudioWorker>,
}

impl VolumeEngine {
    pub fn start(config: VolumeConfig, initially_paused: bool) -> Result<Self, VolumeError> {
        let audio_worker = AudioWorker::start(config.clone())?;
        if let Ok(mut tx_slot) = hook_shared().audio_tx.write() {
            *tx_slot = Some(audio_worker.sender());
        }

        let pending_config = Arc::new(Mutex::new(None));
        let pending_clone = Arc::clone(&pending_config);
        let hook_installed = Arc::new(AtomicBool::new(false));
        let installed_clone = Arc::clone(&hook_installed);

        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<usize, String>>(1);

        let handle = thread::Builder::new()
            .name("wisp-volume-hook".to_string())
            .spawn(move || {
                run_hook_thread(
                    config,
                    initially_paused,
                    pending_clone,
                    installed_clone,
                    &ready_tx,
                );
            })?;

        match ready_rx.recv() {
            Ok(Ok(hwnd_raw)) => Ok(Self {
                hwnd_raw,
                pending_config,
                hook_installed,
                hook_thread: Some(handle),
                audio_worker: Some(audio_worker),
            }),
            Ok(Err(msg)) => {
                let _ = handle.join();
                Err(VolumeError::Win32(msg))
            }
            Err(_) => {
                let _ = handle.join();
                Err(VolumeError::Win32(
                    "volume hook thread exited before readiness".to_string(),
                ))
            }
        }
    }

    /// Returns `true` if `WH_MOUSE_LL` is currently installed in the OS hook chain.
    #[must_use]
    pub fn is_hook_installed(&self) -> bool {
        self.hook_installed.load(Ordering::Acquire)
    }

    pub fn update_config(&self, config: VolumeConfig) {
        if let Some(worker) = &self.audio_worker {
            worker.update_config(config.clone());
        }
        if let Ok(mut guard) = self.pending_config.lock() {
            *guard = Some(config);
        }
        self.post(WM_APP_UPDATE_CONFIG, WPARAM(0));
    }

    /// Called by `wisp-daemon` whenever `wisp-pause` changes state.
    /// Immediately disables fast-path and instructs the hook thread to `UnhookWindowsHookEx`.
    pub fn set_paused(&self, paused: bool) {
        if paused {
            hook_shared().active.store(false, Ordering::Release);
        }
        self.post(WM_APP_SET_PAUSED, WPARAM(usize::from(paused)));
    }

    /// Refreshes cached taskbar `RECT`s after `WM_DISPLAYCHANGE`, DPI change, or `TaskbarCreated`.
    pub fn refresh_taskbar_rects(&self) {
        self.post(WM_APP_REFRESH_RECTS, WPARAM(0));
    }

    fn post(&self, msg: u32, wparam: WPARAM) {
        let hwnd = HWND(self.hwnd_raw as *mut core::ffi::c_void);
        // SAFETY: PostMessageW is thread-safe.
        let _ = unsafe { PostMessageW(Some(hwnd), msg, wparam, LPARAM(0)) };
    }
}

impl Drop for VolumeEngine {
    fn drop(&mut self) {
        hook_shared().active.store(false, Ordering::Release);
        self.post(WM_APP_STOP, WPARAM(0));
        if let Some(handle) = self.hook_thread.take() {
            let _ = handle.join();
        }
        if let Ok(mut tx_slot) = hook_shared().audio_tx.write() {
            *tx_slot = None;
        }
        drop(self.audio_worker.take());
    }
}

struct HookThreadState {
    hinstance: windows::Win32::Foundation::HINSTANCE,
    config: VolumeConfig,
    paused: bool,
    pending_config: Arc<Mutex<Option<VolumeConfig>>>,
    hook_installed: Arc<AtomicBool>,
    hook: Option<WindowsHookGuard>,
}

impl HookThreadState {
    fn sync_hook(&mut self) {
        let should_hook = self.config.enabled && !(self.paused && self.config.unhook_when_paused);
        if should_hook {
            if self.hook.is_none() {
                refresh_cached_rects();
                // SAFETY: Installs WH_MOUSE_LL on this dedicated OS GetMessageW thread with explicit HINSTANCE;
                // unhooked on this exact same thread on pause/disable/exit.
                let installed = unsafe {
                    SetWindowsHookExW(
                        WH_MOUSE_LL,
                        Some(low_level_mouse_proc),
                        Some(self.hinstance),
                        0,
                    )
                };
                match installed {
                    Ok(raw) => {
                        if let Some(guard) = WindowsHookGuard::new(raw) {
                            self.hook = Some(guard);
                            self.hook_installed.store(true, Ordering::Release);
                            info!("installed WH_MOUSE_LL on dedicated OS message loop");
                        }
                    }
                    Err(err) => {
                        warn!("SetWindowsHookExW(WH_MOUSE_LL) failed: {err}");
                        self.hook_installed.store(false, Ordering::Release);
                    }
                }
            }
            hook_shared()
                .active
                .store(self.hook.is_some() && !self.paused, Ordering::Release);
        } else {
            hook_shared().active.store(false, Ordering::Release);
            if self.hook.take().is_some() {
                self.hook_installed.store(false, Ordering::Release);
                hook_shared().wheel_remainder.store(0, Ordering::Relaxed);
                info!("unhooked WH_MOUSE_LL (paused or disabled)");
            }
        }
    }
}

std::thread_local! {
    static HOOK_STATE: std::cell::RefCell<Option<HookThreadState>> = const { std::cell::RefCell::new(None) };
}

fn run_hook_thread(
    config: VolumeConfig,
    initially_paused: bool,
    pending_config: Arc<Mutex<Option<VolumeConfig>>>,
    hook_installed: Arc<AtomicBool>,
    ready_tx: &mpsc::SyncSender<Result<usize, String>>,
) {
    let class_name = wide_null(HOOK_WINDOW_CLASS);
    // SAFETY: Retrieves current executable HMODULE.
    let hinstance = match unsafe { GetModuleHandleW(None) } {
        Ok(h) => h,
        Err(err) => {
            let _ = ready_tx.send(Err(format!("GetModuleHandleW failed: {err}")));
            return;
        }
    };

    let wnd_class = WNDCLASSW {
        lpfnWndProc: Some(hook_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Valid static WndProc and UTF-16 class name.
    let _ = unsafe { RegisterClassW(&raw const wnd_class) };

    // SAFETY: Hidden window used solely to receive thread control messages cleanly.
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

    refresh_cached_rects();

    let mut state = HookThreadState {
        hinstance: hinstance.into(),
        config,
        paused: initially_paused,
        pending_config,
        hook_installed,
        hook: None,
    };
    state.sync_hook();

    HOOK_STATE.with(|slot| {
        *slot.borrow_mut() = Some(state);
    });

    let _ = ready_tx.send(Ok(hwnd.raw().0 as usize));

    let mut msg = MSG::default();
    loop {
        // SAFETY: Dedicated GetMessageW loop servicing WH_MOUSE_LL with near-zero latency.
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: Dispatches control messages to `hook_wnd_proc`.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }

    // Explicitly unhook on this exact installing thread before exit.
    HOOK_STATE.with(|slot| {
        if let Some(mut st) = slot.borrow_mut().take() {
            hook_shared().active.store(false, Ordering::Release);
            st.hook = None;
            st.hook_installed.store(false, Ordering::Release);
        }
    });
    drop(hwnd);
    info!("volume hook thread stopped cleanly");
}

unsafe extern "system" fn hook_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_UPDATE_CONFIG => {
            HOOK_STATE.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut()
                    && let Some(st) = borrow.as_mut()
                {
                    if let Ok(mut pending) = st.pending_config.lock()
                        && let Some(new_cfg) = pending.take()
                    {
                        st.config = new_cfg;
                    }
                    st.sync_hook();
                }
            });
            return LRESULT(0);
        }
        WM_APP_SET_PAUSED => {
            let paused = wparam.0 != 0;
            HOOK_STATE.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut()
                    && let Some(st) = borrow.as_mut()
                {
                    st.paused = paused;
                    st.sync_hook();
                }
            });
            return LRESULT(0);
        }
        WM_APP_REFRESH_RECTS => {
            refresh_cached_rects();
            return LRESULT(0);
        }
        WM_APP_STOP => {
            // SAFETY: Terminates the hook thread's message loop cleanly.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }

    // SAFETY: Standard fallback window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Ultra-thin `WH_MOUSE_LL` callback:
/// - Immediately delegates `WM_MOUSEMOVE` and all non-`WM_MOUSEWHEEL` messages via `CallNextHookEx`.
/// - Never calls COM, never blocks on locks, never allocates.
unsafe extern "system" fn low_level_mouse_proc(
    n_code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if n_code < 0 || w_param.0 as u32 != WM_MOUSEWHEEL {
        // SAFETY: Pass through immediately with zero overhead for WM_MOUSEMOVE and all other events.
        return unsafe { CallNextHookEx(None, n_code, w_param, l_param) };
    }

    let shared = hook_shared();
    if !shared.active.load(Ordering::Acquire) {
        // SAFETY: Pass through when paused/inactive.
        return unsafe { CallNextHookEx(None, n_code, w_param, l_param) };
    }

    // SAFETY: For n_code >= 0 on WH_MOUSE_LL, l_param points to a valid MSLLHOOKSTRUCT.
    let info = unsafe { &*(l_param.0 as *const MSLLHOOKSTRUCT) };
    let autohide = shared.autohide_enabled.load(Ordering::Acquire);
    let over_taskbar = shared.taskbar_targets.try_read().is_ok_and(|targets| {
        is_point_over_visible_taskbar(info.pt.x, info.pt.y, &targets, autohide)
    });

    // High word of mouseData is a signed 16-bit wheel delta.
    let delta = ((info.mouseData >> 16) as u16) as i16;
    if !over_taskbar {
        if tracing::enabled!(tracing::Level::DEBUG)
            && let Ok(guard) = shared.audio_tx.try_read()
            && let Some(tx) = guard.as_ref()
        {
            let _ = tx.try_send(VolumeCommand::WheelMiss {
                pt_x: info.pt.x,
                pt_y: info.pt.y,
                delta,
            });
        }
        // SAFETY: Cursor is outside all taskbars; do not interfere with any application window.
        return unsafe { CallNextHookEx(None, n_code, w_param, l_param) };
    }

    let total = shared
        .wheel_remainder
        .fetch_add(i32::from(delta), Ordering::Relaxed)
        + i32::from(delta);
    let steps = total / WHEEL_DELTA;
    if steps != 0 {
        shared
            .wheel_remainder
            .fetch_sub(steps * WHEEL_DELTA, Ordering::Relaxed);
        if let Ok(guard) = shared.audio_tx.try_read()
            && let Some(tx) = guard.as_ref()
        {
            let _ = tx.try_send(VolumeCommand::AdjustSteps {
                steps,
                pt_x: info.pt.x,
                pt_y: info.pt.y,
            });
        }
    }

    // Swallow the wheel event ONLY because cursor is on the taskbar.
    LRESULT(1)
}

fn is_point_over_visible_taskbar(
    x: i32,
    y: i32,
    targets: &[TaskbarHitTarget],
    autohide: bool,
) -> bool {
    for target in targets {
        let hwnd = HWND(target.hwnd_raw as *mut core::ffi::c_void);
        // SAFETY: Fast kernel read checking whether taskbar HWND is visible.
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            continue;
        }
        if autohide {
            // Under Auto-Hide, read the live taskbar rect (only on WM_MOUSEWHEEL, never WM_MOUSEMOVE)
            // so scrolling near the bottom edge of apps never gets swallowed while the taskbar is hidden.
            let Some(live_rect) = query_rect(hwnd) else {
                continue;
            };
            if is_taskbar_revealed(live_rect, target.monitor_rect) && live_rect.contains_point(x, y)
            {
                return true;
            }
        } else if target.cached_rect.contains_point(x, y) {
            return true;
        }
    }
    false
}

fn query_taskbar_autohide() -> bool {
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    // SAFETY: Queries Windows Shell taskbar Auto-Hide flag via SHAppBarMessage(ABM_GETSTATE).
    let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &raw mut data) };
    (state & (ABS_AUTOHIDE as usize)) != 0
}

fn refresh_cached_rects() {
    let autohide = query_taskbar_autohide();
    hook_shared()
        .autohide_enabled
        .store(autohide, Ordering::Release);

    let mut targets = Vec::new();
    let primary_cls = wide_null("Shell_TrayWnd");
    // SAFETY: Queries primary taskbar HWND.
    if let Ok(primary) = unsafe { FindWindowW(PCWSTR(primary_cls.as_ptr()), PCWSTR::null()) }
        && let Some(target) = build_hit_target(primary)
    {
        targets.push(target);
    }

    let secondary_cls = wide_null("Shell_SecondaryTrayWnd");
    let mut prev: Option<HWND> = None;
    loop {
        // SAFETY: Iterates sibling `Shell_SecondaryTrayWnd` handles across secondary monitors.
        let found =
            unsafe { FindWindowExW(None, prev, PCWSTR(secondary_cls.as_ptr()), PCWSTR::null()) };
        match found {
            Ok(hwnd) if !hwnd.0.is_null() => {
                if let Some(target) = build_hit_target(hwnd) {
                    targets.push(target);
                }
                prev = Some(hwnd);
            }
            _ => break,
        }
    }

    info!(
        count = targets.len(),
        autohide,
        rects = ?targets.iter().map(|t| t.cached_rect).collect::<Vec<_>>(),
        "refreshed cached physical taskbar RECTs"
    );
    if let Ok(mut guard) = hook_shared().taskbar_targets.write() {
        *guard = targets;
    }
}

fn build_hit_target(hwnd: HWND) -> Option<TaskbarHitTarget> {
    let cached_rect = query_rect(hwnd)?;
    // SAFETY: MonitorFromWindow returns the nearest HMONITOR for `hwnd`.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized to exact MONITORINFO size.
    let monitor_rect =
        if !hmon.0.is_null() && unsafe { GetMonitorInfoW(hmon, &raw mut info) }.as_bool() {
            let m = info.rcMonitor;
            Rect::new(m.left, m.top, m.right, m.bottom)
        } else {
            cached_rect
        };

    Some(TaskbarHitTarget {
        hwnd_raw: hwnd.0 as usize,
        cached_rect,
        monitor_rect,
    })
}

fn query_rect(hwnd: HWND) -> Option<Rect> {
    if hwnd.0.is_null() {
        return None;
    }
    let mut r = RECT::default();
    // SAFETY: `r` is a valid mutable Win32 RECT.
    if unsafe { GetWindowRect(hwnd, &raw mut r) }.is_ok() {
        let rect = Rect::new(r.left, r.top, r.right, r.bottom);
        if !rect.is_empty() {
            return Some(rect);
        }
    }
    None
}

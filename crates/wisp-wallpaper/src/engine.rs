use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tracing::{debug, error, info, warn};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Com::COINIT_MULTITHREADED;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CREATE_WAITABLE_TIMER_MANUAL_RESET, CreateEventW,
    CreateWaitableTimerExW, INFINITE, ResetEvent, SetEvent, SetWaitableTimer, TIMER_ALL_ACCESS,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::PCWSTR;
use wisp_core::WallpaperConfig;
use wisp_core::win32::{ComGuard, OwnedHandle};

use crate::decoder::{DecodedFrame, MfGuard, ZeroCopyVideoDecoder};
use crate::error::WallpaperError;
use crate::host::{
    DesktopAttachmentMode, WallpaperHostWindow, discover_desktop_host, enumerate_monitors,
    restore_desktop_wallpaper,
};
use crate::layout::{
    MonitorWallpaperAssignment, PresentationClock, compute_monitor_relative_rect,
    resolve_monitor_assignments,
};
use crate::renderer::D3D11Presenter;

/// Lock-free playback control signaled via a Win32 manual-reset Event so the worker thread
/// waits simultaneously on `CreateWaitableTimerExW(HIGH_RESOLUTION)` and state changes with 0% CPU.
struct PlaybackControl {
    paused: AtomicBool,
    stop: AtomicBool,
    wake_event: OwnedHandle,
}

impl PlaybackControl {
    fn new(initially_paused: bool) -> Result<Self, WallpaperError> {
        // SAFETY: Creates an anonymous manual-reset Win32 event owned by `OwnedHandle`.
        let raw_event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .map_err(|e| WallpaperError::win("CreateEventW(wake)", e))?;
        let wake_event = OwnedHandle::new(raw_event).ok_or_else(|| {
            WallpaperError::DesktopHost("CreateEventW returned invalid handle".into())
        })?;
        Ok(Self {
            paused: AtomicBool::new(initially_paused),
            stop: AtomicBool::new(false),
            wake_event,
        })
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
        // SAFETY: Signals the valid event handle to wake the worker thread immediately.
        let _ = unsafe { SetEvent(self.wake_event.raw()) };
    }

    fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        // SAFETY: Signals the valid event handle to terminate any wait immediately.
        let _ = unsafe { SetEvent(self.wake_event.raw()) };
    }

    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn clear_wake(&self) {
        // SAFETY: Resets the manual-reset event handle before sleeping.
        let _ = unsafe { ResetEvent(self.wake_event.raw()) };
    }

    fn wake_handle(&self) -> HANDLE {
        self.wake_event.raw()
    }
}

/// High-resolution Win32 waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`) for exact PTS
/// frame pacing without raising global `timeBeginPeriod` or spinning CPU.
struct HighResTimer {
    handle: OwnedHandle,
}

impl HighResTimer {
    fn create() -> Result<Self, WallpaperError> {
        // SAFETY: Requests a Windows 10 1803+ sub-millisecond high-resolution waitable timer;
        // falls back to a standard manual-reset waitable timer on older builds.
        let raw = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .or_else(|_| {
                CreateWaitableTimerExW(
                    None,
                    PCWSTR::null(),
                    CREATE_WAITABLE_TIMER_MANUAL_RESET,
                    TIMER_ALL_ACCESS.0,
                )
            })
        }
        .map_err(|e| WallpaperError::win("CreateWaitableTimerExW", e))?;

        let handle = OwnedHandle::new(raw).ok_or_else(|| {
            WallpaperError::DesktopHost("CreateWaitableTimerExW returned invalid handle".into())
        })?;
        Ok(Self { handle })
    }

    /// Sleeps accurately for `duration` (100ns resolution) OR returns immediately if `control` wakes.
    fn wait_for(&self, duration: Duration, control: &PlaybackControl) {
        let ticks_100ns = (duration.as_nanos() / 100) as i64;
        if ticks_100ns <= 0 {
            return;
        }
        // Negative value in SetWaitableTimer specifies relative time in 100-nanosecond intervals.
        let due_time = -ticks_100ns;
        // SAFETY: Arms the owned waitable timer with relative 100ns due time.
        if unsafe { SetWaitableTimer(self.handle.raw(), &raw const due_time, 0, None, None, false) }
            .is_err()
        {
            return;
        }
        let handles = [self.handle.raw(), control.wake_handle()];
        // SAFETY: Both handles are valid kernel objects; waits with 0% CPU until timer or wake event.
        let _ = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
    }
}

struct MonitorWorker {
    control: Arc<PlaybackControl>,
    thread: Option<JoinHandle<()>>,
}

impl MonitorWorker {
    fn spawn(
        assignment: MonitorWallpaperAssignment,
        mode: DesktopAttachmentMode,
        virtual_origin: (i32, i32),
        initially_paused: bool,
    ) -> Result<Self, WallpaperError> {
        let control = Arc::new(PlaybackControl::new(initially_paused)?);
        let ctl_clone = Arc::clone(&control);
        let mon_idx = assignment.monitor.index;

        let handle = thread::Builder::new()
            .name(format!("wisp-wallpaper-mon-{mon_idx}"))
            .spawn(move || {
                if let Err(err) = run_monitor_worker(&assignment, mode, virtual_origin, &ctl_clone)
                {
                    error!(
                        monitor = mon_idx,
                        path = %assignment.video_path.display(),
                        "wallpaper worker stopped with error: {err}"
                    );
                }
            })?;

        Ok(Self {
            control,
            thread: Some(handle),
        })
    }

    fn set_paused(&self, paused: bool) {
        self.control.set_paused(paused);
    }
}

impl Drop for MonitorWorker {
    fn drop(&mut self) {
        self.control.request_stop();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Multi-monitor hardware video-only live wallpaper engine.
/// Completely halts decode and presentation (`FPS = 0`) when paused via Win32 wait event.
pub struct WallpaperEngine {
    config: WallpaperConfig,
    paused: bool,
    workers: Vec<MonitorWorker>,
    had_active_wallpapers: bool,
}

impl WallpaperEngine {
    pub fn start(config: WallpaperConfig, initially_paused: bool) -> Result<Self, WallpaperError> {
        let mut engine = Self {
            config,
            paused: initially_paused,
            workers: Vec::new(),
            had_active_wallpapers: false,
        };
        engine.rebuild_workers();
        Ok(engine)
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        debug!(
            paused,
            workers = self.workers.len(),
            "updating wallpaper pause state"
        );
        for w in &self.workers {
            w.set_paused(paused);
        }
    }

    pub fn update_config(&mut self, config: WallpaperConfig) {
        if self.config == config {
            return;
        }
        self.config = config;
        self.rebuild_workers();
    }

    /// Rebuilds desktop hosts and swap chains after `TaskbarCreated` (`explorer.exe` restart)
    /// or `WM_DISPLAYCHANGE`.
    pub fn notify_shell_or_display_change(&mut self) {
        if self.config.enabled {
            info!("rebuilding wallpaper hosts after shell/display change");
            self.rebuild_workers();
        }
    }

    fn stop_workers(&mut self) {
        self.workers.clear();
        if self.had_active_wallpapers {
            restore_desktop_wallpaper();
            self.had_active_wallpapers = false;
        }
    }

    fn rebuild_workers(&mut self) {
        self.stop_workers();

        if !self.config.enabled {
            return;
        }

        let (monitors, virtual_origin) = enumerate_monitors();
        let assignments = resolve_monitor_assignments(&monitors, &self.config);
        if assignments.is_empty() {
            debug!("wallpaper enabled but no video_path configured for any monitor");
            return;
        }

        let mode = match discover_desktop_host() {
            Ok(m) => m,
            Err(err) => {
                warn!("cannot attach wallpaper host: {err}");
                return;
            }
        };

        for assignment in assignments {
            match MonitorWorker::spawn(assignment, mode, virtual_origin, self.paused) {
                Ok(worker) => {
                    self.workers.push(worker);
                    self.had_active_wallpapers = true;
                }
                Err(err) => {
                    error!("failed to spawn wallpaper monitor worker: {err}");
                }
            }
        }
    }
}

impl Drop for WallpaperEngine {
    fn drop(&mut self) {
        self.stop_workers();
        info!("wallpaper engine stopped cleanly");
    }
}

fn run_monitor_worker(
    assignment: &MonitorWallpaperAssignment,
    mode: DesktopAttachmentMode,
    virtual_origin: (i32, i32),
    control: &PlaybackControl,
) -> Result<(), WallpaperError> {
    let _com = ComGuard::init(COINIT_MULTITHREADED)
        .map_err(|e| WallpaperError::win("CoInitializeEx(MTA)", e))?;
    let _mf = MfGuard::startup()?;
    let timer = HighResTimer::create()?;

    let rel_rect = compute_monitor_relative_rect(assignment.monitor.bounds, virtual_origin);
    let host = WallpaperHostWindow::create(mode, rel_rect)?;
    let mut presenter = D3D11Presenter::new(host.hwnd(), host.width(), host.height())?;
    let mut decoder = ZeroCopyVideoDecoder::open(&assignment.video_path, presenter.dxgi_manager())?;

    let mut clock = PresentationClock::new(Instant::now());

    loop {
        // 1. TRUE PAUSE GATE: blocks on Win32 Event with ZERO ReadSample, ZERO GPU Blt, FPS = 0.
        let was_paused = wait_while_paused(control);
        if control.is_stopped() {
            break;
        }
        if was_paused {
            clock.reset(Instant::now());
            host.assert_z_order();
        }
        control.clear_wake();
        if control.is_stopped() || control.is_paused() {
            continue;
        }

        // 2. Pull exactly ONE zero-copy DXVA GPU NV12 sample. Never re-present without a new sample.
        match decoder.read_next_frame()? {
            DecodedFrame::GpuFrame {
                texture,
                subresource_index,
                pts_100ns,
                sample,
            } => {
                if let Some(delay) = clock.delay_for_sample(
                    pts_100ns,
                    decoder.frame_duration_100ns(),
                    Instant::now(),
                ) {
                    timer.wait_for(delay, control);
                    if control.is_stopped() || control.is_paused() {
                        // Drop `sample` immediately so DXVA surface returns to pool before pausing!
                        drop(sample);
                        continue;
                    }
                }

                presenter.present_nv12_texture(
                    &texture,
                    subresource_index,
                    decoder.video_size(),
                    assignment.scale,
                )?;
                // Explicitly release `sample` right after Present so DXVA decode surfaces return promptly.
                drop(sample);
            }
            DecodedFrame::LoopRestarted => {
                clock.reset(Instant::now());
            }
            DecodedFrame::Skip => {
                let fallback =
                    Duration::from_micros((decoder.frame_duration_100ns().max(10_000) / 10) as u64)
                        .min(Duration::from_millis(33));
                timer.wait_for(fallback, control);
            }
        }
    }

    // Drop decoder and presenter BEFORE destroying the DirectComposition target HWND.
    drop(decoder);
    drop(presenter);
    drop(host);
    debug!(
        monitor = assignment.monitor.index,
        "wallpaper monitor worker exited cleanly"
    );
    Ok(())
}

fn wait_while_paused(control: &PlaybackControl) -> bool {
    let mut paused_once = false;
    while control.is_paused() && !control.is_stopped() {
        paused_once = true;
        control.clear_wake();
        if !control.is_paused() || control.is_stopped() {
            break;
        }
        // SAFETY: Blocks with 0% CPU & 0% GPU until Pause ends or Stop is signaled.
        let _ = unsafe { WaitForSingleObject(control.wake_handle(), INFINITE) };
    }
    paused_once
}

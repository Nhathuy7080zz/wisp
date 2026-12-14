use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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

/// Grace window before releasing DXVA decode surfaces on pause: keeps brief Alt-Tabs and soak tests
/// instant with zero handle churn while freeing 100% of DXVA DPB memory during real gaming sessions.
const PAUSE_DECODER_RELEASE_GRACE_MS: u32 = 500;

/// Lock-free playback control signaled via a Win32 manual-reset Event so the worker thread
/// waits with 0% CPU until state changes (Pause/Resume/Stop).
struct PlaybackControl {
    paused: AtomicBool,
    stop: AtomicBool,
    /// Live measured FPS (`f32::to_bits`), `0.0` when paused.
    fps_bits: AtomicU32,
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
            fps_bits: AtomicU32::new(0.0_f32.to_bits()),
            wake_event,
        })
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
        if paused {
            self.set_fps(0.0);
        }
        // SAFETY: Signals the valid event handle to wake the worker thread immediately.
        let _ = unsafe { SetEvent(self.wake_event.raw()) };
    }

    fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        self.set_fps(0.0);
        // SAFETY: Signals the valid event handle to terminate any wait immediately.
        let _ = unsafe { SetEvent(self.wake_event.raw()) };
    }

    fn set_fps(&self, fps: f32) {
        self.fps_bits
            .store(fps.max(0.0).to_bits(), Ordering::Relaxed);
    }

    fn current_fps(&self) -> f32 {
        f32::from_bits(self.fps_bits.load(Ordering::Relaxed))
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
/// frame pacing without raising global `timeBeginPeriod`.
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

    fn current_fps(&self) -> f32 {
        self.control.current_fps()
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
/// Uses strict video-only `IMFSourceReader` (`VolumeMixerSessions == 0`) with a monitor-sized
/// opaque `BGRA8` D3D11 presenter.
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

    /// Returns the primary active wallpaper's live rendered FPS (`0.0` when paused or stopped).
    #[must_use]
    pub fn current_fps(&self) -> f32 {
        if self.paused {
            return 0.0;
        }
        self.workers
            .iter()
            .map(MonitorWorker::current_fps)
            .fold(0.0_f32, f32::max)
    }

    /// Returns the number of currently active wallpaper monitor workers.
    #[must_use]
    pub fn active_monitor_count(&self) -> u32 {
        self.workers.len() as u32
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

    let rel_rect = compute_monitor_relative_rect(assignment.monitor.bounds, virtual_origin);
    let host = WallpaperHostWindow::create(mode, rel_rect)?;

    let res = run_source_reader_loop(assignment, &host, control);
    drop(host);
    debug!(
        monitor = assignment.monitor.index,
        "wallpaper worker exited cleanly"
    );
    res
}

fn run_source_reader_loop(
    assignment: &MonitorWallpaperAssignment,
    host: &WallpaperHostWindow,
    control: &PlaybackControl,
) -> Result<(), WallpaperError> {
    let timer = HighResTimer::create()?;
    let mut presenter = D3D11Presenter::new(
        host.hwnd(),
        assignment.monitor.bounds,
        host.width(),
        host.height(),
    )?;
    let mut decoder: Option<ZeroCopyVideoDecoder> = if control.is_paused() {
        None
    } else {
        Some(ZeroCopyVideoDecoder::open(
            &assignment.video_path,
            presenter.dxgi_manager(),
        )?)
    };
    let mut clock = PresentationClock::new(Instant::now());
    let mut last_pts_100ns: i64 = 0;

    let min_present_interval = if assignment.max_fps > 0 {
        Some(Duration::from_nanos(
            1_000_000_000 / u64::from(assignment.max_fps),
        ))
    } else {
        None
    };
    let mut last_present_at: Option<Instant> = None;
    let mut fps_window_start = Instant::now();
    let mut fps_window_frames: u32 = 0;
    let mut active_since = Instant::now();
    let mut startup_trimmed = false;

    loop {
        if control.is_stopped() {
            break;
        }
        if control.is_paused() {
            wait_while_paused_with_release(control, &mut presenter, &mut decoder);
            if control.is_stopped() {
                break;
            }
            // Resumed from pause.
            clock.reset(Instant::now());
            last_present_at = None;
            fps_window_start = Instant::now();
            fps_window_frames = 0;
            active_since = Instant::now();
            startup_trimmed = false;
            host.assert_z_order();
        }

        control.clear_wake();
        if control.is_stopped() || control.is_paused() {
            continue;
        }

        if decoder.is_none() {
            let opened =
                ZeroCopyVideoDecoder::open(&assignment.video_path, presenter.dxgi_manager())?;
            if last_pts_100ns > 0 {
                let _ = opened.seek_to_100ns(last_pts_100ns);
            }
            decoder = Some(opened);
            clock.reset(Instant::now());
        }

        // One-time gentle working-set trim 2s after startup/resume to evict cold MF/DLL init pages.
        if !startup_trimmed && active_since.elapsed() >= Duration::from_secs(2) {
            startup_trimmed = true;
            presenter.trim_memory();
        }

        let Some(dec) = decoder.as_mut() else {
            continue;
        };

        let frame = dec.read_next_frame()?;
        let video_size = dec.video_size();
        let frame_dur = dec.frame_duration_100ns();

        match frame {
            DecodedFrame::GpuFrame {
                texture,
                subresource_index,
                pts_100ns,
                sample,
            } => {
                if let Some(delay) = clock.delay_for_sample(pts_100ns, frame_dur, Instant::now()) {
                    timer.wait_for(delay, control);
                    if control.is_stopped() || control.is_paused() {
                        drop(sample);
                        continue;
                    }
                }

                // Honor explicit `max_fps` cap by skipping intermediate GPU presents.
                let now = Instant::now();
                let should_present = match (min_present_interval, last_present_at) {
                    (Some(min_iv), Some(prev)) => now.saturating_duration_since(prev) >= min_iv,
                    _ => true,
                };

                if should_present {
                    presenter.present_nv12_texture(
                        &texture,
                        subresource_index,
                        video_size,
                        assignment.scale,
                    )?;
                    // The convert pass is queued on the decoder's own device (ordered by the driver),
                    // so the DXVA slice can return to the decoder pool right away.
                    drop(sample);
                    last_pts_100ns = pts_100ns;
                    last_present_at = Some(now);
                    fps_window_frames = fps_window_frames.saturating_add(1);
                    let elapsed = now.saturating_duration_since(fps_window_start);
                    if elapsed >= Duration::from_secs(1) {
                        let fps = fps_window_frames as f32 / elapsed.as_secs_f32();
                        control.set_fps(fps);
                        debug!(fps = format!("{fps:.1}"), "measured wallpaper playback fps");
                        fps_window_start = now;
                        fps_window_frames = 0;
                    }
                } else {
                    drop(sample);
                }
            }
            DecodedFrame::LoopRestarted => {
                last_pts_100ns = 0;
                clock.reset(Instant::now());
            }
            DecodedFrame::Skip => {
                let fallback = Duration::from_micros((frame_dur.max(10_000) / 10) as u64)
                    .min(Duration::from_millis(33));
                timer.wait_for(fallback, control);
            }
        }
    }

    presenter.release_decoder_refs();
    drop(decoder);
    drop(presenter);
    Ok(())
}

/// 2-phase pause wait:
/// 1. Waits up to `PAUSE_DECODER_RELEASE_GRACE_MS` keeping decoder warm (instant Alt-Tab / soak test).
/// 2. If still paused, releases DXVA decode surfaces & trims memory to ~15–25 MB and sleeps infinitely.
fn wait_while_paused_with_release(
    control: &PlaybackControl,
    presenter: &mut D3D11Presenter,
    decoder: &mut Option<ZeroCopyVideoDecoder>,
) {
    let pause_start = Instant::now();
    let mut released_decoder = decoder.is_none();
    let mut trimmed_on_pause = false;

    while control.is_paused() && !control.is_stopped() {
        control.clear_wake();
        if !control.is_paused() || control.is_stopped() {
            break;
        }

        if !released_decoder {
            let elapsed_ms = pause_start.elapsed().as_millis() as u32;
            if elapsed_ms < PAUSE_DECODER_RELEASE_GRACE_MS {
                let remaining = PAUSE_DECODER_RELEASE_GRACE_MS - elapsed_ms;
                // SAFETY: Blocks with 0% CPU during grace window until Resume/Stop/timeout.
                let _ = unsafe { WaitForSingleObject(control.wake_handle(), remaining) };
                continue;
            }
            // Sustained pause: drop cached DXVA views + video processor, drop decoder, trim RAM.
            presenter.release_decoder_refs();
            *decoder = None;
            presenter.trim_memory();
            released_decoder = true;
            trimmed_on_pause = true;
            debug!("released DXVA decoder surfaces and trimmed memory during sustained pause");
            continue;
        }

        if !trimmed_on_pause {
            presenter.trim_memory();
            trimmed_on_pause = true;
        }

        // SAFETY: Blocks with 0% CPU & 0% GPU until Resume or Stop is signaled.
        let _ = unsafe { WaitForSingleObject(control.wake_handle(), INFINITE) };
    }
}

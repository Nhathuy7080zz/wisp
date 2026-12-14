use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tracing::{debug, error, info, warn};
use windows::Win32::System::Com::COINIT_MULTITHREADED;
use wisp_core::WallpaperConfig;
use wisp_core::win32::ComGuard;

use crate::decoder::{DecodedFrame, MfGuard, ZeroCopyVideoDecoder};
use crate::error::WallpaperError;
use crate::host::{
    DesktopAttachmentMode, WallpaperHostWindow, discover_desktop_host, enumerate_monitors,
    restore_desktop_wallpaper,
};
use crate::layout::{
    MonitorWallpaperAssignment, compute_frame_delay, compute_monitor_relative_rect,
    resolve_monitor_assignments,
};
use crate::renderer::D3D11Presenter;

#[derive(Debug, Default)]
struct PlaybackControl {
    paused: bool,
    stop: bool,
}

struct MonitorWorker {
    control: Arc<(Mutex<PlaybackControl>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl MonitorWorker {
    fn spawn(
        assignment: MonitorWallpaperAssignment,
        mode: DesktopAttachmentMode,
        virtual_origin: (i32, i32),
        initially_paused: bool,
    ) -> Result<Self, WallpaperError> {
        let control = Arc::new((
            Mutex::new(PlaybackControl {
                paused: initially_paused,
                stop: false,
            }),
            Condvar::new(),
        ));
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
        let (lock, cvar) = &*self.control;
        if let Ok(mut ctl) = lock.lock() {
            ctl.paused = paused;
            cvar.notify_all();
        }
    }
}

impl Drop for MonitorWorker {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.control;
        if let Ok(mut ctl) = lock.lock() {
            ctl.stop = true;
            ctl.paused = false;
            cvar.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Multi-monitor hardware video-only live wallpaper engine.
/// Completely halts decode and presentation (`FPS = 0`) when paused via `Condvar`.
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
    control: &Arc<(Mutex<PlaybackControl>, Condvar)>,
) -> Result<(), WallpaperError> {
    let _com = ComGuard::init(COINIT_MULTITHREADED)
        .map_err(|e| WallpaperError::win("CoInitializeEx(MTA)", e))?;
    let _mf = MfGuard::startup()?;

    let rel_rect = compute_monitor_relative_rect(assignment.monitor.bounds, virtual_origin);
    let host = WallpaperHostWindow::create(mode, rel_rect)?;
    let mut presenter = D3D11Presenter::new(host.hwnd(), host.width(), host.height())?;
    let mut decoder = ZeroCopyVideoDecoder::open(&assignment.video_path, presenter.dxgi_manager())?;

    let mut playback_origin = Instant::now();
    let mut first_pts_100ns: Option<i64> = None;

    loop {
        // 1. TRUE PAUSE GATE: blocks on Condvar with ZERO ReadSample, ZERO GPU Blt, FPS = 0.
        let was_paused = wait_if_paused(control);
        if is_stopped(control) {
            break;
        }
        if was_paused {
            // Reset presentation clock smoothly on resume so we never burst catch-up frames.
            playback_origin = Instant::now();
            first_pts_100ns = None;
            host.assert_z_order();
        }

        // 2. Pull one zero-copy DXVA GPU NV12 sample.
        match decoder.read_next_frame()? {
            DecodedFrame::GpuFrame {
                texture,
                subresource_index,
                pts_100ns,
                sample,
            } => {
                let start_pts = *first_pts_100ns.get_or_insert(pts_100ns);
                if let Some(delay) =
                    compute_frame_delay(pts_100ns, start_pts, playback_origin, Instant::now())
                {
                    let clamped = delay.min(Duration::from_millis(250));
                    wait_interruptible(control, clamped);
                    if is_stopped(control) || is_paused(control) {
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
                // Explicitly release `sample` after Present so DXVA decode surfaces never accumulate.
                drop(sample);
            }
            DecodedFrame::LoopRestarted => {
                playback_origin = Instant::now();
                first_pts_100ns = None;
            }
            DecodedFrame::Skip => {
                let fallback =
                    Duration::from_micros((decoder.frame_duration_100ns().max(10_000) / 10) as u64)
                        .min(Duration::from_millis(33));
                wait_interruptible(control, fallback);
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

fn wait_if_paused(control: &Arc<(Mutex<PlaybackControl>, Condvar)>) -> bool {
    let (lock, cvar) = &**control;
    let Ok(mut guard) = lock.lock() else {
        return false;
    };
    let mut paused_at_least_once = false;
    while guard.paused && !guard.stop {
        paused_at_least_once = true;
        guard = match cvar.wait(guard) {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
    }
    paused_at_least_once
}

fn wait_interruptible(control: &Arc<(Mutex<PlaybackControl>, Condvar)>, duration: Duration) {
    let (lock, cvar) = &**control;
    if let Ok(guard) = lock.lock()
        && !guard.stop
        && !guard.paused
    {
        let _ = cvar.wait_timeout(guard, duration);
    }
}

fn is_stopped(control: &Arc<(Mutex<PlaybackControl>, Condvar)>) -> bool {
    control.0.lock().is_ok_and(|g| g.stop)
}

fn is_paused(control: &Arc<(Mutex<PlaybackControl>, Condvar)>) -> bool {
    control.0.lock().is_ok_and(|g| g.paused)
}

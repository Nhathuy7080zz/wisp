use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossbeam_channel::{RecvTimeoutError, bounded};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tracing::{debug, warn};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(150);

/// Watches the parent directory of `wisp.toml` so both in-place edits and atomic renames
/// trigger a debounced reload notification to the daemon controller window.
pub struct ConfigWatcher {
    _watcher: RecommendedWatcher,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ConfigWatcher {
    pub fn start(config_path: &Path, target_hwnd: HWND, reload_msg: u32) -> Result<Self> {
        let watch_dir = resolve_watch_dir(config_path);
        let file_name = config_path
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .context("config path has no file name")?;

        let (tx, rx) = bounded::<()>(8);
        let target_name = file_name;

        let mut watcher =
            notify::recommended_watcher(move |res: notify::Result<Event>| match res {
                Ok(event) => {
                    let touches_target = event
                        .paths
                        .iter()
                        .any(|p| p.file_name().is_some_and(|n| n == target_name));
                    if touches_target {
                        let _ = tx.try_send(());
                    }
                }
                Err(err) => {
                    warn!("config watcher error: {err}");
                }
            })
            .context("failed to create filesystem watcher")?;

        if watch_dir.exists() {
            watcher
                .watch(&watch_dir, RecursiveMode::NonRecursive)
                .with_context(|| format!("failed to watch '{}'", watch_dir.display()))?;
            debug!("watching '{}' for config changes", watch_dir.display());
        } else {
            debug!(
                "config directory '{}' does not exist yet; hot-reload inactive until created",
                watch_dir.display()
            );
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop);
        let hwnd_raw = target_hwnd.0 as usize;

        let worker = thread::Builder::new()
            .name("wisp-config-debounce".to_string())
            .spawn(move || {
                let mut pending_deadline: Option<Instant> = None;

                while !stop_clone.load(Ordering::Relaxed) {
                    let timeout = match pending_deadline {
                        Some(deadline) => deadline.saturating_duration_since(Instant::now()),
                        None => Duration::from_millis(500),
                    };

                    match rx.recv_timeout(timeout) {
                        Ok(()) => {
                            pending_deadline = Some(Instant::now() + DEBOUNCE_WINDOW);
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            if let Some(deadline) = pending_deadline
                                && Instant::now() >= deadline
                            {
                                pending_deadline = None;
                                let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
                                // SAFETY: PostMessageW is thread-safe; invalid HWND simply returns an error.
                                let _ = unsafe {
                                    PostMessageW(Some(hwnd), reload_msg, WPARAM(0), LPARAM(0))
                                };
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .context("failed to spawn config debounce thread")?;

        Ok(Self {
            _watcher: watcher,
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn resolve_watch_dir(config_path: &Path) -> PathBuf {
    match config_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    }
}

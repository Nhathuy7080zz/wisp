use std::time::Instant;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources, GetProcessHandleCount,
    GetProcessTimes,
};
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};

/// Snapshot of OS handle and GUI resource counts for the current process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceSnapshot {
    pub kernel_handles: u32,
    pub gdi_objects: u32,
    pub user_objects: u32,
}

impl ResourceSnapshot {
    #[must_use]
    pub fn capture() -> Self {
        // SAFETY: GetCurrentProcess returns the pseudo-handle for this process.
        let proc = unsafe { GetCurrentProcess() };
        let mut kernel_handles: u32 = 0;
        // SAFETY: Writes process handle count into `kernel_handles`.
        let _ = unsafe { GetProcessHandleCount(proc, &raw mut kernel_handles) };
        // SAFETY: Queries GDI & User object counts for this process.
        let gdi_objects = unsafe { GetGuiResources(proc, GR_GDIOBJECTS) };
        let user_objects = unsafe { GetGuiResources(proc, GR_USEROBJECTS) };
        Self {
            kernel_handles,
            gdi_objects,
            user_objects,
        }
    }
}

/// On-demand process CPU & memory telemetry sampler (zero background polling when UI is closed).
pub struct TelemetrySampler {
    started_at: Instant,
    last_sample_at: Instant,
    last_cpu_100ns: u64,
    cpu_cores: f64,
}

impl TelemetrySampler {
    #[must_use]
    pub fn new() -> Self {
        let now = Instant::now();
        let cpu_cores =
            std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get) as f64;
        Self {
            started_at: now,
            last_sample_at: now,
            last_cpu_100ns: query_process_cpu_100ns(),
            cpu_cores,
        }
    }

    #[must_use]
    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    /// Returns `(cpu_percent, working_set_mb, private_mb)` computed on demand.
    pub fn sample(&mut self) -> (f32, f32, f32) {
        let now = Instant::now();
        let cur_cpu = query_process_cpu_100ns();
        let elapsed_secs = now
            .saturating_duration_since(self.last_sample_at)
            .as_secs_f64();

        let cpu_pct = if elapsed_secs >= 0.05 {
            let delta_secs = (cur_cpu.saturating_sub(self.last_cpu_100ns) as f64) * 1e-7;
            self.last_sample_at = now;
            self.last_cpu_100ns = cur_cpu;
            ((delta_secs / (elapsed_secs * self.cpu_cores)) * 100.0).clamp(0.0, 100.0) as f32
        } else {
            0.0
        };

        let (ws_mb, priv_mb) = query_memory_mb();
        (cpu_pct, ws_mb, priv_mb)
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

fn query_process_cpu_100ns() -> u64 {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: Queries current process kernel + user CPU times into valid stack FILETIMEs.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    }
    .is_ok();
    if ok {
        filetime_to_u64(kernel).saturating_add(filetime_to_u64(user))
    } else {
        0
    }
}

fn query_memory_mb() -> (f32, f32) {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: `counters.cb` matches exact size of PROCESS_MEMORY_COUNTERS_EX.
    let ok = unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), counters.cb)
    }
    .as_bool();
    if ok {
        let ws = counters.WorkingSetSize as f32 / (1024.0 * 1024.0);
        let priv_mb = counters.PrivateUsage as f32 / (1024.0 * 1024.0);
        (ws, priv_mb)
    } else {
        (0.0, 0.0)
    }
}

/// Queries whether Windows Shell Auto-Hide Taskbar is currently enabled.
#[must_use]
pub fn query_taskbar_autohide() -> bool {
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    // SAFETY: Queries Windows Shell Auto-Hide state via SHAppBarMessage(ABM_GETSTATE).
    let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &raw mut data) };
    (state & (ABS_AUTOHIDE as usize)) != 0
}

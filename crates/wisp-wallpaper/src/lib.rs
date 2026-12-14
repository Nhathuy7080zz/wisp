//! Hardware video-only zero-copy live wallpaper engine (Media Foundation + D3D11 + `DirectComposition`).
//!
//! Strict invariants:
//! - Video-only hardware decode via `IMFSourceReader` + `IMFDXGIDeviceManager` (`NV12` GPU textures).
//! - Audio streams are explicitly disabled (`SetStreamSelection(ALL_STREAMS, false)` then
//!   `SetStreamSelection(FIRST_VIDEO_STREAM, true)`), ensuring `wisp.exe` never opens WASAPI
//!   or appears in the Windows Volume Mixer.
//! - D3D11 device created on the adapter that scans out the target monitor (no cross-adapter copies).
//! - One fixed-function `VideoProcessorBlt` per new frame converts + scales the DXVA `NV12` slice into
//!   a monitor-sized, opaque (`DXGI_ALPHA_MODE_IGNORE`) `BGRA8` `FLIP_DISCARD` composition swap chain,
//!   so DWM only composes a 1:1 surface. Handing DWM a non-1:1 `YUV` surface (e.g. 4K `NV12` on a
//!   1080p panel) makes DWM run its own video processor + 3D pass every frame whenever MPO is
//!   unavailable, which is what pushed `dwm.exe` to ~30% GPU.
//! - High-resolution `CreateWaitableTimerExW` PTS pacing (never spins or re-presents stale frames).
//! - Supports both Windows 11 24H2+ Raised Desktop (`Progman` + `WS_EX_NOREDIRECTIONBITMAP` +
//!   `SHELLDLL_DefView`) and classic Windows 10/11 `WorkerW` desktop hierarchies.

pub mod decoder;
pub mod engine;
pub mod error;
pub mod host;
pub mod layout;
pub mod renderer;
pub mod shader;

pub use engine::WallpaperEngine;
pub use error::WallpaperError;
pub use layout::{
    MonitorWallpaperAssignment, NormalizedRect, PresentationClock, compute_frame_delay,
    compute_monitor_relative_rect, compute_normalized_video_rects, compute_scale_rects,
    resolve_monitor_assignments,
};

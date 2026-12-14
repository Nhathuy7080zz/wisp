//! Hardware video-only zero-copy live wallpaper engine (Media Foundation + D3D11 + `DirectComposition`).
//!
//! Strict invariants:
//! - Video-only hardware decode via `IMFSourceReader` + `IMFDXGIDeviceManager` (`NV12` GPU textures).
//! - Audio streams are explicitly disabled (`SetStreamSelection(ALL_STREAMS, false)` then
//!   `SetStreamSelection(FIRST_VIDEO_STREAM, true)`), ensuring `wisp.exe` never opens WASAPI
//!   or appears in the Windows Volume Mixer.
//! - Zero CPU frame readback: `IMFDXGIBuffer` → `ID3D11Texture2D` → `ID3D11VideoContext::VideoProcessorBlt`
//!   → `IDXGISwapChain1` (`CreateSwapChainForComposition`) → `IDCompositionVisual`.
//! - Supports both Windows 11 24H2+ Raised Desktop (`Progman` + `WS_EX_NOREDIRECTIONBITMAP` +
//!   `SHELLDLL_DefView`) and classic Windows 10/11 `WorkerW` desktop hierarchies.

pub mod decoder;
pub mod engine;
pub mod error;
pub mod host;
pub mod layout;
pub mod renderer;

pub use engine::WallpaperEngine;
pub use error::WallpaperError;
pub use layout::{
    MonitorWallpaperAssignment, compute_frame_delay, compute_monitor_relative_rect,
    compute_scale_rects, resolve_monitor_assignments,
};

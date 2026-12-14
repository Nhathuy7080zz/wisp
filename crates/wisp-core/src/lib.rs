pub mod color;
pub mod config;
pub mod error;
pub mod geometry;
pub mod state;
pub mod tap_ipc;

#[cfg(all(windows, feature = "win32"))]
pub mod win32;

pub use color::RgbaColor;
pub use config::{
    GeneralConfig, MonitorWallpaperConfig, PauseConfig, ScaleMode, TaskbarAlignment,
    TaskbarAppearance, TaskbarConfig, TaskbarStyle, TweaksConfig, VolumeConfig, WallpaperConfig,
    WispConfig,
};
pub use error::ConfigError;
pub use geometry::{MonitorInfo, Rect};
pub use state::{PauseReason, PauseState};

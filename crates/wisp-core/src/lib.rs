pub mod color;
pub mod config;
pub mod error;
pub mod geometry;
pub mod ipc;
pub mod state;
pub mod tap_ipc;

#[cfg(all(windows, feature = "win32"))]
pub mod win32;

pub use color::RgbaColor;
pub use config::{
    GeneralConfig, LanguagePref, LoggingConfig, MonitorWallpaperConfig, PauseConfig, ScaleMode,
    ShapeMargins, TASKBAR_SHAPE_MAX_PX, TaskbarAlignment, TaskbarAppearance, TaskbarConfig,
    TaskbarShapeConfig, TaskbarStyle, TweaksConfig, UiLanguage, VolumeConfig, WallpaperConfig,
    WispConfig,
};
pub use error::ConfigError;
pub use geometry::{MonitorInfo, Rect, is_taskbar_revealed, rects_cover};
pub use state::{PauseReason, PauseState};

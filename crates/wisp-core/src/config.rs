use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::color::RgbaColor;
use crate::error::ConfigError;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WispConfig {
    pub general: GeneralConfig,
    pub logging: LoggingConfig,
    pub pause: PauseConfig,
    pub taskbar: TaskbarConfig,
    pub volume: VolumeConfig,
    pub wallpaper: WallpaperConfig,
    pub tweaks: TweaksConfig,
}

/// Language the UI and tray are actually rendered in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiLanguage {
    Vi,
    En,
}

/// `general.language`: follow the Windows display language, or force one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePref {
    #[default]
    Auto,
    Vi,
    En,
}

impl LanguagePref {
    /// Resolves the preference; `system` is only asked when the preference is `Auto`.
    #[must_use]
    pub fn resolve_with(self, system: impl FnOnce() -> UiLanguage) -> UiLanguage {
        match self {
            Self::Auto => system(),
            Self::Vi => UiLanguage::Vi,
            Self::En => UiLanguage::En,
        }
    }

    /// Resolves `Auto` against the Windows display language.
    #[cfg(all(windows, feature = "win32"))]
    #[must_use]
    pub fn resolve(self) -> UiLanguage {
        self.resolve_with(crate::win32::system_ui_language)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub start_paused: bool,
    pub language: LanguagePref,
    pub start_with_windows: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            start_paused: false,
            language: LanguagePref::Auto,
            start_with_windows: false,
        }
    }
}

/// `[logging]`: off by default, so nothing is written to disk and log calls stay a cheap no-op.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    /// Write `%LOCALAPPDATA%\wisp\wisp.log` (read at startup; `wisp --log` forces it on).
    pub enabled: bool,
    pub level: String,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            level: "info".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PauseConfig {
    pub enabled: bool,
    pub pause_on_fullscreen: bool,
    pub pause_on_borderless: bool,
    pub pause_on_maximized: bool,
    pub pause_on_lock_screen: bool,
    pub pause_on_display_off: bool,
    pub pause_on_battery_saver: bool,
    pub borderless_tolerance_px: i32,
    pub always_pause_processes: Vec<String>,
    pub ignore_processes: Vec<String>,
}

impl Default for PauseConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            pause_on_fullscreen: true,
            pause_on_borderless: true,
            pause_on_maximized: false,
            pause_on_lock_screen: true,
            pause_on_display_off: true,
            pause_on_battery_saver: false,
            borderless_tolerance_px: 2,
            always_pause_processes: Vec::new(),
            ignore_processes: vec![
                "explorer.exe".to_string(),
                "SearchHost.exe".to_string(),
                "StartMenuExperienceHost.exe".to_string(),
                "ShellExperienceHost.exe".to_string(),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarStyle {
    Normal,
    Opaque,
    Clear,
    Blur,
    Acrylic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskbarAppearance {
    pub style: TaskbarStyle,
    pub color: String,
}

impl TaskbarAppearance {
    #[must_use]
    pub fn new(style: TaskbarStyle, color: impl Into<String>) -> Self {
        Self {
            style,
            color: color.into(),
        }
    }

    pub fn parsed_color(&self) -> Result<RgbaColor, ConfigError> {
        RgbaColor::parse_hex(&self.color)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskbarConfig {
    pub enabled: bool,
    pub hide_border: bool,
    pub desktop: TaskbarAppearance,
    pub normal_window: TaskbarAppearance,
    pub maximized_window: TaskbarAppearance,
    pub start_opened: TaskbarAppearance,
    pub search_opened: TaskbarAppearance,
    pub task_view_opened: TaskbarAppearance,
    pub battery_saver: TaskbarAppearance,
    pub shape: TaskbarShapeConfig,
}

/// Largest accepted corner radius and per-side margin, in logical (96-DPI) pixels.
pub const TASKBAR_SHAPE_MAX_PX: u32 = 32;

/// RoundedTB-style taskbar shape, applied as a window region on `Shell_TrayWnd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskbarShapeConfig {
    pub enabled: bool,
    /// Corner radius in logical pixels (`0` keeps square corners).
    pub corner_radius: u32,
    /// Gap cut from each edge of the taskbar in logical pixels; the gap is click-through.
    pub margin: ShapeMargins,
    /// Dock-style: shrink the bar to fit Start, pinned and running app buttons.
    pub dynamic: bool,
    /// In dynamic mode, keep the system tray and clock as a separate rounded island.
    pub show_tray: bool,
    /// Restore the full-width bar while a maximized window is on that monitor.
    pub fill_on_maximize: bool,
}

impl Default for TaskbarShapeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            corner_radius: 8,
            margin: ShapeMargins::uniform(3),
            dynamic: false,
            show_tray: true,
            fill_on_maximize: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShapeMargins {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl ShapeMargins {
    #[must_use]
    pub const fn uniform(px: u32) -> Self {
        Self {
            left: px,
            top: px,
            right: px,
            bottom: px,
        }
    }
}

impl Default for TaskbarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hide_border: true,
            desktop: TaskbarAppearance::new(TaskbarStyle::Clear, "#00000000"),
            normal_window: TaskbarAppearance::new(TaskbarStyle::Acrylic, "#66121218"),
            maximized_window: TaskbarAppearance::new(TaskbarStyle::Opaque, "#FF181820"),
            start_opened: TaskbarAppearance::new(TaskbarStyle::Acrylic, "#AA181820"),
            search_opened: TaskbarAppearance::new(TaskbarStyle::Acrylic, "#AA181820"),
            task_view_opened: TaskbarAppearance::new(TaskbarStyle::Blur, "#88101018"),
            battery_saver: TaskbarAppearance::new(TaskbarStyle::Opaque, "#FF101014"),
            shape: TaskbarShapeConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumeConfig {
    pub enabled: bool,
    pub step_percent: f32,
    pub unmute_on_scroll_up: bool,
    pub unhook_when_paused: bool,
}

impl Default for VolumeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            step_percent: 2.0,
            unmute_on_scroll_up: true,
            unhook_when_paused: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScaleMode {
    #[default]
    Fill,
    Fit,
    Center,
    Stretch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorWallpaperConfig {
    pub monitor_index: usize,
    pub video_path: String,
    #[serde(default)]
    pub scale: ScaleMode,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperConfig {
    pub enabled: bool,
    pub video_path: String,
    pub scale: ScaleMode,
    /// Optional presentation FPS cap (`0` = native video FPS using windowless swapchain MPO).
    pub max_fps: u32,
    pub library_folders: Vec<String>,
    pub library_files: Vec<String>,
    pub monitors: Vec<MonitorWallpaperConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarAlignment {
    Left,
    Center,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TweaksConfig {
    pub enabled: bool,
    pub smart_autohide: bool,
    pub hide_taskbar: bool,
    pub taskbar_alignment: Option<TaskbarAlignment>,
    pub show_seconds_in_clock: Option<bool>,
}

impl WispConfig {
    /// Parses and validates a TOML configuration string.
    pub fn from_toml_str(input: &str) -> Result<Self, ConfigError> {
        let cfg: Self = toml::from_str(input)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Serializes to pretty TOML.
    pub fn to_toml_string(&self) -> Result<String, ConfigError> {
        self.validate()?;
        Ok(toml::to_string_pretty(self)?)
    }

    /// Loads `path` if present, otherwise returns `Default`.
    pub fn load_or_default(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::from_toml_str(&raw)
    }

    /// Writes `wisp.toml` atomically via a sibling temporary file + rename.
    pub fn save_atomic(&self, path: &Path) -> Result<(), ConfigError> {
        let serialized = self.to_toml_string()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
        let tmp_path = path.with_extension("toml.tmp");
        fs::write(&tmp_path, serialized).map_err(|source| ConfigError::Io {
            path: tmp_path.display().to_string(),
            source,
        })?;
        // On Windows, std::fs::rename replaces an existing target atomically (MoveFileExW MOVEFILE_REPLACE_EXISTING).
        fs::rename(&tmp_path, path).map_err(|source| ConfigError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Ok(())
    }

    /// Validates invariants across all sections.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let valid_levels = ["trace", "debug", "info", "warn", "error"];
        if !valid_levels
            .iter()
            .any(|lvl| lvl.eq_ignore_ascii_case(self.logging.level.trim()))
        {
            return Err(ConfigError::Validation {
                field: "logging.level",
                reason: format!(
                    "expected one of trace|debug|info|warn|error, got '{}'",
                    self.logging.level
                ),
            });
        }

        if !(0..=64).contains(&self.pause.borderless_tolerance_px) {
            return Err(ConfigError::Validation {
                field: "pause.borderless_tolerance_px",
                reason: format!(
                    "expected 0..=64, got {}",
                    self.pause.borderless_tolerance_px
                ),
            });
        }

        if !self.volume.step_percent.is_finite()
            || self.volume.step_percent <= 0.0
            || self.volume.step_percent > 50.0
        {
            return Err(ConfigError::Validation {
                field: "volume.step_percent",
                reason: format!("expected (0.0, 50.0], got {}", self.volume.step_percent),
            });
        }

        if self.wallpaper.max_fps > 240 {
            return Err(ConfigError::Validation {
                field: "wallpaper.max_fps",
                reason: format!("expected 0..=240, got {}", self.wallpaper.max_fps),
            });
        }

        for appearance in [
            &self.taskbar.desktop,
            &self.taskbar.normal_window,
            &self.taskbar.maximized_window,
            &self.taskbar.start_opened,
            &self.taskbar.search_opened,
            &self.taskbar.task_view_opened,
            &self.taskbar.battery_saver,
        ] {
            appearance.parsed_color()?;
        }

        let shape = &self.taskbar.shape;
        let m = shape.margin;
        for (field, value) in [
            ("taskbar.shape.corner_radius", shape.corner_radius),
            ("taskbar.shape.margin.left", m.left),
            ("taskbar.shape.margin.top", m.top),
            ("taskbar.shape.margin.right", m.right),
            ("taskbar.shape.margin.bottom", m.bottom),
        ] {
            if value > TASKBAR_SHAPE_MAX_PX {
                return Err(ConfigError::Validation {
                    field,
                    reason: format!("expected 0..={TASKBAR_SHAPE_MAX_PX}, got {value}"),
                });
            }
        }

        Ok(())
    }

    /// Resolves the default `wisp.toml` path: prefers a local `wisp.toml` beside the executable,
    /// falling back to `%APPDATA%\wisp\wisp.toml`.
    #[must_use]
    pub fn default_config_path() -> PathBuf {
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let portable = dir.join("wisp.toml");
            if portable.exists() {
                return portable;
            }
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("wisp").join("wisp.toml");
        }
        PathBuf::from("wisp.toml")
    }

    /// Resolves the runtime state directory (`%LOCALAPPDATA%\wisp`) for crash-safe restore journals.
    #[must_use]
    pub fn state_dir() -> PathBuf {
        if let Ok(local_appdata) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local_appdata).join("wisp");
        }
        std::env::temp_dir().join("wisp")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_toml_uses_valid_defaults() {
        let cfg = WispConfig::from_toml_str("").unwrap();
        assert_eq!(cfg, WispConfig::default());
        assert!(!cfg.tweaks.enabled);
        assert!(!cfg.wallpaper.enabled);
        assert!((cfg.volume.step_percent - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn parses_partial_override_and_round_trips() {
        let raw = r##"
[logging]
enabled = true
level = "debug"

[volume]
step_percent = 5.0

[taskbar.desktop]
style = "blur"
color = "#44112233"

[wallpaper]
enabled = true
video_path = "C:\\Media\\loop.mp4"
scale = "fit"

[tweaks]
enabled = true
smart_autohide = true
taskbar_alignment = "left"
"##;
        let cfg = WispConfig::from_toml_str(raw).unwrap();
        assert!(cfg.logging.enabled);
        assert_eq!(cfg.logging.level, "debug");
        assert!((cfg.volume.step_percent - 5.0).abs() < f32::EPSILON);
        assert_eq!(cfg.taskbar.desktop.style, TaskbarStyle::Blur);
        assert_eq!(cfg.wallpaper.scale, ScaleMode::Fit);
        assert_eq!(cfg.tweaks.taskbar_alignment, Some(TaskbarAlignment::Left));

        let serialized = cfg.to_toml_string().unwrap();
        let reparsed = WispConfig::from_toml_str(&serialized).unwrap();
        assert_eq!(cfg, reparsed);
    }

    #[test]
    fn parses_repo_example_toml() {
        let example = include_str!("../../../wisp.example.toml");
        let cfg = WispConfig::from_toml_str(example).unwrap();
        assert!(cfg.taskbar.enabled);
        assert!(cfg.volume.enabled);
        assert!(!cfg.tweaks.enabled);
    }

    #[test]
    fn logging_is_off_and_language_follows_windows_by_default() {
        let cfg = WispConfig::default();
        assert!(!cfg.logging.enabled);
        assert_eq!(cfg.general.language, LanguagePref::Auto);
        assert_eq!(
            LanguagePref::Auto.resolve_with(|| UiLanguage::Vi),
            UiLanguage::Vi
        );
        assert_eq!(
            LanguagePref::En.resolve_with(|| unreachable!("forced language never asks Windows")),
            UiLanguage::En
        );
    }

    #[test]
    fn older_config_keeps_explicit_language_and_ignores_legacy_log_level() {
        let cfg =
            WispConfig::from_toml_str("[general]\nlog_level = \"debug\"\nlanguage = \"vi\"\n")
                .unwrap();
        assert_eq!(cfg.general.language, LanguagePref::Vi);
        assert!(!cfg.logging.enabled);
        assert_eq!(cfg.logging.level, "info");
    }

    #[test]
    fn rejects_invalid_volume_step() {
        let err = WispConfig::from_toml_str("[volume]\nstep_percent = 0.0\n").unwrap_err();
        assert!(matches!(
            err,
            ConfigError::Validation {
                field: "volume.step_percent",
                ..
            }
        ));

        let err2 = WispConfig::from_toml_str("[volume]\nstep_percent = 75.0\n").unwrap_err();
        assert!(matches!(
            err2,
            ConfigError::Validation {
                field: "volume.step_percent",
                ..
            }
        ));
    }

    #[test]
    fn parses_taskbar_shape_and_rejects_oversized_radius() {
        let raw = "[taskbar.shape]\nenabled = true\ndynamic = true\ncorner_radius = 12\nmargin = { left = 4, top = 2, right = 4, bottom = 2 }\n";
        let cfg = WispConfig::from_toml_str(raw).unwrap();
        assert!(cfg.taskbar.shape.enabled && cfg.taskbar.shape.dynamic);
        assert_eq!(cfg.taskbar.shape.corner_radius, 12);
        assert_eq!(cfg.taskbar.shape.margin.top, 2);
        assert!(cfg.taskbar.shape.show_tray, "unset fields keep defaults");

        let too_round = "[taskbar.shape]\ncorner_radius = 99\n";
        assert!(WispConfig::from_toml_str(too_round).is_err());
    }

    #[test]
    fn rejects_invalid_taskbar_color() {
        let raw = "[taskbar.desktop]\nstyle = \"clear\"\ncolor = \"not-a-color\"\n";
        let err = WispConfig::from_toml_str(raw).unwrap_err();
        assert!(matches!(err, ConfigError::InvalidColor { .. }));
    }

    #[test]
    fn rejects_invalid_log_level_and_tolerance() {
        assert!(WispConfig::from_toml_str("[logging]\nlevel = \"verbose\"\n").is_err());
        assert!(WispConfig::from_toml_str("[pause]\nborderless_tolerance_px = -1\n").is_err());
        assert!(WispConfig::from_toml_str("[pause]\nborderless_tolerance_px = 999\n").is_err());
        assert!(WispConfig::from_toml_str("[wallpaper]\nmax_fps = 300\n").is_err());
    }

    #[test]
    fn parses_legacy_wallpaper_config_and_new_fields_round_trip() {
        let legacy =
            "[wallpaper]\nenabled = true\nvideo_path = \"C:\\\\a.mp4\"\nscale = \"fill\"\n";
        let cfg = WispConfig::from_toml_str(legacy).unwrap();
        assert_eq!(cfg.wallpaper.max_fps, 0);
        assert_eq!(cfg.wallpaper.library_folders, Vec::<String>::new());
        assert_eq!(cfg.wallpaper.library_files, Vec::<String>::new());

        let modern = r#"
[wallpaper]
enabled = true
video_path = "C:\\b.mp4"
scale = "center"
max_fps = 30
library_folders = ["C:\\Videos"]
library_files = ["C:\\b.mp4"]
"#;
        let cfg2 = WispConfig::from_toml_str(modern).unwrap();
        assert_eq!(cfg2.wallpaper.scale, ScaleMode::Center);
        assert_eq!(cfg2.wallpaper.max_fps, 30);
        assert_eq!(cfg2.wallpaper.library_folders, vec!["C:\\Videos"]);
        let serialized = cfg2.to_toml_string().unwrap();
        let reparsed = WispConfig::from_toml_str(&serialized).unwrap();
        assert_eq!(cfg2, reparsed);
    }

    #[test]
    fn atomic_save_and_reload_round_trip() {
        let dir = std::env::temp_dir().join(format!("wisp-cfg-test-{}", std::process::id()));
        let path = dir.join("wisp.toml");
        let mut cfg = WispConfig::default();
        cfg.volume.step_percent = 4.0;
        cfg.save_atomic(&path).unwrap();

        let loaded = WispConfig::load_or_default(&path).unwrap();
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&dir);
    }
}

//! Application state, action model, hit-test regions, and live config mutations for `wisp-ui`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use wisp_core::ipc::{DaemonStatus, MonitorStatusInfo};
use wisp_core::{
    LanguagePref, MonitorWallpaperConfig, RgbaColor, ScaleMode, ShapeMargins, TaskbarAlignment,
    TaskbarAppearance, TaskbarStyle, UiLanguage, WispConfig,
};

use crate::i18n::{Screen, TaskbarContext, t};
use crate::ipc_client::{self, ApplyOutcome};
use crate::thumbnails::{is_supported_video, scan_video_folder};

/// Slider ranges for the taskbar shape (logical px); the config accepts up to 32.
pub const SHAPE_RADIUS_SLIDER_MAX: u32 = 24;
pub const SHAPE_MARGIN_SLIDER_MAX: u32 = 16;

/// Axis-aligned DIP rectangle used for layout and hit-testing.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DipRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl DipRect {
    #[must_use]
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    #[must_use]
    pub const fn xywh(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }

    #[must_use]
    pub const fn width(self) -> f32 {
        self.right - self.left
    }

    #[must_use]
    pub const fn height(self) -> f32 {
        self.bottom - self.top
    }

    #[must_use]
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

/// Interactive slider identifier for continuous drag handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderKind {
    TaskbarOpacity,
    VolumeStep,
    BorderlessTolerance,
    ShapeRadius,
    ShapeMargin,
}

/// Which process list is receiving an inline `.exe` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessListTarget {
    AlwaysPause,
    Ignore,
}

/// Interactive control action emitted during Direct2D layout & hit-testing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    SelectScreen(Screen),
    TogglePause,

    // Dashboard / module switches
    ToggleWallpaper,
    ToggleTaskbar,
    ToggleVolume,
    ToggleTweaks,

    // Wallpapers
    SelectMonitor(Option<usize>),
    ClearMonitorOverride(usize),
    AddVideoFile,
    AddVideoFolder,
    SelectWallpaper(String),
    RemoveWallpaper(String),
    SetScaleMode(ScaleMode),
    SetMaxFps(u32),

    // Taskbar Studio
    ToggleHideBorder,
    SelectTaskbarContext(TaskbarContext),
    SetTaskbarStyle(TaskbarStyle),
    SetTaskbarSwatch(String),
    ToggleShape,
    ToggleShapeDynamic,
    ToggleShapeTray,
    ToggleShapeFillMaximized,

    // Volume & Tweaks
    ToggleVolumeUnmute,
    ToggleVolumeUnhook,
    ToggleSmartAutohide,
    ToggleHideTaskbar,
    SetTaskbarAlignment(Option<TaskbarAlignment>),
    SetShowSeconds(Option<bool>),

    // Pause Rules
    TogglePauseMaster,
    TogglePauseFullscreen,
    TogglePauseBorderless,
    TogglePauseMaximized,
    TogglePauseLock,
    TogglePauseDisplayOff,
    TogglePauseBattery,
    StartAddProcess(ProcessListTarget),
    RemoveProcess(ProcessListTarget, usize),

    // System
    ToggleStartWithWindows,
    SetLanguage(LanguagePref),
    ToggleLogging,
    OpenConfigFolder,
    OpenLogFile,
    ResetDefaults,
    RestartDaemon,

    // Continuous slider track (click or drag)
    Slider(SliderKind),
}

#[derive(Debug, Clone)]
pub struct HitRegion {
    pub rect: DipRect,
    pub action: UiAction,
}

/// Live UI state shared between Win32 message dispatch and Direct2D rendering.
pub struct UiState {
    pub config_path: PathBuf,
    pub log_path: PathBuf,
    pub config: WispConfig,
    /// Windows display language, read once at startup (used when `general.language = "auto"`).
    pub system_lang: UiLanguage,
    pub daemon_connected: bool,
    pub status: Option<Box<DaemonStatus>>,
    pub screen: Screen,
    pub scroll_y: f32,
    pub max_scroll_y: f32,

    // Interactive selections
    pub selected_monitor: Option<usize>,
    pub selected_tb_context: TaskbarContext,
    pub hovered_index: Option<usize>,
    pub active_slider: Option<(SliderKind, DipRect)>,
    pub editing_process_list: Option<ProcessListTarget>,

    // Transient feedback toast
    pub toast_text: Option<String>,
    pub toast_until: Option<Instant>,
    pub toast_is_error: bool,

    // Hit-regions rebuilt on every render pass
    pub hits: Vec<HitRegion>,
}

impl UiState {
    pub fn load(config_path: PathBuf) -> Self {
        let mut status = ipc_client::query_status();
        let daemon_connected = status.is_some();
        let config = status.as_ref().map_or_else(
            || WispConfig::load_or_default(&config_path).unwrap_or_default(),
            |st| st.config.clone(),
        );
        let log_path = status.as_ref().map_or_else(
            || WispConfig::state_dir().join("wisp.log"),
            |st| PathBuf::from(&st.log_path),
        );
        if status.is_none() {
            // Keep `status` as None in offline mode; monitors fall back to empty/default list.
            status = None;
        }

        Self {
            config_path,
            log_path,
            config,
            system_lang: wisp_core::win32::system_ui_language(),
            daemon_connected,
            status,
            screen: Screen::Dashboard,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            selected_monitor: None,
            selected_tb_context: TaskbarContext::Desktop,
            hovered_index: None,
            active_slider: None,
            editing_process_list: None,
            toast_text: None,
            toast_until: None,
            toast_is_error: false,
            hits: Vec::new(),
        }
    }

    /// Creates a rich deterministic preview snapshot for `--capture-screens` visual QA.
    #[must_use]
    pub fn for_screenshot_preview(config_path: PathBuf) -> Self {
        let mut config = WispConfig::load_or_default(&config_path).unwrap_or_default();
        config.wallpaper.enabled = true;
        if config.wallpaper.video_path.is_empty() {
            config.wallpaper.video_path = r"C:\Videos\sample.mp4".to_string();
        }
        if config.pause.always_pause_processes.is_empty() {
            config.pause.always_pause_processes = vec![
                "Valorant-Win64-Shipping.exe".to_string(),
                "cs2.exe".to_string(),
            ];
        }

        let status = DaemonStatus {
            pid: 14820,
            version: env!("CARGO_PKG_VERSION").to_string(),
            uptime_secs: 1845,
            paused: false,
            pause_reason: None,
            cpu_percent: 0.42,
            working_set_mb: 28.6,
            private_mb: 114.2,
            current_fps: 60.0,
            active_wallpaper_monitors: 1,
            monitors: vec![MonitorStatusInfo {
                index: 0,
                name: r"\\.\DISPLAY1".to_string(),
                width: 1920,
                height: 1080,
                is_primary: true,
            }],
            taskbar_autohide: true,
            volume_hook_installed: true,
            config_path: config_path.display().to_string(),
            log_path: WispConfig::state_dir()
                .join("wisp.log")
                .display()
                .to_string(),
            config: config.clone(),
        };

        Self {
            config_path,
            log_path: WispConfig::state_dir().join("wisp.log"),
            config,
            system_lang: wisp_core::win32::system_ui_language(),
            daemon_connected: true,
            status: Some(Box::new(status)),
            screen: Screen::Dashboard,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            selected_monitor: None,
            selected_tb_context: TaskbarContext::Normal,
            hovered_index: None,
            active_slider: None,
            editing_process_list: None,
            toast_text: None,
            toast_until: None,
            toast_is_error: false,
            hits: Vec::new(),
        }
    }

    #[must_use]
    pub fn lang(&self) -> UiLanguage {
        let system = self.system_lang;
        self.config.general.language.resolve_with(|| system)
    }

    pub fn poll_telemetry(&mut self) {
        if let Some(st) = ipc_client::query_status() {
            self.daemon_connected = true;
            self.log_path = PathBuf::from(&st.log_path);
            self.status = Some(st);
        } else {
            self.daemon_connected = false;
        }
    }

    pub fn set_toast(&mut self, text: impl Into<String>, is_error: bool) {
        self.toast_text = Some(text.into());
        self.toast_until = Some(Instant::now() + Duration::from_millis(2600));
        self.toast_is_error = is_error;
    }

    #[must_use]
    pub fn active_toast(&self) -> Option<(&str, bool)> {
        let until = self.toast_until?;
        if Instant::now() > until {
            return None;
        }
        self.toast_text.as_deref().map(|s| (s, self.toast_is_error))
    }

    /// Commits the current `self.config` live via Named Pipe IPC (or atomic file fallback).
    pub fn persist_and_apply(&mut self) {
        match ipc_client::apply_config(&self.config, &self.config_path) {
            Ok(ApplyOutcome::Live(st)) => {
                self.daemon_connected = true;
                self.status = Some(st);
                let msg = t(self.lang(), "toast_applied").to_string();
                self.set_toast(msg, false);
            }
            Ok(ApplyOutcome::SavedOffline) => {
                self.daemon_connected = false;
                let msg = t(self.lang(), "toast_saved_file").to_string();
                self.set_toast(msg, false);
            }
            Err(err) => {
                self.set_toast(err, true);
            }
        }
    }

    /// Returns deduplicated wallpaper library paths (active + explicit files + scanned folders).
    #[must_use]
    pub fn library_videos(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push_unique = |path: &str| {
            let trimmed = path.trim();
            if trimmed.is_empty() {
                return;
            }
            if !out.iter().any(|p| p.eq_ignore_ascii_case(trimmed)) {
                out.push(trimmed.to_string());
            }
        };

        push_unique(&self.config.wallpaper.video_path);
        for mon in &self.config.wallpaper.monitors {
            push_unique(&mon.video_path);
        }
        for file in &self.config.wallpaper.library_files {
            push_unique(file);
        }
        for folder in &self.config.wallpaper.library_folders {
            for p in scan_video_folder(Path::new(folder)) {
                push_unique(&p.to_string_lossy());
            }
        }
        out
    }

    #[must_use]
    pub fn active_wallpaper_for_selection(&self) -> &str {
        if let Some(mon_idx) = self.selected_monitor
            && let Some(m) = self
                .config
                .wallpaper
                .monitors
                .iter()
                .find(|m| m.monitor_index == mon_idx)
        {
            return m.video_path.as_str();
        }
        self.config.wallpaper.video_path.as_str()
    }

    #[must_use]
    pub fn active_scale_for_selection(&self) -> ScaleMode {
        if let Some(mon_idx) = self.selected_monitor
            && let Some(m) = self
                .config
                .wallpaper
                .monitors
                .iter()
                .find(|m| m.monitor_index == mon_idx)
        {
            return m.scale;
        }
        self.config.wallpaper.scale
    }

    pub fn add_dropped_paths(&mut self, paths: &[PathBuf]) -> bool {
        let mut changed = false;
        let mut first_video: Option<String> = None;

        for p in paths {
            if p.is_dir() {
                let s = p.to_string_lossy().to_string();
                if !self
                    .config
                    .wallpaper
                    .library_folders
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&s))
                {
                    self.config.wallpaper.library_folders.push(s);
                    changed = true;
                }
            } else if p.is_file() && is_supported_video(p) {
                let s = p.to_string_lossy().to_string();
                if first_video.is_none() {
                    first_video = Some(s.clone());
                }
                if !self
                    .config
                    .wallpaper
                    .library_files
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&s))
                {
                    self.config.wallpaper.library_files.push(s);
                    changed = true;
                }
            }
        }

        if let Some(vid) = first_video
            && self.config.wallpaper.video_path.trim().is_empty()
        {
            self.config.wallpaper.video_path = vid;
            self.config.wallpaper.enabled = true;
            changed = true;
        }

        if changed {
            self.persist_and_apply();
        }
        changed
    }

    #[must_use]
    pub fn taskbar_appearance(&self, ctx: TaskbarContext) -> &TaskbarAppearance {
        match ctx {
            TaskbarContext::Desktop => &self.config.taskbar.desktop,
            TaskbarContext::Normal => &self.config.taskbar.normal_window,
            TaskbarContext::Maximized => &self.config.taskbar.maximized_window,
            TaskbarContext::Start => &self.config.taskbar.start_opened,
            TaskbarContext::Search => &self.config.taskbar.search_opened,
            TaskbarContext::TaskView => &self.config.taskbar.task_view_opened,
            TaskbarContext::BatterySaver => &self.config.taskbar.battery_saver,
        }
    }

    pub fn taskbar_appearance_mut(&mut self, ctx: TaskbarContext) -> &mut TaskbarAppearance {
        match ctx {
            TaskbarContext::Desktop => &mut self.config.taskbar.desktop,
            TaskbarContext::Normal => &mut self.config.taskbar.normal_window,
            TaskbarContext::Maximized => &mut self.config.taskbar.maximized_window,
            TaskbarContext::Start => &mut self.config.taskbar.start_opened,
            TaskbarContext::Search => &mut self.config.taskbar.search_opened,
            TaskbarContext::TaskView => &mut self.config.taskbar.task_view_opened,
            TaskbarContext::BatterySaver => &mut self.config.taskbar.battery_saver,
        }
    }

    /// Updates a slider value from normalized `[0.0, 1.0]` position. Returns `true` if changed.
    pub fn update_slider_normalized(&mut self, kind: SliderKind, ratio: f32) -> bool {
        let r = ratio.clamp(0.0, 1.0);
        match kind {
            SliderKind::TaskbarOpacity => {
                let alpha = (r * 255.0).round() as u8;
                let app = self.taskbar_appearance_mut(self.selected_tb_context);
                let parsed = app
                    .parsed_color()
                    .unwrap_or_else(|_| RgbaColor::new(0x18, 0x18, 0x20, 0x99));
                let next_hex = format!(
                    "#{alpha:02X}{:02X}{:02X}{:02X}",
                    parsed.r, parsed.g, parsed.b
                );
                if app.color != next_hex {
                    app.color = next_hex;
                    return true;
                }
                false
            }
            SliderKind::VolumeStep => {
                // 1.0% to 10.0% in 0.5% increments
                let steps = (r * 18.0).round();
                let val = 1.0 + steps * 0.5;
                if (self.config.volume.step_percent - val).abs() > 0.01 {
                    self.config.volume.step_percent = val;
                    return true;
                }
                false
            }
            SliderKind::BorderlessTolerance => {
                let px = (r * 16.0).round() as i32;
                if self.config.pause.borderless_tolerance_px != px {
                    self.config.pause.borderless_tolerance_px = px;
                    return true;
                }
                false
            }
            SliderKind::ShapeRadius => {
                let px = (r * SHAPE_RADIUS_SLIDER_MAX as f32).round() as u32;
                let shape = &mut self.config.taskbar.shape;
                if shape.corner_radius != px {
                    shape.corner_radius = px;
                    return true;
                }
                false
            }
            SliderKind::ShapeMargin => {
                // One slider sets all four sides; per-side values stay editable in wisp.toml.
                let px = (r * SHAPE_MARGIN_SLIDER_MAX as f32).round() as u32;
                let shape = &mut self.config.taskbar.shape;
                if shape.margin != ShapeMargins::uniform(px) {
                    shape.margin = ShapeMargins::uniform(px);
                    return true;
                }
                false
            }
        }
    }

    pub fn set_wallpaper_for_selection(&mut self, video_path: String) {
        if !self
            .config
            .wallpaper
            .library_files
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&video_path))
        {
            self.config.wallpaper.library_files.push(video_path.clone());
        }
        if let Some(mon_idx) = self.selected_monitor {
            let scale = self.active_scale_for_selection();
            if let Some(m) = self
                .config
                .wallpaper
                .monitors
                .iter_mut()
                .find(|m| m.monitor_index == mon_idx)
            {
                m.video_path = video_path;
            } else {
                self.config.wallpaper.monitors.push(MonitorWallpaperConfig {
                    monitor_index: mon_idx,
                    video_path,
                    scale,
                });
            }
        } else {
            self.config.wallpaper.video_path = video_path;
        }
        self.config.wallpaper.enabled = true;
        self.persist_and_apply();
    }

    pub fn set_scale_for_selection(&mut self, scale: ScaleMode) {
        if let Some(mon_idx) = self.selected_monitor {
            if let Some(m) = self
                .config
                .wallpaper
                .monitors
                .iter_mut()
                .find(|m| m.monitor_index == mon_idx)
            {
                m.scale = scale;
            } else {
                let path = self.config.wallpaper.video_path.clone();
                self.config.wallpaper.monitors.push(MonitorWallpaperConfig {
                    monitor_index: mon_idx,
                    video_path: path,
                    scale,
                });
            }
        } else {
            self.config.wallpaper.scale = scale;
        }
        self.persist_and_apply();
    }

    pub fn remove_wallpaper_from_library(&mut self, path: &str) {
        self.config
            .wallpaper
            .library_files
            .retain(|p| !p.eq_ignore_ascii_case(path));
        if self.config.wallpaper.video_path.eq_ignore_ascii_case(path) {
            self.config.wallpaper.video_path.clear();
        }
        self.config
            .wallpaper
            .monitors
            .retain(|m| !m.video_path.eq_ignore_ascii_case(path));
        self.persist_and_apply();
    }

    pub fn commit_process_entry(&mut self, raw: &str) {
        let Some(target) = self.editing_process_list.take() else {
            return;
        };
        let cleaned = raw.trim();
        if cleaned.is_empty() {
            return;
        }
        let list = match target {
            ProcessListTarget::AlwaysPause => &mut self.config.pause.always_pause_processes,
            ProcessListTarget::Ignore => &mut self.config.pause.ignore_processes,
        };
        if !list.iter().any(|p| p.eq_ignore_ascii_case(cleaned)) {
            list.push(cleaned.to_string());
            self.persist_and_apply();
        }
    }

    pub fn apply_swatch(&mut self, rrggbb: &str) {
        let app = self.taskbar_appearance_mut(self.selected_tb_context);
        let cur = app
            .parsed_color()
            .unwrap_or_else(|_| RgbaColor::new(0x18, 0x18, 0x20, 0x99));
        let alpha = if app.style == TaskbarStyle::Opaque {
            0xFF
        } else if cur.a == 0 {
            0x88
        } else {
            cur.a
        };
        app.color = format!("#{alpha:02X}{rrggbb}");
        self.persist_and_apply();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_normalization_updates_opacity_volume_and_tolerance() {
        let mut st = UiState::for_screenshot_preview(PathBuf::from("wisp.toml"));

        st.selected_tb_context = TaskbarContext::Normal;
        assert!(st.update_slider_normalized(SliderKind::TaskbarOpacity, 0.5));
        let parsed = st
            .taskbar_appearance(TaskbarContext::Normal)
            .parsed_color()
            .unwrap();
        assert!((i32::from(parsed.a) - 128).abs() <= 1);

        assert!(st.update_slider_normalized(SliderKind::VolumeStep, 0.5));
        assert!((st.config.volume.step_percent - 5.5).abs() < 0.01);

        assert!(st.update_slider_normalized(SliderKind::BorderlessTolerance, 0.25));
        assert_eq!(st.config.pause.borderless_tolerance_px, 4);

        assert!(st.update_slider_normalized(SliderKind::ShapeRadius, 0.5));
        assert_eq!(st.config.taskbar.shape.corner_radius, 12);
        assert!(st.update_slider_normalized(SliderKind::ShapeMargin, 0.25));
        assert_eq!(st.config.taskbar.shape.margin, ShapeMargins::uniform(4));
        assert!(!st.update_slider_normalized(SliderKind::ShapeMargin, 0.25));
    }

    #[test]
    fn dip_rect_hit_test_boundaries() {
        let r = DipRect::xywh(10.0, 20.0, 100.0, 40.0);
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(110.0, 60.0));
        assert!(!r.contains(9.9, 20.0));
        assert!(!r.contains(50.0, 61.0));
    }
}

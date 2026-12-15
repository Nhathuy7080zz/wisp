use wisp_core::{PauseConfig, PauseReason, PauseState, Rect};

/// Pure mirror of Win32 `QUERY_USER_NOTIFICATION_STATE`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum UserNotificationKind {
    #[default]
    AcceptsNotifications,
    NotPresent,
    Busy,
    RunningD3dFullScreen,
    PresentationMode,
    App,
    QuietTime,
}

/// Snapshot of the current foreground window and the monitor that hosts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundWindowSnapshot {
    pub class_name: String,
    pub process_name: String,
    pub window_rect: Rect,
    pub monitor_rect: Rect,
    pub is_visible: bool,
    pub is_minimized: bool,
    pub is_cloaked: bool,
    pub is_maximized: bool,
    pub has_window_chrome: bool,
}

/// Complete, pure input state for pause evaluation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvironmentSnapshot {
    pub manual_paused: bool,
    pub session_locked: bool,
    pub display_off: bool,
    pub battery_saver: bool,
    pub notification_state: UserNotificationKind,
    pub foreground: Option<ForegroundWindowSnapshot>,
    /// Visible windows together hide the whole work area of the foreground window's monitor
    /// (two snapped halves, a quadrant layout, or anything stacked on a maximized window).
    pub desktop_covered: bool,
}

/// Known Windows desktop/shell window classes that must never trigger fullscreen pause.
const SHELL_WINDOW_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "TaskListThumbnailWnd",
    "Shell_InputSwitchTopLevelWindow",
    "ForegroundStaging",
    "Windows.UI.Core.CoreWindow",
];

#[must_use]
pub fn is_shell_window_class(class_name: &str) -> bool {
    SHELL_WINDOW_CLASSES
        .iter()
        .any(|known| known.eq_ignore_ascii_case(class_name))
}

fn matches_process_list(list: &[String], process_name: &str) -> bool {
    if process_name.is_empty() {
        return false;
    }
    list.iter()
        .any(|entry| entry.trim().eq_ignore_ascii_case(process_name))
}

/// Deterministic, side-effect-free pause decision evaluator.
#[must_use]
pub fn evaluate_pause(config: &PauseConfig, env: &EnvironmentSnapshot) -> PauseState {
    if env.manual_paused {
        return PauseState::Paused(PauseReason::Manual);
    }

    if !config.enabled {
        return PauseState::Running;
    }

    if config.pause_on_lock_screen && env.session_locked {
        return PauseState::Paused(PauseReason::LockScreen);
    }

    if config.pause_on_display_off && env.display_off {
        return PauseState::Paused(PauseReason::DisplayOff);
    }

    if config.pause_on_battery_saver && env.battery_saver {
        return PauseState::Paused(PauseReason::BatterySaver);
    }

    let fg_is_ignored = env.foreground.as_ref().is_some_and(|fg| {
        is_shell_window_class(&fg.class_name)
            || matches_process_list(&config.ignore_processes, &fg.process_name)
    });

    if config.pause_on_fullscreen {
        match env.notification_state {
            UserNotificationKind::RunningD3dFullScreen => {
                return PauseState::Paused(PauseReason::FullscreenExclusive);
            }
            UserNotificationKind::Busy | UserNotificationKind::PresentationMode
                if !fg_is_ignored =>
            {
                return PauseState::Paused(PauseReason::FullscreenExclusive);
            }
            UserNotificationKind::AcceptsNotifications
            | UserNotificationKind::NotPresent
            | UserNotificationKind::Busy
            | UserNotificationKind::PresentationMode
            | UserNotificationKind::App
            | UserNotificationKind::QuietTime => {}
        }
    }

    if let Some(fg) = &env.foreground
        && fg.is_visible
        && !fg.is_minimized
        && !fg.is_cloaked
        && !fg_is_ignored
    {
        if matches_process_list(&config.always_pause_processes, &fg.process_name) {
            return PauseState::Paused(PauseReason::ProcessRule {
                process_name: fg.process_name.clone(),
            });
        }

        // Standard maximized desktop windows (e.g. browsers, IDEs, Explorer) fill the full
        // monitor when Windows Auto-Hide Taskbar is enabled; never misclassify them as borderless games.
        if fg.is_maximized && fg.has_window_chrome {
            if config.pause_on_maximized {
                return PauseState::Paused(PauseReason::MaximizedWindow {
                    process_name: fg.process_name.clone(),
                });
            }
            return PauseState::Running;
        }

        if config.pause_on_borderless
            && fg
                .window_rect
                .covers_within_tolerance(fg.monitor_rect, config.borderless_tolerance_px)
        {
            return PauseState::Paused(PauseReason::BorderlessFullscreen {
                process_name: fg.process_name.clone(),
            });
        }

        // The wallpaper is just as hidden behind snapped windows as behind a maximized one.
        if config.pause_on_maximized && env.desktop_covered {
            return PauseState::Paused(PauseReason::WindowsCoverScreen);
        }
    }

    PauseState::Running
}

/// Stateful transition tracker that only emits when the effective `PauseState` changes.
#[derive(Debug, Clone)]
pub struct PauseStateTracker {
    current: PauseState,
}

impl PauseStateTracker {
    #[must_use]
    pub const fn new(initial: PauseState) -> Self {
        Self { current: initial }
    }

    #[must_use]
    pub fn current(&self) -> &PauseState {
        &self.current
    }

    /// Re-evaluates against `config` and `env`. Returns `Some(new_state)` only on transition.
    pub fn update(
        &mut self,
        config: &PauseConfig,
        env: &EnvironmentSnapshot,
    ) -> Option<PauseState> {
        let next = evaluate_pause(config, env);
        if next == self.current {
            None
        } else {
            self.current = next.clone();
            Some(next)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_monitor() -> Rect {
        Rect::new(0, 0, 1920, 1080)
    }

    fn make_fg(class_name: &str, process_name: &str, rect: Rect) -> ForegroundWindowSnapshot {
        ForegroundWindowSnapshot {
            class_name: class_name.to_string(),
            process_name: process_name.to_string(),
            window_rect: rect,
            monitor_rect: default_monitor(),
            is_visible: true,
            is_minimized: false,
            is_cloaked: false,
            is_maximized: false,
            has_window_chrome: false,
        }
    }

    #[test]
    fn running_on_clean_desktop() {
        let cfg = PauseConfig::default();
        let env = EnvironmentSnapshot {
            foreground: Some(make_fg("Progman", "explorer.exe", default_monitor())),
            ..Default::default()
        };
        assert_eq!(evaluate_pause(&cfg, &env), PauseState::Running);
    }

    #[test]
    fn detects_d3d_fullscreen_exclusive() {
        let cfg = PauseConfig::default();
        let env = EnvironmentSnapshot {
            notification_state: UserNotificationKind::RunningD3dFullScreen,
            ..Default::default()
        };
        assert_eq!(
            evaluate_pause(&cfg, &env),
            PauseState::Paused(PauseReason::FullscreenExclusive)
        );
    }

    #[test]
    fn detects_borderless_fullscreen_within_tolerance() {
        let cfg = PauseConfig::default();
        let env = EnvironmentSnapshot {
            foreground: Some(make_fg(
                "UnrealWindow",
                "Valorant-Win64-Shipping.exe",
                Rect::new(1, 1, 1919, 1079),
            )),
            ..Default::default()
        };
        assert_eq!(
            evaluate_pause(&cfg, &env),
            PauseState::Paused(PauseReason::BorderlessFullscreen {
                process_name: "Valorant-Win64-Shipping.exe".to_string()
            })
        );
    }

    #[test]
    fn normal_window_does_not_pause() {
        let cfg = PauseConfig::default();
        let env = EnvironmentSnapshot {
            foreground: Some(make_fg(
                "Chrome_WidgetWin_1",
                "chrome.exe",
                Rect::new(100, 100, 1400, 900),
            )),
            ..Default::default()
        };
        assert_eq!(evaluate_pause(&cfg, &env), PauseState::Running);
    }

    #[test]
    fn maximized_window_with_taskbar_gap_does_not_false_trigger_borderless() {
        let cfg = PauseConfig::default();
        // Maximized window stops at taskbar top (y = 1032) on a 1080p screen.
        let env = EnvironmentSnapshot {
            foreground: Some(make_fg(
                "CabinetWClass",
                "code.exe",
                Rect::new(0, 0, 1920, 1032),
            )),
            ..Default::default()
        };
        assert_eq!(evaluate_pause(&cfg, &env), PauseState::Running);
    }

    #[test]
    fn detects_lock_screen_and_display_off_and_battery_saver() {
        let mut cfg = PauseConfig::default();
        let locked = EnvironmentSnapshot {
            session_locked: true,
            ..Default::default()
        };
        assert_eq!(
            evaluate_pause(&cfg, &locked),
            PauseState::Paused(PauseReason::LockScreen)
        );

        let display_off = EnvironmentSnapshot {
            display_off: true,
            ..Default::default()
        };
        assert_eq!(
            evaluate_pause(&cfg, &display_off),
            PauseState::Paused(PauseReason::DisplayOff)
        );

        let battery = EnvironmentSnapshot {
            battery_saver: true,
            ..Default::default()
        };
        assert_eq!(evaluate_pause(&cfg, &battery), PauseState::Running);
        cfg.pause_on_battery_saver = true;
        assert_eq!(
            evaluate_pause(&cfg, &battery),
            PauseState::Paused(PauseReason::BatterySaver)
        );
    }

    #[test]
    fn honors_always_pause_and_ignore_process_rules_case_insensitively() {
        let cfg = PauseConfig {
            always_pause_processes: vec!["CS2.EXE".to_string()],
            ignore_processes: vec!["explorer.exe".to_string(), "obs64.exe".to_string()],
            ..Default::default()
        };

        let small_game = EnvironmentSnapshot {
            foreground: Some(make_fg("SDL_app", "cs2.exe", Rect::new(50, 50, 800, 600))),
            ..Default::default()
        };
        assert_eq!(
            evaluate_pause(&cfg, &small_game),
            PauseState::Paused(PauseReason::ProcessRule {
                process_name: "cs2.exe".to_string()
            })
        );

        let ignored_fullscreen = EnvironmentSnapshot {
            foreground: Some(make_fg("Qt6QWindowIcon", "OBS64.EXE", default_monitor())),
            ..Default::default()
        };
        assert_eq!(
            evaluate_pause(&cfg, &ignored_fullscreen),
            PauseState::Running
        );
    }

    #[test]
    fn manual_pause_overrides_even_when_auto_pause_disabled() {
        let cfg = PauseConfig {
            enabled: false,
            ..Default::default()
        };
        let env = EnvironmentSnapshot {
            manual_paused: true,
            ..Default::default()
        };
        assert_eq!(
            evaluate_pause(&cfg, &env),
            PauseState::Paused(PauseReason::Manual)
        );
    }

    #[test]
    fn tracker_deduplicates_identical_states() {
        let cfg = PauseConfig::default();
        let mut tracker = PauseStateTracker::new(PauseState::Running);
        let desktop = EnvironmentSnapshot::default();
        assert_eq!(tracker.update(&cfg, &desktop), None);

        let game = EnvironmentSnapshot {
            notification_state: UserNotificationKind::RunningD3dFullScreen,
            ..Default::default()
        };
        assert_eq!(
            tracker.update(&cfg, &game),
            Some(PauseState::Paused(PauseReason::FullscreenExclusive))
        );
        assert_eq!(tracker.update(&cfg, &game), None);
        assert_eq!(tracker.update(&cfg, &desktop), Some(PauseState::Running));
    }

    #[test]
    fn cloaked_or_minimized_window_never_pauses() {
        let cfg = PauseConfig::default();
        let mut fg = make_fg("GameClass", "game.exe", default_monitor());
        fg.is_cloaked = true;
        let env = EnvironmentSnapshot {
            foreground: Some(fg),
            ..Default::default()
        };
        assert_eq!(evaluate_pause(&cfg, &env), PauseState::Running);
    }

    #[test]
    fn snapped_windows_covering_the_screen_follow_pause_on_maximized() {
        let mut cfg = PauseConfig::default();
        let mut fg = make_fg(
            "Chrome_WidgetWin_1",
            "msedge.exe",
            Rect::new(0, 0, 960, 1048),
        );
        fg.has_window_chrome = true;
        let env = EnvironmentSnapshot {
            foreground: Some(fg),
            desktop_covered: true,
            ..Default::default()
        };

        assert_eq!(evaluate_pause(&cfg, &env), PauseState::Running);
        cfg.pause_on_maximized = true;
        assert_eq!(
            evaluate_pause(&cfg, &env),
            PauseState::Paused(PauseReason::WindowsCoverScreen)
        );

        let uncovered = EnvironmentSnapshot {
            desktop_covered: false,
            ..env.clone()
        };
        assert_eq!(evaluate_pause(&cfg, &uncovered), PauseState::Running);

        // An ignored or shell foreground window still never pauses.
        cfg.ignore_processes = vec!["msedge.exe".to_string()];
        assert_eq!(evaluate_pause(&cfg, &env), PauseState::Running);
    }

    #[test]
    fn borderless_game_reason_wins_over_covered_desktop() {
        let cfg = PauseConfig {
            pause_on_maximized: true,
            ..Default::default()
        };
        let env = EnvironmentSnapshot {
            foreground: Some(make_fg("UnrealWindow", "game.exe", default_monitor())),
            desktop_covered: true,
            ..Default::default()
        };
        assert_eq!(
            evaluate_pause(&cfg, &env),
            PauseState::Paused(PauseReason::BorderlessFullscreen {
                process_name: "game.exe".to_string()
            })
        );
    }

    #[test]
    fn maximized_desktop_app_under_autohide_respects_pause_on_maximized_setting() {
        let mut cfg = PauseConfig::default();
        let mut fg = make_fg("Chrome_WidgetWin_1", "msedge.exe", default_monitor());
        fg.is_maximized = true;
        fg.has_window_chrome = true;
        let env = EnvironmentSnapshot {
            foreground: Some(fg),
            ..Default::default()
        };

        // Default `pause_on_maximized = false` must NOT false-trigger BorderlessFullscreen.
        assert_eq!(evaluate_pause(&cfg, &env), PauseState::Running);

        cfg.pause_on_maximized = true;
        assert_eq!(
            evaluate_pause(&cfg, &env),
            PauseState::Paused(PauseReason::MaximizedWindow {
                process_name: "msedge.exe".to_string()
            })
        );
    }
}

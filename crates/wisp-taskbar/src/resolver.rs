use wisp_core::{RgbaColor, TaskbarAppearance, TaskbarConfig, TaskbarStyle};

/// Effective logical state of a taskbar on a specific monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskbarState {
    Desktop,
    NormalWindow,
    MaximizedWindow,
    StartOpened,
    SearchOpened,
    TaskViewOpened,
    BatterySaver,
}

/// Per-monitor summary of visible user windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MonitorWindowSummary {
    pub has_normal_window: bool,
    pub has_maximized_window: bool,
}

/// Global shell overlay / power flags affecting taskbar appearance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShellOverlayState {
    pub start_opened: bool,
    pub search_opened: bool,
    pub task_view_opened: bool,
    pub battery_saver: bool,
}

/// Win32 `ACCENT_STATE` values consumed by `SetWindowCompositionAttribute`.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccentPolicyKind {
    Disabled = 0,
    EnableGradient = 1,
    EnableTransparentGradient = 2,
    EnableBlurBehind = 3,
    EnableAcrylicBlurBehind = 4,
}

/// Concrete Win32 composition parameters ready to apply to a taskbar `HWND`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResolvedAccent {
    pub accent_state: AccentPolicyKind,
    pub accent_flags: u32,
    pub gradient_color_abgr: u32,
    pub hide_border: bool,
}

/// Standard border flags in `ACCENT_POLICY.AccentFlags` (top/bottom/left/right borders).
const ACCENT_FLAG_DRAW_ALL_BORDERS: u32 = 0x20 | 0x40 | 0x80 | 0x100;
/// Tells DWM to paint `GradientColor`; without it the gradient accents fall back to the
/// system accent colour, which is why "clear" showed a solid tinted bar.
const ACCENT_FLAG_USE_GRADIENT_COLOR: u32 = 0x2;

/// Resolves the highest-precedence `TaskbarState` for a single monitor.
#[must_use]
pub const fn resolve_taskbar_state(
    summary: MonitorWindowSummary,
    overlay: ShellOverlayState,
) -> TaskbarState {
    if overlay.start_opened {
        return TaskbarState::StartOpened;
    }
    if overlay.search_opened {
        return TaskbarState::SearchOpened;
    }
    if overlay.task_view_opened {
        return TaskbarState::TaskViewOpened;
    }
    if overlay.battery_saver {
        return TaskbarState::BatterySaver;
    }
    if summary.has_maximized_window {
        return TaskbarState::MaximizedWindow;
    }
    if summary.has_normal_window {
        return TaskbarState::NormalWindow;
    }
    TaskbarState::Desktop
}

/// Maps a logical `TaskbarState` and `TaskbarConfig` into exact `ACCENT_POLICY` values.
#[must_use]
pub fn resolve_accent(config: &TaskbarConfig, state: TaskbarState) -> ResolvedAccent {
    let appearance: &TaskbarAppearance = match state {
        TaskbarState::Desktop => &config.desktop,
        TaskbarState::NormalWindow => &config.normal_window,
        TaskbarState::MaximizedWindow => &config.maximized_window,
        TaskbarState::StartOpened => &config.start_opened,
        TaskbarState::SearchOpened => &config.search_opened,
        TaskbarState::TaskViewOpened => &config.task_view_opened,
        TaskbarState::BatterySaver => &config.battery_saver,
    };

    let mut color = appearance.parsed_color().unwrap_or(RgbaColor::TRANSPARENT);
    let accent_flags = if config.hide_border {
        ACCENT_FLAG_USE_GRADIENT_COLOR
    } else {
        ACCENT_FLAG_USE_GRADIENT_COLOR | ACCENT_FLAG_DRAW_ALL_BORDERS
    };

    let accent_state = match appearance.style {
        TaskbarStyle::Normal => {
            return ResolvedAccent {
                accent_state: AccentPolicyKind::Disabled,
                accent_flags: 0,
                gradient_color_abgr: 0,
                hide_border: false,
            };
        }
        TaskbarStyle::Opaque => {
            color.a = 0xFF;
            AccentPolicyKind::EnableGradient
        }
        TaskbarStyle::Clear => AccentPolicyKind::EnableTransparentGradient,
        TaskbarStyle::Blur => AccentPolicyKind::EnableBlurBehind,
        TaskbarStyle::Acrylic => {
            // DWM Acrylic requires non-zero alpha; alpha=0 fails silently on Windows 10/11.
            if color.a == 0 {
                color.a = 1;
            }
            AccentPolicyKind::EnableAcrylicBlurBehind
        }
    };

    ResolvedAccent {
        accent_state,
        accent_flags,
        gradient_color_abgr: color.to_win32_abgr(),
        hide_border: config.hide_border,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_state_precedence_correctly() {
        let maximized = MonitorWindowSummary {
            has_normal_window: true,
            has_maximized_window: true,
        };
        let normal = MonitorWindowSummary {
            has_normal_window: true,
            has_maximized_window: false,
        };
        let empty = MonitorWindowSummary::default();
        let no_overlay = ShellOverlayState::default();

        assert_eq!(
            resolve_taskbar_state(empty, no_overlay),
            TaskbarState::Desktop
        );
        assert_eq!(
            resolve_taskbar_state(normal, no_overlay),
            TaskbarState::NormalWindow
        );
        assert_eq!(
            resolve_taskbar_state(maximized, no_overlay),
            TaskbarState::MaximizedWindow
        );

        let with_start = ShellOverlayState {
            start_opened: true,
            battery_saver: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_taskbar_state(maximized, with_start),
            TaskbarState::StartOpened
        );

        let with_search = ShellOverlayState {
            search_opened: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_taskbar_state(maximized, with_search),
            TaskbarState::SearchOpened
        );

        let with_task_view = ShellOverlayState {
            task_view_opened: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_taskbar_state(maximized, with_task_view),
            TaskbarState::TaskViewOpened
        );

        let with_battery = ShellOverlayState {
            battery_saver: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_taskbar_state(maximized, with_battery),
            TaskbarState::BatterySaver
        );
    }

    #[test]
    fn maps_styles_to_win32_accent_policies() {
        let mut cfg = TaskbarConfig::default();

        let desktop = resolve_accent(&cfg, TaskbarState::Desktop);
        assert_eq!(
            desktop.accent_state,
            AccentPolicyKind::EnableTransparentGradient
        );
        assert_eq!(desktop.gradient_color_abgr, 0);
        assert_eq!(desktop.accent_flags, ACCENT_FLAG_USE_GRADIENT_COLOR);

        let maximized = resolve_accent(&cfg, TaskbarState::MaximizedWindow);
        assert_eq!(maximized.accent_state, AccentPolicyKind::EnableGradient);
        assert_eq!(maximized.gradient_color_abgr >> 24, 0xFF);

        // Acrylic with zero alpha clamps alpha to 1 so DWM renders Acrylic reliably.
        cfg.normal_window = TaskbarAppearance::new(TaskbarStyle::Acrylic, "#00102030");
        let acrylic = resolve_accent(&cfg, TaskbarState::NormalWindow);
        assert_eq!(
            acrylic.accent_state,
            AccentPolicyKind::EnableAcrylicBlurBehind
        );
        assert_eq!(acrylic.gradient_color_abgr, 0x0130_2010);

        cfg.desktop = TaskbarAppearance::new(TaskbarStyle::Normal, "#00000000");
        let normal = resolve_accent(&cfg, TaskbarState::Desktop);
        assert_eq!(normal.accent_state, AccentPolicyKind::Disabled);
        assert!(!normal.hide_border);
    }
}

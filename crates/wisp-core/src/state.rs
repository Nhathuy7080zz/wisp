use std::fmt;

/// Why `wisp` paused live wallpaper rendering and suspended the mouse hook.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PauseReason {
    Manual,
    LockScreen,
    DisplayOff,
    FullscreenExclusive,
    BorderlessFullscreen {
        process_name: String,
    },
    MaximizedWindow {
        process_name: String,
    },
    /// Visible windows (snapped, tiled or stacked) hide the whole work area.
    WindowsCoverScreen,
    ProcessRule {
        process_name: String,
    },
    BatterySaver,
}

impl fmt::Display for PauseReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Manual => write!(f, "manual pause"),
            Self::LockScreen => write!(f, "session locked"),
            Self::DisplayOff => write!(f, "display powered off"),
            Self::FullscreenExclusive => write!(f, "fullscreen exclusive app/game"),
            Self::BorderlessFullscreen { process_name } => {
                write!(f, "borderless fullscreen ({process_name})")
            }
            Self::MaximizedWindow { process_name } => {
                write!(f, "maximized window ({process_name})")
            }
            Self::WindowsCoverScreen => write!(f, "windows cover the screen"),
            Self::ProcessRule { process_name } => write!(f, "process rule ({process_name})"),
            Self::BatterySaver => write!(f, "battery saver enabled"),
        }
    }
}

/// Global pause state broadcast from `wisp-pause` to `wisp-wallpaper` and `wisp-volume`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum PauseState {
    #[default]
    Running,
    Paused(PauseReason),
}

impl PauseState {
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        matches!(self, Self::Paused(_))
    }
}

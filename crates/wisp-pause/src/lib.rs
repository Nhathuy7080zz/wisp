//! Event-driven game, fullscreen, borderless fullscreen, and lock-screen pause engine.

pub mod error;
pub mod evaluator;
pub mod monitor;

pub use error::PauseError;
pub use evaluator::{
    EnvironmentSnapshot, ForegroundWindowSnapshot, PauseStateTracker, UserNotificationKind,
    evaluate_pause, is_shell_window_class,
};
pub use monitor::PauseMonitor;

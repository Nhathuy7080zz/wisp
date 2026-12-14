//! Event-driven Windows taskbar appearance engine (TranslucentTB-inspired, 0% idle CPU).

pub mod composition;
pub mod engine;
pub mod error;
pub mod resolver;
pub mod shape;
pub mod tap_host;

pub use engine::TaskbarEngine;
pub use error::TaskbarError;
pub use resolver::{
    AccentPolicyKind, MonitorWindowSummary, ResolvedAccent, ShellOverlayState, TaskbarState,
    resolve_accent, resolve_taskbar_state,
};

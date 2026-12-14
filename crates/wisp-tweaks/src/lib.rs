//! Opt-in, crash-safe Windows shell and taskbar tweaks.
//!
//! Safety guarantees:
//! - Disabled by default (`tweaks.enabled = false`).
//! - Uses ONLY documented Win32/Shell/HKCU APIs (zero DLL injection, zero `explorer.exe` offsets).
//! - Snapshots pre-tweak values to `%LOCALAPPDATA%\wisp\restore.toml` before mutating anything
//!   and restores cleanly on disable, exit (`Drop`), or `wisp --restore` after an unexpected crash.

pub mod apply;
pub mod engine;
pub mod error;
pub mod journal;

pub use engine::{TweaksEngine, restore_persisted_journal};
pub use error::TweaksError;
pub use journal::{DesiredTweaks, RegistrySnapshot, RestoreJournal, plan_tweaks};

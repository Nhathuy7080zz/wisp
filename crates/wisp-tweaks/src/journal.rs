use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use wisp_core::{TaskbarAlignment, TweaksConfig};

use crate::error::TweaksError;

/// Snapshot of a single HKCU `REG_DWORD` value prior to `wisp` touching it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RegistrySnapshot {
    Missing,
    Dword(u32),
}

/// Persisted crash-recovery journal storing pre-tweak Windows state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreJournal {
    pub original_appbar_state: Option<u32>,
    pub original_taskbar_al: Option<RegistrySnapshot>,
    pub original_show_seconds: Option<RegistrySnapshot>,
    pub taskbar_was_hidden: bool,
}

impl RestoreJournal {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.original_appbar_state.is_none()
            && self.original_taskbar_al.is_none()
            && self.original_show_seconds.is_none()
            && !self.taskbar_was_hidden
    }

    pub fn load(path: &Path) -> Result<Option<Self>, TweaksError> {
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path).map_err(|source| TweaksError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let journal: Self = toml::from_str(&raw)?;
        Ok(Some(journal))
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), TweaksError> {
        if self.is_empty() {
            let _ = fs::remove_file(path);
            return Ok(());
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| TweaksError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
        let content = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, content).map_err(|source| TweaksError::Io {
            path: tmp.display().to_string(),
            source,
        })?;
        fs::rename(&tmp, path).map_err(|source| TweaksError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Ok(())
    }

    pub fn remove(path: &Path) {
        let _ = fs::remove_file(path);
    }
}

/// Pure desired target state computed from `TweaksConfig` and desktop window state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DesiredTweaks {
    pub active: bool,
    pub autohide: Option<bool>,
    pub hide_taskbar: bool,
    pub taskbar_al: Option<u32>,
    pub show_seconds: Option<u32>,
}

/// Computes the exact desired tweak mutations without touching Windows APIs.
#[must_use]
pub const fn plan_tweaks(config: &TweaksConfig, has_maximized_window: bool) -> DesiredTweaks {
    if !config.enabled {
        return DesiredTweaks {
            active: false,
            autohide: None,
            hide_taskbar: false,
            taskbar_al: None,
            show_seconds: None,
        };
    }

    let autohide = if config.smart_autohide {
        Some(has_maximized_window)
    } else {
        None
    };

    let taskbar_al = match config.taskbar_alignment {
        Some(TaskbarAlignment::Left) => Some(0),
        Some(TaskbarAlignment::Center) => Some(1),
        None => None,
    };

    let show_seconds = match config.show_seconds_in_clock {
        Some(true) => Some(1),
        Some(false) => Some(0),
        None => None,
    };

    DesiredTweaks {
        active: true,
        autohide,
        hide_taskbar: config.hide_taskbar,
        taskbar_al,
        show_seconds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_config_produces_inactive_plan() {
        let cfg = TweaksConfig {
            enabled: false,
            smart_autohide: true,
            hide_taskbar: true,
            taskbar_alignment: Some(TaskbarAlignment::Left),
            show_seconds_in_clock: Some(true),
        };
        let plan = plan_tweaks(&cfg, true);
        assert!(!plan.active);
        assert_eq!(plan.autohide, None);
        assert!(!plan.hide_taskbar);
        assert_eq!(plan.taskbar_al, None);
        assert_eq!(plan.show_seconds, None);
    }

    #[test]
    fn smart_autohide_tracks_maximized_state_and_maps_alignment() {
        let cfg = TweaksConfig {
            enabled: true,
            smart_autohide: true,
            hide_taskbar: false,
            taskbar_alignment: Some(TaskbarAlignment::Left),
            show_seconds_in_clock: Some(true),
        };

        let on_desktop = plan_tweaks(&cfg, false);
        assert!(on_desktop.active);
        assert_eq!(on_desktop.autohide, Some(false));
        assert_eq!(on_desktop.taskbar_al, Some(0));
        assert_eq!(on_desktop.show_seconds, Some(1));

        let with_max = plan_tweaks(&cfg, true);
        assert_eq!(with_max.autohide, Some(true));
    }

    #[test]
    fn journal_atomic_round_trip_and_cleanup() {
        let dir = std::env::temp_dir().join(format!("wisp-tweak-journal-{}", std::process::id()));
        let path = dir.join("restore.toml");

        let journal = RestoreJournal {
            original_appbar_state: Some(0x2),
            original_taskbar_al: Some(RegistrySnapshot::Dword(1)),
            original_show_seconds: Some(RegistrySnapshot::Missing),
            taskbar_was_hidden: true,
        };
        journal.save_atomic(&path).unwrap();

        let loaded = RestoreJournal::load(&path).unwrap().unwrap();
        assert_eq!(loaded, journal);

        RestoreJournal::default().save_atomic(&path).unwrap();
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}

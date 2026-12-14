use std::path::{Path, PathBuf};

use tracing::{info, warn};
use wisp_core::TweaksConfig;

use crate::apply::{
    broadcast_tray_settings_changed, get_appbar_state, read_explorer_advanced_dword,
    restore_explorer_advanced_dword, set_all_taskbars_visible, set_appbar_autohide,
    set_appbar_raw_state, write_explorer_advanced_dword,
};
use crate::error::TweaksError;
use crate::journal::{DesiredTweaks, RestoreJournal, plan_tweaks};

const VAL_TASKBAR_AL: &str = "TaskbarAl";
const VAL_SHOW_SECONDS: &str = "ShowSecondsInSystemClock";

/// Restores any leftover tweaks from a previous crash (`wisp.exe --restore`).
pub fn restore_persisted_journal(journal_path: &Path) -> Result<bool, TweaksError> {
    let Some(journal) = RestoreJournal::load(journal_path)? else {
        return Ok(false);
    };
    apply_restore(&journal);
    RestoreJournal::remove(journal_path);
    info!(
        path = %journal_path.display(),
        "restored shell tweaks from persisted crash-recovery journal"
    );
    Ok(true)
}

fn apply_restore(journal: &RestoreJournal) {
    if let Some(appbar_state) = journal.original_appbar_state {
        set_appbar_raw_state(appbar_state);
    }
    if journal.taskbar_was_hidden {
        set_all_taskbars_visible(true);
    }
    let mut broadcast_needed = false;
    if let Some(snap) = journal.original_taskbar_al {
        restore_explorer_advanced_dword(VAL_TASKBAR_AL, snap);
        broadcast_needed = true;
    }
    if let Some(snap) = journal.original_show_seconds {
        restore_explorer_advanced_dword(VAL_SHOW_SECONDS, snap);
        broadcast_needed = true;
    }
    if broadcast_needed {
        broadcast_tray_settings_changed();
    }
}

/// Manages opt-in safe shell tweaks with automatic pre-mutation snapshotting and guaranteed restore.
pub struct TweaksEngine {
    config: TweaksConfig,
    journal_path: PathBuf,
    journal: RestoreJournal,
    applied: DesiredTweaks,
    has_maximized: bool,
}

impl TweaksEngine {
    pub fn start(config: TweaksConfig, journal_path: PathBuf) -> Self {
        // Recover cleanly if a previous run terminated unexpectedly while tweaks were active.
        if let Err(err) = restore_persisted_journal(&journal_path) {
            warn!("failed to inspect previous tweak restore journal: {err}");
        }

        let mut engine = Self {
            config,
            journal_path,
            journal: RestoreJournal::default(),
            applied: DesiredTweaks::default(),
            has_maximized: false,
        };
        engine.reconcile();
        engine
    }

    pub fn update_config(&mut self, config: TweaksConfig) {
        if self.config == config {
            return;
        }
        self.config = config;
        self.reconcile();
    }

    pub fn set_maximized_present(&mut self, has_maximized: bool) {
        if self.has_maximized == has_maximized {
            return;
        }
        self.has_maximized = has_maximized;
        if self.config.enabled && self.config.smart_autohide {
            self.reconcile();
        }
    }

    /// Re-applies active tweaks after `explorer.exe` restarts (`TaskbarCreated`).
    pub fn notify_shell_restart(&mut self) {
        if self.config.enabled {
            self.applied = DesiredTweaks::default();
            self.reconcile();
        }
    }

    pub fn restore_all(&mut self) {
        if !self.journal.is_empty() {
            apply_restore(&self.journal);
            self.journal = RestoreJournal::default();
            RestoreJournal::remove(&self.journal_path);
            info!("restored all opt-in shell tweaks to original Windows state");
        }
        self.applied = DesiredTweaks::default();
    }

    fn reconcile(&mut self) {
        let desired = plan_tweaks(&self.config, self.has_maximized);
        if !desired.active {
            self.restore_all();
            return;
        }

        let mut journal_dirty = false;
        let mut broadcast_needed = false;

        // 1. Smart Auto-Hide
        if desired.autohide != self.applied.autohide {
            if let Some(enable_autohide) = desired.autohide {
                let base = *self.journal.original_appbar_state.get_or_insert_with(|| {
                    journal_dirty = true;
                    get_appbar_state()
                });
                set_appbar_autohide(enable_autohide, base);
            } else if let Some(orig) = self.journal.original_appbar_state.take() {
                journal_dirty = true;
                set_appbar_raw_state(orig);
            }
        }

        // 2. Taskbar Visibility Toggle
        if desired.hide_taskbar != self.applied.hide_taskbar {
            if desired.hide_taskbar {
                if !self.journal.taskbar_was_hidden {
                    self.journal.taskbar_was_hidden = true;
                    journal_dirty = true;
                }
                set_all_taskbars_visible(false);
            } else if self.journal.taskbar_was_hidden {
                self.journal.taskbar_was_hidden = false;
                journal_dirty = true;
                set_all_taskbars_visible(true);
            }
        }

        // 3. Taskbar Alignment (HKCU TaskbarAl)
        if desired.taskbar_al != self.applied.taskbar_al {
            if let Some(target) = desired.taskbar_al {
                if self.journal.original_taskbar_al.is_none() {
                    self.journal.original_taskbar_al =
                        Some(read_explorer_advanced_dword(VAL_TASKBAR_AL));
                    journal_dirty = true;
                }
                if write_explorer_advanced_dword(VAL_TASKBAR_AL, target) {
                    broadcast_needed = true;
                }
            } else if let Some(orig) = self.journal.original_taskbar_al.take() {
                journal_dirty = true;
                restore_explorer_advanced_dword(VAL_TASKBAR_AL, orig);
                broadcast_needed = true;
            }
        }

        // 4. Show Seconds in System Clock (HKCU ShowSecondsInSystemClock)
        if desired.show_seconds != self.applied.show_seconds {
            if let Some(target) = desired.show_seconds {
                if self.journal.original_show_seconds.is_none() {
                    self.journal.original_show_seconds =
                        Some(read_explorer_advanced_dword(VAL_SHOW_SECONDS));
                    journal_dirty = true;
                }
                if write_explorer_advanced_dword(VAL_SHOW_SECONDS, target) {
                    broadcast_needed = true;
                }
            } else if let Some(orig) = self.journal.original_show_seconds.take() {
                journal_dirty = true;
                restore_explorer_advanced_dword(VAL_SHOW_SECONDS, orig);
                broadcast_needed = true;
            }
        }

        if journal_dirty && let Err(err) = self.journal.save_atomic(&self.journal_path) {
            warn!("failed to persist tweak restore journal: {err}");
        }
        if broadcast_needed {
            broadcast_tray_settings_changed();
        }
        self.applied = desired;
    }
}

impl Drop for TweaksEngine {
    fn drop(&mut self) {
        self.restore_all();
    }
}

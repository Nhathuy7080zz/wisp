#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod controller;
mod diagnostics;
mod ipc_server;
mod logging;
mod single_instance;
mod startup;
mod tray;
mod watcher;

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use tracing::info;
use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use wisp_core::WispConfig;
use wisp_core::win32::{ComGuard, OwnedHandle};

use crate::controller::{DaemonOptions, run_daemon};
use crate::single_instance::SingleInstanceGuard;

#[derive(Debug)]
struct CliArgs {
    config_path: PathBuf,
    check_config: bool,
    smoke_test: bool,
    soak_test: bool,
    restore: bool,
    wait_pid: Option<u32>,
    /// `--log`: write the log file even when `[logging] enabled = false`.
    log: bool,
    /// `--debug`: write the log file at debug level.
    debug: bool,
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<CliArgs> {
    let mut config_path: Option<PathBuf> = None;
    let mut check_config = false;
    let mut smoke_test = false;
    let mut soak_test = false;
    let mut restore = false;
    let mut wait_pid: Option<u32> = None;
    let mut log = false;
    let mut debug = false;

    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--config" => {
                let value = iter.next().context("--config requires a file path")?;
                config_path = Some(PathBuf::from(value));
            }
            "--wait-pid" => {
                let value = iter.next().context("--wait-pid requires a numeric PID")?;
                let pid = value
                    .parse::<u32>()
                    .with_context(|| format!("invalid --wait-pid '{value}'"))?;
                wait_pid = Some(pid);
            }
            "--check-config" => check_config = true,
            "--smoke-test" => smoke_test = true,
            "--soak-test" => soak_test = true,
            "--restore" => restore = true,
            "--log" => log = true,
            "--debug" => debug = true,
            "--help" | "-h" => {
                println!(
                    "wisp {} — Ultra-lightweight Windows desktop customization daemon\n\n\
                     USAGE:\n    wisp [OPTIONS]\n\n\
                     OPTIONS:\n    --config <PATH>   Path to wisp.toml\n    --wait-pid <PID>  Wait for previous daemon PID to exit before starting\n    --check-config    Validate wisp.toml and exit\n    --smoke-test      Initialize all engines and exit cleanly\n    --soak-test       Run 25 pause/resume cycles and verify zero handle leaks\n    --restore         Restore any persisted shell tweaks and exit\n    --log             Write %LOCALAPPDATA%\\wisp\\wisp.log (off by default)\n    --debug           Same as --log, at debug level\n    -h, --help        Show this help message",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            other => bail!("unknown argument: {other}"),
        }
    }

    Ok(CliArgs {
        config_path: config_path.unwrap_or_else(WispConfig::default_config_path),
        check_config,
        smoke_test,
        soak_test,
        restore,
        wait_pid,
        log,
        debug,
    })
}

fn wait_for_previous_pid(pid: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    // SAFETY: Opens target PID with SYNCHRONIZE only and waits up to 5s for graceful exit.
    if let Ok(raw) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }
        && let Some(handle) = OwnedHandle::new(raw)
    {
        let _ = unsafe { WaitForSingleObject(handle.raw(), 5000) };
    }
}

fn main() -> Result<()> {
    // Enable PerMonitorV2 DPI awareness before creating windows or reading GetWindowRect
    // so cached taskbar RECTs match physical MSLLHOOKSTRUCT.pt coordinates at all DPI scales.
    let dpi_v2_ok = wisp_core::win32::enable_per_monitor_dpi_awareness();
    let cli = parse_args(std::env::args())?;

    if cli.restore {
        let journal_path = WispConfig::state_dir().join("restore.toml");
        if wisp_tweaks::restore_persisted_journal(&journal_path)? {
            println!(
                "Restored persisted shell tweaks from {}",
                journal_path.display()
            );
        } else {
            println!(
                "No persisted tweak state found at {}",
                journal_path.display()
            );
        }
        return Ok(());
    }

    let config = WispConfig::load_or_default(&cli.config_path)
        .with_context(|| format!("failed to load config '{}'", cli.config_path.display()))?;

    if cli.check_config {
        println!("Configuration valid: {}", cli.config_path.display());
        return Ok(());
    }

    let mirror_stderr = cfg!(debug_assertions) || cli.smoke_test || cli.soak_test;
    let log_to_file = config.logging.enabled || cli.log || cli.debug;
    let log_level = if cli.debug {
        "debug"
    } else {
        config.logging.level.as_str()
    };
    logging::init_logging(log_level, log_to_file, mirror_stderr);
    info!(
        version = env!("CARGO_PKG_VERSION"),
        dpi_per_monitor_v2 = dpi_v2_ok,
        log_to_file,
        config = %cli.config_path.display(),
        "starting wisp daemon"
    );

    if let Some(prev_pid) = cli.wait_pid {
        wait_for_previous_pid(prev_pid);
    }

    let mutex_override = if cli.smoke_test || cli.soak_test {
        Some(format!("Local\\WispTest_{}", std::process::id()))
    } else {
        None
    };
    let _instance = SingleInstanceGuard::acquire(mutex_override.as_deref())?;
    let _com = ComGuard::init(COINIT_APARTMENTTHREADED).context("CoInitializeEx failed")?;

    run_daemon(
        &DaemonOptions {
            config_path: cli.config_path,
            smoke_test: cli.smoke_test,
            soak_test: cli.soak_test,
            log_flag: if cli.debug {
                Some("--debug")
            } else if cli.log {
                Some("--log")
            } else {
                None
            },
        },
        config,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_correctly() {
        let cli = parse_args([
            "wisp".to_string(),
            "--config".to_string(),
            "custom.toml".to_string(),
            "--check-config".to_string(),
        ])
        .unwrap();
        assert_eq!(cli.config_path, PathBuf::from("custom.toml"));
        assert!(cli.check_config);
        assert!(!cli.smoke_test);
        assert!(
            !cli.log && !cli.debug,
            "file logging stays off unless asked"
        );

        let cli = parse_args(["wisp".to_string(), "--debug".to_string()]).unwrap();
        assert!(cli.debug);
    }

    #[test]
    fn rejects_unknown_cli_flag() {
        assert!(parse_args(["wisp".to_string(), "--bogus".to_string()]).is_err());
    }
}

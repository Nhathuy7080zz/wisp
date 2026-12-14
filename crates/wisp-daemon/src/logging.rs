use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use wisp_core::WispConfig;

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024; // 2 MB cap before rotating to wisp.log.old

/// Returns `%LOCALAPPDATA%\wisp\wisp.log`.
#[must_use]
pub fn log_file_path() -> PathBuf {
    WispConfig::state_dir().join("wisp.log")
}

#[derive(Clone)]
struct LogWriterFactory {
    file: Option<Arc<Mutex<File>>>,
    mirror_stderr: bool,
}

struct LogLineWriter {
    file: Option<Arc<Mutex<File>>>,
    mirror_stderr: bool,
}

impl Write for LogLineWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(f) = &self.file
            && let Ok(mut guard) = f.lock()
        {
            let _ = guard.write_all(buf);
        }
        if self.mirror_stderr {
            let _ = io::stderr().write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(f) = &self.file
            && let Ok(mut guard) = f.lock()
        {
            let _ = guard.flush();
        }
        if self.mirror_stderr {
            let _ = io::stderr().flush();
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogWriterFactory {
    type Writer = LogLineWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogLineWriter {
            file: self.file.as_ref().map(Arc::clone),
            mirror_stderr: self.mirror_stderr,
        }
    }
}

fn open_rotated_log_file() -> Option<Arc<Mutex<File>>> {
    let path = log_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(&path)
        && meta.len() > MAX_LOG_BYTES
    {
        let backup = path.with_extension("log.old");
        let _ = fs::rename(&path, backup);
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()
        .map(|f| Arc::new(Mutex::new(f)))
}

/// Initializes structured tracing to `%LOCALAPPDATA%\wisp\wisp.log` (and optionally stderr in debug/CLI runs).
pub fn init_logging(default_level: &str, mirror_stderr: bool) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("wisp={default_level},wisp_wallpaper={default_level},wisp_taskbar={default_level},wisp_volume={default_level},wisp_pause={default_level},wisp_tweaks={default_level},warn")));

    let factory = LogWriterFactory {
        file: open_rotated_log_file(),
        mirror_stderr,
    };

    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_target(true)
        .with_thread_names(true)
        .with_writer(factory)
        .compact()
        .try_init();
}

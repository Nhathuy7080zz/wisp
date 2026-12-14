use thiserror::Error;

#[derive(Debug, Error)]
pub enum TaskbarError {
    #[error("failed to spawn taskbar engine thread: {0}")]
    ThreadSpawn(#[from] std::io::Error),

    #[error("Win32 initialization failed in taskbar engine: {0}")]
    Win32(String),
}

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PauseError {
    #[error("failed to spawn pause monitor thread: {0}")]
    ThreadSpawn(#[from] std::io::Error),

    #[error("Win32 initialization failed in pause monitor: {0}")]
    Win32(String),
}

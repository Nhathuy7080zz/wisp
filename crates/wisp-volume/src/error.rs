use thiserror::Error;

#[derive(Debug, Error)]
pub enum VolumeError {
    #[error("failed to spawn volume engine thread: {0}")]
    ThreadSpawn(#[from] std::io::Error),

    #[error("Win32 initialization failed in volume engine: {0}")]
    Win32(String),
}

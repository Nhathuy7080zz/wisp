use thiserror::Error;

#[derive(Debug, Error)]
pub enum WallpaperError {
    #[error("failed to spawn wallpaper worker thread: {0}")]
    ThreadSpawn(#[from] std::io::Error),

    #[error("desktop host discovery failed: {0}")]
    DesktopHost(String),

    #[error("video file not found: '{0}'")]
    VideoNotFound(String),

    #[error("hardware DXVA/D3D11 decode unavailable (refusing CPU fallback): {0}")]
    HardwareDecodeUnavailable(String),

    #[error("Win32/COM/Media Foundation error during {context}: {source}")]
    Windows {
        context: &'static str,
        #[source]
        source: windows::core::Error,
    },
}

impl WallpaperError {
    #[must_use]
    pub fn win(context: &'static str, source: windows::core::Error) -> Self {
        Self::Windows { context, source }
    }
}

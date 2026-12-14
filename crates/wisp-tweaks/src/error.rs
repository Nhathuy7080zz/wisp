use thiserror::Error;

#[derive(Debug, Error)]
pub enum TweaksError {
    #[error("journal I/O error at '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse restore journal: {0}")]
    Parse(#[from] toml::de::Error),

    #[error("failed to serialize restore journal: {0}")]
    Serialize(#[from] toml::ser::Error),
}

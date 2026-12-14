use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse TOML configuration: {0}")]
    Parse(#[from] toml::de::Error),

    #[error("failed to serialize TOML configuration: {0}")]
    Serialize(#[from] toml::ser::Error),

    #[error("invalid color '{value}': expected #RRGGBB or #AARRGGBB")]
    InvalidColor { value: String },

    #[error("invalid configuration value for '{field}': {reason}")]
    Validation { field: &'static str, reason: String },
}

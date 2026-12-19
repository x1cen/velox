use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VeloxError {
    #[error("I/O error on '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("Transfer error: {0}")]
    Message(String),

    #[error("Cannot copy '{src}' into itself or descendant '{dst}'")]
    SelfCopy { src: PathBuf, dst: PathBuf },

    #[error("BLAKE3 verification failed (expected {expected}, got {actual})")]
    ChecksumMismatch { expected: String, actual: String },

    #[error("Insufficient disk space: required {required} bytes, available {available} bytes")]
    InsufficientSpace { required: u64, available: u64 },

    #[error("Transfer cancelled")]
    Cancelled,

    #[error("File skipped: {0}")]
    Skipped(String),

    #[error("Invalid path: {0}")]
    InvalidPath(String),

    #[error("Integration error: {0}")]
    Integration(String),

    #[error("Power action error: {0}")]
    Power(String),

    #[error("Configuration error: {0}")]
    Config(String),
}

impl VeloxError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    pub fn is_skipped(&self) -> bool {
        matches!(self, Self::Skipped(_))
    }
}

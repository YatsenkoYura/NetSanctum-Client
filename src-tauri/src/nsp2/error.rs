use thiserror::Error;

#[derive(Debug, Error)]
pub enum NspError {
    #[error("invalid NSP2 magic")]
    InvalidMagic,
    #[error("unsupported NSP2 version {0}")]
    InvalidVersion(u16),
    #[error("invalid footer magic")]
    InvalidFooterMagic,
    #[error("footer CRC mismatch")]
    CrcMismatch,
    #[error("header/footer flags mismatch")]
    FlagsMismatch,
    #[error("corrupted NSP2 index: {0}")]
    CorruptedIndex(String),
    #[error("Argon2 parameters exceed safe limits")]
    Argon2LimitExceeded,
    #[error("wrong passphrase")]
    WrongPassphrase,
    #[error("authentication failed")]
    AuthFailed,
    #[error("resource not found: {0}")]
    NotFound(String),
    #[error("invalid NSP2 container: {0}")]
    InvalidContainer(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("compression error: {0}")]
    Compression(String),
}
pub type Result<T> = std::result::Result<T, NspError>;

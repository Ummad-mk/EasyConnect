//! Typed errors for EasyConnect core boundaries.

use thiserror::Error;

pub type Result<T> = std::result::Result<T, ConnectError>;

#[derive(Debug, Error)]
pub enum ConnectError {
    #[error("invalid device identifier: {0}")]
    InvalidDeviceId(String),

    #[error("invalid certificate fingerprint: {0}")]
    InvalidFingerprint(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("protocol version mismatch: local={local}, remote={remote}")]
    VersionMismatch { local: u32, remote: u32 },

    #[error("frame exceeds limit: {size} bytes > max {max} bytes")]
    FrameTooLarge { size: usize, max: usize },

    #[error("peer not trusted: {0}")]
    UntrustedPeer(String),

    #[error("peer key mismatch for {device_id}")]
    KeyMismatch { device_id: String },

    #[error("peer revoked: {0}")]
    Revoked(String),

    #[error("permission denied for capability: {0}")]
    PermissionDenied(String),

    #[error("pairing error: {0}")]
    Pairing(String),

    #[error("pairing invite expired")]
    InviteExpired,

    #[error("pairing invite already used")]
    InviteReplayed,

    #[error("unsafe transfer path: {0}")]
    UnsafePath(String),

    #[error("integrity check failed for {path}")]
    IntegrityMismatch { path: String },

    #[error("insufficient disk space: need {needed} bytes, have {available} bytes")]
    InsufficientSpace { needed: u64, available: u64 },

    #[error("quota exceeded: {0}")]
    QuotaExceeded(String),

    #[error("cancelled")]
    Cancelled,

    #[error("storage error: {0}")]
    Storage(String),

    #[error("keystore error: {0}")]
    KeyStore(String),

    #[error("transport error: {0}")]
    Transport(String),

    #[error("ipc error: {0}")]
    Ipc(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

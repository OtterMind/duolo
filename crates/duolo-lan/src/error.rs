//! Typed errors for `duolo-lan`.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum LanError {
    #[error("LAN peer service is disabled")]
    Disabled,

    #[error("LAN directory {0} is already locked by another running instance")]
    AlreadyRunning(String),

    #[error("peer {0} not found")]
    PeerNotFound(String),

    #[error("peer {0} has been unpaired and revoked")]
    PeerRevoked(String),

    #[error("peer {0} is unreachable")]
    PeerUnreachable(String),

    #[error("invalid peer address: {0}")]
    InvalidAddress(String),

    #[error("invalid invite payload: {0}")]
    InvalidInvite(String),

    #[error("invite has expired or is no longer active")]
    InviteExpired,

    #[error("invite locked after too many failed attempts")]
    InviteLocked,

    #[error("invalid invite code")]
    InvalidCode,

    #[error("pairing request {0} not found or expired")]
    PairRequestNotFound(String),

    #[error("cryptographic signature verification failed")]
    SignatureInvalid,

    #[error("cryptographic error: {0}")]
    CryptoFailed(String),

    #[error("file checksum verification failed")]
    ChecksumMismatch,

    #[error("invalid file name: {0}")]
    InvalidFileName(String),

    #[error("file size {size} bytes exceeds maximum allowed {max} bytes")]
    FileTooLarge { size: u64, max: u64 },

    #[error("exchange {0} not found")]
    ExchangeNotFound(String),

    #[error("exchange {0} is already resolved")]
    ExchangeResolved(String),

    #[error("transport error: {0}")]
    Transport(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0:#}")]
    Other(#[from] anyhow::Error),
}

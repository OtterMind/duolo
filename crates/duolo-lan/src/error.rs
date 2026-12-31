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

/// Maps a [`LanError`] on an outbound delivery path to a canonical snake_case `error_code`.
pub fn classify_delivery_error(err: &LanError) -> &'static str {
    match err {
        LanError::PeerNotFound(_) => "peer_unpaired",
        LanError::PeerRevoked(_) => "peer_revoked",
        LanError::PeerUnreachable(_) | LanError::InvalidAddress(_) => "peer_unreachable",
        LanError::ChecksumMismatch => "checksum_mismatch",
        LanError::SignatureInvalid => "signature_invalid",
        LanError::FileTooLarge { .. } => "file_too_large",
        LanError::InvalidFileName(_) => "rejected",
        LanError::Io(io_err) if io_err.kind() == std::io::ErrorKind::NotFound => "file_missing",
        LanError::Io(_) => "io_error",
        LanError::Transport(msg) => {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("timeout") || lower.contains("timed out") {
                "timeout"
            } else if msg.starts_with("HTTP ") {
                "rejected"
            } else {
                "transport_error"
            }
        }
        LanError::Disabled
        | LanError::AlreadyRunning(_)
        | LanError::InvalidInvite(_)
        | LanError::InviteExpired
        | LanError::InviteLocked
        | LanError::InvalidCode
        | LanError::PairRequestNotFound(_)
        | LanError::CryptoFailed(_)
        | LanError::ExchangeNotFound(_)
        | LanError::ExchangeResolved(_)
        | LanError::Other(_) => "transport_error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_delivery_error_maps_canonical_codes() {
        assert_eq!(classify_delivery_error(&LanError::PeerNotFound("p".into())), "peer_unpaired");
        assert_eq!(classify_delivery_error(&LanError::PeerRevoked("p".into())), "peer_revoked");
        assert_eq!(classify_delivery_error(&LanError::PeerUnreachable("p".into())), "peer_unreachable");
        assert_eq!(classify_delivery_error(&LanError::ChecksumMismatch), "checksum_mismatch");
        assert_eq!(classify_delivery_error(&LanError::SignatureInvalid), "signature_invalid");
        assert_eq!(classify_delivery_error(&LanError::FileTooLarge { size: 10, max: 5 }), "file_too_large");
        assert_eq!(
            classify_delivery_error(&LanError::Io(std::io::Error::from(std::io::ErrorKind::NotFound))),
            "file_missing"
        );
        assert_eq!(
            classify_delivery_error(&LanError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied))),
            "io_error"
        );
        assert_eq!(classify_delivery_error(&LanError::Transport("read timeout from 127.0.0.1".into())), "timeout");
        assert_eq!(classify_delivery_error(&LanError::Transport("HTTP 400: bad".into())), "rejected");
        assert_eq!(classify_delivery_error(&LanError::Transport("broken".into())), "transport_error");
    }
}

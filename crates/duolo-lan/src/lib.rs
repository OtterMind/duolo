//! Peer-to-peer LAN bot discovery, pairing, E2E encrypted messaging, and streaming file transfer.

pub mod crypto;
pub mod error;
pub mod net;
pub mod outbox;
pub mod protocol;
pub mod server;
pub mod service;
pub mod state;
pub mod store;
pub mod transport;
pub mod types;

pub use error::LanError;
pub use protocol::{DiscoveryBeacon, EncryptedEnvelope, PlainPayload, WIRE_VERSION};
pub use service::LanService;
pub use state::{
    read_readonly_snapshot, update_disabled_config, validate_and_normalize_bot_cards, LanOptions, MAX_LOCAL_BOT_CARDS,
    MAX_TEXT_BYTES,
};
pub use store::{is_lan_locked, try_acquire_lan_lock, LanOwnerLock, LanPaths};
pub use transport::{BoxFuture, DeliveryAck, DirectLanTransport, FileStreamSpec, PeerTarget, Transport};
pub use types::{
    BotCard, DeliveryStatus, DiscoveredPeer, ExchangeDirection, ExchangeKind, ExposedBotCard, LanConfig, LanEvent,
    LanExchange, LanInviteView, LanMutationResult, LanSnapshot, LocalBotCard, OutboxStatusSummary,
    PairRequestDirection, PairRequestView, PeerRecord, RevokedPeer, TriageFallbackReason, TriageStatus,
};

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
pub use state::LanOptions;
pub use store::LanPaths;
pub use transport::{BoxFuture, DeliveryAck, DirectLanTransport, FileStreamSpec, PeerTarget, Transport};
pub use types::{
    BotCard, DeliveryStatus, DiscoveredPeer, ExchangeDirection, ExchangeKind, LanConfig, LanEvent, LanExchange,
    LanInviteView, LanSnapshot, OutboxStatusSummary, PairRequestDirection, PairRequestView, PeerRecord, RevokedPeer,
    TriageStatus,
};

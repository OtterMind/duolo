//! Versioned (`v: 1`) wire protocol structs for LAN discovery, pairing, and E2E messaging.
//!
//! All wire structs default missing fields and ignore unknown fields/types cleanly so future
//! protocol additions remain backward compatible.

use serde::{Deserialize, Serialize};

use crate::types::ExchangeKind;

/// Current wire protocol version.
pub const WIRE_VERSION: u32 = 1;

/// UDP multicast discovery beacon.
///
/// Unsigned beacons are discovery hints only and NEVER overwrite paired peer public keys or routes.
/// Paired peers include an Ed25519 signature (`sig`) so receivers can authenticate liveness updates.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiscoveryBeacon {
    pub v: u32,
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub addrs: Vec<String>,
    pub port: u16,
    pub ts_ms: u64,
    pub leaving: bool,
    pub sig: Option<String>,
}

/// Track A: signed pairing request sent from initiator to responder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PairRequestWire {
    pub v: u32,
    pub request_id: String,
    pub from_peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub ed25519_pk: String,
    pub x25519_pk: String,
    pub addrs: Vec<String>,
    pub port: u16,
    pub nonce: String,
    pub ts_ms: u64,
    pub sig: String,
}

/// Track A: responder's immediate signed challenge containing `nonce_b` for mutual SAS derivation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PairChallengeResponseWire {
    pub v: u32,
    pub request_id: String,
    pub responder_peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub ed25519_pk: String,
    pub x25519_pk: String,
    pub addrs: Vec<String>,
    pub port: u16,
    pub nonce_b: String,
    pub ts_ms: u64,
    pub sig: String,
}

/// Track A: responder's signed Accept / Reject decision sent back to initiator.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PairDecisionWire {
    pub v: u32,
    pub request_id: String,
    pub from_peer_id: String,
    pub accepted: bool,
    pub addrs: Vec<String>,
    pub port: u16,
    pub ts_ms: u64,
    pub sig: String,
}

/// Track B Step 1: client starts ephemeral X25519 key-bound challenge-response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InviteChallengeRequestWire {
    pub v: u32,
    pub client_eph_pk: String,
    pub client_nonce: String,
}

/// Track B Step 1 response: inviter returns ephemeral X25519 pk, nonce, identity, and Ed25519 signature.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InviteChallengeResponseWire {
    pub v: u32,
    pub challenge_id: String,
    pub server_eph_pk: String,
    pub server_nonce: String,
    pub inviter_peer_id: String,
    pub inviter_ed_pk: String,
    pub inviter_x_pk: String,
    pub inviter_sig: String,
}

/// Track B Step 2: client proves knowledge of the 6-digit invite code solely via AEAD ciphertext.
///
/// The raw 6-digit code is never transmitted over HTTP.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InviteRedeemRequestWire {
    pub v: u32,
    pub challenge_id: String,
    pub ciphertext: String,
}

/// Decrypted Track B Step 2 client proof payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InviteRedeemProof {
    pub v: u32,
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub ed25519_pk: String,
    pub x25519_pk: String,
    pub addrs: Vec<String>,
    pub port: u16,
    pub client_nonce: String,
    pub challenge_id: String,
    pub sig: String,
}

/// Track B Step 2 response: AEAD-sealed acceptance from inviter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InviteRedeemResponseWire {
    pub v: u32,
    pub ciphertext: String,
}

/// Decrypted Track B Step 2 inviter acceptance payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InviteRedeemAccepted {
    pub v: u32,
    pub accepted: bool,
    pub display_name: String,
    pub bio: String,
    pub addrs: Vec<String>,
    pub port: u16,
}

/// E2E encrypted and Ed25519-signed envelope carried over any `Transport`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EncryptedEnvelope {
    pub v: u32,
    pub message_id: String,
    pub from_peer_id: String,
    pub to_peer_id: String,
    pub eph_pk: String,
    pub counter: u64,
    pub ts_ms: u64,
    pub nonce: String,
    pub ciphertext: String,
    pub sig: String,
}

/// Decrypted plaintext payload inside `EncryptedEnvelope`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlainPayload {
    pub v: u32,
    pub kind: ExchangeKind,
    pub text: String,
    pub project_id: Option<String>,
    pub reply_to_id: Option<String>,
    pub file: Option<FileOfferMeta>,
    pub sender_addrs: Vec<String>,
    pub sender_port: u16,
}

/// File transfer metadata carried inside an E2E-encrypted `PlainPayload`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FileOfferMeta {
    pub transfer_id: String,
    pub file_name: String,
    pub size: u64,
    pub sha256: String,
    pub file_key: String,
    pub nonce_prefix: String,
}

/// Acknowledgment returned by `POST /v1/message` and `POST /v1/file`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WireAck {
    pub v: u32,
    pub message_id: String,
    pub status: String,
}

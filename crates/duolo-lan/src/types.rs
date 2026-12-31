//! Public domain, configuration, persistence, and event types for `duolo-lan`.

use serde::{Deserialize, Serialize};

/// Persisted user configuration stored in `<data_dir>/lan/lan.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LanConfig {
    pub enabled: bool,
    pub display_name: String,
    pub bio: String,
    pub allowed_projects: Vec<String>,
    pub listen_port: Option<u16>,
}

impl Default for LanConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            display_name: default_display_name(),
            bio: String::new(),
            allowed_projects: Vec::new(),
            listen_port: None,
        }
    }
}

fn default_display_name() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .map_or_else(|| "Duolo Bot".to_string(), |u| format!("{u}'s Bot"))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BotCard {
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub online: bool,
    pub port: Option<u16>,
    pub candidate_ips: Vec<String>,
}

/// Persisted record for a paired peer stored in `<data_dir>/lan/peers.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PeerRecord {
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub ed25519_pk: String,
    pub x25519_pk: String,
    pub addrs: Vec<String>,
    #[serde(default)]
    pub manual_addrs: Vec<String>,
    #[serde(default)]
    pub learned_addrs: Vec<String>,
    #[serde(default, alias = "lastMsgTsMs")]
    pub last_learned_route_ts_ms: u64,
    pub paired_at: u64,
    pub last_seen: u64,
    #[serde(skip)]
    pub online: bool,
    pub tx_seq: u64,
    pub rx_high_seq: u64,
}

impl PeerRecord {
    /// Recomputes effective `addrs` preferring explicit `manual_addrs` over `learned_addrs`.
    pub fn refresh_effective_addrs(&mut self) {
        if !self.manual_addrs.is_empty() {
            self.addrs = self.manual_addrs.clone();
        } else if !self.learned_addrs.is_empty() {
            self.addrs = self.learned_addrs.clone();
        } else {
            self.addrs.clear();
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RevokedPeer {
    pub peer_id: String,
    pub ed25519_pk: String,
    pub x25519_pk: String,
    pub revoked_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiscoveredPeer {
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub addrs: Vec<String>,
    pub port: u16,
    pub last_seen: u64,
    pub already_paired: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PairRequestDirection {
    #[default]
    Incoming,
    Outgoing,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PairRequestView {
    pub request_id: String,
    pub direction: PairRequestDirection,
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub addr: String,
    pub addrs: Vec<String>,
    pub sas_code: String,
    pub created_at: u64,
    pub expires_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LanInviteView {
    pub invite_id: String,
    pub code: String,
    pub copy_text: String,
    pub addrs: Vec<String>,
    pub qr_payload: String,
    pub qr_svg: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub attempts_remaining: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExchangeDirection {
    #[default]
    Inbound,
    Outbound,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExchangeKind {
    #[default]
    Chat,
    File,
    Ask,
    Reply,
    #[serde(other)]
    Unknown,
}

impl ExchangeKind {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "chat" => Self::Chat,
            "file" => Self::File,
            "ask" => Self::Ask,
            "reply" => Self::Reply,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::File => "file",
            Self::Ask => "ask",
            Self::Reply => "reply",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryStatus {
    #[default]
    Queued,
    Sending,
    Delivered,
    Failed,
    Received,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TriageStatus {
    #[default]
    None,
    Running,
    Ready,
    Sent,
    Dismissed,
    Failed,
}

/// Persisted message/file/ask/reply exchange record in `<data_dir>/lan/exchanges.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LanExchange {
    pub id: String,
    pub peer_id: String,
    pub direction: ExchangeDirection,
    pub kind: ExchangeKind,
    pub text: String,
    pub project_id: Option<String>,
    pub reply_to_id: Option<String>,
    pub created_at: u64,
    pub status: DeliveryStatus,
    pub error: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    pub file_name: Option<String>,
    pub file_size: Option<u64>,
    pub file_sha256: Option<String>,
    pub file_path: Option<String>,
    pub triage_status: TriageStatus,
    pub draft_reply: Option<String>,
    pub redaction_warnings: Vec<String>,
    pub triage_error: Option<String>,
    #[serde(default)]
    pub triage_error_code: Option<String>,
    pub triage_generation: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutboxStatusSummary {
    pub queued: usize,
    pub sending: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LanSnapshot {
    #[serde(default)]
    pub instance_id: String,
    pub revision: u64,
    pub enabled: bool,
    pub online: bool,
    pub card: BotCard,
    pub allowed_projects: Vec<String>,
    pub peers: Vec<PeerRecord>,
    pub discovered: Vec<DiscoveredPeer>,
    pub pair_requests: Vec<PairRequestView>,
    pub active_invite: Option<LanInviteView>,
    pub exchanges: Vec<LanExchange>,
    pub outbox: OutboxStatusSummary,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LanMutationResult {
    pub instance_id: String,
    pub revision: u64,
    pub exchange: LanExchange,
    pub related_exchange: Option<LanExchange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LanEvent {
    StateChanged,
    PeerDiscovered(DiscoveredPeer),
    PairRequested(PairRequestView),
    PeerPaired(PeerRecord),
    PeerUnpaired { peer_id: String },
    ExchangeAdded(LanExchange),
    ExchangeUpdated(LanExchange),
    OutboxUpdated { exchange_id: String, status: DeliveryStatus, error: Option<String> },
}

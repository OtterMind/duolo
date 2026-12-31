//! Persistent storage under `<data_dir>/lan/` using atomic writes from `duolo_core::store`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use duolo_core::store::{load_json, save_json, save_private_json};
use serde::{Deserialize, Serialize};

use crate::crypto::{sanitize_file_name, LanIdentity};
use crate::error::LanError;
use crate::protocol::{EncryptedEnvelope, FileOfferMeta};
use crate::types::{DeliveryStatus, ExchangeKind, LanConfig, LanExchange, PeerRecord, RevokedPeer};

/// Retention window for message deduplication records (30 days in ms).
const DEDUP_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// Maximum persisted dedup entries.
const DEDUP_MAX_ENTRIES: usize = 10_000;

/// Directory and file layout under `<data_dir>/lan/`.
#[derive(Debug, Clone)]
pub struct LanPaths {
    pub root: PathBuf,
}

impl LanPaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn identity_file(&self) -> PathBuf {
        self.root.join("identity.json")
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("lan.json")
    }

    pub fn peers_file(&self) -> PathBuf {
        self.root.join("peers.json")
    }

    pub fn revoked_file(&self) -> PathBuf {
        self.root.join("revoked.json")
    }

    pub fn exchanges_file(&self) -> PathBuf {
        self.root.join("exchanges.json")
    }

    pub fn outbox_file(&self) -> PathBuf {
        self.root.join("outbox.json")
    }

    pub fn dedup_file(&self) -> PathBuf {
        self.root.join("dedup.json")
    }

    pub fn downloads_dir(&self) -> PathBuf {
        self.root.join("downloads")
    }

    /// Returns `<root>/downloads/<sanitized_peer_id>/` and verifies it stays under `downloads/`.
    pub fn peer_downloads_dir(&self, peer_id: &str) -> Result<PathBuf, LanError> {
        let safe_peer = sanitize_file_name(peer_id)?;
        let base = self.downloads_dir();
        let dir = base.join(safe_peer);
        if dir.parent() != Some(base.as_path()) {
            return Err(LanError::InvalidFileName(peer_id.to_string()));
        }
        Ok(dir)
    }
}

/// Persisted list of paired peers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PeersFile {
    pub peers: Vec<PeerRecord>,
}

/// Persisted set of revoked peer identities and public keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RevokedFile {
    pub revoked: Vec<RevokedPeer>,
}

impl RevokedFile {
    /// Returns `true` if `peer_id` or either public key has been revoked.
    pub fn is_revoked(&self, peer_id: Option<&str>, ed25519_pk: Option<&str>, x25519_pk: Option<&str>) -> bool {
        self.revoked.iter().any(|r| {
            peer_id.is_some_and(|id| !id.is_empty() && r.peer_id == id)
                || ed25519_pk.is_some_and(|k| !k.is_empty() && r.ed25519_pk == k)
                || x25519_pk.is_some_and(|k| !k.is_empty() && r.x25519_pk == k)
        })
    }

    /// Records a peer's ID and public keys in the revocation set.
    pub fn add(&mut self, peer: &PeerRecord, now_ms: u64) {
        if self.revoked.iter().any(|r| r.peer_id == peer.peer_id && r.ed25519_pk == peer.ed25519_pk) {
            return;
        }
        self.revoked.push(RevokedPeer {
            peer_id: peer.peer_id.clone(),
            ed25519_pk: peer.ed25519_pk.clone(),
            x25519_pk: peer.x25519_pk.clone(),
            revoked_at: now_ms,
        });
    }
}

/// Persisted exchange timeline.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ExchangesFile {
    pub exchanges: Vec<LanExchange>,
}

/// One queued/sending/failed entry in the persistent transactional outbox.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutboxItem {
    pub id: String,
    pub peer_id: String,
    pub kind: ExchangeKind,
    pub text: String,
    pub project_id: Option<String>,
    pub reply_to_id: Option<String>,
    pub file_path: Option<String>,
    pub status: DeliveryStatus,
    pub attempts: u32,
    pub max_attempts: u32,
    pub next_retry_ms: u64,
    pub created_at: u64,
    pub updated_at: u64,
    pub last_error: Option<String>,
    /// Pre-sealed envelope for message kinds so retries reuse the same `message_id` and ciphertext.
    pub envelope: Option<EncryptedEnvelope>,
    /// File transfer cipher metadata for streaming retries.
    pub file_meta: Option<FileOfferMeta>,
}

/// Persisted outbox queue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutboxFile {
    pub items: Vec<OutboxItem>,
}

/// Persisted deduplication record for received `message_id` values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DedupEntry {
    pub peer_id: String,
    pub message_id: String,
    pub received_at: u64,
}

/// Persistent `messageId` deduplication store.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DedupFile {
    pub seen: Vec<DedupEntry>,
}

impl DedupFile {
    pub fn contains(&self, peer_id: &str, message_id: &str) -> bool {
        self.seen.iter().any(|e| e.peer_id == peer_id && e.message_id == message_id)
    }

    /// Inserts `(peer_id, message_id)` if new; returns `false` if duplicate.
    pub fn insert(&mut self, peer_id: &str, message_id: &str, now_ms: u64) -> bool {
        if self.contains(peer_id, message_id) {
            return false;
        }
        self.seen.push(DedupEntry {
            peer_id: peer_id.to_string(),
            message_id: message_id.to_string(),
            received_at: now_ms,
        });
        self.prune(now_ms);
        true
    }

    pub fn prune(&mut self, now_ms: u64) {
        self.seen.retain(|e| now_ms.saturating_sub(e.received_at) <= DEDUP_TTL_MS);
        if self.seen.len() > DEDUP_MAX_ENTRIES {
            let excess = self.seen.len() - DEDUP_MAX_ENTRIES;
            self.seen.drain(0..excess);
        }
    }
}

/// Loads or initializes the node's private cryptographic identity (`0600` on Unix).
pub fn load_or_create_identity(path: &Path) -> Result<LanIdentity> {
    if path.exists() {
        let raw: crate::crypto::IdentityFile = load_json(path)?;
        if !raw.ed25519_pkcs8.is_empty() && !raw.x25519_sk.is_empty() {
            return Ok(LanIdentity::from_file(raw)?);
        }
    }
    let identity = LanIdentity::generate()?;
    save_private_json(path, identity.to_file())?;
    Ok(identity)
}

pub fn load_config(path: &Path) -> Result<LanConfig> {
    load_json(path)
}

pub fn save_config(path: &Path, config: &LanConfig) -> Result<()> {
    save_json(path, config)
}

pub fn load_peers(path: &Path) -> Result<PeersFile> {
    let mut file: PeersFile = load_json(path)?;
    let mut seen = HashSet::new();
    file.peers.retain(|p| !p.peer_id.is_empty() && seen.insert(p.peer_id.clone()));
    Ok(file)
}

pub fn save_peers(path: &Path, peers: &PeersFile) -> Result<()> {
    save_json(path, peers)
}

pub fn load_revoked(path: &Path) -> Result<RevokedFile> {
    load_json(path)
}

pub fn save_revoked(path: &Path, revoked: &RevokedFile) -> Result<()> {
    save_json(path, revoked)
}

pub fn load_exchanges(path: &Path) -> Result<ExchangesFile> {
    load_json(path)
}

pub fn save_exchanges(path: &Path, exchanges: &ExchangesFile) -> Result<()> {
    save_json(path, exchanges)
}

pub fn load_outbox(path: &Path) -> Result<OutboxFile> {
    let mut file: OutboxFile = load_json(path)?;
    // Any entry stuck in `Sending` from an unclean shutdown returns to `Queued`.
    for item in &mut file.items {
        if item.status == DeliveryStatus::Sending {
            item.status = DeliveryStatus::Queued;
        }
    }
    Ok(file)
}

pub fn save_outbox(path: &Path, outbox: &OutboxFile) -> Result<()> {
    save_private_json(path, outbox)
}

pub fn load_dedup(path: &Path) -> Result<DedupFile> {
    let mut file: DedupFile = load_json(path)?;
    let mut seen_keys: HashMap<(String, String), usize> = HashMap::new();
    let mut deduped = Vec::with_capacity(file.seen.len());
    for entry in file.seen {
        let key = (entry.peer_id.clone(), entry.message_id.clone());
        if let std::collections::hash_map::Entry::Vacant(e) = seen_keys.entry(key) {
            e.insert(deduped.len());
            deduped.push(entry);
        }
    }
    file.seen = deduped;
    Ok(file)
}

pub fn save_dedup(path: &Path, dedup: &DedupFile) -> Result<()> {
    save_json(path, dedup)
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

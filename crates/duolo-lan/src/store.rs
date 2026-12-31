//! Persistent storage under `<data_dir>/lan/` using atomic writes from `duolo_core::store`.

use std::collections::{HashMap, HashSet};
use std::fs::{OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use duolo_core::store::{load_json, save_json, save_private_json};
use duolo_core::FileLock;
use serde::{Deserialize, Serialize};

use crate::crypto::{sanitize_file_name, LanIdentity};
use crate::error::LanError;
use crate::protocol::{EncryptedEnvelope, FileOfferMeta};
use crate::types::{DeliveryStatus, ExchangeKind, LanConfig, LanExchange, PeerRecord, RevokedPeer};

const DEDUP_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const DEDUP_MAX_ENTRIES: usize = 10_000;
const DEDUP_PER_PEER_MAX: usize = 2_048;

/// Exclusive process lock guarding `<lan_dir>/lan.lock` for the single long-lived LAN owner.
#[derive(Debug)]
pub struct LanOwnerLock {
    _lock: FileLock,
}

fn map_try_lock_acquire(file: std::fs::File, res: Result<(), TryLockError>) -> Result<Option<LanOwnerLock>, LanError> {
    match res {
        Ok(()) => Ok(Some(LanOwnerLock { _lock: FileLock::held(file) })),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(LanError::Io(err)),
    }
}

fn map_try_lock_probe(file: std::fs::File, res: Result<(), TryLockError>) -> Result<bool, LanError> {
    match res {
        Ok(()) => {
            let _ = file.unlock();
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(err)) => Err(LanError::Io(err)),
    }
}

/// Attempts to acquire `<lan_dir>/lan.lock` exclusively without blocking.
///
/// Returns `Ok(None)` when another running process currently holds the lock.
/// Refuses writable ownership if exclusive locking cannot be established.
pub fn try_acquire_lan_lock(lan_dir: &Path) -> Result<Option<LanOwnerLock>, LanError> {
    std::fs::create_dir_all(lan_dir)?;
    let lock_path = LanPaths::new(lan_dir).lock_file();
    let file = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&lock_path)?;
    let res = file.try_lock();
    map_try_lock_acquire(file, res)
}

/// Returns `true` if another process currently holds `<lan_dir>/lan.lock` (strictly read-only probe).
pub fn is_lan_locked(lan_dir: &Path) -> Result<bool, LanError> {
    let lock_path = LanPaths::new(lan_dir).lock_file();
    if !lock_path.exists() {
        return Ok(false);
    }
    let file = match OpenOptions::new().read(true).write(true).open(&lock_path) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(LanError::Io(err)),
    };
    let res = file.try_lock();
    map_try_lock_probe(file, res)
}

#[derive(Debug, Clone)]
pub struct LanPaths {
    pub root: PathBuf,
}

impl LanPaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn lock_file(&self) -> PathBuf {
        self.root.join("lan.lock")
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CompletedPairDecisionRecord {
    pub request_id: String,
    pub peer_id: String,
    pub ed25519_pk: String,
    pub x25519_pk: String,
    pub accepted: bool,
    pub expires_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PeersFile {
    pub peers: Vec<PeerRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub completed_pair_decisions: Vec<CompletedPairDecisionRecord>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RevokedFile {
    pub revoked: Vec<RevokedPeer>,
}

impl RevokedFile {
    pub fn is_revoked(&self, peer_id: Option<&str>, ed25519_pk: Option<&str>, x25519_pk: Option<&str>) -> bool {
        self.revoked.iter().any(|r| {
            peer_id.is_some_and(|id| !id.is_empty() && r.peer_id == id)
                || ed25519_pk.is_some_and(|k| !k.is_empty() && r.ed25519_pk == k)
                || x25519_pk.is_some_and(|k| !k.is_empty() && r.x25519_pk == k)
        })
    }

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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ExchangesFile {
    pub exchanges: Vec<LanExchange>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutboxItem {
    pub id: String,
    pub peer_id: String,
    pub kind: ExchangeKind,
    pub text: String,
    pub project_id: Option<String>,
    pub reply_to_id: Option<String>,
    #[serde(default)]
    pub target_bot_id: Option<String>,
    #[serde(default)]
    pub target_bot_name: Option<String>,
    pub file_path: Option<String>,
    pub status: DeliveryStatus,
    pub attempts: u32,
    pub max_attempts: u32,
    pub next_retry_ms: u64,
    pub created_at: u64,
    pub updated_at: u64,
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_error_code: Option<String>,
    /// Pre-sealed envelope for message kinds so retries reuse the same `message_id` and ciphertext.
    pub envelope: Option<EncryptedEnvelope>,
    /// File transfer cipher metadata for streaming retries.
    pub file_meta: Option<FileOfferMeta>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutboxFile {
    pub items: Vec<OutboxItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DedupEntry {
    pub peer_id: String,
    pub message_id: String,
    pub received_at: u64,
    pub counter: u64,
    #[serde(default)]
    pub is_profile_sync: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DedupFile {
    pub seen: Vec<DedupEntry>,
    pub peer_floors: HashMap<String, u64>,
}

impl DedupFile {
    pub fn contains(&self, peer_id: &str, message_id: &str) -> bool {
        self.seen.iter().any(|e| e.peer_id == peer_id && e.message_id == message_id)
    }

    pub fn peer_floor(&self, peer_id: &str) -> u64 {
        self.peer_floors.get(peer_id).copied().unwrap_or(0)
    }

    pub fn insert(&mut self, peer_id: &str, message_id: &str, now_ms: u64) -> bool {
        self.insert_with_counter(peer_id, message_id, 0, now_ms)
    }

    pub fn insert_with_counter(&mut self, peer_id: &str, message_id: &str, counter: u64, now_ms: u64) -> bool {
        self.insert_entry(peer_id, message_id, counter, now_ms, false)
    }

    pub fn insert_profile_sync(&mut self, peer_id: &str, message_id: &str, counter: u64, now_ms: u64) -> bool {
        self.insert_entry(peer_id, message_id, counter, now_ms, true)
    }

    fn insert_entry(
        &mut self,
        peer_id: &str,
        message_id: &str,
        counter: u64,
        now_ms: u64,
        is_profile_sync: bool,
    ) -> bool {
        if self.contains(peer_id, message_id) {
            return false;
        }
        self.seen.push(DedupEntry {
            peer_id: peer_id.to_string(),
            message_id: message_id.to_string(),
            received_at: now_ms,
            counter,
            is_profile_sync,
        });
        self.prune(now_ms);
        true
    }

    /// Removes non-profile-sync dedup receipts whose inbound exchange is not durably present on disk.
    pub fn reconcile_with_exchanges(&mut self, inbound_ids: &HashSet<(String, String)>) -> bool {
        let before = self.seen.len();
        self.seen.retain(|e| e.is_profile_sync || inbound_ids.contains(&(e.peer_id.clone(), e.message_id.clone())));
        self.seen.len() != before
    }

    fn advance_floor(&mut self, peer_id: &str, counter: u64) {
        if counter == 0 {
            return;
        }
        let entry = self.peer_floors.entry(peer_id.to_string()).or_insert(0);
        *entry = (*entry).max(counter);
    }

    pub fn prune(&mut self, now_ms: u64) {
        let mut evicted: Vec<(String, u64)> = Vec::new();
        let mut kept = Vec::with_capacity(self.seen.len());
        for entry in std::mem::take(&mut self.seen) {
            if now_ms.saturating_sub(entry.received_at) <= DEDUP_TTL_MS {
                kept.push(entry);
            } else {
                evicted.push((entry.peer_id, entry.counter));
            }
        }
        for (peer_id, counter) in evicted {
            self.advance_floor(&peer_id, counter);
        }

        // Enforce per-peer cap first so one noisy peer cannot evict another peer's recent window.
        let mut per_peer_counts: HashMap<String, usize> = HashMap::new();
        for entry in &kept {
            *per_peer_counts.entry(entry.peer_id.clone()).or_insert(0) += 1;
        }
        if per_peer_counts.values().any(|&c| c > DEDUP_PER_PEER_MAX) {
            let mut overage: HashMap<String, usize> = per_peer_counts
                .into_iter()
                .filter_map(|(k, c)| {
                    c.checked_sub(DEDUP_PER_PEER_MAX).filter(|&extra| extra > 0).map(|extra| (k, extra))
                })
                .collect();
            let mut next = Vec::with_capacity(kept.len());
            let mut peer_evicted: Vec<(String, u64)> = Vec::new();
            for entry in kept {
                if let Some(drop_n) = overage.get_mut(&entry.peer_id) {
                    if *drop_n > 0 {
                        *drop_n -= 1;
                        peer_evicted.push((entry.peer_id, entry.counter));
                        continue;
                    }
                }
                next.push(entry);
            }
            for (peer_id, counter) in peer_evicted {
                self.advance_floor(&peer_id, counter);
            }
            kept = next;
        }

        if kept.len() > DEDUP_MAX_ENTRIES {
            let excess = kept.len() - DEDUP_MAX_ENTRIES;
            let global_evicted: Vec<(String, u64)> = kept.drain(0..excess).map(|e| (e.peer_id, e.counter)).collect();
            for (peer_id, counter) in global_evicted {
                self.advance_floor(&peer_id, counter);
            }
        }
        self.seen = kept;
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
    for peer in &mut file.peers {
        if peer.manual_addrs.is_empty() && peer.learned_addrs.is_empty() && !peer.addrs.is_empty() {
            peer.learned_addrs = peer.addrs.clone();
        }
        peer.refresh_effective_addrs();
    }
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

fn recover_interrupted_sends(outbox: &mut OutboxFile) {
    for item in &mut outbox.items {
        if item.status == DeliveryStatus::Sending {
            item.status = DeliveryStatus::Queued;
        }
    }
}

pub fn load_outbox(path: &Path) -> Result<OutboxFile> {
    let mut file: OutboxFile = load_json(path)?;
    recover_interrupted_sends(&mut file);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_acquire_lan_lock_refuses_unsupported_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.path().join("lan.lock"))
            .unwrap();
        let res = map_try_lock_acquire(file, Err(TryLockError::Error(io::Error::from(io::ErrorKind::Unsupported))));
        assert!(matches!(res, Err(LanError::Io(ref e)) if e.kind() == io::ErrorKind::Unsupported));

        let file2 = OpenOptions::new().read(true).write(true).open(dir.path().join("lan.lock")).unwrap();
        let probe = map_try_lock_probe(file2, Err(TryLockError::Error(io::Error::from(io::ErrorKind::Unsupported))));
        assert!(matches!(probe, Err(LanError::Io(ref e)) if e.kind() == io::ErrorKind::Unsupported));
    }

    #[test]
    fn dedup_prune_does_not_panic_when_one_peer_exceeds_limit_and_another_is_below() {
        let mut dedup = DedupFile::default();
        let now = 1_000_000;
        for i in 1..=5u64 {
            assert!(dedup.insert_with_counter("quiet-peer", &format!("q-{i}"), i, now));
        }
        for i in 1..=2_055u64 {
            assert!(dedup.insert_with_counter("noisy-peer", &format!("m-{i}"), i, now));
        }
        assert_eq!(dedup.seen.iter().filter(|e| e.peer_id == "noisy-peer").count(), DEDUP_PER_PEER_MAX);
        assert_eq!(dedup.seen.iter().filter(|e| e.peer_id == "quiet-peer").count(), 5);
        assert_eq!(dedup.peer_floor("noisy-peer"), 7);
        assert_eq!(dedup.peer_floor("quiet-peer"), 0);
    }
}

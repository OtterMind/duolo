//! Core in-memory + persistent LAN state and protocol handlers.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use duolo_core::store::load_json;
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;
use x25519_dalek::{EphemeralSecret, PublicKey};

use crate::crypto::{
    decode_key32, derive_invite_key, derive_sas_code, encode_key32_url, open_aead_packed, random_6digit_code,
    random_nonce_b64, seal_aead_packed, verify_b64, verify_peer_id, IdentityFile, LanIdentity,
};
use crate::error::LanError;
use crate::net::{candidate_ips_for_bind, format_candidate_addrs};
use crate::protocol::{
    DiscoveryBeacon, EncryptedEnvelope, InviteChallengeRequestWire, InviteChallengeResponseWire, InviteRedeemAccepted,
    InviteRedeemProof, InviteRedeemRequestWire, InviteRedeemResponseWire, PairChallengeResponseWire, PairDecisionWire,
    PairRequestWire, PlainPayload, WIRE_VERSION,
};
use crate::store::{
    load_config, load_dedup, load_exchanges, load_or_create_identity, load_outbox, load_peers, load_revoked, now_ms,
    save_config, save_dedup, save_exchanges, save_outbox, save_peers, save_revoked, try_acquire_lan_lock,
    CompletedPairDecisionRecord, DedupFile, ExchangesFile, LanPaths, OutboxFile, OutboxItem, PeersFile, RevokedFile,
};
use crate::types::{
    BotCard, DeliveryStatus, DiscoveredPeer, ExchangeDirection, ExchangeKind, ExposedBotCard, LanConfig, LanEvent,
    LanExchange, LanInviteView, LanMutationResult, LanSnapshot, LocalBotCard, OutboxStatusSummary,
    PairRequestDirection, PairRequestView, PeerRecord, TriageFallbackReason, TriageStatus,
};

pub const MAX_TEXT_BYTES: usize = 64 * 1024;
pub const MAX_LOCAL_BOT_CARDS: usize = 32;
const MAX_BOT_ID_LEN: usize = 64;
const MAX_BOT_NAME_LEN: usize = 80;
const MAX_BOT_BIO_LEN: usize = 500;
const MAX_BOT_PROJECTS: usize = 64;
const PAIR_REQUEST_TTL_MS: u64 = 10 * 60 * 1000;
const MAX_PENDING_PAIR_REQUESTS: usize = 32;
const MAX_COMPLETED_PAIR_DECISIONS: usize = 128;
const MAX_INVITE_CHALLENGES: usize = 32;
const MAX_DISCOVERED_PEERS: usize = 256;
const CHALLENGE_TTL_SECS: u64 = 120;
const INVITE_MAX_ATTEMPTS: u32 = 5;
const DISCOVERY_STALE_MS: u64 = 60 * 1000;
const BEACON_MAX_AGE_MS: u64 = 60 * 1000;
const CLOCK_FUTURE_SKEW_MS: u64 = 5 * 60 * 1000;
const REPLAY_WINDOW_SIZE: u64 = 1_024;
const DEFAULT_ENVELOPE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone)]
pub struct LanOptions {
    pub data_dir: PathBuf,
    pub bind_ip: std::net::IpAddr,
    pub multicast_addr: std::net::SocketAddrV4,
    pub enable_multicast: bool,
    pub beacon_interval: Duration,
    pub outbox_base_backoff: Duration,
    pub outbox_max_attempts: u32,
    pub invite_ttl: Duration,
    pub envelope_max_age: Duration,
    pub max_file_bytes: u64,
    pub candidate_ips_override: Option<Vec<String>>,
}

impl LanOptions {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            bind_ip: std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
            multicast_addr: std::net::SocketAddrV4::new(std::net::Ipv4Addr::new(239, 255, 74, 20), 47420),
            enable_multicast: !cfg!(test),
            beacon_interval: Duration::from_secs(5),
            outbox_base_backoff: Duration::from_secs(2),
            outbox_max_attempts: 5,
            invite_ttl: Duration::from_secs(600),
            envelope_max_age: DEFAULT_ENVELOPE_MAX_AGE,
            max_file_bytes: 256 * 1024 * 1024,
            candidate_ips_override: None,
        }
    }

    pub fn with_multicast(mut self, enabled: bool) -> Self {
        self.enable_multicast = enabled;
        self
    }

    pub fn with_multicast_addr(mut self, addr: std::net::SocketAddrV4) -> Self {
        self.multicast_addr = addr;
        self
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ProfileSyncRequest {
    Peers { peer_ids: Vec<String>, force: bool },
    OnlinePeers,
    AllKnownPeers,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingPair {
    pub view: PairRequestView,
    pub ed25519_pk: String,
    pub x25519_pk: String,
}

#[derive(Debug, Clone)]
pub(crate) struct CompletedPairDecision {
    pub peer_id: String,
    pub ed25519_pk: String,
    pub x25519_pk: String,
    pub accepted: bool,
    pub expires_at: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct ActiveInvite {
    pub invite_id: String,
    pub code: String,
    pub addrs: Vec<String>,
    pub copy_text: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub attempts: u32,
}

impl ActiveInvite {
    pub fn to_view(&self) -> LanInviteView {
        LanInviteView {
            invite_id: self.invite_id.clone(),
            code: self.code.clone(),
            copy_text: self.copy_text.clone(),
            addrs: self.addrs.clone(),
            created_at: self.created_at,
            expires_at: self.expires_at,
            attempts_remaining: INVITE_MAX_ATTEMPTS.saturating_sub(self.attempts),
        }
    }
}

pub(crate) struct PendingInviteChallenge {
    pub server_eph_sk: EphemeralSecret,
    pub server_nonce: String,
    pub client_eph_pk: [u8; 32],
    pub client_nonce: String,
    pub created_at: Instant,
}

pub(crate) type EventCallback = std::sync::Arc<dyn Fn(LanEvent) + Send + Sync>;

pub(crate) struct LanCoreState {
    pub options: LanOptions,
    pub paths: LanPaths,
    pub identity: LanIdentity,
    pub config: LanConfig,
    pub peers: PeersFile,
    pub revoked: RevokedFile,
    pub exchanges: ExchangesFile,
    pub outbox: OutboxFile,
    pub dedup: DedupFile,
    pub listen_port: Option<u16>,
    pub online_peers: HashSet<String>,
    pub peer_beacon_ts: HashMap<String, u64>,
    pub discovered: HashMap<String, DiscoveredPeer>,
    pub pair_requests: HashMap<String, PendingPair>,
    pub active_invite: Option<ActiveInvite>,
    pub invite_challenges: HashMap<String, PendingInviteChallenge>,
    pub completed_pair_decisions: HashMap<String, CompletedPairDecision>,
    pub ancillary_peers_dirty: bool,
    pub ancillary_outbox_dirty: bool,
    pub ancillary_exchanges_dirty: bool,
    pub ancillary_dedup_dirty: bool,
    pub instance_id: String,
    pub revision: u64,
    pub local_profile_gen: u64,
    pub synced_profile_gen: HashMap<String, u64>,
    pub profile_sync_tx: Option<mpsc::UnboundedSender<ProfileSyncRequest>>,
    pub event_tx: broadcast::Sender<LanEvent>,
    pub callbacks: Vec<EventCallback>,
}

impl LanCoreState {
    pub fn load(options: LanOptions, event_tx: broadcast::Sender<LanEvent>) -> Result<Self, LanError> {
        let paths = LanPaths::new(&options.data_dir);
        let identity = load_or_create_identity(&paths.identity_file())?;
        let config = load_config(&paths.config_file())?;
        let mut peers = load_peers(&paths.peers_file())?;
        let revoked = load_revoked(&paths.revoked_file())?;
        let mut exchanges = load_exchanges(&paths.exchanges_file())?;
        let mut outbox = load_outbox(&paths.outbox_file())?;
        let mut dedup = load_dedup(&paths.dedup_file())?;

        // Reconcile any unpair that succeeded in writing revoked.json before updating peers/outbox/exchanges.
        let now = now_ms();
        let mut peers_dirty = false;
        let mut completed_pair_decisions = HashMap::new();
        let before_decisions = peers.completed_pair_decisions.len();
        peers.completed_pair_decisions.retain(|d| !d.request_id.is_empty() && d.expires_at > now);
        if peers.completed_pair_decisions.len() != before_decisions {
            peers_dirty = true;
        }
        for d in &peers.completed_pair_decisions {
            completed_pair_decisions.insert(
                d.request_id.clone(),
                CompletedPairDecision {
                    peer_id: d.peer_id.clone(),
                    ed25519_pk: d.ed25519_pk.clone(),
                    x25519_pk: d.x25519_pk.clone(),
                    accepted: d.accepted,
                    expires_at: d.expires_at,
                },
            );
        }

        let (revoked_peers_dirty, revoked_out_dirty, revoked_ex_dirty) =
            reconcile_revoked_state(&revoked, &mut peers, &mut outbox, &mut exchanges);
        if revoked_peers_dirty {
            peers_dirty = true;
        }

        let (exchanges_dirty, outbox_dirty) = reconcile_exchanges_and_outbox(&mut exchanges, &mut outbox);
        let inbound_ids: HashSet<(String, String)> = exchanges
            .exchanges
            .iter()
            .filter(|e| e.direction == ExchangeDirection::Inbound)
            .map(|e| (e.peer_id.clone(), e.id.clone()))
            .collect();
        let dedup_dirty = dedup.reconcile_with_exchanges(&inbound_ids);

        if peers_dirty {
            save_peers(&paths.peers_file(), &peers)?;
        }
        if outbox_dirty || revoked_out_dirty {
            save_outbox(&paths.outbox_file(), &outbox)?;
        }
        if exchanges_dirty || revoked_ex_dirty {
            save_exchanges(&paths.exchanges_file(), &exchanges)?;
        }
        if dedup_dirty {
            save_dedup(&paths.dedup_file(), &dedup)?;
        }

        Ok(Self {
            options,
            paths,
            identity,
            config,
            peers,
            revoked,
            exchanges,
            outbox,
            dedup,
            listen_port: None,
            online_peers: HashSet::new(),
            peer_beacon_ts: HashMap::new(),
            discovered: HashMap::new(),
            pair_requests: HashMap::new(),
            active_invite: None,
            invite_challenges: HashMap::new(),
            completed_pair_decisions,
            ancillary_peers_dirty: false,
            ancillary_outbox_dirty: false,
            ancillary_exchanges_dirty: false,
            ancillary_dedup_dirty: false,
            instance_id: Uuid::new_v4().to_string(),
            revision: 1,
            local_profile_gen: 1,
            synced_profile_gen: HashMap::new(),
            profile_sync_tx: None,
            event_tx,
            callbacks: Vec::new(),
        })
    }

    pub fn exposed_bots(&self) -> Vec<ExposedBotCard> {
        exposed_bots_from_config(&self.config)
    }

    pub fn request_profile_sync(&self, req: ProfileSyncRequest) {
        if let Some(tx) = &self.profile_sync_tx {
            let _ = tx.send(req);
        }
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }

    pub fn emit(&self, event: LanEvent) {
        let _ = self.event_tx.send(event.clone());
        for cb in &self.callbacks {
            cb(event.clone());
        }
    }

    pub fn candidate_ips(&self) -> Vec<String> {
        if !self.config.enabled {
            return Vec::new();
        }
        if let Some(override_ips) = &self.options.candidate_ips_override {
            return override_ips.clone();
        }
        let ips = candidate_ips_for_bind(self.options.bind_ip);
        if ips.is_empty() && self.options.bind_ip.is_loopback() {
            return vec![self.options.bind_ip.to_string()];
        }
        ips
    }

    pub fn advertised_addrs(&self) -> Vec<String> {
        let Some(port) = self.listen_port else {
            return Vec::new();
        };
        let mut addrs = format_candidate_addrs(&self.candidate_ips(), port);
        if addrs.is_empty() {
            let fallback_ip = if self.options.bind_ip.is_unspecified() {
                "127.0.0.1".to_string()
            } else {
                self.options.bind_ip.to_string()
            };
            addrs.push(format!("{fallback_ip}:{port}"));
        }
        addrs
    }

    pub fn bot_card(&self) -> BotCard {
        let enabled = self.config.enabled;
        BotCard {
            peer_id: self.identity.peer_id.clone(),
            display_name: self.config.display_name.clone(),
            bio: self.config.bio.clone(),
            online: enabled && self.listen_port.is_some(),
            port: if enabled { self.listen_port } else { None },
            candidate_ips: if enabled { self.candidate_ips() } else { Vec::new() },
        }
    }

    pub fn snapshot(&mut self) -> LanSnapshot {
        self.prune_expired(now_ms());
        let peers: Vec<PeerRecord> = self
            .peers
            .peers
            .iter()
            .cloned()
            .map(|mut p| {
                p.online = self.online_peers.contains(&p.peer_id);
                p
            })
            .collect();

        let paired_ids: HashSet<&str> = peers.iter().map(|p| p.peer_id.as_str()).collect();
        let mut discovered: Vec<DiscoveredPeer> = self
            .discovered
            .values()
            .cloned()
            .map(|mut d| {
                d.already_paired = paired_ids.contains(d.peer_id.as_str());
                d
            })
            .collect();
        discovered.sort_by(|a, b| a.display_name.cmp(&b.display_name).then(a.peer_id.cmp(&b.peer_id)));

        let mut pair_requests: Vec<PairRequestView> = self.pair_requests.values().map(|p| p.view.clone()).collect();
        pair_requests.sort_by_key(|r| r.created_at);

        let mut outbox = OutboxStatusSummary::default();
        for item in &self.outbox.items {
            match item.status {
                DeliveryStatus::Queued => outbox.queued += 1,
                DeliveryStatus::Sending => outbox.sending += 1,
                DeliveryStatus::Failed => outbox.failed += 1,
                DeliveryStatus::Delivered | DeliveryStatus::Received => {}
            }
        }

        LanSnapshot {
            instance_id: self.instance_id.clone(),
            revision: self.revision,
            enabled: self.config.enabled,
            online: self.config.enabled && self.listen_port.is_some(),
            card: self.bot_card(),
            allowed_projects: self.config.allowed_projects.clone(),
            bots: self.config.bots.clone(),
            peers,
            discovered,
            pair_requests,
            active_invite: self.active_invite.as_ref().map(ActiveInvite::to_view),
            exchanges: self.exchanges.exchanges.clone(),
            outbox,
        }
    }

    pub fn prune_expired(&mut self, now: u64) -> bool {
        if self.ancillary_peers_dirty && save_peers(&self.paths.peers_file(), &self.peers).is_ok() {
            self.ancillary_peers_dirty = false;
        }
        if self.ancillary_outbox_dirty && save_outbox(&self.paths.outbox_file(), &self.outbox).is_ok() {
            self.ancillary_outbox_dirty = false;
        }
        if self.ancillary_exchanges_dirty && save_exchanges(&self.paths.exchanges_file(), &self.exchanges).is_ok() {
            self.ancillary_exchanges_dirty = false;
        }
        if self.ancillary_dedup_dirty && save_dedup(&self.paths.dedup_file(), &self.dedup).is_ok() {
            self.ancillary_dedup_dirty = false;
        }

        let before_reqs = self.pair_requests.len();
        let before_disc = self.discovered.len();
        let had_invite = self.active_invite.is_some();
        let before_online = self.online_peers.len();
        let before_decisions = self.completed_pair_decisions.len();

        self.pair_requests.retain(|_, req| req.view.expires_at > now);
        self.discovered.retain(|_, d| now.saturating_sub(d.last_seen) <= DISCOVERY_STALE_MS);
        if self.active_invite.as_ref().is_some_and(|inv| inv.expires_at <= now || inv.attempts >= INVITE_MAX_ATTEMPTS) {
            self.active_invite = None;
        }
        self.invite_challenges.retain(|_, c| c.created_at.elapsed() <= Duration::from_secs(CHALLENGE_TTL_SECS));
        self.completed_pair_decisions.retain(|_, d| d.expires_at > now);
        if self.completed_pair_decisions.len() != before_decisions {
            sync_completed_decisions_into(&self.completed_pair_decisions, &mut self.peers);
            if save_peers(&self.paths.peers_file(), &self.peers).is_err() {
                self.ancillary_peers_dirty = true;
            }
        }

        let peer_online_ttl_ms = u64::try_from(self.options.beacon_interval.as_millis())
            .unwrap_or(5_000)
            .saturating_mul(4)
            .clamp(1_000, 60_000);
        let expired_peers: HashSet<String> = self
            .peers
            .peers
            .iter()
            .filter(|p| self.online_peers.contains(&p.peer_id) && now.saturating_sub(p.last_seen) > peer_online_ttl_ms)
            .map(|p| p.peer_id.clone())
            .collect();
        if !expired_peers.is_empty() {
            self.online_peers.retain(|id| !expired_peers.contains(id));
        }

        let changed = self.pair_requests.len() != before_reqs
            || self.discovered.len() != before_disc
            || (had_invite && self.active_invite.is_none())
            || self.online_peers.len() != before_online;
        if changed {
            self.bump_revision();
            self.emit(LanEvent::StateChanged);
        }
        changed
    }

    pub fn is_revoked_peer(&self, peer_id: Option<&str>, ed: Option<&str>, x: Option<&str>) -> bool {
        self.revoked.is_revoked(peer_id, ed, x)
    }

    pub fn build_beacon(&self, leaving: bool) -> Option<DiscoveryBeacon> {
        let port = self.listen_port?;
        let addrs = self.advertised_addrs();
        let ts_ms = now_ms();
        let sig_input = beacon_sig_bytes(WIRE_VERSION, &self.identity.peer_id, &addrs, port, ts_ms, leaving);
        let sig = self.identity.sign("duolo-lan/beacon/v1", &sig_input);
        Some(DiscoveryBeacon {
            v: WIRE_VERSION,
            peer_id: self.identity.peer_id.clone(),
            display_name: self.config.display_name.clone(),
            bio: self.config.bio.clone(),
            addrs,
            port,
            ts_ms,
            leaving,
            sig: Some(sig),
        })
    }

    pub fn handle_beacon(&mut self, beacon: DiscoveryBeacon) {
        if beacon.v != WIRE_VERSION || beacon.peer_id.is_empty() || beacon.peer_id == self.identity.peer_id {
            return;
        }
        if self.is_revoked_peer(Some(&beacon.peer_id), None, None) {
            return;
        }

        let now = now_ms();
        if let Some(paired_idx) = self.peers.peers.iter().position(|p| p.peer_id == beacon.peer_id) {
            let Some(sig) = beacon.sig.as_deref() else {
                return;
            };
            if beacon.ts_ms > now.saturating_add(CLOCK_FUTURE_SKEW_MS)
                || now.saturating_sub(beacon.ts_ms) > BEACON_MAX_AGE_MS
            {
                return;
            }
            if self.peer_beacon_ts.get(&beacon.peer_id).copied().is_some_and(|prev| beacon.ts_ms <= prev) {
                return;
            }
            let ed25519_pk = self.peers.peers[paired_idx].ed25519_pk.clone();
            let sig_input =
                beacon_sig_bytes(beacon.v, &beacon.peer_id, &beacon.addrs, beacon.port, beacon.ts_ms, beacon.leaving);
            if verify_b64(&ed25519_pk, "duolo-lan/beacon/v1", &sig_input, sig).is_err() {
                return;
            }
            self.peer_beacon_ts.insert(beacon.peer_id.clone(), beacon.ts_ms);

            if beacon.leaving {
                let was_online = self.online_peers.remove(&beacon.peer_id);
                if was_online {
                    self.bump_revision();
                    self.emit(LanEvent::StateChanged);
                }
                return;
            }

            let was_online = self.online_peers.contains(&beacon.peer_id);
            self.online_peers.insert(beacon.peer_id.clone());
            let valid_addrs = filter_valid_socket_addrs(&beacon.addrs);
            let mut learned_changed = false;
            let mut effective_changed = false;
            {
                let paired = &mut self.peers.peers[paired_idx];
                paired.last_seen = now;
                if !valid_addrs.is_empty() && beacon.ts_ms >= paired.last_learned_route_ts_ms {
                    let ts_was_zero = paired.last_learned_route_ts_ms == 0;
                    paired.last_learned_route_ts_ms = beacon.ts_ms;
                    if paired.learned_addrs != valid_addrs {
                        let prev_effective = paired.addrs.clone();
                        paired.learned_addrs = valid_addrs;
                        paired.refresh_effective_addrs();
                        learned_changed = true;
                        effective_changed = paired.addrs != prev_effective;
                    } else if ts_was_zero {
                        learned_changed = true;
                    }
                }
            }
            if learned_changed && save_peers(&self.paths.peers_file(), &self.peers).is_err() {
                self.ancillary_peers_dirty = true;
            }
            if !was_online {
                self.synced_profile_gen.remove(&beacon.peer_id);
                self.request_profile_sync(ProfileSyncRequest::Peers {
                    peer_ids: vec![beacon.peer_id.clone()],
                    force: false,
                });
            }
            if !was_online || effective_changed {
                self.bump_revision();
                self.emit(LanEvent::StateChanged);
            }
            return;
        }

        // Unpaired leaving beacons lack a verified paired key and must not evict discovery entries.
        if beacon.leaving {
            return;
        }

        self.prune_expired(now);
        if !self.discovered.contains_key(&beacon.peer_id) && self.discovered.len() >= MAX_DISCOVERED_PEERS {
            return;
        }

        let addrs = if beacon.addrs.is_empty() { Vec::new() } else { beacon.addrs };
        let entry = DiscoveredPeer {
            peer_id: beacon.peer_id.clone(),
            display_name: beacon.display_name,
            bio: beacon.bio,
            addrs,
            port: beacon.port,
            last_seen: now,
            already_paired: false,
        };
        let changed = self.discovered.get(&beacon.peer_id).is_none_or(|prev| {
            prev.display_name != entry.display_name
                || prev.bio != entry.bio
                || prev.addrs != entry.addrs
                || prev.port != entry.port
        });
        self.discovered.insert(beacon.peer_id.clone(), entry.clone());
        if changed {
            self.bump_revision();
            self.emit(LanEvent::PeerDiscovered(entry));
        }
    }

    pub fn create_invite(&mut self) -> Result<LanInviteView, LanError> {
        if !self.config.enabled || self.listen_port.is_none() {
            return Err(LanError::Disabled);
        }
        let addrs = self.advertised_addrs();
        let code = random_6digit_code();
        let invite_id = Uuid::new_v4().to_string();
        let created_at = now_ms();
        let expires_at = created_at + u64::try_from(self.options.invite_ttl.as_millis()).unwrap_or(600_000);
        let addrs_joined = addrs.join(",");
        let pk = encode_key32_url(&self.identity.ed25519_pk_bytes());
        let copy_text = format!("{addrs_joined} {code} {pk}");

        let active = ActiveInvite { invite_id, code, addrs, copy_text, created_at, expires_at, attempts: 0 };
        let view = active.to_view();
        self.active_invite = Some(active);
        self.bump_revision();
        self.emit(LanEvent::StateChanged);
        Ok(view)
    }

    pub fn handle_invite_challenge(
        &mut self,
        req: InviteChallengeRequestWire,
    ) -> Result<InviteChallengeResponseWire, (u16, &'static str, String)> {
        if !self.config.enabled {
            return Err((503, "disabled", "LAN service is disabled".into()));
        }
        if req.v != WIRE_VERSION {
            return Err((400, "bad_version", "unsupported wire version".into()));
        }
        let now = now_ms();
        self.prune_expired(now);
        if self.invite_challenges.len() >= MAX_INVITE_CHALLENGES {
            return Err((429, "too_many_requests", "too many pending invite challenges".into()));
        }
        let Some(active) = &self.active_invite else {
            return Err((410, "invite_expired", "no active invite".into()));
        };
        if active.attempts >= INVITE_MAX_ATTEMPTS {
            self.active_invite = None;
            return Err((403, "invite_locked", "invite locked after too many failed attempts".into()));
        }
        let client_eph_pk = decode_key32(&req.client_eph_pk)
            .map_err(|e| (400, "bad_request", format!("invalid client_eph_pk: {e}")))?;

        let challenge_id = Uuid::new_v4().to_string();
        let server_eph_sk = EphemeralSecret::random_from_rng(rand_core::OsRng);
        let server_eph_pk_b64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            PublicKey::from(&server_eph_sk).to_bytes(),
        );
        let server_nonce = random_nonce_b64();

        let sig_input = invite_challenge_sig_bytes(
            &challenge_id,
            &server_eph_pk_b64,
            &server_nonce,
            &req.client_eph_pk,
            &req.client_nonce,
        );
        let inviter_sig = self.identity.sign("duolo-lan/invite-challenge/v1", &sig_input);

        self.invite_challenges.insert(
            challenge_id.clone(),
            PendingInviteChallenge {
                server_eph_sk,
                server_nonce: server_nonce.clone(),
                client_eph_pk,
                client_nonce: req.client_nonce,
                created_at: Instant::now(),
            },
        );

        Ok(InviteChallengeResponseWire {
            v: WIRE_VERSION,
            challenge_id,
            server_eph_pk: server_eph_pk_b64,
            server_nonce,
            inviter_peer_id: self.identity.peer_id.clone(),
            inviter_ed_pk: self.identity.ed25519_pk_b64().to_string(),
            inviter_x_pk: self.identity.x25519_pk_b64().to_string(),
            inviter_sig,
        })
    }

    pub fn handle_invite_redeem(
        &mut self,
        req: InviteRedeemRequestWire,
    ) -> Result<InviteRedeemResponseWire, (u16, &'static str, String)> {
        if !self.config.enabled {
            return Err((503, "disabled", "LAN service is disabled".into()));
        }
        if req.v != WIRE_VERSION {
            return Err((400, "bad_version", "unsupported wire version".into()));
        }
        let now = now_ms();
        self.prune_expired(now);

        let challenge = self
            .invite_challenges
            .remove(&req.challenge_id)
            .ok_or_else(|| (410, "invite_expired", "challenge not found or expired".to_string()))?;

        let (code, expires_at, attempts) = match &self.active_invite {
            Some(inv) => (inv.code.clone(), inv.expires_at, inv.attempts),
            None => return Err((410, "invite_expired", "invite expired or already used".into())),
        };
        if expires_at <= now {
            self.active_invite = None;
            return Err((410, "invite_expired", "invite expired".into()));
        }
        if attempts >= INVITE_MAX_ATTEMPTS {
            self.active_invite = None;
            return Err((403, "invite_locked", "invite locked after too many failed attempts".into()));
        }

        let shared = challenge.server_eph_sk.diffie_hellman(&PublicKey::from(challenge.client_eph_pk));
        if !shared.was_contributory() {
            return Err((400, "bad_request", "non-contributory DH key".into()));
        }
        let invite_key = derive_invite_key(
            shared.as_bytes(),
            &code,
            &req.challenge_id,
            &challenge.client_nonce,
            &challenge.server_nonce,
        )
        .map_err(|e| (500, "crypto_error", e.to_string()))?;

        let client_aad = format!("duolo-lan/invite-client/v1\n{}", req.challenge_id);
        let Ok(plain) = open_aead_packed(&invite_key, &req.ciphertext, client_aad.as_bytes()) else {
            if let Some(inv) = &mut self.active_invite {
                inv.attempts += 1;
                if inv.attempts >= INVITE_MAX_ATTEMPTS {
                    self.active_invite = None;
                    self.bump_revision();
                    self.emit(LanEvent::StateChanged);
                    return Err((403, "invite_locked", "invite locked after too many failed attempts".into()));
                }
            }
            self.bump_revision();
            self.emit(LanEvent::StateChanged);
            return Err((403, "invalid_code", "invalid pairing code".into()));
        };

        let proof: InviteRedeemProof =
            serde_json::from_slice(&plain).map_err(|e| (400, "bad_request", format!("invalid proof payload: {e}")))?;
        if proof.v != WIRE_VERSION
            || proof.challenge_id != req.challenge_id
            || proof.client_nonce != challenge.client_nonce
        {
            return Err((400, "bad_request", "invite proof challenge mismatch".into()));
        }
        if self.is_revoked_peer(Some(&proof.peer_id), Some(&proof.ed25519_pk), Some(&proof.x25519_pk)) {
            return Err((403, "revoked", "peer key is revoked".into()));
        }
        if verify_peer_id(&proof.peer_id, &proof.ed25519_pk, &proof.x25519_pk).is_err() {
            return Err((403, "signature_invalid", "peerId does not match public keys".into()));
        }
        let proof_sig_bytes = invite_proof_sig_bytes(
            &proof.challenge_id,
            &proof.client_nonce,
            &challenge.server_nonce,
            &self.identity.peer_id,
        );
        if verify_b64(&proof.ed25519_pk, "duolo-lan/invite-proof/v1", &proof_sig_bytes, &proof.sig).is_err() {
            return Err((403, "signature_invalid", "invalid peer signature".into()));
        }

        self.active_invite = None;
        let peer_id = proof.peer_id.clone();
        let peer = PeerRecord {
            peer_id: proof.peer_id,
            display_name: proof.display_name,
            bio: proof.bio,
            bots: sanitize_exposed_bots(proof.bots),
            ed25519_pk: proof.ed25519_pk,
            x25519_pk: proof.x25519_pk,
            addrs: proof.addrs.clone(),
            manual_addrs: Vec::new(),
            learned_addrs: proof.addrs,
            last_learned_route_ts_ms: 0,
            paired_at: now,
            last_seen: now,
            online: true,
            tx_seq: 0,
            rx_high_seq: 0,
            last_profile_sync_seq: 0,
        };
        self.upsert_paired_peer(peer)?;
        self.synced_profile_gen.insert(peer_id, self.local_profile_gen);

        let accepted = InviteRedeemAccepted {
            v: WIRE_VERSION,
            accepted: true,
            display_name: self.config.display_name.clone(),
            bio: self.config.bio.clone(),
            bots: self.exposed_bots(),
            addrs: self.advertised_addrs(),
            port: self.listen_port.unwrap_or(0),
        };
        let accepted_json = serde_json::to_vec(&accepted).map_err(|e| (500, "internal", e.to_string()))?;
        let server_aad = format!("duolo-lan/invite-server/v1\n{}", req.challenge_id);
        let ciphertext = seal_aead_packed(&invite_key, &accepted_json, server_aad.as_bytes())
            .map_err(|e| (500, "crypto_error", e.to_string()))?;
        Ok(InviteRedeemResponseWire { v: WIRE_VERSION, ciphertext })
    }

    pub fn handle_incoming_pair_request(
        &mut self,
        req: PairRequestWire,
    ) -> Result<PairChallengeResponseWire, (u16, &'static str, String)> {
        if !self.config.enabled {
            return Err((503, "disabled", "LAN service is disabled".into()));
        }
        if req.v != WIRE_VERSION {
            return Err((400, "bad_version", "unsupported wire version".into()));
        }
        if req.request_id.trim().is_empty() {
            return Err((400, "bad_request", "missing requestId".into()));
        }
        if req.from_peer_id == self.identity.peer_id {
            return Err((400, "bad_request", "cannot pair with self".into()));
        }
        let now = now_ms();
        self.prune_expired(now);
        if self.pair_requests.contains_key(&req.request_id) {
            return Err((409, "duplicate_request", "pair request id already pending".into()));
        }
        if self.pair_requests.len() >= MAX_PENDING_PAIR_REQUESTS {
            return Err((429, "too_many_requests", "too many pending pairing requests".into()));
        }
        if self.is_revoked_peer(Some(&req.from_peer_id), Some(&req.ed25519_pk), Some(&req.x25519_pk)) {
            return Err((403, "revoked", "peer key is revoked".into()));
        }
        if verify_peer_id(&req.from_peer_id, &req.ed25519_pk, &req.x25519_pk).is_err() {
            return Err((403, "signature_invalid", "peerId does not match public keys".into()));
        }
        let sig_bytes = pair_req_sig_bytes(
            &req.request_id,
            &req.from_peer_id,
            &req.ed25519_pk,
            &req.x25519_pk,
            &req.nonce,
            req.ts_ms,
        );
        if verify_b64(&req.ed25519_pk, "duolo-lan/pair-req/v1", &sig_bytes, &req.sig).is_err() {
            return Err((403, "signature_invalid", "invalid pair request signature".into()));
        }

        let nonce_b = random_nonce_b64();
        let sas_code = derive_sas_code(
            crate::crypto::SasPeer {
                peer_id: &req.from_peer_id,
                ed25519_pk_b64: &req.ed25519_pk,
                x25519_pk_b64: &req.x25519_pk,
                nonce_b64: &req.nonce,
            },
            crate::crypto::SasPeer {
                peer_id: &self.identity.peer_id,
                ed25519_pk_b64: self.identity.ed25519_pk_b64(),
                x25519_pk_b64: self.identity.x25519_pk_b64(),
                nonce_b64: &nonce_b,
            },
        )
        .map_err(|e| (500, "crypto_error", e.to_string()))?;

        let now = now_ms();
        let addr = req.addrs.first().cloned().unwrap_or_default();
        let view = PairRequestView {
            request_id: req.request_id.clone(),
            direction: PairRequestDirection::Incoming,
            peer_id: req.from_peer_id.clone(),
            display_name: req.display_name,
            bio: req.bio,
            addr,
            addrs: req.addrs,
            sas_code,
            created_at: now,
            expires_at: now + PAIR_REQUEST_TTL_MS,
        };
        self.pair_requests.insert(
            req.request_id.clone(),
            PendingPair { view: view.clone(), ed25519_pk: req.ed25519_pk, x25519_pk: req.x25519_pk },
        );
        self.bump_revision();
        self.emit(LanEvent::PairRequested(view));

        let resp_ts = now_ms();
        let my_addrs = self.advertised_addrs();
        let my_port = self.listen_port.unwrap_or(0);
        let ack_sig_bytes = pair_challenge_sig_bytes(&PairChallengeSig {
            request_id: &req.request_id,
            responder_peer_id: &self.identity.peer_id,
            ed25519_pk: self.identity.ed25519_pk_b64(),
            x25519_pk: self.identity.x25519_pk_b64(),
            initiator_peer_id: &req.from_peer_id,
            nonce_a: &req.nonce,
            nonce_b: &nonce_b,
            ts_ms: resp_ts,
        });
        let sig = self.identity.sign("duolo-lan/pair-challenge/v1", &ack_sig_bytes);

        Ok(PairChallengeResponseWire {
            v: WIRE_VERSION,
            request_id: req.request_id,
            responder_peer_id: self.identity.peer_id.clone(),
            display_name: self.config.display_name.clone(),
            bio: self.config.bio.clone(),
            ed25519_pk: self.identity.ed25519_pk_b64().to_string(),
            x25519_pk: self.identity.x25519_pk_b64().to_string(),
            addrs: my_addrs,
            port: my_port,
            nonce_b,
            ts_ms: resp_ts,
            sig,
        })
    }

    pub fn handle_pair_decision(&mut self, decision: PairDecisionWire) -> Result<(), (u16, &'static str, String)> {
        if !self.config.enabled {
            return Err((503, "disabled", "LAN service is disabled".into()));
        }
        if decision.v != WIRE_VERSION {
            return Err((400, "bad_version", "unsupported wire version".into()));
        }
        let now = now_ms();
        self.prune_expired(now);
        let Some(pending) = self.pair_requests.get(&decision.request_id).cloned() else {
            if let Some(completed) = self.completed_pair_decisions.get(&decision.request_id).cloned() {
                if completed.expires_at <= now {
                    self.completed_pair_decisions.remove(&decision.request_id);
                    return Err((410, "expired", "pair request expired".into()));
                }
                if completed.peer_id != decision.from_peer_id {
                    return Err((403, "signature_invalid", "peer mismatch".into()));
                }
                if self.is_revoked_peer(
                    Some(&completed.peer_id),
                    Some(&completed.ed25519_pk),
                    Some(&completed.x25519_pk),
                ) {
                    return Err((403, "revoked", "peer key is revoked".into()));
                }
                if completed.accepted != decision.accepted {
                    return Err((409, "conflict", "pair decision already completed".into()));
                }
                let sig_bytes = pair_decision_sig_bytes(
                    &decision.request_id,
                    &decision.from_peer_id,
                    decision.accepted,
                    &decision.addrs,
                    decision.port,
                    decision.ts_ms,
                );
                if verify_b64(&completed.ed25519_pk, "duolo-lan/pair-decision/v1", &sig_bytes, &decision.sig).is_err() {
                    return Err((403, "signature_invalid", "invalid decision signature".into()));
                }
                return Ok(());
            }
            return Err((404, "not_found", "pair request not found".into()));
        };
        if pending.view.expires_at <= now {
            self.pair_requests.remove(&decision.request_id);
            self.bump_revision();
            self.emit(LanEvent::StateChanged);
            return Err((410, "expired", "pair request expired".into()));
        }
        if pending.view.direction != PairRequestDirection::Outgoing {
            return Err((403, "forbidden", "pair decision is only valid for outgoing requests".into()));
        }
        if pending.view.peer_id != decision.from_peer_id {
            return Err((403, "signature_invalid", "peer mismatch".into()));
        }
        if self.is_revoked_peer(Some(&pending.view.peer_id), Some(&pending.ed25519_pk), Some(&pending.x25519_pk)) {
            return Err((403, "revoked", "peer key is revoked".into()));
        }
        let sig_bytes = pair_decision_sig_bytes(
            &decision.request_id,
            &decision.from_peer_id,
            decision.accepted,
            &decision.addrs,
            decision.port,
            decision.ts_ms,
        );
        if verify_b64(&pending.ed25519_pk, "duolo-lan/pair-decision/v1", &sig_bytes, &decision.sig).is_err() {
            return Err((403, "signature_invalid", "invalid decision signature".into()));
        }

        let completed = CompletedPairDecision {
            peer_id: pending.view.peer_id.clone(),
            ed25519_pk: pending.ed25519_pk.clone(),
            x25519_pk: pending.x25519_pk.clone(),
            accepted: decision.accepted,
            expires_at: now + PAIR_REQUEST_TTL_MS,
        };
        let mut next_completed = self.completed_pair_decisions.clone();
        if next_completed.len() >= MAX_COMPLETED_PAIR_DECISIONS {
            if let Some(oldest_key) = next_completed.iter().min_by_key(|(_, d)| d.expires_at).map(|(k, _)| k.clone()) {
                next_completed.remove(&oldest_key);
            }
        }
        next_completed.insert(decision.request_id.clone(), completed);

        if decision.accepted {
            let valid_addrs = filter_valid_socket_addrs(&decision.addrs);
            let addrs = if valid_addrs.is_empty() { pending.view.addrs.clone() } else { valid_addrs };
            let peer_id = pending.view.peer_id.clone();
            let existing_bots =
                self.peers.peers.iter().find(|p| p.peer_id == peer_id).map(|p| p.bots.clone()).unwrap_or_default();
            let peer = PeerRecord {
                peer_id: pending.view.peer_id,
                display_name: pending.view.display_name,
                bio: pending.view.bio,
                bots: existing_bots,
                ed25519_pk: pending.ed25519_pk,
                x25519_pk: pending.x25519_pk,
                addrs: addrs.clone(),
                manual_addrs: Vec::new(),
                learned_addrs: addrs,
                last_learned_route_ts_ms: 0,
                paired_at: now,
                last_seen: now,
                online: true,
                tx_seq: 0,
                rx_high_seq: 0,
                last_profile_sync_seq: 0,
            };
            let prev_decisions = self.peers.completed_pair_decisions.clone();
            sync_completed_decisions_into(&next_completed, &mut self.peers);
            if let Err(err) = self.upsert_paired_peer(peer) {
                self.peers.completed_pair_decisions = prev_decisions;
                return Err(err);
            }
            self.completed_pair_decisions = next_completed;
            self.pair_requests.remove(&decision.request_id);
            self.request_profile_sync(ProfileSyncRequest::Peers { peer_ids: vec![peer_id], force: true });
        } else {
            let mut next_peers = self.peers.clone();
            sync_completed_decisions_into(&next_completed, &mut next_peers);
            save_peers(&self.paths.peers_file(), &next_peers)
                .map_err(|e| (500, "io_error", format!("failed to persist pair decision: {e}")))?;
            self.peers = next_peers;
            self.completed_pair_decisions = next_completed;
            self.pair_requests.remove(&decision.request_id);
            self.bump_revision();
            self.emit(LanEvent::StateChanged);
        }
        Ok(())
    }

    pub fn upsert_paired_peer(&mut self, mut peer: PeerRecord) -> Result<(), (u16, &'static str, String)> {
        if self.is_revoked_peer(Some(&peer.peer_id), Some(&peer.ed25519_pk), Some(&peer.x25519_pk)) {
            return Err((403, "revoked", "peer key is revoked".into()));
        }
        let prev_peers = self.peers.clone();
        if let Some(existing) = self.peers.peers.iter_mut().find(|p| p.peer_id == peer.peer_id) {
            peer.tx_seq = existing.tx_seq.max(peer.tx_seq);
            peer.rx_high_seq = existing.rx_high_seq.max(peer.rx_high_seq);
            peer.last_profile_sync_seq = existing.last_profile_sync_seq.max(peer.last_profile_sync_seq);
            peer.last_learned_route_ts_ms = existing.last_learned_route_ts_ms.max(peer.last_learned_route_ts_ms);
            if existing.paired_at > 0 {
                peer.paired_at = existing.paired_at;
            }
            peer.manual_addrs = existing.manual_addrs.clone();
            if peer.learned_addrs.is_empty() {
                peer.learned_addrs =
                    if !peer.addrs.is_empty() { peer.addrs.clone() } else { existing.learned_addrs.clone() };
            }
            peer.refresh_effective_addrs();
            *existing = peer.clone();
        } else {
            if peer.learned_addrs.is_empty() && !peer.addrs.is_empty() {
                peer.learned_addrs = peer.addrs.clone();
            }
            peer.refresh_effective_addrs();
            self.peers.peers.push(peer.clone());
        }
        if let Err(e) = save_peers(&self.paths.peers_file(), &self.peers) {
            self.peers = prev_peers;
            return Err((500, "io_error", format!("failed to persist peers: {e}")));
        }
        self.discovered.remove(&peer.peer_id);
        self.online_peers.insert(peer.peer_id.clone());
        self.bump_revision();
        self.emit(LanEvent::PeerPaired(peer));
        Ok(())
    }

    pub fn has_inbound_exchange(&self, peer_id: &str, message_id: &str) -> bool {
        self.exchanges
            .exchanges
            .iter()
            .any(|e| e.direction == ExchangeDirection::Inbound && e.peer_id == peer_id && e.id == message_id)
    }

    pub fn is_inbound_duplicate(&self, peer_id: &str, message_id: &str) -> bool {
        self.has_inbound_exchange(peer_id, message_id)
    }

    pub fn verify_and_open_envelope(
        &self,
        env: &EncryptedEnvelope,
    ) -> Result<(PeerRecord, PlainPayload), (u16, &'static str, String)> {
        if !self.config.enabled {
            return Err((503, "disabled", "LAN service is disabled".into()));
        }
        if self.is_revoked_peer(Some(&env.from_peer_id), None, None) {
            return Err((403, "revoked", "peer is revoked".into()));
        }
        let Some(peer) = self.peers.peers.iter().find(|p| p.peer_id == env.from_peer_id).cloned() else {
            return Err((403, "unknown_peer", "sender is not a paired peer".into()));
        };
        if self.is_revoked_peer(Some(&peer.peer_id), Some(&peer.ed25519_pk), Some(&peer.x25519_pk)) {
            return Err((403, "revoked", "peer key is revoked".into()));
        }
        let now = now_ms();
        let max_age_ms = u64::try_from(self.options.envelope_max_age.as_millis()).unwrap_or(u64::MAX);
        if env.ts_ms > now.saturating_add(CLOCK_FUTURE_SKEW_MS) || now.saturating_sub(env.ts_ms) > max_age_ms {
            return Err((403, "stale_envelope", "envelope timestamp is outside allowed freshness window".into()));
        }
        let payload = self
            .identity
            .open_envelope(env, &peer.ed25519_pk, &peer.x25519_pk)
            .map_err(|e| (403, "signature_invalid", e.to_string()))?;
        if payload.text.len() > MAX_TEXT_BYTES {
            return Err((413, "bad_request", format!("message text exceeds {MAX_TEXT_BYTES} bytes")));
        }

        // Check replay floor AFTER signature verification unless already durably received (idempotent duplicate).
        if !self.is_inbound_duplicate(&env.from_peer_id, &env.message_id) {
            let floor = self.dedup.peer_floor(&peer.peer_id).max(peer.rx_high_seq.saturating_sub(REPLAY_WINDOW_SIZE));
            if env.counter == 0 || env.counter <= floor {
                return Err((403, "replay_rejected", "envelope counter is below replay protection floor".into()));
            }
        }
        Ok((peer, payload))
    }

    pub fn record_inbound_message(
        &mut self,
        env: &EncryptedEnvelope,
        payload: PlainPayload,
        downloaded_file: Option<(String, u64, String, String)>,
    ) -> Result<(&'static str, Option<LanExchange>), LanError> {
        let now = now_ms();
        let sender_addrs = filter_valid_socket_addrs(&payload.sender_addrs);

        if payload.kind == ExchangeKind::ProfileSync {
            if self.dedup.contains(&env.from_peer_id, &env.message_id) {
                return Ok(("duplicate", None));
            }
            let sanitized_bots = sanitize_exposed_bots(payload.bots);
            let next_name = payload
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_utf8(s, MAX_BOT_NAME_LEN));
            let next_bio = payload.bio.as_deref().map(|s| truncate_utf8(s.trim(), MAX_BOT_BIO_LEN));

            let was_online = self.online_peers.contains(&env.from_peer_id);
            let mut changed = !was_online;
            if let Some(peer) = self.peers.peers.iter_mut().find(|p| p.peer_id == env.from_peer_id) {
                peer.last_seen = now;
                peer.rx_high_seq = peer.rx_high_seq.max(env.counter);
                if env.counter > peer.last_profile_sync_seq {
                    peer.last_profile_sync_seq = env.counter;
                    if let Some(name) = next_name {
                        if peer.display_name != name {
                            peer.display_name = name;
                            changed = true;
                        }
                    }
                    if let Some(bio) = next_bio {
                        if peer.bio != bio {
                            peer.bio = bio;
                            changed = true;
                        }
                    }
                    if peer.bots != sanitized_bots {
                        peer.bots = sanitized_bots;
                        changed = true;
                    }
                }
                if !sender_addrs.is_empty() && env.ts_ms >= peer.last_learned_route_ts_ms {
                    peer.last_learned_route_ts_ms = env.ts_ms;
                    if peer.learned_addrs != sender_addrs {
                        let prev_effective = peer.addrs.clone();
                        peer.learned_addrs = sender_addrs;
                        peer.refresh_effective_addrs();
                        if peer.addrs != prev_effective {
                            changed = true;
                        }
                    }
                }
                self.online_peers.insert(peer.peer_id.clone());
                if let Err(err) = save_peers(&self.paths.peers_file(), &self.peers) {
                    eprintln!("lan: ancillary peers save failed after profile sync: {err:#}");
                    self.ancillary_peers_dirty = true;
                } else {
                    self.ancillary_peers_dirty = false;
                }
            }
            if self.dedup.insert_profile_sync(&env.from_peer_id, &env.message_id, env.counter, now) {
                if let Err(err) = save_dedup(&self.paths.dedup_file(), &self.dedup) {
                    eprintln!("lan: ancillary dedup save failed after profile sync: {err:#}");
                    self.ancillary_dedup_dirty = true;
                } else {
                    self.ancillary_dedup_dirty = false;
                }
            }
            if !was_online {
                self.synced_profile_gen.remove(&env.from_peer_id);
            }
            if self.synced_profile_gen.get(&env.from_peer_id) != Some(&self.local_profile_gen) {
                self.request_profile_sync(ProfileSyncRequest::Peers {
                    peer_ids: vec![env.from_peer_id.clone()],
                    force: false,
                });
            }
            if changed {
                self.bump_revision();
                self.emit(LanEvent::StateChanged);
            }
            return Ok(("delivered", None));
        }

        if self.has_inbound_exchange(&env.from_peer_id, &env.message_id) {
            if self.dedup.insert_with_counter(&env.from_peer_id, &env.message_id, env.counter, now) {
                let _ = save_dedup(&self.paths.dedup_file(), &self.dedup);
            }
            return Ok(("duplicate", None));
        }

        let (file_name, file_size, file_sha256, file_path) = match downloaded_file {
            Some((name, size, sha, path)) => (Some(name), Some(size), Some(sha), Some(path)),
            None => (None, None, None, None),
        };
        let target_bot_id = sanitize_optional_bot_field(payload.target_bot_id, MAX_BOT_ID_LEN);
        let target_bot_name = sanitize_optional_bot_field(payload.target_bot_name, MAX_BOT_NAME_LEN);
        let exchange = LanExchange {
            id: env.message_id.clone(),
            peer_id: env.from_peer_id.clone(),
            direction: ExchangeDirection::Inbound,
            kind: payload.kind,
            text: payload.text,
            project_id: payload.project_id,
            reply_to_id: payload.reply_to_id,
            target_bot_id,
            target_bot_name,
            created_at: now,
            status: DeliveryStatus::Received,
            error: None,
            error_code: None,
            file_name,
            file_size,
            file_sha256,
            file_path,
            triage_status: TriageStatus::None,
            draft_reply: None,
            redaction_warnings: Vec::new(),
            triage_error: None,
            triage_error_code: None,
            triage_fallback: None,
            triage_generation: 0,
        };

        // Persist durable exchange BEFORE persisting ancillary peers/dedup receipts.
        let mut next_exchanges = self.exchanges.clone();
        next_exchanges.exchanges.push(exchange.clone());
        save_exchanges(&self.paths.exchanges_file(), &next_exchanges)?;
        self.exchanges = next_exchanges;

        let was_online = self.online_peers.contains(&env.from_peer_id);
        if let Some(peer) = self.peers.peers.iter_mut().find(|p| p.peer_id == env.from_peer_id) {
            peer.last_seen = now;
            peer.rx_high_seq = peer.rx_high_seq.max(env.counter);
            if !sender_addrs.is_empty() && env.ts_ms >= peer.last_learned_route_ts_ms {
                peer.last_learned_route_ts_ms = env.ts_ms;
                if peer.learned_addrs != sender_addrs {
                    peer.learned_addrs = sender_addrs;
                    peer.refresh_effective_addrs();
                }
            }
            self.online_peers.insert(peer.peer_id.clone());
            if let Err(err) = save_peers(&self.paths.peers_file(), &self.peers) {
                eprintln!("lan: ancillary peers save failed after inbound commit: {err:#}");
                self.ancillary_peers_dirty = true;
            } else {
                self.ancillary_peers_dirty = false;
            }
        }
        if !was_online {
            self.synced_profile_gen.remove(&env.from_peer_id);
            self.request_profile_sync(ProfileSyncRequest::Peers {
                peer_ids: vec![env.from_peer_id.clone()],
                force: false,
            });
        }

        if self.dedup.insert_with_counter(&env.from_peer_id, &env.message_id, env.counter, now) {
            if let Err(err) = save_dedup(&self.paths.dedup_file(), &self.dedup) {
                eprintln!("lan: ancillary dedup save failed after inbound commit: {err:#}");
                self.ancillary_dedup_dirty = true;
            } else {
                self.ancillary_dedup_dirty = false;
            }
        }
        self.bump_revision();
        self.emit(LanEvent::ExchangeAdded(exchange.clone()));
        Ok(("delivered", Some(exchange)))
    }

    pub fn unpair_peer(&mut self, peer_id: &str) -> Result<LanSnapshot, LanError> {
        let Some(idx) = self.peers.peers.iter().position(|p| p.peer_id == peer_id) else {
            return Err(LanError::PeerNotFound(peer_id.to_string()));
        };
        let mut next_peers = self.peers.clone();
        let removed = next_peers.peers.remove(idx);
        let now = now_ms();
        let mut next_revoked = self.revoked.clone();
        next_revoked.add(&removed, now);

        let mut cancelled_ids = HashSet::new();
        let mut next_outbox = self.outbox.clone();
        next_outbox.items.retain(|item| {
            if item.peer_id == peer_id {
                cancelled_ids.insert(item.id.clone());
                false
            } else {
                true
            }
        });
        let mut next_exchanges = self.exchanges.clone();
        let latest_replies = latest_reply_indices(&next_exchanges.exchanges);
        let mut ask_ids_to_restore = Vec::new();
        for (ex_idx, ex) in next_exchanges.exchanges.iter_mut().enumerate() {
            if cancelled_ids.contains(&ex.id) && matches!(ex.status, DeliveryStatus::Queued | DeliveryStatus::Sending) {
                ex.status = DeliveryStatus::Failed;
                ex.error = Some("peer unpaired".into());
                ex.error_code = Some("peer_unpaired".into());
                if ex.kind == ExchangeKind::Reply {
                    if let Some(ask_id) = &ex.reply_to_id {
                        if latest_replies.get(ask_id).is_some_and(|&(_, latest_idx)| latest_idx == ex_idx) {
                            ask_ids_to_restore.push(ask_id.clone());
                        }
                    }
                }
            }
        }
        for ex in &mut next_exchanges.exchanges {
            if ex.peer_id == peer_id
                && ex.direction == ExchangeDirection::Inbound
                && !matches!(ex.triage_status, TriageStatus::Sent | TriageStatus::Dismissed)
            {
                ex.triage_generation = ex.triage_generation.saturating_add(1);
                ex.triage_status = TriageStatus::Dismissed;
                ex.triage_error = None;
                ex.triage_error_code = None;
                ex.triage_fallback = None;
            }
        }
        for ask_id in ask_ids_to_restore {
            restore_failed_reply_ask(&mut next_exchanges.exchanges, &ask_id, "peer_unpaired", "peer unpaired");
        }

        // Persist revoked.json as the commit point, then immediately sync all live in-memory
        // state and clean up peers/outbox/exchanges, marking failed ancillary saves dirty.
        save_revoked(&self.paths.revoked_file(), &next_revoked)?;
        self.revoked = next_revoked;
        self.peers = next_peers;
        self.online_peers.remove(peer_id);
        self.peer_beacon_ts.remove(peer_id);
        self.synced_profile_gen.remove(peer_id);
        self.discovered.remove(peer_id);
        self.pair_requests.retain(|_, req| req.view.peer_id != peer_id);
        self.outbox = next_outbox;
        self.exchanges = next_exchanges;

        let mut first_err = None;
        if let Err(err) = save_peers(&self.paths.peers_file(), &self.peers) {
            self.ancillary_peers_dirty = true;
            first_err.get_or_insert(err);
        } else {
            self.ancillary_peers_dirty = false;
        }
        if let Err(err) = save_outbox(&self.paths.outbox_file(), &self.outbox) {
            self.ancillary_outbox_dirty = true;
            first_err.get_or_insert(err);
        } else {
            self.ancillary_outbox_dirty = false;
        }
        if let Err(err) = save_exchanges(&self.paths.exchanges_file(), &self.exchanges) {
            self.ancillary_exchanges_dirty = true;
            first_err.get_or_insert(err);
        } else {
            self.ancillary_exchanges_dirty = false;
        }

        self.bump_revision();
        self.emit(LanEvent::PeerUnpaired { peer_id: peer_id.to_string() });
        if let Some(err) = first_err {
            return Err(err.into());
        }
        Ok(self.snapshot())
    }

    pub fn next_tx_seq(&mut self, peer_id: &str) -> Result<(PeerRecord, u64), LanError> {
        if self.is_revoked_peer(Some(peer_id), None, None) {
            return Err(LanError::PeerRevoked(peer_id.to_string()));
        }
        let Some(peer) = self.peers.peers.iter_mut().find(|p| p.peer_id == peer_id) else {
            return Err(LanError::PeerNotFound(peer_id.to_string()));
        };
        if self.revoked.is_revoked(Some(&peer.peer_id), Some(&peer.ed25519_pk), Some(&peer.x25519_pk)) {
            return Err(LanError::PeerRevoked(peer_id.to_string()));
        }
        peer.tx_seq += 1;
        let seq = peer.tx_seq;
        let cloned = peer.clone();
        save_peers(&self.paths.peers_file(), &self.peers)?;
        Ok((cloned, seq))
    }

    pub fn enqueue_outbox(&mut self, item: OutboxItem, exchange: LanExchange) -> Result<LanMutationResult, LanError> {
        let mut next_outbox = self.outbox.clone();
        next_outbox.items.push(item);
        let mut next_exchanges = self.exchanges.clone();
        next_exchanges.exchanges.push(exchange.clone());
        save_outbox(&self.paths.outbox_file(), &next_outbox)?;
        if let Err(err) = save_exchanges(&self.paths.exchanges_file(), &next_exchanges) {
            let _ = save_outbox(&self.paths.outbox_file(), &self.outbox);
            return Err(err.into());
        }
        self.outbox = next_outbox;
        self.exchanges = next_exchanges;
        self.bump_revision();
        self.emit(LanEvent::ExchangeAdded(exchange.clone()));
        Ok(LanMutationResult {
            instance_id: self.instance_id.clone(),
            revision: self.revision,
            exchange,
            related_exchange: None,
        })
    }

    pub fn is_peer_paired(&self, peer_id: &str) -> bool {
        self.peers.peers.iter().any(|p| p.peer_id == peer_id) && !self.is_revoked_peer(Some(peer_id), None, None)
    }

    pub fn begin_triage(&mut self, exchange_id: &str) -> Result<(LanExchange, u64), LanError> {
        self.begin_triage_inner(exchange_id, false)
    }

    pub fn begin_auto_triage(&mut self, exchange_id: &str) -> Result<(LanExchange, u64), LanError> {
        self.begin_triage_inner(exchange_id, true)
    }

    fn begin_triage_inner(&mut self, exchange_id: &str, require_none: bool) -> Result<(LanExchange, u64), LanError> {
        let Some(ex) = self.exchanges.exchanges.iter().find(|e| e.id == exchange_id) else {
            return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
        };
        if matches!(ex.triage_status, TriageStatus::Sent | TriageStatus::Dismissed) {
            return Err(LanError::ExchangeResolved(exchange_id.to_string()));
        }
        if require_none && ex.triage_status != TriageStatus::None {
            return Err(LanError::ExchangeStaleGeneration(exchange_id.to_string()));
        }
        let mut next_exchanges = self.exchanges.clone();
        let ex_next = next_exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id).unwrap();
        ex_next.triage_generation = ex_next.triage_generation.saturating_add(1);
        ex_next.triage_status = TriageStatus::Running;
        ex_next.triage_error = None;
        ex_next.triage_error_code = None;
        ex_next.triage_fallback = None;
        let gen = ex_next.triage_generation;
        let updated = ex_next.clone();
        save_exchanges(&self.paths.exchanges_file(), &next_exchanges)?;
        self.exchanges = next_exchanges;
        self.bump_revision();
        self.emit(LanEvent::ExchangeUpdated(updated.clone()));
        Ok((updated, gen))
    }

    pub fn set_triage_fallback(
        &mut self,
        exchange_id: &str,
        fallback: TriageFallbackReason,
    ) -> Result<Option<LanExchange>, LanError> {
        let Some(ex) = self.exchanges.exchanges.iter().find(|e| e.id == exchange_id) else {
            return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
        };
        if ex.triage_status != TriageStatus::None || ex.triage_generation != 0 {
            return Ok(None);
        }
        let mut next_exchanges = self.exchanges.clone();
        let ex_next = next_exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id).unwrap();
        ex_next.triage_fallback = Some(fallback);
        let updated = ex_next.clone();
        save_exchanges(&self.paths.exchanges_file(), &next_exchanges)?;
        self.exchanges = next_exchanges;
        self.bump_revision();
        self.emit(LanEvent::ExchangeUpdated(updated.clone()));
        Ok(Some(updated))
    }

    pub fn finish_auto_triage(
        &mut self,
        exchange_id: &str,
        generation: u64,
        draft_reply: String,
        redaction_warnings: Vec<String>,
    ) -> Result<Option<LanExchange>, LanError> {
        let Some(ex) = self.exchanges.exchanges.iter().find(|e| e.id == exchange_id) else {
            return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
        };
        if ex.triage_generation != generation
            || ex.triage_status != TriageStatus::Running
            || !self.is_peer_paired(&ex.peer_id)
        {
            return Ok(None);
        }
        let mut next_exchanges = self.exchanges.clone();
        let ex_next = next_exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id).unwrap();
        ex_next.triage_status = TriageStatus::Ready;
        ex_next.draft_reply = Some(draft_reply);
        ex_next.redaction_warnings = redaction_warnings;
        ex_next.triage_error = None;
        ex_next.triage_error_code = None;
        ex_next.triage_fallback = None;
        let updated = ex_next.clone();
        save_exchanges(&self.paths.exchanges_file(), &next_exchanges)?;
        self.exchanges = next_exchanges;
        self.bump_revision();
        self.emit(LanEvent::ExchangeUpdated(updated.clone()));
        Ok(Some(updated))
    }

    pub fn fail_auto_triage(
        &mut self,
        exchange_id: &str,
        generation: u64,
        error_code: String,
        error_detail: String,
    ) -> Result<Option<LanExchange>, LanError> {
        let Some(ex) = self.exchanges.exchanges.iter().find(|e| e.id == exchange_id) else {
            return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
        };
        if ex.triage_generation != generation
            || ex.triage_status != TriageStatus::Running
            || !self.is_peer_paired(&ex.peer_id)
        {
            return Ok(None);
        }
        let mut next_exchanges = self.exchanges.clone();
        let ex_next = next_exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id).unwrap();
        ex_next.triage_status = TriageStatus::None;
        ex_next.triage_fallback = Some(TriageFallbackReason::Failed);
        ex_next.triage_error_code = Some(error_code);
        ex_next.triage_error = Some(error_detail);
        let updated = ex_next.clone();
        save_exchanges(&self.paths.exchanges_file(), &next_exchanges)?;
        self.exchanges = next_exchanges;
        self.bump_revision();
        self.emit(LanEvent::ExchangeUpdated(updated.clone()));
        Ok(Some(updated))
    }

    pub fn finish_triage(
        &mut self,
        exchange_id: &str,
        generation: u64,
        status: TriageStatus,
        draft_reply: Option<String>,
        redaction_warnings: Vec<String>,
        triage_error: Option<String>,
    ) -> Result<Option<LanExchange>, LanError> {
        let Some(ex) = self.exchanges.exchanges.iter().find(|e| e.id == exchange_id) else {
            return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
        };
        if ex.triage_generation != generation
            || matches!(ex.triage_status, TriageStatus::Sent | TriageStatus::Dismissed)
        {
            return Ok(None);
        }
        let mut next_exchanges = self.exchanges.clone();
        let ex_next = next_exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id).unwrap();
        ex_next.triage_status = status;
        ex_next.draft_reply = draft_reply;
        ex_next.redaction_warnings = redaction_warnings;
        ex_next.triage_error_code = canonical_triage_error_code(status, triage_error.as_deref());
        ex_next.triage_error = triage_error;
        ex_next.triage_fallback = None;
        let updated = ex_next.clone();
        save_exchanges(&self.paths.exchanges_file(), &next_exchanges)?;
        self.exchanges = next_exchanges;
        self.bump_revision();
        self.emit(LanEvent::ExchangeUpdated(updated.clone()));
        Ok(Some(updated))
    }

    pub fn set_exchange_triage(
        &mut self,
        exchange_id: &str,
        status: TriageStatus,
        draft_reply: Option<String>,
        redaction_warnings: Vec<String>,
        triage_error: Option<String>,
    ) -> Result<LanExchange, LanError> {
        let Some(ex) = self.exchanges.exchanges.iter().find(|e| e.id == exchange_id) else {
            return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
        };
        if matches!(ex.triage_status, TriageStatus::Sent | TriageStatus::Dismissed) {
            return Err(LanError::ExchangeResolved(exchange_id.to_string()));
        }
        let mut next_exchanges = self.exchanges.clone();
        let ex_next = next_exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id).unwrap();
        ex_next.triage_generation = ex_next.triage_generation.saturating_add(1);
        ex_next.triage_status = status;
        ex_next.draft_reply = draft_reply;
        ex_next.redaction_warnings = redaction_warnings;
        ex_next.triage_error_code = canonical_triage_error_code(status, triage_error.as_deref());
        ex_next.triage_error = triage_error;
        ex_next.triage_fallback = None;
        let updated = ex_next.clone();
        save_exchanges(&self.paths.exchanges_file(), &next_exchanges)?;
        self.exchanges = next_exchanges;
        self.bump_revision();
        self.emit(LanEvent::ExchangeUpdated(updated.clone()));
        Ok(updated)
    }

    pub fn send_draft_reply_tx(
        &mut self,
        exchange_id: &str,
        text: String,
        expected_generation: Option<u64>,
    ) -> Result<LanMutationResult, LanError> {
        if !self.config.enabled {
            return Err(LanError::Disabled);
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err(LanError::TextTooLarge { size: text.len() as u64, max: MAX_TEXT_BYTES as u64 });
        }
        let (peer_id, target_bot_id, target_bot_name) = {
            let Some(ask) = self.exchanges.exchanges.iter().find(|e| e.id == exchange_id) else {
                return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
            };
            if matches!(ask.triage_status, TriageStatus::Sent | TriageStatus::Dismissed) {
                return Err(LanError::ExchangeResolved(exchange_id.to_string()));
            }
            if let Some(expected_gen) = expected_generation {
                if ask.triage_generation != expected_gen {
                    return Err(LanError::ExchangeStaleGeneration(exchange_id.to_string()));
                }
            }
            (ask.peer_id.clone(), ask.target_bot_id.clone(), ask.target_bot_name.clone())
        };
        if self.is_revoked_peer(Some(&peer_id), None, None) {
            return Err(LanError::PeerRevoked(peer_id));
        }
        let Some(peer_idx) = self.peers.peers.iter().position(|p| p.peer_id == peer_id) else {
            return Err(LanError::PeerNotFound(peer_id));
        };
        let peer_snapshot = &self.peers.peers[peer_idx];
        if self.revoked.is_revoked(
            Some(&peer_snapshot.peer_id),
            Some(&peer_snapshot.ed25519_pk),
            Some(&peer_snapshot.x25519_pk),
        ) {
            return Err(LanError::PeerRevoked(peer_id));
        }

        let seq = peer_snapshot.tx_seq + 1;
        let message_id = Uuid::new_v4().to_string();
        let now = now_ms();
        let payload = PlainPayload {
            v: WIRE_VERSION,
            kind: ExchangeKind::Reply,
            text: text.clone(),
            project_id: None,
            reply_to_id: Some(exchange_id.to_string()),
            target_bot_id: target_bot_id.clone(),
            target_bot_name: target_bot_name.clone(),
            display_name: None,
            bio: None,
            bots: Vec::new(),
            file: None,
            sender_addrs: self.advertised_addrs(),
            sender_port: self.listen_port.unwrap_or(0),
        };
        let envelope = self.identity.seal_envelope(
            &message_id,
            &peer_snapshot.peer_id,
            &peer_snapshot.x25519_pk,
            seq,
            now,
            &payload,
        )?;
        let max_attempts = self.options.outbox_max_attempts.max(1);
        let item = OutboxItem {
            id: message_id.clone(),
            peer_id: peer_snapshot.peer_id.clone(),
            kind: ExchangeKind::Reply,
            text: text.clone(),
            project_id: None,
            reply_to_id: Some(exchange_id.to_string()),
            target_bot_id: target_bot_id.clone(),
            target_bot_name: target_bot_name.clone(),
            file_path: None,
            status: DeliveryStatus::Queued,
            attempts: 0,
            max_attempts,
            next_retry_ms: now,
            created_at: now,
            updated_at: now,
            last_error: None,
            last_error_code: None,
            envelope: Some(envelope),
            file_meta: None,
        };
        let outbound = LanExchange {
            id: message_id,
            peer_id: peer_snapshot.peer_id.clone(),
            direction: ExchangeDirection::Outbound,
            kind: ExchangeKind::Reply,
            text: text.clone(),
            project_id: None,
            reply_to_id: Some(exchange_id.to_string()),
            target_bot_id,
            target_bot_name,
            created_at: now,
            status: DeliveryStatus::Queued,
            error: None,
            error_code: None,
            file_name: None,
            file_size: None,
            file_sha256: None,
            file_path: None,
            triage_status: TriageStatus::None,
            draft_reply: None,
            redaction_warnings: Vec::new(),
            triage_error: None,
            triage_error_code: None,
            triage_fallback: None,
            triage_generation: 0,
        };

        let mut next_peers = self.peers.clone();
        next_peers.peers[peer_idx].tx_seq = seq;

        let mut next_outbox = self.outbox.clone();
        next_outbox.items.push(item);

        let mut next_exchanges = self.exchanges.clone();
        let inbound = {
            let ask = next_exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id).unwrap();
            ask.triage_generation = ask.triage_generation.saturating_add(1);
            ask.triage_status = TriageStatus::Sent;
            ask.draft_reply = Some(text);
            ask.redaction_warnings.clear();
            ask.triage_error = None;
            ask.triage_error_code = None;
            ask.triage_fallback = None;
            ask.clone()
        };
        next_exchanges.exchanges.push(outbound.clone());

        save_peers(&self.paths.peers_file(), &next_peers)?;
        if let Err(err) = save_outbox(&self.paths.outbox_file(), &next_outbox) {
            let _ = save_peers(&self.paths.peers_file(), &self.peers);
            return Err(err.into());
        }
        // Outbox persistence is the commit point: once queued on disk, reconcile forward if
        // exchanges.json fails instead of rolling back or hiding a live reply.
        self.peers = next_peers;
        self.outbox = next_outbox;
        self.exchanges = next_exchanges;
        if let Err(err) = save_exchanges(&self.paths.exchanges_file(), &self.exchanges) {
            eprintln!("lan: ancillary exchanges save failed after draft reply commit: {err:#}");
            self.ancillary_exchanges_dirty = true;
        } else {
            self.ancillary_exchanges_dirty = false;
        }
        self.bump_revision();
        self.emit(LanEvent::ExchangeUpdated(inbound.clone()));
        self.emit(LanEvent::ExchangeAdded(outbound.clone()));
        Ok(LanMutationResult {
            instance_id: self.instance_id.clone(),
            revision: self.revision,
            exchange: outbound,
            related_exchange: Some(inbound),
        })
    }

    pub fn dismiss_exchange(
        &mut self,
        exchange_id: &str,
        expected_generation: Option<u64>,
    ) -> Result<LanMutationResult, LanError> {
        let Some(current) = self.exchanges.exchanges.iter().find(|e| e.id == exchange_id) else {
            return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
        };
        if matches!(current.triage_status, TriageStatus::Sent | TriageStatus::Dismissed) {
            return Err(LanError::ExchangeResolved(exchange_id.to_string()));
        }
        if let Some(expected_gen) = expected_generation {
            if current.triage_generation != expected_gen {
                return Err(LanError::ExchangeStaleGeneration(exchange_id.to_string()));
            }
        }
        let mut next_exchanges = self.exchanges.clone();
        let ex = next_exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id).unwrap();
        ex.triage_generation = ex.triage_generation.saturating_add(1);
        ex.triage_status = TriageStatus::Dismissed;
        ex.triage_error = None;
        ex.triage_error_code = None;
        ex.triage_fallback = None;
        let updated = ex.clone();
        save_exchanges(&self.paths.exchanges_file(), &next_exchanges)?;
        self.exchanges = next_exchanges;
        self.bump_revision();
        self.emit(LanEvent::ExchangeUpdated(updated.clone()));
        Ok(LanMutationResult {
            instance_id: self.instance_id.clone(),
            revision: self.revision,
            exchange: updated,
            related_exchange: None,
        })
    }
}

static READONLY_INSTANCE_ID: OnceLock<String> = OnceLock::new();

fn readonly_instance_id() -> String {
    READONLY_INSTANCE_ID.get_or_init(|| Uuid::new_v4().to_string()).clone()
}

/// Updates `display_name`, `bio`, `allowed_projects`, and optionally `bots` directly in `lan.json`
/// ONLY when `lan.json` has `enabled == false` and no active [`LanService`] holds `lan.lock`.
///
/// Returns `Err(LanError::AlreadyRunning)` if `lan.lock` is held or `enabled == true`.
/// Does not create `identity.json`, start `LanService`, or probe interfaces/UDP sockets.
pub fn update_disabled_config(
    lan_dir: &Path,
    display_name: String,
    bio: String,
    allowed_projects: Vec<String>,
    bots: Option<Vec<LocalBotCard>>,
) -> Result<LanSnapshot, LanError> {
    let _owner_lock =
        try_acquire_lan_lock(lan_dir)?.ok_or_else(|| LanError::AlreadyRunning(lan_dir.display().to_string()))?;
    let paths = LanPaths::new(lan_dir);
    let mut config: LanConfig =
        if paths.config_file().exists() { load_config(&paths.config_file())? } else { LanConfig::default() };
    if config.enabled {
        return Err(LanError::AlreadyRunning(lan_dir.display().to_string()));
    }
    if let Some(cards) = bots {
        config.bots = validate_and_normalize_bot_cards(cards)?;
    }
    let name = display_name.trim();
    if !name.is_empty() {
        config.display_name = name.to_string();
    }
    config.bio = bio.trim().to_string();
    config.allowed_projects = allowed_projects;
    save_config(&paths.config_file(), &config)?;
    read_readonly_snapshot(lan_dir)
}

/// Loads a strictly read-only [`LanSnapshot`] from disk without creating files,
/// writing `identity.json`, spawning threads, binding sockets, or probing network interfaces.
pub fn read_readonly_snapshot(lan_dir: &Path) -> Result<LanSnapshot, LanError> {
    let paths = LanPaths::new(lan_dir);
    let peer_id = if paths.identity_file().exists() {
        let raw: IdentityFile = load_json(&paths.identity_file())?;
        if !raw.ed25519_pkcs8.is_empty() && !raw.x25519_sk.is_empty() {
            LanIdentity::from_file(raw)?.peer_id
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let config: LanConfig =
        if paths.config_file().exists() { load_config(&paths.config_file())? } else { LanConfig::default() };
    let mut peers = if paths.peers_file().exists() { load_peers(&paths.peers_file())? } else { PeersFile::default() };
    let revoked =
        if paths.revoked_file().exists() { load_revoked(&paths.revoked_file())? } else { RevokedFile::default() };
    let mut exchanges = if paths.exchanges_file().exists() {
        load_exchanges(&paths.exchanges_file())?
    } else {
        ExchangesFile::default()
    };
    let mut outbox =
        if paths.outbox_file().exists() { load_outbox(&paths.outbox_file())? } else { OutboxFile::default() };

    let _ = reconcile_revoked_state(&revoked, &mut peers, &mut outbox, &mut exchanges);
    let _ = reconcile_exchanges_and_outbox(&mut exchanges, &mut outbox);

    let mut outbox_summary = OutboxStatusSummary::default();
    for item in &outbox.items {
        match item.status {
            DeliveryStatus::Queued => outbox_summary.queued += 1,
            DeliveryStatus::Sending => outbox_summary.sending += 1,
            DeliveryStatus::Failed => outbox_summary.failed += 1,
            DeliveryStatus::Delivered | DeliveryStatus::Received => {}
        }
    }

    Ok(LanSnapshot {
        instance_id: readonly_instance_id(),
        revision: 0,
        enabled: config.enabled,
        online: false,
        card: BotCard {
            peer_id,
            display_name: config.display_name,
            bio: config.bio,
            online: false,
            port: if config.enabled { config.listen_port } else { None },
            candidate_ips: Vec::new(),
        },
        allowed_projects: config.allowed_projects,
        bots: config.bots,
        peers: peers.peers,
        discovered: Vec::new(),
        pair_requests: Vec::new(),
        active_invite: None,
        exchanges: exchanges.exchanges,
        outbox: outbox_summary,
    })
}

fn sync_completed_decisions_into(map: &HashMap<String, CompletedPairDecision>, target: &mut PeersFile) {
    target.completed_pair_decisions = map
        .iter()
        .map(|(request_id, d)| CompletedPairDecisionRecord {
            request_id: request_id.clone(),
            peer_id: d.peer_id.clone(),
            ed25519_pk: d.ed25519_pk.clone(),
            x25519_pk: d.x25519_pk.clone(),
            accepted: d.accepted,
            expires_at: d.expires_at,
        })
        .collect();
    target
        .completed_pair_decisions
        .sort_by(|a, b| a.expires_at.cmp(&b.expires_at).then(a.request_id.cmp(&b.request_id)));
}

fn canonical_triage_error_code(status: TriageStatus, triage_error: Option<&str>) -> Option<String> {
    if status != TriageStatus::Failed {
        return None;
    }
    let raw = triage_error?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw == "triage_interrupted" {
        Some("triage_interrupted".to_string())
    } else {
        Some("triage_failed".to_string())
    }
}

fn latest_reply_indices(exchanges: &[LanExchange]) -> HashMap<String, (u64, usize)> {
    let mut latest: HashMap<String, (u64, usize)> = HashMap::new();
    for (idx, ex) in exchanges.iter().enumerate() {
        if ex.direction == ExchangeDirection::Outbound && ex.kind == ExchangeKind::Reply {
            if let Some(ask_id) = &ex.reply_to_id {
                let replace =
                    latest.get(ask_id).is_none_or(|(prev_ts, prev_idx)| (ex.created_at, idx) >= (*prev_ts, *prev_idx));
                if replace {
                    latest.insert(ask_id.clone(), (ex.created_at, idx));
                }
            }
        }
    }
    latest
}

pub(crate) fn restore_failed_reply_ask(
    exchanges: &mut [LanExchange],
    ask_id: &str,
    error_code: &str,
    reason: &str,
) -> Option<LanExchange> {
    let ask = exchanges.iter_mut().find(|e| {
        e.id == ask_id && e.direction == ExchangeDirection::Inbound && e.triage_status == TriageStatus::Sent
    })?;
    ask.triage_status = TriageStatus::Failed;
    ask.triage_error = Some(format!("reply_delivery_failed: {reason}"));
    ask.triage_error_code = Some(error_code.to_string());
    ask.triage_fallback = None;
    let home = duolo_core::process::home_dir();
    let home_opt = (!home.as_os_str().is_empty()).then_some(home);
    ask.redaction_warnings = ask
        .draft_reply
        .as_deref()
        .map(|draft| duolo_core::redact::lan_warnings(draft, home_opt.as_deref()))
        .unwrap_or_default();
    Some(ask.clone())
}

fn reconcile_revoked_state(
    revoked: &RevokedFile,
    peers: &mut PeersFile,
    outbox: &mut OutboxFile,
    exchanges: &mut ExchangesFile,
) -> (bool, bool, bool) {
    let mut peers_dirty = false;
    let mut outbox_dirty = false;
    let mut exchanges_dirty = false;

    let mut revoked_peer_ids: HashSet<String> =
        revoked.revoked.iter().filter(|r| !r.peer_id.is_empty()).map(|r| r.peer_id.clone()).collect();
    let before_peers = peers.peers.len();
    peers.peers.retain(|p| {
        if revoked.is_revoked(Some(&p.peer_id), Some(&p.ed25519_pk), Some(&p.x25519_pk)) {
            revoked_peer_ids.insert(p.peer_id.clone());
            false
        } else {
            true
        }
    });
    if peers.peers.len() != before_peers {
        peers_dirty = true;
    }

    if !revoked.revoked.is_empty() {
        let mut cancelled_ids = HashSet::new();
        let before_outbox = outbox.items.len();
        outbox.items.retain(|item| {
            if revoked_peer_ids.contains(&item.peer_id) || revoked.is_revoked(Some(&item.peer_id), None, None) {
                cancelled_ids.insert(item.id.clone());
                false
            } else {
                true
            }
        });
        if outbox.items.len() != before_outbox {
            outbox_dirty = true;
        }
        for ex in &mut exchanges.exchanges {
            let is_revoked_outbound = ex.direction == ExchangeDirection::Outbound
                && (revoked_peer_ids.contains(&ex.peer_id) || revoked.is_revoked(Some(&ex.peer_id), None, None));
            if (cancelled_ids.contains(&ex.id)
                && ex.status != DeliveryStatus::Delivered
                && ex.status != DeliveryStatus::Failed)
                || (is_revoked_outbound && matches!(ex.status, DeliveryStatus::Queued | DeliveryStatus::Sending))
            {
                ex.status = DeliveryStatus::Failed;
                ex.error = Some("peer unpaired".into());
                ex.error_code = Some("peer_unpaired".into());
                exchanges_dirty = true;
            }
        }
    }

    (peers_dirty, outbox_dirty, exchanges_dirty)
}

fn reconcile_exchanges_and_outbox(exchanges: &mut ExchangesFile, outbox: &mut OutboxFile) -> (bool, bool) {
    let mut ex_dirty = false;
    let mut out_dirty = false;

    // 1. Remove outbox items whose exchange is already durably Delivered.
    let delivered_ids: HashSet<String> = exchanges
        .exchanges
        .iter()
        .filter(|e| e.direction == ExchangeDirection::Outbound && e.status == DeliveryStatus::Delivered)
        .map(|e| e.id.clone())
        .collect();
    let before_out = outbox.items.len();
    outbox.items.retain(|i| !delivered_ids.contains(&i.id));
    if outbox.items.len() != before_out {
        out_dirty = true;
    }

    // 2. Sync outbox items -> exchanges (recover missing exchange records or stale statuses).
    let mut outbox_ids = HashSet::new();
    for item in &outbox.items {
        outbox_ids.insert(item.id.clone());
        if let Some(ex) = exchanges.exchanges.iter_mut().find(|e| e.id == item.id) {
            if ex.status != item.status || ex.error != item.last_error || ex.error_code != item.last_error_code {
                ex.status = item.status;
                ex.error = item.last_error.clone();
                ex.error_code = item.last_error_code.clone();
                ex_dirty = true;
            }
        } else {
            let (file_name, file_size, file_sha256) = match &item.file_meta {
                Some(meta) => (Some(meta.file_name.clone()), Some(meta.size), Some(meta.sha256.clone())),
                None => (None, None, None),
            };
            exchanges.exchanges.push(LanExchange {
                id: item.id.clone(),
                peer_id: item.peer_id.clone(),
                direction: ExchangeDirection::Outbound,
                kind: item.kind,
                text: item.text.clone(),
                project_id: item.project_id.clone(),
                reply_to_id: item.reply_to_id.clone(),
                target_bot_id: item.target_bot_id.clone(),
                target_bot_name: item.target_bot_name.clone(),
                created_at: item.created_at,
                status: item.status,
                error: item.last_error.clone(),
                error_code: item.last_error_code.clone(),
                file_name,
                file_size,
                file_sha256,
                file_path: item.file_path.clone(),
                triage_status: TriageStatus::None,
                draft_reply: None,
                redaction_warnings: Vec::new(),
                triage_error: None,
                triage_error_code: None,
                triage_fallback: None,
                triage_generation: 0,
            });
            ex_dirty = true;
        }
    }

    // 3. Reconcile outbound exchanges missing from outbox and running triages.
    for ex in &mut exchanges.exchanges {
        if ex.direction == ExchangeDirection::Outbound
            && matches!(ex.status, DeliveryStatus::Queued | DeliveryStatus::Sending)
            && !outbox_ids.contains(&ex.id)
        {
            ex.status = DeliveryStatus::Failed;
            ex.error = Some("interrupted before queue persistence".into());
            ex.error_code = Some("interrupted_before_queue".into());
            ex_dirty = true;
        }
        if ex.direction == ExchangeDirection::Inbound && ex.triage_status == TriageStatus::Running {
            ex.triage_status = TriageStatus::Failed;
            ex.triage_error = Some("triage_interrupted".into());
            ex.triage_error_code = Some("triage_interrupted".into());
            ex_dirty = true;
        }
    }

    // 4. Reconcile inbound asks against their latest outbound reply only (P1-7 / P1-9).
    let latest_replies: Vec<(String, DeliveryStatus, String, String, String)> =
        latest_reply_indices(&exchanges.exchanges)
            .into_iter()
            .map(|(ask_id, (_, idx))| {
                let ex = &exchanges.exchanges[idx];
                (
                    ask_id,
                    ex.status,
                    ex.error_code.clone().unwrap_or_else(|| "transport_error".into()),
                    ex.error.clone().unwrap_or_else(|| "delivery failed".into()),
                    ex.text.clone(),
                )
            })
            .collect();

    for (ask_id, status, error_code, reason, reply_text) in latest_replies {
        match status {
            DeliveryStatus::Failed => {
                if restore_failed_reply_ask(&mut exchanges.exchanges, &ask_id, &error_code, &reason).is_some() {
                    ex_dirty = true;
                }
            }
            DeliveryStatus::Queued | DeliveryStatus::Sending | DeliveryStatus::Delivered => {
                if let Some(ask) = exchanges.exchanges.iter_mut().find(|e| {
                    e.id == ask_id
                        && e.direction == ExchangeDirection::Inbound
                        && !matches!(e.triage_status, TriageStatus::Sent | TriageStatus::Dismissed)
                }) {
                    ask.triage_status = TriageStatus::Sent;
                    ask.draft_reply = Some(reply_text);
                    ask.redaction_warnings.clear();
                    ask.triage_error = None;
                    ask.triage_error_code = None;
                    ex_dirty = true;
                }
            }
            DeliveryStatus::Received => {}
        }
    }

    (ex_dirty, out_dirty)
}

/// Validates local Bot cards, assigning UUIDs to blank IDs and trimming and deduplicating project lists.
pub fn validate_and_normalize_bot_cards(cards: Vec<LocalBotCard>) -> Result<Vec<LocalBotCard>, LanError> {
    if cards.len() > MAX_LOCAL_BOT_CARDS {
        return Err(LanError::InvalidBotCard(format!("too many bot cards (max {MAX_LOCAL_BOT_CARDS})")));
    }
    let mut seen_ids = HashSet::new();
    let mut out = Vec::with_capacity(cards.len());
    for card in cards {
        let name = card.name.trim().to_string();
        if name.is_empty() {
            return Err(LanError::InvalidBotCard("bot card name cannot be empty".into()));
        }
        if name.chars().any(char::is_control) {
            return Err(LanError::InvalidBotCard("bot card name contains control characters".into()));
        }
        if name.len() > MAX_BOT_NAME_LEN {
            return Err(LanError::InvalidBotCard(format!("bot card name exceeds {MAX_BOT_NAME_LEN} bytes")));
        }

        let id = {
            let raw = card.id.trim();
            if raw.is_empty() {
                let mut generated = Uuid::new_v4().to_string();
                while seen_ids.contains(&generated) {
                    generated = Uuid::new_v4().to_string();
                }
                generated
            } else {
                if raw.chars().any(char::is_control) {
                    return Err(LanError::InvalidBotCard("bot card id contains control characters".into()));
                }
                if raw.len() > MAX_BOT_ID_LEN {
                    return Err(LanError::InvalidBotCard(format!("bot card id exceeds {MAX_BOT_ID_LEN} bytes")));
                }
                raw.to_string()
            }
        };
        if !seen_ids.insert(id.clone()) {
            return Err(LanError::InvalidBotCard(format!("duplicate bot card id '{id}'")));
        }

        let bio = card.bio.trim().to_string();
        if bio.len() > MAX_BOT_BIO_LEN {
            return Err(LanError::InvalidBotCard(format!("bot card bio exceeds {MAX_BOT_BIO_LEN} bytes")));
        }

        let mut projects = Vec::new();
        for p in card.projects {
            let trimmed = p.trim();
            if !trimmed.is_empty() && !projects.iter().any(|existing| existing == trimmed) {
                projects.push(trimmed.to_string());
            }
        }
        if projects.len() > MAX_BOT_PROJECTS {
            return Err(LanError::InvalidBotCard(format!("bot card projects exceed {MAX_BOT_PROJECTS} entries")));
        }

        out.push(LocalBotCard { id, name, bio, projects, enabled: card.enabled, auto_triage: card.auto_triage });
    }
    Ok(out)
}

pub(crate) fn exposed_bots_from_config(config: &LanConfig) -> Vec<ExposedBotCard> {
    let mut seen_ids = HashSet::new();
    let mut out = Vec::new();
    for card in &config.bots {
        if !card.enabled {
            continue;
        }
        let id = card.id.trim();
        let name = card.name.trim();
        if id.is_empty() || name.is_empty() {
            continue;
        }
        let norm_id = truncate_utf8(id, MAX_BOT_ID_LEN);
        if !seen_ids.insert(norm_id.clone()) {
            continue;
        }
        out.push(ExposedBotCard {
            id: norm_id,
            name: truncate_utf8(name, MAX_BOT_NAME_LEN),
            bio: truncate_utf8(card.bio.trim(), MAX_BOT_BIO_LEN),
        });
        if out.len() >= MAX_LOCAL_BOT_CARDS {
            break;
        }
    }
    out
}

pub(crate) fn sanitize_exposed_bots(raw: Vec<ExposedBotCard>) -> Vec<ExposedBotCard> {
    let mut seen_ids = HashSet::new();
    let mut out = Vec::new();
    for card in raw {
        let id = card.id.trim();
        let name = card.name.trim();
        if id.is_empty() || name.is_empty() || id.chars().any(char::is_control) {
            continue;
        }
        let norm_id = truncate_utf8(id, MAX_BOT_ID_LEN);
        if !seen_ids.insert(norm_id.clone()) {
            continue;
        }
        let norm_name = truncate_utf8(name, MAX_BOT_NAME_LEN).replace(['\r', '\n'], " ");
        if norm_name.trim().is_empty() {
            continue;
        }
        out.push(ExposedBotCard { id: norm_id, name: norm_name, bio: truncate_utf8(card.bio.trim(), MAX_BOT_BIO_LEN) });
        if out.len() >= MAX_LOCAL_BOT_CARDS {
            break;
        }
    }
    out
}

pub(crate) fn sanitize_optional_bot_field(raw: Option<String>, max_len: usize) -> Option<String> {
    let trimmed = raw?.trim().to_string();
    if trimmed.is_empty() {
        return None;
    }
    let clean = truncate_utf8(&trimmed, max_len).replace(['\r', '\n'], " ");
    let clean_trimmed = clean.trim().to_string();
    (!clean_trimmed.is_empty()).then_some(clean_trimmed)
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn filter_valid_socket_addrs(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for s in raw {
        if let Ok(addr) = s.trim().parse::<SocketAddr>() {
            let norm = addr.to_string();
            if !out.contains(&norm) {
                out.push(norm);
            }
        }
    }
    out
}

pub(crate) fn beacon_sig_bytes(
    v: u32,
    peer_id: &str,
    addrs: &[String],
    port: u16,
    ts_ms: u64,
    leaving: bool,
) -> Vec<u8> {
    format!("{v}\n{peer_id}\n{}\n{port}\n{ts_ms}\n{}", addrs.join(","), u8::from(leaving)).into_bytes()
}

pub(crate) fn pair_req_sig_bytes(
    request_id: &str,
    from_peer_id: &str,
    ed25519_pk: &str,
    x25519_pk: &str,
    nonce: &str,
    ts_ms: u64,
) -> Vec<u8> {
    format!("{request_id}\n{from_peer_id}\n{ed25519_pk}\n{x25519_pk}\n{nonce}\n{ts_ms}").into_bytes()
}

pub(crate) struct PairChallengeSig<'a> {
    pub request_id: &'a str,
    pub responder_peer_id: &'a str,
    pub ed25519_pk: &'a str,
    pub x25519_pk: &'a str,
    pub initiator_peer_id: &'a str,
    pub nonce_a: &'a str,
    pub nonce_b: &'a str,
    pub ts_ms: u64,
}

pub(crate) fn pair_challenge_sig_bytes(sig: &PairChallengeSig<'_>) -> Vec<u8> {
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        sig.request_id,
        sig.responder_peer_id,
        sig.ed25519_pk,
        sig.x25519_pk,
        sig.initiator_peer_id,
        sig.nonce_a,
        sig.nonce_b,
        sig.ts_ms
    )
    .into_bytes()
}

pub(crate) fn pair_decision_sig_bytes(
    request_id: &str,
    from_peer_id: &str,
    accepted: bool,
    addrs: &[String],
    port: u16,
    ts_ms: u64,
) -> Vec<u8> {
    format!("{request_id}\n{from_peer_id}\n{}\n{}\n{port}\n{ts_ms}", u8::from(accepted), addrs.join(",")).into_bytes()
}

pub(crate) fn invite_challenge_sig_bytes(
    challenge_id: &str,
    server_eph_pk: &str,
    server_nonce: &str,
    client_eph_pk: &str,
    client_nonce: &str,
) -> Vec<u8> {
    format!("{challenge_id}\n{server_eph_pk}\n{server_nonce}\n{client_eph_pk}\n{client_nonce}").into_bytes()
}

pub(crate) fn invite_proof_sig_bytes(
    challenge_id: &str,
    client_nonce: &str,
    server_nonce: &str,
    inviter_peer_id: &str,
) -> Vec<u8> {
    format!("{challenge_id}\n{client_nonce}\n{server_nonce}\n{inviter_peer_id}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::RevokedPeer;

    fn test_core(dir: &Path) -> (LanCoreState, broadcast::Receiver<LanEvent>) {
        let mut opts = LanOptions::new(dir.join("lan"));
        opts.enable_multicast = false;
        opts.candidate_ips_override = Some(vec!["127.0.0.1".to_string()]);
        let (tx, rx) = broadcast::channel(64);
        let mut core = LanCoreState::load(opts, tx).unwrap();
        core.config.enabled = true;
        core.listen_port = Some(47421);
        (core, rx)
    }

    fn make_peer_identity() -> (LanIdentity, PeerRecord) {
        let id = LanIdentity::generate().unwrap();
        let peer = PeerRecord {
            peer_id: id.peer_id.clone(),
            display_name: "Peer".into(),
            bio: String::new(),
            bots: Vec::new(),
            ed25519_pk: id.ed25519_pk_b64().to_string(),
            x25519_pk: id.x25519_pk_b64().to_string(),
            addrs: vec!["127.0.0.1:47422".into()],
            manual_addrs: Vec::new(),
            learned_addrs: vec!["127.0.0.1:47422".into()],
            last_learned_route_ts_ms: 0,
            paired_at: 100,
            last_seen: 100,
            online: true,
            tx_seq: 0,
            rx_high_seq: 0,
            last_profile_sync_seq: 0,
        };
        (id, peer)
    }

    #[test]
    fn p1_6_prune_expired_emits_state_changed_for_all_expiry_kinds() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, mut rx) = test_core(dir.path());
        let now = 1_000_000u64;

        // 1. Discovered peer expiry
        core.discovered.insert(
            "disc-1".into(),
            DiscoveredPeer {
                peer_id: "disc-1".into(),
                display_name: "D1".into(),
                bio: String::new(),
                addrs: vec![],
                port: 47421,
                last_seen: now - DISCOVERY_STALE_MS - 1,
                already_paired: false,
            },
        );
        assert!(core.prune_expired(now));
        assert!(matches!(rx.try_recv(), Ok(LanEvent::StateChanged)));

        // 2. Paired online presence expiry
        let (_id, mut peer) = make_peer_identity();
        peer.last_seen = now - 60_001;
        core.online_peers.insert(peer.peer_id.clone());
        core.peers.peers.push(peer);
        assert!(core.prune_expired(now));
        assert!(matches!(rx.try_recv(), Ok(LanEvent::StateChanged)));

        // 3. Pair request expiry
        core.pair_requests.insert(
            "req-1".into(),
            PendingPair {
                view: PairRequestView {
                    request_id: "req-1".into(),
                    direction: PairRequestDirection::Incoming,
                    peer_id: "p1".into(),
                    display_name: "P1".into(),
                    bio: String::new(),
                    addr: String::new(),
                    addrs: vec![],
                    sas_code: "123456".into(),
                    created_at: now - 10_000,
                    expires_at: now - 1,
                },
                ed25519_pk: String::new(),
                x25519_pk: String::new(),
            },
        );
        assert!(core.prune_expired(now));
        assert!(matches!(rx.try_recv(), Ok(LanEvent::StateChanged)));

        // 4. Active invite expiry
        core.active_invite = Some(ActiveInvite {
            invite_id: "inv-1".into(),
            code: "123456".into(),
            addrs: vec![],
            copy_text: String::new(),
            created_at: now - 10_000,
            expires_at: now - 1,
            attempts: 0,
        });
        assert!(core.prune_expired(now));
        assert!(matches!(rx.try_recv(), Ok(LanEvent::StateChanged)));
    }

    #[test]
    fn n3_committed_inbound_ask_notifies_even_when_ancillary_saves_fail() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, mut rx) = test_core(dir.path());
        let (peer_id, peer) = make_peer_identity();
        core.upsert_paired_peer(peer).unwrap();
        while rx.try_recv().is_ok() {}

        // Make dedup.json a directory so save_dedup fails.
        std::fs::create_dir_all(core.paths.dedup_file()).unwrap();
        let env = peer_id
            .seal_envelope(
                "msg-n3",
                &core.identity.peer_id,
                core.identity.x25519_pk_b64(),
                1,
                now_ms(),
                &PlainPayload {
                    v: WIRE_VERSION,
                    kind: ExchangeKind::Ask,
                    text: "Question?".into(),
                    project_id: None,
                    reply_to_id: None,
                    file: None,
                    sender_addrs: vec![],
                    sender_port: 0,
                    ..PlainPayload::default()
                },
            )
            .unwrap();
        let (_p, payload) = core.verify_and_open_envelope(&env).unwrap();
        let rev_before = core.revision;

        let (status, ex) = core.record_inbound_message(&env, payload, None).unwrap();
        assert_eq!(status, "delivered");
        assert!(ex.is_some());
        assert!(core.revision > rev_before);
        assert!(core.ancillary_dedup_dirty);
        assert!(matches!(rx.try_recv(), Ok(LanEvent::ExchangeAdded(_))));
        assert!(rx.try_recv().is_err(), "inbound commit must emit a single event without duplicate StateChanged");

        // Once writable again, prune_expired flushes dirty ancillary state.
        std::fs::remove_dir_all(core.paths.dedup_file()).unwrap();
        let _ = core.prune_expired(now_ms());
        assert!(!core.ancillary_dedup_dirty);
        assert!(core.paths.dedup_file().exists());
    }

    #[test]
    fn n8_partial_unpair_persistence_keeps_memory_and_disk_consistent() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (_peer_id, peer) = make_peer_identity();
        let pid = peer.peer_id.clone();
        core.upsert_paired_peer(peer).unwrap();

        // Force save_outbox to fail by placing a directory at outbox.json.
        std::fs::create_dir_all(core.paths.outbox_file()).unwrap();
        let err = core.unpair_peer(&pid).unwrap_err();
        assert!(matches!(err, LanError::Other(_) | LanError::Io(_)));

        // In-memory peers & revoked must already match committed disk files.
        assert!(core.peers.peers.is_empty());
        assert!(core.revoked.is_revoked(Some(&pid), None, None));
        let disk_peers = load_peers(&core.paths.peers_file()).unwrap();
        assert!(disk_peers.peers.is_empty());
        let disk_revoked = load_revoked(&core.paths.revoked_file()).unwrap();
        assert!(disk_revoked.is_revoked(Some(&pid), None, None));

        // Subsequent save_peers cannot resurrect the deleted peer.
        save_peers(&core.paths.peers_file(), &core.peers).unwrap();
        assert!(load_peers(&core.paths.peers_file()).unwrap().peers.is_empty());

        // Also test startup reconciliation when revoked.json has a peer left in peers.json.
        std::fs::remove_dir_all(core.paths.outbox_file()).unwrap();
        let mut stale_peers = PeersFile::default();
        stale_peers.peers.push(PeerRecord { peer_id: pid.clone(), ..PeerRecord::default() });
        save_peers(&core.paths.peers_file(), &stale_peers).unwrap();
        let revoked_file = load_revoked(&core.paths.revoked_file()).unwrap();
        assert!(revoked_file.revoked.iter().any(|r: &RevokedPeer| r.peer_id == pid));

        let reloaded = LanCoreState::load(core.options.clone(), core.event_tx.clone()).unwrap();
        assert!(reloaded.peers.peers.is_empty());
    }

    #[test]
    fn p1_7_reconcile_interrupted_reply_transactions_with_inbound_asks() {
        let mut exchanges = ExchangesFile {
            exchanges: vec![
                LanExchange {
                    id: "ask-in-flight".into(),
                    peer_id: "p1".into(),
                    direction: ExchangeDirection::Inbound,
                    kind: ExchangeKind::Ask,
                    text: "Q1".into(),
                    triage_status: TriageStatus::Ready,
                    ..LanExchange::default()
                },
                LanExchange {
                    id: "ask-orphan".into(),
                    peer_id: "p1".into(),
                    direction: ExchangeDirection::Inbound,
                    kind: ExchangeKind::Ask,
                    text: "Q2".into(),
                    triage_status: TriageStatus::Sent,
                    draft_reply: Some("Draft with ghp_0123456789abcdefghijABCDEFGHIJ012345".into()),
                    ..LanExchange::default()
                },
                LanExchange {
                    id: "reply-orphan".into(),
                    peer_id: "p1".into(),
                    direction: ExchangeDirection::Outbound,
                    kind: ExchangeKind::Reply,
                    text: "Draft".into(),
                    reply_to_id: Some("ask-orphan".into()),
                    status: DeliveryStatus::Sending,
                    ..LanExchange::default()
                },
            ],
        };
        let mut outbox = OutboxFile {
            items: vec![OutboxItem {
                id: "reply-in-flight".into(),
                peer_id: "p1".into(),
                kind: ExchangeKind::Reply,
                text: "Answer 1".into(),
                reply_to_id: Some("ask-in-flight".into()),
                status: DeliveryStatus::Queued,
                ..OutboxItem::default()
            }],
        };

        let (ex_dirty, _out_dirty) = reconcile_exchanges_and_outbox(&mut exchanges, &mut outbox);
        assert!(ex_dirty);
        let ask1 = exchanges.exchanges.iter().find(|e| e.id == "ask-in-flight").unwrap();
        assert_eq!(ask1.triage_status, TriageStatus::Sent);
        assert_eq!(ask1.draft_reply.as_deref(), Some("Answer 1"));

        let orphan_reply = exchanges.exchanges.iter().find(|e| e.id == "reply-orphan").unwrap();
        assert_eq!(orphan_reply.status, DeliveryStatus::Failed);
        assert_eq!(orphan_reply.error_code.as_deref(), Some("interrupted_before_queue"));
        let ask2 = exchanges.exchanges.iter().find(|e| e.id == "ask-orphan").unwrap();
        assert_eq!(ask2.triage_status, TriageStatus::Failed);
        assert_eq!(ask2.triage_error_code.as_deref(), Some("interrupted_before_queue"));
        assert!(ask2.redaction_warnings.iter().any(|w| w == "lan.redaction.secret"));
    }

    #[test]
    fn p2_3_cold_disabled_snapshot_port_matches_live_disabled_card() {
        let dir = tempfile::tempdir().unwrap();
        let lan_dir = dir.path().join("lan");
        std::fs::create_dir_all(&lan_dir).unwrap();
        save_config(
            &LanPaths::new(&lan_dir).config_file(),
            &LanConfig {
                enabled: false,
                display_name: "Bot".into(),
                bio: String::new(),
                allowed_projects: Vec::new(),
                bots: Vec::new(),
                listen_port: Some(47421),
            },
        )
        .unwrap();

        let (tx, _rx) = broadcast::channel(8);
        let mut opts = LanOptions::new(&lan_dir);
        opts.enable_multicast = false;
        let core = LanCoreState::load(opts, tx).unwrap();
        assert_eq!(core.bot_card().port, None);
        drop(core);

        let ro = read_readonly_snapshot(&lan_dir).unwrap();
        assert!(!ro.enabled);
        assert_eq!(ro.card.port, None);
    }

    #[test]
    fn n2_unified_learned_route_timestamp_across_beacon_and_message() {
        let legacy: PeerRecord = serde_json::from_str(r#"{"peerId":"p","lastMsgTsMs":12345}"#).unwrap();
        assert_eq!(legacy.last_learned_route_ts_ms, 12345);

        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (peer_id, peer) = make_peer_identity();
        core.upsert_paired_peer(peer).unwrap();

        let now = now_ms();
        let t_beacon_new = now;
        let t_msg_old = now - 10_000;
        let beacon_addrs = vec!["127.0.0.1:48010".to_string()];
        let sig_in = beacon_sig_bytes(WIRE_VERSION, &peer_id.peer_id, &beacon_addrs, 48010, t_beacon_new, false);
        core.handle_beacon(DiscoveryBeacon {
            v: WIRE_VERSION,
            peer_id: peer_id.peer_id.clone(),
            display_name: "Peer".into(),
            bio: String::new(),
            addrs: beacon_addrs.clone(),
            port: 48010,
            ts_ms: t_beacon_new,
            leaving: false,
            sig: Some(peer_id.sign("duolo-lan/beacon/v1", &sig_in)),
        });
        assert_eq!(core.peers.peers[0].learned_addrs, beacon_addrs);
        assert_eq!(core.peers.peers[0].last_learned_route_ts_ms, t_beacon_new);

        // Older queued message must NOT overwrite newer beacon route.
        let old_env = peer_id
            .seal_envelope(
                "n2-msg-old",
                &core.identity.peer_id,
                core.identity.x25519_pk_b64(),
                1,
                t_msg_old,
                &PlainPayload {
                    v: WIRE_VERSION,
                    kind: ExchangeKind::Chat,
                    text: "stale".into(),
                    project_id: None,
                    reply_to_id: None,
                    file: None,
                    sender_addrs: vec!["127.0.0.1:49001".into()],
                    sender_port: 49001,
                    ..PlainPayload::default()
                },
            )
            .unwrap();
        let (_p, payload) = core.verify_and_open_envelope(&old_env).unwrap();
        core.record_inbound_message(&old_env, payload, None).unwrap();
        assert_eq!(core.peers.peers[0].learned_addrs, beacon_addrs);

        // Newer message updates learned_addrs; older beacon must NOT overwrite newer message route.
        let t_msg_new = t_beacon_new + 5_000;
        let t_beacon_old = t_beacon_new + 1_000;
        let new_msg_addrs = vec!["127.0.0.1:49002".to_string()];
        let new_env = peer_id
            .seal_envelope(
                "n2-msg-new",
                &core.identity.peer_id,
                core.identity.x25519_pk_b64(),
                2,
                t_msg_new,
                &PlainPayload {
                    v: WIRE_VERSION,
                    kind: ExchangeKind::Chat,
                    text: "fresh".into(),
                    project_id: None,
                    reply_to_id: None,
                    file: None,
                    sender_addrs: new_msg_addrs.clone(),
                    sender_port: 49002,
                    ..PlainPayload::default()
                },
            )
            .unwrap();
        let (_p, payload_new) = core.verify_and_open_envelope(&new_env).unwrap();
        core.record_inbound_message(&new_env, payload_new, None).unwrap();
        assert_eq!(core.peers.peers[0].learned_addrs, new_msg_addrs);
        assert_eq!(core.peers.peers[0].last_learned_route_ts_ms, t_msg_new);

        let old_beacon_addrs = vec!["127.0.0.1:48011".to_string()];
        let old_sig_in =
            beacon_sig_bytes(WIRE_VERSION, &peer_id.peer_id, &old_beacon_addrs, 48011, t_beacon_old, false);
        core.handle_beacon(DiscoveryBeacon {
            v: WIRE_VERSION,
            peer_id: peer_id.peer_id.clone(),
            display_name: "Peer".into(),
            bio: String::new(),
            addrs: old_beacon_addrs,
            port: 48011,
            ts_ms: t_beacon_old,
            leaving: false,
            sig: Some(peer_id.sign("duolo-lan/beacon/v1", &old_sig_in)),
        });
        assert_eq!(core.peers.peers[0].learned_addrs, new_msg_addrs);
        assert_eq!(core.peers.peers[0].last_learned_route_ts_ms, t_msg_new);
    }

    #[test]
    fn p1_3_pair_decision_keeps_pending_on_save_failure_and_persists_completed_decisions() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (peer_id, peer) = make_peer_identity();
        let req_id = "req-p1-3".to_string();
        let now = now_ms();
        core.pair_requests.insert(
            req_id.clone(),
            PendingPair {
                view: PairRequestView {
                    request_id: req_id.clone(),
                    direction: PairRequestDirection::Outgoing,
                    peer_id: peer.peer_id.clone(),
                    display_name: "Peer".into(),
                    bio: String::new(),
                    addr: "127.0.0.1:47422".into(),
                    addrs: vec!["127.0.0.1:47422".into()],
                    sas_code: "123456".into(),
                    created_at: now,
                    expires_at: now + 60_000,
                },
                ed25519_pk: peer.ed25519_pk.clone(),
                x25519_pk: peer.x25519_pk.clone(),
            },
        );
        let addrs = vec!["127.0.0.1:47422".to_string()];
        let sig_bytes = pair_decision_sig_bytes(&req_id, &peer.peer_id, true, &addrs, 47422, now);
        let decision = PairDecisionWire {
            v: WIRE_VERSION,
            request_id: req_id.clone(),
            from_peer_id: peer.peer_id.clone(),
            accepted: true,
            addrs,
            port: 47422,
            ts_ms: now,
            sig: peer_id.sign("duolo-lan/pair-decision/v1", &sig_bytes),
        };

        // Failure in save_peers must preserve pair_requests and avoid recording completed_pair_decisions.
        std::fs::create_dir_all(core.paths.peers_file()).unwrap();
        assert!(core.handle_pair_decision(decision.clone()).is_err());
        assert!(core.pair_requests.contains_key(&req_id));
        assert!(!core.completed_pair_decisions.contains_key(&req_id));

        // Once writable, pair decision succeeds, removes pending request, and persists completed_pair_decisions.
        std::fs::remove_dir_all(core.paths.peers_file()).unwrap();
        core.handle_pair_decision(decision.clone()).unwrap();
        assert!(!core.pair_requests.contains_key(&req_id));
        assert!(core.completed_pair_decisions.contains_key(&req_id));

        // Reloading from disk preserves completed_pair_decisions so retries remain idempotent across restarts.
        let mut reloaded = LanCoreState::load(core.options.clone(), core.event_tx.clone()).unwrap();
        reloaded.config.enabled = true;
        reloaded.handle_pair_decision(decision).unwrap();
        assert_eq!(reloaded.peers.peers.len(), 1);
    }

    #[test]
    fn p1_7_send_draft_reply_commits_outbox_forward_when_exchanges_save_fails() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (_peer_id, peer) = make_peer_identity();
        let pid = peer.peer_id.clone();
        core.upsert_paired_peer(peer).unwrap();
        core.exchanges.exchanges.push(LanExchange {
            id: "ask-1".into(),
            peer_id: pid,
            direction: ExchangeDirection::Inbound,
            kind: ExchangeKind::Ask,
            text: "Need help".into(),
            triage_status: TriageStatus::Ready,
            triage_generation: 1,
            ..LanExchange::default()
        });
        save_exchanges(&core.paths.exchanges_file(), &core.exchanges).unwrap();

        // Break exchanges.json while outbox.json remains writable.
        std::fs::remove_file(core.paths.exchanges_file()).unwrap();
        std::fs::create_dir_all(core.paths.exchanges_file()).unwrap();

        let res = core.send_draft_reply_tx("ask-1", "Here is the answer".into(), Some(1)).unwrap();
        assert_eq!(res.exchange.kind, ExchangeKind::Reply);
        assert_eq!(res.related_exchange.as_ref().unwrap().triage_status, TriageStatus::Sent);
        assert!(core.ancillary_exchanges_dirty);
        assert_eq!(load_outbox(&core.paths.outbox_file()).unwrap().items.len(), 1);

        // Even if the process crashes before ancillary flush, startup reconciles forward from outbox.json.
        std::fs::remove_dir_all(core.paths.exchanges_file()).unwrap();
        save_exchanges(
            &core.paths.exchanges_file(),
            &ExchangesFile {
                exchanges: vec![LanExchange {
                    id: "ask-1".into(),
                    peer_id: core.peers.peers[0].peer_id.clone(),
                    direction: ExchangeDirection::Inbound,
                    kind: ExchangeKind::Ask,
                    text: "Need help".into(),
                    triage_status: TriageStatus::Ready,
                    triage_generation: 1,
                    ..LanExchange::default()
                }],
            },
        )
        .unwrap();
        let reloaded = LanCoreState::load(core.options.clone(), core.event_tx.clone()).unwrap();
        assert_eq!(
            reloaded.exchanges.exchanges.iter().find(|e| e.id == "ask-1").unwrap().triage_status,
            TriageStatus::Sent
        );
        assert!(reloaded.exchanges.exchanges.iter().any(|e| e.id == res.exchange.id));
    }

    #[test]
    fn p1_9_unpair_latest_reply_selection_does_not_reopen_ask_with_later_delivered_reply() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (_peer_id, peer) = make_peer_identity();
        let pid = peer.peer_id.clone();
        core.upsert_paired_peer(peer).unwrap();

        core.exchanges.exchanges = vec![
            LanExchange {
                id: "ask-1".into(),
                peer_id: pid.clone(),
                direction: ExchangeDirection::Inbound,
                kind: ExchangeKind::Ask,
                text: "Question".into(),
                triage_status: TriageStatus::Sent,
                draft_reply: Some("Succeeded reply".into()),
                ..LanExchange::default()
            },
            LanExchange {
                id: "reply-old-failed".into(),
                peer_id: pid.clone(),
                direction: ExchangeDirection::Outbound,
                kind: ExchangeKind::Reply,
                text: "Old failed".into(),
                reply_to_id: Some("ask-1".into()),
                created_at: 100,
                status: DeliveryStatus::Failed,
                error: Some("timeout".into()),
                error_code: Some("timeout".into()),
                ..LanExchange::default()
            },
            LanExchange {
                id: "reply-new-ok".into(),
                peer_id: pid.clone(),
                direction: ExchangeDirection::Outbound,
                kind: ExchangeKind::Reply,
                text: "Succeeded reply".into(),
                reply_to_id: Some("ask-1".into()),
                created_at: 200,
                status: DeliveryStatus::Delivered,
                ..LanExchange::default()
            },
        ];
        // Dead-lettered historical attempt still sits in outbox.json.
        core.outbox.items.push(OutboxItem {
            id: "reply-old-failed".into(),
            peer_id: pid.clone(),
            kind: ExchangeKind::Reply,
            text: "Old failed".into(),
            reply_to_id: Some("ask-1".into()),
            status: DeliveryStatus::Failed,
            ..OutboxItem::default()
        });

        core.unpair_peer(&pid).unwrap();
        let ask = core.exchanges.exchanges.iter().find(|e| e.id == "ask-1").unwrap();
        assert_eq!(ask.triage_status, TriageStatus::Sent, "later delivered reply must keep ask Sent");
        let old_reply = core.exchanges.exchanges.iter().find(|e| e.id == "reply-old-failed").unwrap();
        assert_eq!(old_reply.error_code.as_deref(), Some("timeout"));
    }

    #[test]
    fn n8_startup_reconciles_revoked_peer_outbox_after_peer_removed_and_retries_dirty_unpair() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (_peer_id, peer) = make_peer_identity();
        let pid = peer.peer_id.clone();
        core.upsert_paired_peer(peer).unwrap();

        core.exchanges.exchanges.push(LanExchange {
            id: "ask-1".into(),
            peer_id: pid.clone(),
            direction: ExchangeDirection::Inbound,
            kind: ExchangeKind::Ask,
            text: "Q".into(),
            triage_status: TriageStatus::Sent,
            draft_reply: Some("Answer".into()),
            ..LanExchange::default()
        });
        core.exchanges.exchanges.push(LanExchange {
            id: "reply-queued".into(),
            peer_id: pid.clone(),
            direction: ExchangeDirection::Outbound,
            kind: ExchangeKind::Reply,
            text: "Answer".into(),
            reply_to_id: Some("ask-1".into()),
            status: DeliveryStatus::Queued,
            ..LanExchange::default()
        });
        core.outbox.items.push(OutboxItem {
            id: "reply-queued".into(),
            peer_id: pid.clone(),
            kind: ExchangeKind::Reply,
            text: "Answer".into(),
            reply_to_id: Some("ask-1".into()),
            status: DeliveryStatus::Queued,
            ..OutboxItem::default()
        });
        save_exchanges(&core.paths.exchanges_file(), &core.exchanges).unwrap();
        save_outbox(&core.paths.outbox_file(), &core.outbox).unwrap();

        // Fail save_exchanges during unpair -> ancillary_exchanges_dirty set and later flushed by prune_expired.
        std::fs::remove_file(core.paths.exchanges_file()).unwrap();
        std::fs::create_dir_all(core.paths.exchanges_file()).unwrap();
        assert!(core.unpair_peer(&pid).is_err());
        assert!(core.ancillary_exchanges_dirty);
        assert!(core.outbox.items.is_empty());

        std::fs::remove_dir_all(core.paths.exchanges_file()).unwrap();
        let _ = core.prune_expired(now_ms());
        assert!(!core.ancillary_exchanges_dirty);
        let flushed = load_exchanges(&core.paths.exchanges_file()).unwrap();
        assert_eq!(flushed.exchanges.iter().find(|e| e.id == "reply-queued").unwrap().status, DeliveryStatus::Failed);
        assert_eq!(flushed.exchanges.iter().find(|e| e.id == "ask-1").unwrap().triage_status, TriageStatus::Failed);

        // Also simulate startup when peers.json already dropped pid, revoked.json has pid,
        // and stale Queued outbox/exchange entries still remain on disk.
        save_outbox(
            &core.paths.outbox_file(),
            &OutboxFile {
                items: vec![OutboxItem {
                    id: "stale-queued".into(),
                    peer_id: pid.clone(),
                    kind: ExchangeKind::Chat,
                    text: "stale".into(),
                    status: DeliveryStatus::Queued,
                    ..OutboxItem::default()
                }],
            },
        )
        .unwrap();
        let mut ex_file = load_exchanges(&core.paths.exchanges_file()).unwrap();
        ex_file.exchanges.push(LanExchange {
            id: "stale-queued".into(),
            peer_id: pid,
            direction: ExchangeDirection::Outbound,
            kind: ExchangeKind::Chat,
            text: "stale".into(),
            status: DeliveryStatus::Queued,
            ..LanExchange::default()
        });
        save_exchanges(&core.paths.exchanges_file(), &ex_file).unwrap();

        let reloaded = LanCoreState::load(core.options.clone(), core.event_tx.clone()).unwrap();
        assert!(reloaded.outbox.items.is_empty());
        let stale_ex = reloaded.exchanges.exchanges.iter().find(|e| e.id == "stale-queued").unwrap();
        assert_eq!(stale_ex.status, DeliveryStatus::Failed);
        assert_eq!(stale_ex.error_code.as_deref(), Some("peer_unpaired"));
    }

    #[test]
    fn n8_unpair_peers_file_failure_cleans_live_state_and_readonly_snapshot_filters_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, mut rx) = test_core(dir.path());
        let (_peer_id, peer) = make_peer_identity();
        let pid = peer.peer_id.clone();
        core.upsert_paired_peer(peer.clone()).unwrap();
        while rx.try_recv().is_ok() {}

        core.online_peers.insert(pid.clone());
        core.outbox.items.push(OutboxItem {
            id: "queued-1".into(),
            peer_id: pid.clone(),
            kind: ExchangeKind::Chat,
            text: "hi".into(),
            status: DeliveryStatus::Queued,
            ..OutboxItem::default()
        });
        core.exchanges.exchanges.push(LanExchange {
            id: "queued-1".into(),
            peer_id: pid.clone(),
            direction: ExchangeDirection::Outbound,
            kind: ExchangeKind::Chat,
            text: "hi".into(),
            status: DeliveryStatus::Queued,
            ..LanExchange::default()
        });
        save_outbox(&core.paths.outbox_file(), &core.outbox).unwrap();
        save_exchanges(&core.paths.exchanges_file(), &core.exchanges).unwrap();

        // Force save_peers to fail by replacing peers.json with a directory.
        std::fs::remove_file(core.paths.peers_file()).unwrap();
        std::fs::create_dir_all(core.paths.peers_file()).unwrap();

        let rev_before = core.revision;
        let err = core.unpair_peer(&pid).unwrap_err();
        assert!(matches!(err, LanError::Other(_) | LanError::Io(_)));

        // Live state, outbox, exchanges, dirty flag, revision, and event must all be updated.
        assert!(core.peers.peers.is_empty());
        assert!(!core.online_peers.contains(&pid));
        assert!(core.outbox.items.is_empty());
        assert_eq!(core.exchanges.exchanges[0].status, DeliveryStatus::Failed);
        assert!(core.ancillary_peers_dirty);
        assert!(!core.ancillary_outbox_dirty);
        assert!(!core.ancillary_exchanges_dirty);
        assert!(core.revision > rev_before);
        assert!(matches!(rx.try_recv(), Ok(LanEvent::PeerUnpaired { .. })));

        // Cold read-only snapshot loading while peers.json still holds stale peer & outbox must filter revoked.
        std::fs::remove_dir_all(core.paths.peers_file()).unwrap();
        save_peers(&core.paths.peers_file(), &PeersFile { peers: vec![peer], ..PeersFile::default() }).unwrap();
        save_outbox(
            &core.paths.outbox_file(),
            &OutboxFile {
                items: vec![OutboxItem {
                    id: "stale-ro-1".into(),
                    peer_id: pid.clone(),
                    kind: ExchangeKind::Chat,
                    text: "stale".into(),
                    status: DeliveryStatus::Queued,
                    ..OutboxItem::default()
                }],
            },
        )
        .unwrap();
        let ro = read_readonly_snapshot(&core.options.data_dir).unwrap();
        assert!(ro.peers.is_empty(), "cold readonly snapshot must filter revoked peers");
        assert_eq!(ro.outbox.queued, 0, "cold readonly snapshot must filter revoked outbox items");

        // Once writable again, prune_expired flushes dirty peers.json.
        let _ = core.prune_expired(now_ms());
        assert!(!core.ancillary_peers_dirty);
        assert!(load_peers(&core.paths.peers_file()).unwrap().peers.is_empty());
    }

    #[test]
    fn w5_1_rejects_oversized_draft_reply_and_inbound_text() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        core.config.enabled = true;
        let (peer_id, peer) = make_peer_identity();
        core.upsert_paired_peer(peer).unwrap();

        core.exchanges.exchanges.push(LanExchange {
            id: "ask-1".into(),
            peer_id: peer_id.peer_id.clone(),
            direction: ExchangeDirection::Inbound,
            kind: ExchangeKind::Ask,
            text: "question".into(),
            triage_status: TriageStatus::Ready,
            triage_generation: 1,
            ..LanExchange::default()
        });

        let oversized = "a".repeat(MAX_TEXT_BYTES + 1);
        let err = core.send_draft_reply_tx("ask-1", oversized.clone(), Some(1)).unwrap_err();
        assert!(
            matches!(err, LanError::TextTooLarge { size, max } if size as usize == MAX_TEXT_BYTES + 1 && max as usize == MAX_TEXT_BYTES)
        );

        let env = peer_id
            .seal_envelope(
                "env-huge",
                &core.identity.peer_id,
                core.identity.x25519_pk_b64(),
                1,
                now_ms(),
                &PlainPayload {
                    v: WIRE_VERSION,
                    kind: ExchangeKind::Ask,
                    text: oversized,
                    project_id: None,
                    reply_to_id: None,
                    file: None,
                    sender_addrs: vec![],
                    sender_port: 0,
                    ..PlainPayload::default()
                },
            )
            .unwrap();
        let err = core.verify_and_open_envelope(&env).unwrap_err();
        assert_eq!(err.0, 413);
        assert_eq!(err.1, "bad_request");
    }

    #[test]
    fn test_multicast_defaults_disabled_in_cfg_test_and_builders_override() {
        let dir = tempfile::tempdir().unwrap();
        let default_opts = LanOptions::new(dir.path().join("lan"));
        assert!(!default_opts.enable_multicast, "LanOptions::new must disable multicast under #[cfg(test)]");

        let custom_addr = std::net::SocketAddrV4::new(std::net::Ipv4Addr::new(239, 255, 99, 1), 49991);
        let overridden = default_opts.with_multicast(true).with_multicast_addr(custom_addr);
        assert!(overridden.enable_multicast);
        assert_eq!(overridden.multicast_addr, custom_addr);
    }

    #[test]
    fn bot_card_validation_and_exposed_privacy_filtering() {
        let valid = validate_and_normalize_bot_cards(vec![
            LocalBotCard {
                id: "  ".into(),
                name: "  RepoBot  ".into(),
                bio: "  Reviews auth  ".into(),
                projects: vec![" proj-a ".into(), "".into(), "proj-a".into(), "proj-b".into()],
                enabled: true,
                auto_triage: false,
            },
            LocalBotCard {
                id: "bot-2".into(),
                name: "HiddenBot".into(),
                bio: "Secret".into(),
                projects: vec!["secret-proj".into()],
                enabled: false,
                auto_triage: true,
            },
        ])
        .unwrap();
        assert_eq!(valid.len(), 2);
        assert!(!valid[0].id.is_empty());
        assert_eq!(valid[0].name, "RepoBot");
        assert_eq!(valid[0].bio, "Reviews auth");
        assert_eq!(valid[0].projects, vec!["proj-a", "proj-b"]);
        assert!(!valid[0].auto_triage);
        assert!(valid[1].auto_triage);

        let cfg = LanConfig { bots: valid, ..LanConfig::default() };
        let exposed = exposed_bots_from_config(&cfg);
        assert_eq!(exposed.len(), 1);
        assert_eq!(exposed[0].name, "RepoBot");
        let json = serde_json::to_string(&exposed[0]).unwrap();
        assert!(!json.contains("proj-a"));
        assert!(!json.contains("projects"));
        assert!(!json.contains("autoTriage"));
        assert!(!json.contains("auto_triage"));
        assert!(!json.contains("HiddenBot"));

        assert!(matches!(
            validate_and_normalize_bot_cards(vec![LocalBotCard { name: "   ".into(), ..LocalBotCard::default() }]),
            Err(LanError::InvalidBotCard(_))
        ));
        assert!(matches!(
            validate_and_normalize_bot_cards(vec![
                LocalBotCard { id: "dup".into(), name: "A".into(), ..LocalBotCard::default() },
                LocalBotCard { id: "dup".into(), name: "B".into(), ..LocalBotCard::default() },
            ]),
            Err(LanError::InvalidBotCard(_))
        ));
        let too_many: Vec<LocalBotCard> = (0..=MAX_LOCAL_BOT_CARDS)
            .map(|i| LocalBotCard { id: format!("b-{i}"), name: format!("Bot {i}"), ..LocalBotCard::default() })
            .collect();
        assert!(matches!(validate_and_normalize_bot_cards(too_many), Err(LanError::InvalidBotCard(_))));
    }

    fn seal_profile_sync(
        sender: &LanIdentity,
        target: &LanIdentity,
        msg_id: &str,
        counter: u64,
        display_name: &str,
        bio: &str,
        bots: Vec<ExposedBotCard>,
    ) -> EncryptedEnvelope {
        sender
            .seal_envelope(
                msg_id,
                &target.peer_id,
                target.x25519_pk_b64(),
                counter,
                now_ms(),
                &PlainPayload {
                    v: WIRE_VERSION,
                    kind: ExchangeKind::ProfileSync,
                    display_name: Some(display_name.into()),
                    bio: Some(bio.into()),
                    bots,
                    ..PlainPayload::default()
                },
            )
            .unwrap()
    }

    #[test]
    fn p1_profile_sync_dedup_persists_across_restart_and_prevents_revert() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (peer_id, peer) = make_peer_identity();
        let pid = peer.peer_id.clone();
        core.upsert_paired_peer(peer).unwrap();

        let bot_old = ExposedBotCard { id: "b-old".into(), name: "OldBot".into(), bio: "Old".into() };
        let bot_new = ExposedBotCard { id: "b-new".into(), name: "NewBot".into(), bio: "New".into() };
        let env_old =
            seal_profile_sync(&peer_id, &core.identity, "ps-old", 1, "Alice Old", "Old bio", vec![bot_old.clone()]);
        let env_new = seal_profile_sync(
            &peer_id,
            &core.identity,
            "ps-new",
            2,
            "Alice New",
            "New bio",
            vec![bot_old.clone(), bot_new.clone()],
        );

        let (_, p_old) = core.verify_and_open_envelope(&env_old).unwrap();
        assert_eq!(core.record_inbound_message(&env_old, p_old, None).unwrap().0, "delivered");
        let (_, p_new) = core.verify_and_open_envelope(&env_new).unwrap();
        assert_eq!(core.record_inbound_message(&env_new, p_new, None).unwrap().0, "delivered");

        let mut reloaded = LanCoreState::load(core.options.clone(), core.event_tx.clone()).unwrap();
        reloaded.config.enabled = true;
        assert!(reloaded.dedup.contains(&pid, "ps-old"));
        assert!(reloaded.dedup.contains(&pid, "ps-new"));

        let (_, p_replay) = reloaded.verify_and_open_envelope(&env_old).unwrap();
        assert_eq!(reloaded.record_inbound_message(&env_old, p_replay, None).unwrap().0, "duplicate");
        let peer_after = reloaded.peers.peers.iter().find(|p| p.peer_id == pid).unwrap();
        assert_eq!(peer_after.display_name, "Alice New");
        assert_eq!(peer_after.bio, "New bio");
        assert_eq!(peer_after.bots, vec![bot_old, bot_new]);
    }

    #[test]
    fn p1_out_of_order_profile_sync_does_not_overwrite_newer_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (peer_id, peer) = make_peer_identity();
        let pid = peer.peer_id.clone();
        core.upsert_paired_peer(peer).unwrap();

        let bot_old = ExposedBotCard { id: "b-old".into(), name: "OldBot".into(), bio: "Old".into() };
        let bot_new = ExposedBotCard { id: "b-new".into(), name: "NewBot".into(), bio: "New".into() };
        let env_new = seal_profile_sync(
            &peer_id,
            &core.identity,
            "ps-2",
            2,
            "Alice New",
            "New bio",
            vec![bot_old.clone(), bot_new.clone()],
        );
        let env_old =
            seal_profile_sync(&peer_id, &core.identity, "ps-1", 1, "Alice Old", "Old bio", vec![bot_old.clone()]);

        let (_, p_new) = core.verify_and_open_envelope(&env_new).unwrap();
        assert_eq!(core.record_inbound_message(&env_new, p_new, None).unwrap().0, "delivered");
        let (_, p_old) = core.verify_and_open_envelope(&env_old).unwrap();
        assert_eq!(core.record_inbound_message(&env_old, p_old, None).unwrap().0, "delivered");

        let peer_after = core.peers.peers.iter().find(|p| p.peer_id == pid).unwrap();
        assert_eq!(peer_after.display_name, "Alice New");
        assert_eq!(peer_after.bio, "New bio");
        assert_eq!(peer_after.bots, vec![bot_old, bot_new]);
        assert_eq!(peer_after.last_profile_sync_seq, 2);
    }

    #[test]
    fn p1_unpair_peer_dismisses_all_unresolved_inbound_asks() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (_peer_id, peer) = make_peer_identity();
        let pid = peer.peer_id.clone();
        core.upsert_paired_peer(peer).unwrap();

        for (id, status) in [
            ("ask-none", TriageStatus::None),
            ("ask-running", TriageStatus::Running),
            ("ask-ready", TriageStatus::Ready),
            ("ask-failed", TriageStatus::Failed),
        ] {
            core.exchanges.exchanges.push(LanExchange {
                id: id.into(),
                peer_id: pid.clone(),
                direction: ExchangeDirection::Inbound,
                kind: ExchangeKind::Ask,
                text: "Question".into(),
                triage_status: status,
                triage_generation: 1,
                ..LanExchange::default()
            });
        }

        let snap = core.unpair_peer(&pid).unwrap();
        for id in ["ask-none", "ask-running", "ask-ready", "ask-failed"] {
            let ex = snap.exchanges.iter().find(|e| e.id == id).unwrap();
            assert_eq!(ex.triage_status, TriageStatus::Dismissed, "{id} should be Dismissed");
            assert_eq!(ex.triage_generation, 2, "{id} generation should increment");
        }
        let unresolved = snap
            .exchanges
            .iter()
            .filter(|e| {
                e.direction == ExchangeDirection::Inbound
                    && e.kind == ExchangeKind::Ask
                    && !matches!(e.triage_status, TriageStatus::Sent | TriageStatus::Dismissed)
            })
            .count();
        assert_eq!(unresolved, 0);
    }

    #[test]
    fn p2_begin_auto_triage_rejects_running_and_ready_states() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, _rx) = test_core(dir.path());
        let (_peer_id, peer) = make_peer_identity();
        let pid = peer.peer_id.clone();
        core.upsert_paired_peer(peer).unwrap();

        for (id, status) in [
            ("ask-none", TriageStatus::None),
            ("ask-running", TriageStatus::Running),
            ("ask-ready", TriageStatus::Ready),
            ("ask-failed", TriageStatus::Failed),
        ] {
            core.exchanges.exchanges.push(LanExchange {
                id: id.into(),
                peer_id: pid.clone(),
                direction: ExchangeDirection::Inbound,
                kind: ExchangeKind::Ask,
                text: "Q".into(),
                triage_status: status,
                triage_generation: 3,
                ..LanExchange::default()
            });
        }

        let (started, gen) = core.begin_auto_triage("ask-none").unwrap();
        assert_eq!(started.triage_status, TriageStatus::Running);
        assert_eq!(gen, 4);

        assert!(matches!(core.begin_auto_triage("ask-running"), Err(LanError::ExchangeStaleGeneration(_))));
        assert!(matches!(core.begin_auto_triage("ask-ready"), Err(LanError::ExchangeStaleGeneration(_))));
        assert!(matches!(core.begin_auto_triage("ask-failed"), Err(LanError::ExchangeStaleGeneration(_))));
        assert_eq!(core.exchanges.exchanges.iter().find(|e| e.id == "ask-ready").unwrap().triage_generation, 3);
    }
}

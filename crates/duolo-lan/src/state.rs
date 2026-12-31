//! Core in-memory + persistent LAN state and protocol handlers.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use qrcode::render::svg;
use qrcode::QrCode;
use tokio::sync::broadcast;
use uuid::Uuid;
use x25519_dalek::{EphemeralSecret, PublicKey};

use crate::crypto::{
    decode_key32, derive_invite_key, derive_sas_code, open_aead_packed, random_6digit_code, random_nonce_b64,
    seal_aead_packed, verify_b64, verify_peer_id, LanIdentity,
};
use crate::error::LanError;
use crate::net::{candidate_ips, format_candidate_addrs};
use crate::protocol::{
    DiscoveryBeacon, EncryptedEnvelope, InviteChallengeRequestWire, InviteChallengeResponseWire, InviteRedeemAccepted,
    InviteRedeemProof, InviteRedeemRequestWire, InviteRedeemResponseWire, PairChallengeResponseWire, PairDecisionWire,
    PairRequestWire, PlainPayload, WIRE_VERSION,
};
use crate::store::{
    load_config, load_dedup, load_exchanges, load_or_create_identity, load_outbox, load_peers, load_revoked, now_ms,
    save_dedup, save_exchanges, save_outbox, save_peers, save_revoked, DedupFile, ExchangesFile, LanPaths, OutboxFile,
    OutboxItem, PeersFile, RevokedFile,
};
use crate::types::{
    BotCard, DeliveryStatus, DiscoveredPeer, ExchangeDirection, LanConfig, LanEvent, LanExchange, LanInviteView,
    LanSnapshot, OutboxStatusSummary, PairRequestDirection, PairRequestView, PeerRecord, TriageStatus,
};

const PAIR_REQUEST_TTL_MS: u64 = 10 * 60 * 1000;
const MAX_PENDING_PAIR_REQUESTS: usize = 32;
const CHALLENGE_TTL_SECS: u64 = 120;
const INVITE_MAX_ATTEMPTS: u32 = 5;
const DISCOVERY_STALE_MS: u64 = 60 * 1000;

/// Configuration options for [`crate::LanService`].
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
    pub max_file_bytes: u64,
    pub candidate_ips_override: Option<Vec<String>>,
}

impl LanOptions {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            bind_ip: std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
            multicast_addr: std::net::SocketAddrV4::new(std::net::Ipv4Addr::new(239, 255, 74, 20), 47420),
            enable_multicast: true,
            beacon_interval: Duration::from_secs(5),
            outbox_base_backoff: Duration::from_secs(2),
            outbox_max_attempts: 5,
            invite_ttl: Duration::from_secs(600),
            max_file_bytes: 256 * 1024 * 1024,
            candidate_ips_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PendingPair {
    pub view: PairRequestView,
    pub ed25519_pk: String,
    pub x25519_pk: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ActiveInvite {
    pub invite_id: String,
    pub code: String,
    pub addrs: Vec<String>,
    pub copy_text: String,
    pub qr_payload: String,
    pub qr_svg: String,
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
            qr_payload: self.qr_payload.clone(),
            qr_svg: self.qr_svg.clone(),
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
    pub discovered: HashMap<String, DiscoveredPeer>,
    pub pair_requests: HashMap<String, PendingPair>,
    pub active_invite: Option<ActiveInvite>,
    pub invite_challenges: HashMap<String, PendingInviteChallenge>,
    pub event_tx: broadcast::Sender<LanEvent>,
    pub callbacks: Vec<EventCallback>,
}

impl LanCoreState {
    pub fn load(options: LanOptions, event_tx: broadcast::Sender<LanEvent>) -> Result<Self, LanError> {
        let paths = LanPaths::new(&options.data_dir);
        let identity = load_or_create_identity(&paths.identity_file())?;
        let config = load_config(&paths.config_file())?;
        let peers = load_peers(&paths.peers_file())?;
        let revoked = load_revoked(&paths.revoked_file())?;
        let exchanges = load_exchanges(&paths.exchanges_file())?;
        let outbox = load_outbox(&paths.outbox_file())?;
        let dedup = load_dedup(&paths.dedup_file())?;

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
            discovered: HashMap::new(),
            pair_requests: HashMap::new(),
            active_invite: None,
            invite_challenges: HashMap::new(),
            event_tx,
            callbacks: Vec::new(),
        })
    }

    pub fn emit(&self, event: LanEvent) {
        let _ = self.event_tx.send(event.clone());
        for cb in &self.callbacks {
            cb(event.clone());
        }
    }

    pub fn candidate_ips(&self) -> Vec<String> {
        if let Some(override_ips) = &self.options.candidate_ips_override {
            return override_ips.clone();
        }
        let ips = candidate_ips();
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
        BotCard {
            peer_id: self.identity.peer_id.clone(),
            display_name: self.config.display_name.clone(),
            bio: self.config.bio.clone(),
            online: self.config.enabled && self.listen_port.is_some(),
            port: self.listen_port,
            candidate_ips: self.candidate_ips(),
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
            enabled: self.config.enabled,
            online: self.config.enabled && self.listen_port.is_some(),
            card: self.bot_card(),
            allowed_projects: self.config.allowed_projects.clone(),
            peers,
            discovered,
            pair_requests,
            active_invite: self.active_invite.as_ref().map(ActiveInvite::to_view),
            exchanges: self.exchanges.exchanges.clone(),
            outbox,
        }
    }

    pub fn prune_expired(&mut self, now: u64) {
        self.pair_requests.retain(|_, req| req.view.expires_at > now);
        self.discovered.retain(|_, d| now.saturating_sub(d.last_seen) <= DISCOVERY_STALE_MS);
        if self.active_invite.as_ref().is_some_and(|inv| inv.expires_at <= now || inv.attempts >= INVITE_MAX_ATTEMPTS) {
            self.active_invite = None;
        }
        self.invite_challenges.retain(|_, c| c.created_at.elapsed() <= Duration::from_secs(CHALLENGE_TTL_SECS));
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

    /// Processes a received UDP multicast discovery beacon.
    ///
    /// Security rule: unsigned beacons (or beacons with invalid signatures) NEVER overwrite paired
    /// peer public keys, identities, or routes (`PeerRecord.addrs`).
    pub fn handle_beacon(&mut self, beacon: DiscoveryBeacon) {
        if beacon.v != WIRE_VERSION || beacon.peer_id.is_empty() || beacon.peer_id == self.identity.peer_id {
            return;
        }
        if self.is_revoked_peer(Some(&beacon.peer_id), None, None) {
            return;
        }

        let now = now_ms();
        if let Some(paired) = self.peers.peers.iter_mut().find(|p| p.peer_id == beacon.peer_id) {
            // Only accept authenticated beacons for already-paired peers; NEVER overwrite keys or addrs.
            let Some(sig) = beacon.sig.as_deref() else {
                return;
            };
            let sig_input =
                beacon_sig_bytes(beacon.v, &beacon.peer_id, &beacon.addrs, beacon.port, beacon.ts_ms, beacon.leaving);
            if verify_b64(&paired.ed25519_pk, "duolo-lan/beacon/v1", &sig_input, sig).is_err() {
                return;
            }
            if beacon.leaving {
                self.online_peers.remove(&paired.peer_id);
            } else {
                self.online_peers.insert(paired.peer_id.clone());
                paired.last_seen = now;
            }
            self.emit(LanEvent::StateChanged);
            return;
        }

        if beacon.leaving {
            if self.discovered.remove(&beacon.peer_id).is_some() {
                self.emit(LanEvent::StateChanged);
            }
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
        let changed = self.discovered.get(&beacon.peer_id) != Some(&entry);
        self.discovered.insert(beacon.peer_id.clone(), entry.clone());
        if changed {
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
        let copy_text = format!("{addrs_joined} {code}");
        let qr_payload = format!("duolo-lan://invite?addrs={addrs_joined}&code={code}");
        let qr_svg = QrCode::new(qr_payload.as_bytes())
            .map(|qr| qr.render::<svg::Color<'_>>().min_dimensions(180, 180).build())
            .unwrap_or_default();

        let active =
            ActiveInvite { invite_id, code, addrs, copy_text, qr_payload, qr_svg, created_at, expires_at, attempts: 0 };
        let view = active.to_view();
        self.active_invite = Some(active);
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
                    self.emit(LanEvent::StateChanged);
                    return Err((403, "invite_locked", "invite locked after too many failed attempts".into()));
                }
            }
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

        // Single-use invite consumed!
        self.active_invite = None;
        let peer = PeerRecord {
            peer_id: proof.peer_id.clone(),
            display_name: proof.display_name,
            bio: proof.bio,
            ed25519_pk: proof.ed25519_pk,
            x25519_pk: proof.x25519_pk,
            addrs: proof.addrs,
            paired_at: now,
            last_seen: now,
            online: true,
            tx_seq: 0,
            rx_high_seq: 0,
        };
        self.upsert_paired_peer(peer)?;

        let accepted = InviteRedeemAccepted {
            v: WIRE_VERSION,
            accepted: true,
            display_name: self.config.display_name.clone(),
            bio: self.config.bio.clone(),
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
        self.emit(LanEvent::PairRequested(view));

        let resp_ts = now_ms();
        let my_addrs = self.advertised_addrs();
        let my_port = self.listen_port.unwrap_or(0);
        let ack_sig_bytes = pair_challenge_sig_bytes(
            &req.request_id,
            &self.identity.peer_id,
            self.identity.ed25519_pk_b64(),
            self.identity.x25519_pk_b64(),
            &req.from_peer_id,
            &req.nonce,
            &nonce_b,
            resp_ts,
        );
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
        if decision.v != WIRE_VERSION {
            return Err((400, "bad_version", "unsupported wire version".into()));
        }
        let Some(pending) = self.pair_requests.get(&decision.request_id).cloned() else {
            return Err((404, "not_found", "pair request not found".into()));
        };
        if pending.view.peer_id != decision.from_peer_id {
            return Err((403, "signature_invalid", "peer mismatch".into()));
        }
        if self.is_revoked_peer(Some(&pending.view.peer_id), Some(&pending.ed25519_pk), Some(&pending.x25519_pk)) {
            return Err((403, "revoked", "peer key is revoked".into()));
        }
        let sig_bytes =
            pair_decision_sig_bytes(&decision.request_id, &decision.from_peer_id, decision.accepted, decision.ts_ms);
        if verify_b64(&pending.ed25519_pk, "duolo-lan/pair-decision/v1", &sig_bytes, &decision.sig).is_err() {
            return Err((403, "signature_invalid", "invalid decision signature".into()));
        }

        self.pair_requests.remove(&decision.request_id);
        if decision.accepted {
            let now = now_ms();
            let addrs = if decision.addrs.is_empty() { pending.view.addrs.clone() } else { decision.addrs };
            let peer = PeerRecord {
                peer_id: pending.view.peer_id,
                display_name: pending.view.display_name,
                bio: pending.view.bio,
                ed25519_pk: pending.ed25519_pk,
                x25519_pk: pending.x25519_pk,
                addrs,
                paired_at: now,
                last_seen: now,
                online: true,
                tx_seq: 0,
                rx_high_seq: 0,
            };
            self.upsert_paired_peer(peer)?;
        } else {
            self.emit(LanEvent::StateChanged);
        }
        Ok(())
    }

    pub fn upsert_paired_peer(&mut self, peer: PeerRecord) -> Result<(), (u16, &'static str, String)> {
        if self.is_revoked_peer(Some(&peer.peer_id), Some(&peer.ed25519_pk), Some(&peer.x25519_pk)) {
            return Err((403, "revoked", "peer key is revoked".into()));
        }
        self.discovered.remove(&peer.peer_id);
        self.online_peers.insert(peer.peer_id.clone());
        if let Some(existing) = self.peers.peers.iter_mut().find(|p| p.peer_id == peer.peer_id) {
            *existing = peer.clone();
        } else {
            self.peers.peers.push(peer.clone());
        }
        save_peers(&self.paths.peers_file(), &self.peers)
            .map_err(|e| (500, "io_error", format!("failed to persist peers: {e}")))?;
        self.emit(LanEvent::PeerPaired(peer));
        Ok(())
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
        let payload = self
            .identity
            .open_envelope(env, &peer.ed25519_pk, &peer.x25519_pk)
            .map_err(|e| (403, "signature_invalid", e.to_string()))?;
        Ok((peer, payload))
    }

    pub fn record_inbound_message(
        &mut self,
        env: &EncryptedEnvelope,
        payload: PlainPayload,
        downloaded_file: Option<(String, u64, String, String)>,
    ) -> Result<(&'static str, Option<LanExchange>), LanError> {
        let now = now_ms();
        if !self.dedup.insert(&env.from_peer_id, &env.message_id, now) {
            return Ok(("duplicate", None));
        }
        save_dedup(&self.paths.dedup_file(), &self.dedup)?;

        if let Some(peer) = self.peers.peers.iter_mut().find(|p| p.peer_id == env.from_peer_id) {
            peer.last_seen = now;
            peer.rx_high_seq = peer.rx_high_seq.max(env.counter);
            self.online_peers.insert(peer.peer_id.clone());
            save_peers(&self.paths.peers_file(), &self.peers)?;
        }

        let (file_name, file_size, file_sha256, file_path) = match downloaded_file {
            Some((name, size, sha, path)) => (Some(name), Some(size), Some(sha), Some(path)),
            None => (None, None, None, None),
        };
        let exchange = LanExchange {
            id: env.message_id.clone(),
            peer_id: env.from_peer_id.clone(),
            direction: ExchangeDirection::Inbound,
            kind: payload.kind,
            text: payload.text,
            project_id: payload.project_id,
            reply_to_id: payload.reply_to_id,
            created_at: now,
            status: DeliveryStatus::Received,
            error: None,
            file_name,
            file_size,
            file_sha256,
            file_path,
            triage_status: TriageStatus::None,
            draft_reply: None,
            redaction_warnings: Vec::new(),
            triage_error: None,
        };
        self.exchanges.exchanges.push(exchange.clone());
        save_exchanges(&self.paths.exchanges_file(), &self.exchanges)?;
        self.emit(LanEvent::ExchangeAdded(exchange.clone()));
        Ok(("delivered", Some(exchange)))
    }

    pub fn unpair_peer(&mut self, peer_id: &str) -> Result<LanSnapshot, LanError> {
        let Some(idx) = self.peers.peers.iter().position(|p| p.peer_id == peer_id) else {
            return Err(LanError::PeerNotFound(peer_id.to_string()));
        };
        let removed = self.peers.peers.remove(idx);
        let now = now_ms();
        self.revoked.add(&removed, now);
        self.online_peers.remove(peer_id);
        self.discovered.remove(peer_id);
        self.pair_requests.retain(|_, req| req.view.peer_id != peer_id);

        let mut cancelled_ids = Vec::new();
        self.outbox.items.retain(|item| {
            if item.peer_id == peer_id {
                cancelled_ids.push(item.id.clone());
                false
            } else {
                true
            }
        });
        for ex in &mut self.exchanges.exchanges {
            if cancelled_ids.contains(&ex.id) && ex.status != DeliveryStatus::Delivered {
                ex.status = DeliveryStatus::Failed;
                ex.error = Some("peer unpaired".into());
            }
        }

        save_revoked(&self.paths.revoked_file(), &self.revoked)?;
        save_peers(&self.paths.peers_file(), &self.peers)?;
        save_outbox(&self.paths.outbox_file(), &self.outbox)?;
        save_exchanges(&self.paths.exchanges_file(), &self.exchanges)?;

        self.emit(LanEvent::PeerUnpaired { peer_id: peer_id.to_string() });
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

    pub fn enqueue_outbox(&mut self, item: OutboxItem, exchange: LanExchange) -> Result<(), LanError> {
        self.outbox.items.push(item);
        self.exchanges.exchanges.push(exchange.clone());
        save_outbox(&self.paths.outbox_file(), &self.outbox)?;
        save_exchanges(&self.paths.exchanges_file(), &self.exchanges)?;
        self.emit(LanEvent::ExchangeAdded(exchange));
        Ok(())
    }

    pub fn set_exchange_triage(
        &mut self,
        exchange_id: &str,
        status: TriageStatus,
        draft_reply: Option<String>,
        redaction_warnings: Vec<String>,
        triage_error: Option<String>,
    ) -> Result<LanExchange, LanError> {
        let Some(ex) = self.exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id) else {
            return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
        };
        ex.triage_status = status;
        ex.draft_reply = draft_reply;
        ex.redaction_warnings = redaction_warnings;
        ex.triage_error = triage_error;
        let updated = ex.clone();
        save_exchanges(&self.paths.exchanges_file(), &self.exchanges)?;
        self.emit(LanEvent::ExchangeUpdated(updated.clone()));
        Ok(updated)
    }

    pub fn dismiss_exchange(&mut self, exchange_id: &str) -> Result<LanSnapshot, LanError> {
        let Some(ex) = self.exchanges.exchanges.iter_mut().find(|e| e.id == exchange_id) else {
            return Err(LanError::ExchangeNotFound(exchange_id.to_string()));
        };
        ex.triage_status = TriageStatus::Dismissed;
        save_exchanges(&self.paths.exchanges_file(), &self.exchanges)?;
        self.emit(LanEvent::StateChanged);
        Ok(self.snapshot())
    }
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn pair_challenge_sig_bytes(
    request_id: &str,
    responder_peer_id: &str,
    ed25519_pk: &str,
    x25519_pk: &str,
    initiator_peer_id: &str,
    nonce_a: &str,
    nonce_b: &str,
    ts_ms: u64,
) -> Vec<u8> {
    format!(
        "{request_id}\n{responder_peer_id}\n{ed25519_pk}\n{x25519_pk}\n{initiator_peer_id}\n{nonce_a}\n{nonce_b}\n{ts_ms}"
    )
    .into_bytes()
}

pub(crate) fn pair_decision_sig_bytes(request_id: &str, from_peer_id: &str, accepted: bool, ts_ms: u64) -> Vec<u8> {
    format!("{request_id}\n{from_peer_id}\n{}\n{ts_ms}", u8::from(accepted)).into_bytes()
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

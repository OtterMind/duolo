//! Host lifecycle, IPC views, outbound bot actions, and isolated read-only triage for `duolo-lan`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use duolo_core::{t, tf, Paths, Risk, State, UserError};
use duolo_engine::actions::{Action, Described};
use duolo_engine::lan_triage::{investigate, TriageRequest};
use duolo_engine::Engine;
use duolo_lan::{
    DeliveryStatus, DiscoveredPeer, ExchangeDirection, ExchangeKind, LanError, LanEvent, LanExchange,
    LanInviteView as RawInvite, LanMutationResult, LanOptions, LanService, LanSnapshot as RawSnapshot,
    PairRequestDirection, PairRequestView, PeerRecord, TriageStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::HostState;

type UpdateCallback = Arc<dyn Fn() + Send + Sync>;

fn invoke_callbacks(callbacks: &Mutex<Vec<UpdateCallback>>) {
    let list = callbacks.lock().unwrap_or_else(|p| p.into_inner()).clone();
    for cb in list {
        cb();
    }
}

/// Long-lived host wrapper around [`LanService`].
///
/// Lazy opt-in: initializes on demand or at startup only if `lan.json` has `enabled: true`
/// or `peers.json` has paired peers, and binds zero TCP/UDP sockets when `enabled == false`.
pub struct LanHost {
    paths: Paths,
    service: OnceLock<Arc<LanService>>,
    init_lock: Mutex<()>,
    callbacks: Arc<Mutex<Vec<UpdateCallback>>>,
    discovered_cache: Arc<Mutex<HashMap<String, DiscoveredPeer>>>,
    offline_revision: AtomicU64,
}

impl std::fmt::Debug for LanHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanHost").field("initialized", &self.service.get().is_some()).finish_non_exhaustive()
    }
}

impl LanHost {
    pub fn new(paths: Paths) -> Self {
        Self {
            paths,
            service: OnceLock::new(),
            init_lock: Mutex::new(()),
            callbacks: Arc::new(Mutex::new(Vec::new())),
            discovered_cache: Arc::new(Mutex::new(HashMap::new())),
            offline_revision: AtomicU64::new(0),
        }
    }

    /// Registers a push notification listener invoked whenever `LanService` emits a [`LanEvent`].
    pub fn add_listener(&self, cb: UpdateCallback) {
        self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).push(cb);
    }

    fn notify_listeners(&self) {
        invoke_callbacks(&self.callbacks);
    }

    /// Returns true if `lan.json` has `enabled: true`.
    fn config_enabled(&self) -> bool {
        let cfg_path = self.paths.lan_dir().join("lan.json");
        std::fs::read(&cfg_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<duolo_lan::LanConfig>(&b).ok())
            .is_some_and(|c| c.enabled)
    }

    /// Returns true if `lan.json` has `enabled: true` or `peers.json` has paired peers.
    pub fn should_warm(&self) -> bool {
        let lan_dir = self.paths.lan_dir();
        let peers_path = lan_dir.join("peers.json");
        let has_peers = std::fs::read(&peers_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("peers").and_then(Value::as_array).map(|a| !a.is_empty()))
            .unwrap_or(false);
        self.config_enabled() || has_peers
    }

    /// Starts `LanService` automatically at host boot only if LAN was previously enabled or paired peers exist.
    pub fn warm_if_enabled(&self) {
        if self.should_warm() {
            if let Err(err) = self.service() {
                eprintln!("lan: failed to warm service: {err:#}");
            }
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.service.get().is_some()
    }

    fn sync_discovered_cache(&self, discovered: &[DiscoveredPeer]) {
        let mut cache = self.discovered_cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.clear();
        for peer in discovered {
            cache.insert(peer.peer_id.clone(), peer.clone());
        }
    }

    /// Reads cached discovered peers without calling `LanService::snapshot()` (which probes `ifconfig`).
    /// Safe to call under the `Engine` lock (`held::slow_calls() == 0`).
    fn cached_discovered(&self) -> Vec<DiscoveredPeer> {
        let Some(svc) = self.service.get() else {
            return Vec::new();
        };
        if !svc.config().enabled {
            self.discovered_cache.lock().unwrap_or_else(|p| p.into_inner()).clear();
            return Vec::new();
        }
        self.discovered_cache.lock().unwrap_or_else(|p| p.into_inner()).values().cloned().collect()
    }

    /// Returns a snapshot without starting `LanService` when LAN is disabled and has no paired peers.
    fn snapshot_lazy(&self) -> Result<RawSnapshot> {
        if let Some(svc) = self.service.get() {
            let snap = svc.snapshot();
            self.sync_discovered_cache(&snap.discovered);
            return Ok(snap);
        }
        if self.should_warm() {
            let snap = self.service()?.snapshot();
            self.sync_discovered_cache(&snap.discovered);
            return Ok(snap);
        }
        let mut snap = map_lan_err(duolo_lan::read_readonly_snapshot(&self.paths.lan_dir()))?;
        snap.revision = snap.revision.max(self.offline_revision.load(Ordering::SeqCst));
        Ok(snap)
    }

    /// Returns the running [`LanService`], starting it lazily on first access.
    pub fn service(&self) -> Result<Arc<LanService>> {
        if let Some(svc) = self.service.get() {
            return Ok(svc.clone());
        }
        let _guard = self.init_lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(svc) = self.service.get() {
            return Ok(svc.clone());
        }
        let svc =
            Arc::new(LanService::start(LanOptions::new(self.paths.lan_dir())).context("failed to start LAN service")?);
        let callbacks = self.callbacks.clone();
        let discovered_cache = self.discovered_cache.clone();
        svc.on_event(move |event: LanEvent| {
            if let LanEvent::PeerDiscovered(peer) = &event {
                discovered_cache.lock().unwrap_or_else(|p| p.into_inner()).insert(peer.peer_id.clone(), peer.clone());
            }
            invoke_callbacks(&callbacks);
        });
        let _ = self.service.set(svc.clone());
        Ok(svc)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanSnapshotView {
    #[serde(default)]
    pub instance_id: String,
    #[serde(default)]
    pub revision: u64,
    pub enabled: bool,
    pub online: bool,
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub allowed_projects: Vec<String>,
    pub listen_port: Option<u16>,
    pub candidate_ips: Vec<String>,
    pub peers: Vec<LanPeerView>,
    pub discovered: Vec<LanDiscoveredPeerView>,
    pub incoming_pair_requests: Vec<LanPairRequestView>,
    pub exchanges: Vec<LanExchangeView>,
    pub active_invite: Option<LanInviteView>,
    pub pending_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanPeerView {
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub online: bool,
    pub addrs: Vec<String>,
    #[serde(default)]
    pub manual_addrs: Vec<String>,
    pub paired_at: u64,
    pub last_seen: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanDiscoveredPeerView {
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub addrs: Vec<String>,
    pub port: u16,
    pub last_seen: u64,
    pub already_paired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanPairRequestView {
    pub request_id: String,
    pub peer_id: String,
    pub display_name: String,
    pub bio: String,
    pub addr: String,
    pub sas_code: String,
    pub created_at: u64,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanPairingChallenge {
    pub request_id: String,
    pub peer_id: String,
    pub display_name: String,
    pub addr: String,
    pub sas_code: String,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanInviteView {
    pub invite_id: String,
    pub payload: String,
    pub addrs: Vec<String>,
    pub code: String,
    pub qr_svg: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub attempts_left: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanExchangeView {
    pub exchange_id: String,
    pub peer_id: String,
    pub peer_name: String,
    pub direction: String,
    pub kind: String,
    pub text: String,
    pub project_id: Option<String>,
    pub reply_to_id: Option<String>,
    pub created_at: u64,
    pub delivery_status: String,
    pub delivery_error: Option<String>,
    #[serde(default)]
    pub delivery_error_code: Option<String>,
    pub file_name: Option<String>,
    pub file_size: Option<u64>,
    pub file_path: Option<String>,
    pub file_sha256: Option<String>,
    pub triage_status: String,
    pub draft_reply: Option<String>,
    pub redaction_warnings: Vec<String>,
    pub triage_error: Option<String>,
    #[serde(default)]
    pub triage_error_code: Option<String>,
    #[serde(default)]
    pub triage_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanMutationReceipt {
    pub instance_id: String,
    pub revision: u64,
    pub exchange: LanExchangeView,
    pub related_exchange: Option<LanExchangeView>,
}

fn peer_view(p: PeerRecord) -> LanPeerView {
    LanPeerView {
        peer_id: p.peer_id,
        display_name: p.display_name,
        bio: p.bio,
        online: p.online,
        addrs: p.addrs,
        manual_addrs: p.manual_addrs,
        paired_at: p.paired_at,
        last_seen: (p.last_seen > 0).then_some(p.last_seen),
    }
}

fn discovered_view(d: DiscoveredPeer) -> LanDiscoveredPeerView {
    LanDiscoveredPeerView {
        peer_id: d.peer_id,
        display_name: d.display_name,
        bio: d.bio,
        addrs: d.addrs,
        port: d.port,
        last_seen: d.last_seen,
        already_paired: d.already_paired,
    }
}

fn pair_request_view(r: PairRequestView) -> LanPairRequestView {
    LanPairRequestView {
        request_id: r.request_id,
        peer_id: r.peer_id,
        display_name: r.display_name,
        bio: r.bio,
        addr: r.addr,
        sas_code: r.sas_code,
        created_at: r.created_at,
        expires_at: r.expires_at,
    }
}

fn invite_view(inv: RawInvite) -> LanInviteView {
    LanInviteView {
        invite_id: inv.invite_id,
        payload: inv.copy_text,
        addrs: inv.addrs,
        code: inv.code,
        qr_svg: inv.qr_svg,
        created_at: inv.created_at,
        expires_at: inv.expires_at,
        attempts_left: inv.attempts_remaining,
    }
}

fn direction_str(d: ExchangeDirection) -> &'static str {
    match d {
        ExchangeDirection::Inbound => "inbound",
        ExchangeDirection::Outbound => "outbound",
    }
}

fn delivery_str(s: DeliveryStatus) -> &'static str {
    match s {
        DeliveryStatus::Queued => "queued",
        DeliveryStatus::Sending => "sending",
        DeliveryStatus::Delivered => "delivered",
        DeliveryStatus::Failed => "failed",
        DeliveryStatus::Received => "received",
    }
}

fn triage_str(s: TriageStatus) -> &'static str {
    match s {
        TriageStatus::None => "none",
        TriageStatus::Running => "running",
        TriageStatus::Ready => "ready",
        TriageStatus::Sent => "sent",
        TriageStatus::Dismissed => "dismissed",
        TriageStatus::Failed => "failed",
    }
}

fn exchange_view(ex: LanExchange, peer_names: &HashMap<String, String>) -> LanExchangeView {
    let peer_name = peer_names.get(&ex.peer_id).cloned().unwrap_or_else(|| ex.peer_id.clone());
    LanExchangeView {
        exchange_id: ex.id,
        peer_id: ex.peer_id,
        peer_name,
        direction: direction_str(ex.direction).to_string(),
        kind: ex.kind.as_str().to_string(),
        text: ex.text,
        project_id: ex.project_id,
        reply_to_id: ex.reply_to_id,
        created_at: ex.created_at,
        delivery_status: delivery_str(ex.status).to_string(),
        delivery_error: ex.error,
        delivery_error_code: ex.error_code,
        file_name: ex.file_name,
        file_size: ex.file_size,
        file_path: ex.file_path,
        file_sha256: ex.file_sha256,
        triage_status: triage_str(ex.triage_status).to_string(),
        draft_reply: ex.draft_reply,
        redaction_warnings: ex.redaction_warnings,
        triage_error: ex.triage_error,
        triage_error_code: ex.triage_error_code,
        triage_generation: ex.triage_generation,
    }
}

fn truncate_utf8_bytes(s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

const MAX_RECEIPT_TRIAGE_ERROR_BYTES: usize = 4 * 1024;

fn bound_receipt_exchange(mut ex: LanExchangeView) -> LanExchangeView {
    if ex.text.len() > duolo_lan::MAX_TEXT_BYTES {
        ex.text = truncate_utf8_bytes(ex.text, duolo_lan::MAX_TEXT_BYTES);
    }
    if let Some(draft) = ex.draft_reply {
        ex.draft_reply = Some(truncate_utf8_bytes(draft, duolo_lan::MAX_TEXT_BYTES));
    }
    if let Some(err) = ex.triage_error {
        ex.triage_error = Some(truncate_utf8_bytes(err, MAX_RECEIPT_TRIAGE_ERROR_BYTES));
    }
    ex
}

fn mutation_receipt(svc: &LanService, res: LanMutationResult) -> LanMutationReceipt {
    let peer_names = peer_names_map(svc);
    LanMutationReceipt {
        instance_id: res.instance_id,
        revision: res.revision,
        exchange: bound_receipt_exchange(exchange_view(res.exchange, &peer_names)),
        related_exchange: res.related_exchange.map(|ex| bound_receipt_exchange(exchange_view(ex, &peer_names))),
    }
}

fn snapshot_view(raw: RawSnapshot) -> LanSnapshotView {
    let peer_names: HashMap<String, String> =
        raw.peers.iter().map(|p| (p.peer_id.clone(), p.display_name.clone())).collect();
    let incoming_pair_requests: Vec<LanPairRequestView> = raw
        .pair_requests
        .into_iter()
        .filter(|r| r.direction == PairRequestDirection::Incoming)
        .map(pair_request_view)
        .collect();
    let pending_exchanges = raw
        .exchanges
        .iter()
        .filter(|e| {
            e.direction == ExchangeDirection::Inbound
                && e.kind == ExchangeKind::Ask
                && !matches!(e.triage_status, TriageStatus::Sent | TriageStatus::Dismissed)
        })
        .count();
    let pending_count = incoming_pair_requests.len() + pending_exchanges;
    LanSnapshotView {
        instance_id: raw.instance_id,
        revision: raw.revision,
        enabled: raw.enabled,
        online: raw.online,
        peer_id: raw.card.peer_id,
        display_name: raw.card.display_name,
        bio: raw.card.bio,
        allowed_projects: raw.allowed_projects,
        listen_port: raw.card.port,
        candidate_ips: raw.card.candidate_ips,
        peers: raw.peers.into_iter().map(peer_view).collect(),
        discovered: raw.discovered.into_iter().map(discovered_view).collect(),
        incoming_pair_requests,
        exchanges: raw.exchanges.into_iter().map(|e| exchange_view(e, &peer_names)).collect(),
        active_invite: raw.active_invite.map(invite_view),
        pending_count,
    }
}

/// Maps user-actionable [`LanError`] variants into localized [`UserError`] values.
pub(crate) fn lan_user_error(err: &LanError) -> Option<UserError> {
    match err {
        LanError::Disabled => Some(UserError::LanDisabled),
        LanError::AlreadyRunning(_) => Some(UserError::LanAlreadyRunning),
        LanError::PeerNotFound(peer) => Some(UserError::LanPeerNotFound { peer: peer.clone() }),
        LanError::PeerRevoked(peer) => Some(UserError::LanPeerRevoked { peer: peer.clone() }),
        LanError::PeerUnreachable(peer) => Some(UserError::LanPeerUnreachable { peer: peer.clone() }),
        LanError::InvalidAddress(detail) => Some(UserError::LanInvalidAddress { detail: detail.clone() }),
        LanError::InvalidInvite(detail) => Some(UserError::LanInvalidInvite { detail: detail.clone() }),
        LanError::InviteExpired => Some(UserError::LanInviteExpired),
        LanError::InviteLocked => Some(UserError::LanInviteLocked),
        LanError::InvalidCode => Some(UserError::LanInvalidCode),
        LanError::PairRequestNotFound(request) => Some(UserError::LanPairRequestNotFound { request: request.clone() }),
        LanError::SignatureInvalid => Some(UserError::LanSignatureInvalid),
        LanError::ChecksumMismatch => Some(UserError::LanChecksumMismatch),
        LanError::InvalidFileName(name) => Some(UserError::InvalidFileName { name: name.clone() }),
        LanError::FileTooLarge { size, max } => Some(UserError::LanFileTooLarge { size: *size, max: *max }),
        LanError::TextTooLarge { size, max } => Some(UserError::LanTextTooLarge { size: *size, max: *max }),
        LanError::ExchangeNotFound(exchange) => Some(UserError::LanExchangeNotFound { exchange: exchange.clone() }),
        LanError::ExchangeResolved(exchange) => Some(UserError::LanExchangeResolved { exchange: exchange.clone() }),
        LanError::ExchangeStaleGeneration(exchange) => {
            Some(UserError::LanExchangeStaleGeneration { exchange: exchange.clone() })
        }
        LanError::CryptoFailed(_) | LanError::Transport(_) | LanError::Io(_) | LanError::Other(_) => None,
    }
}

fn map_lan_err<T>(res: std::result::Result<T, LanError>) -> Result<T> {
    res.map_err(|err| lan_user_error(&err).map_or_else(|| anyhow::Error::new(err), Into::into))
}

fn peer_names_map(svc: &LanService) -> HashMap<String, String> {
    svc.snapshot().peers.into_iter().map(|p| (p.peer_id, p.display_name)).collect()
}

pub fn status(host: &HostState) -> Result<LanSnapshotView> {
    Ok(snapshot_view(host.lan.snapshot_lazy()?))
}

pub fn set_enabled(host: &HostState, enabled: bool) -> Result<LanSnapshotView> {
    Ok(snapshot_view(map_lan_err(host.lan.service()?.set_enabled(enabled))?))
}

pub fn update_profile(
    host: &HostState,
    display_name: String,
    bio: String,
    allowed_projects: Vec<String>,
) -> Result<LanSnapshotView> {
    update_profile_with_lan(&host.lan, host.paths(), None, Some(display_name), Some(bio), Some(allowed_projects))
}

fn update_profile_with_lan(
    lan: &LanHost,
    paths: &Paths,
    enabled: Option<bool>,
    display_name: Option<String>,
    bio: Option<String>,
    allowed_projects: Option<Vec<String>>,
) -> Result<LanSnapshotView> {
    let has_profile_fields = display_name.is_some() || bio.is_some() || allowed_projects.is_some();

    if enabled != Some(true) && !lan.is_initialized() && (!lan.should_warm() || !lan.config_enabled()) {
        if !has_profile_fields {
            return Ok(snapshot_view(lan.snapshot_lazy()?));
        }
        let current = map_lan_err(duolo_lan::read_readonly_snapshot(&paths.lan_dir()))?;
        let next_name = display_name.clone().unwrap_or(current.card.display_name);
        let next_bio = bio.clone().unwrap_or(current.card.bio);
        let next_projects = allowed_projects.clone().unwrap_or(current.allowed_projects);
        match duolo_lan::update_disabled_config(&paths.lan_dir(), next_name, next_bio, next_projects) {
            Ok(mut snap) => {
                let rev = lan.offline_revision.fetch_add(1, Ordering::SeqCst) + 1;
                snap.revision = snap.revision.max(rev);
                lan.notify_listeners();
                return Ok(snapshot_view(snap));
            }
            // If lan.json was externally enabled after checking disk, fall through to service().
            Err(LanError::AlreadyRunning(_)) if lan.config_enabled() => {}
            Err(err) => return Err(map_lan_err::<RawSnapshot>(Err(err)).unwrap_err()),
        }
    }

    let svc = lan.service()?;
    let mut latest = if has_profile_fields {
        let cur = svc.config();
        let next_name = display_name.unwrap_or(cur.display_name);
        let next_bio = bio.unwrap_or(cur.bio);
        let next_projects = allowed_projects.unwrap_or(cur.allowed_projects);
        Some(map_lan_err(svc.update_profile(next_name, next_bio, next_projects))?)
    } else {
        None
    };
    if let Some(flag) = enabled {
        latest = Some(map_lan_err(svc.set_enabled(flag))?);
    }
    Ok(snapshot_view(latest.unwrap_or_else(|| svc.snapshot())))
}

pub fn create_invite(host: &HostState) -> Result<LanSnapshotView> {
    let svc = host.lan.service()?;
    let _ = map_lan_err(svc.create_invite())?;
    Ok(snapshot_view(svc.snapshot()))
}

pub fn redeem_invite(host: &HostState, payload: String, code: Option<String>) -> Result<LanSnapshotView> {
    Ok(snapshot_view(map_lan_err(host.lan.service()?.redeem_invite(payload, code))?))
}

pub fn request_pair(host: &HostState, peer_id: String, addr: String) -> Result<LanPairingChallenge> {
    let req = map_lan_err(host.lan.service()?.request_pair(peer_id, addr))?;
    Ok(LanPairingChallenge {
        request_id: req.request_id,
        peer_id: req.peer_id,
        display_name: req.display_name,
        addr: req.addr,
        sas_code: req.sas_code,
        expires_at: req.expires_at,
    })
}

pub fn respond_pair(host: &HostState, request_id: String, accept: bool) -> Result<LanSnapshotView> {
    Ok(snapshot_view(map_lan_err(host.lan.service()?.respond_pair(request_id, accept))?))
}

pub fn update_peer_addr(host: &HostState, peer_id: String, addr: String) -> Result<LanSnapshotView> {
    Ok(snapshot_view(map_lan_err(host.lan.service()?.update_peer_addr(&peer_id, addr))?))
}

pub fn unpair(host: &HostState, peer_id: String) -> Result<LanSnapshotView> {
    Ok(snapshot_view(map_lan_err(host.lan.service()?.unpair(&peer_id))?))
}

pub fn send_message(
    host: &HostState,
    peer_id: String,
    kind: String,
    text: String,
    project_id: Option<String>,
    reply_to_id: Option<String>,
) -> Result<LanMutationReceipt> {
    let svc = host.lan.service()?;
    let parsed_kind = match ExchangeKind::parse(&kind) {
        ExchangeKind::Unknown => return Err(UserError::LanInvalidExchangeKind { kind }.into()),
        other => other,
    };
    let res = map_lan_err(svc.send_message(&peer_id, parsed_kind, text, project_id, reply_to_id))?;
    Ok(mutation_receipt(&svc, res))
}

pub fn send_file(host: &HostState, peer_id: String, path: String) -> Result<LanMutationReceipt> {
    let svc = host.lan.service()?;
    let res = map_lan_err(svc.send_file(&peer_id, Path::new(&path)))?;
    Ok(mutation_receipt(&svc, res))
}

/// Runs an isolated, ephemeral, read-only triage session for an inbound peer exchange.
///
/// Produces an editable `draft_reply` plus local secret/path `redaction_warnings`; never
/// auto-sends a reply, never creates visible tasks or git worktrees, and never injects
/// peer content into the main Duolo Bot conversation.
pub fn investigate_exchange(host: &HostState, exchange_id: String) -> Result<LanSnapshotView> {
    // Refresh enabled-package snapshot outside the Engine lock (P1-13).
    host.refresh_packages();
    let svc = host.lan.service()?;
    let (ex, generation) = map_lan_err(svc.begin_triage(&exchange_id))?;
    let config = svc.config();
    let names = peer_names_map(&svc);
    let peer_name = names.get(&ex.peer_id).cloned().unwrap_or_else(|| ex.peer_id.clone());

    let req = TriageRequest {
        peer_id: ex.peer_id.clone(),
        peer_name,
        kind: ex.kind.as_str().to_string(),
        text: ex.text.clone(),
        project_id: ex.project_id.clone(),
        allowed_projects: config.allowed_projects,
    };

    match investigate(&host.engine, &req) {
        Ok(outcome) => {
            let updated = map_lan_err(svc.finish_triage(
                &exchange_id,
                generation,
                TriageStatus::Ready,
                Some(outcome.draft_reply),
                outcome.redaction_warnings,
                None,
            ))?;
            if updated.is_none() && svc.get_exchange(&exchange_id).is_none() {
                return Err(UserError::LanExchangeNotFound { exchange: exchange_id }.into());
            }
            Ok(snapshot_view(svc.snapshot()))
        }
        Err(err) => {
            let detail = duolo_core::error::describe(&err);
            let _ = svc.finish_triage(
                &exchange_id,
                generation,
                TriageStatus::Failed,
                ex.draft_reply,
                ex.redaction_warnings,
                Some(detail),
            );
            Err(err)
        }
    }
}

pub fn send_draft_reply(
    host: &HostState,
    exchange_id: String,
    text: String,
    expected_generation: Option<u64>,
) -> Result<LanMutationReceipt> {
    let svc = host.lan.service()?;
    let res = map_lan_err(svc.send_draft_reply(&exchange_id, text, expected_generation))?;
    Ok(mutation_receipt(&svc, res))
}

pub fn dismiss_exchange(
    host: &HostState,
    exchange_id: String,
    expected_generation: Option<u64>,
) -> Result<LanMutationReceipt> {
    let svc = host.lan.service()?;
    let res = map_lan_err(svc.dismiss_exchange(&exchange_id, expected_generation))?;
    Ok(mutation_receipt(&svc, res))
}

/// Registers `lan.peers`, `lan.profile`, `lan.invite`, `lan.pair`, `lan.ask`, `lan.reply`, and
/// `lan.send_file` on `engine`.
///
/// When `lan` is `Some`, action execution reuses the host's long-lived [`LanHost`].
/// When `lan` is `None` (standalone CLI process), `lan.peers` reads strictly read-only from
/// the running daemon or disk, and mutating actions forward to a reachable daemon or return
/// [`UserError::LanHostRequired`] without spawning a racing [`LanService`].
pub fn register_actions(engine: &mut Engine, lan: Option<Arc<LanHost>>) {
    engine.add_action(Arc::new(LanPeersAction { lan: lan.clone() }));
    engine.add_action(Arc::new(LanProfileAction { lan: lan.clone() }));
    engine.add_action(Arc::new(LanInviteAction { lan: lan.clone() }));
    engine.add_action(Arc::new(LanPairAction { lan: lan.clone() }));
    engine.add_action(Arc::new(LanAskAction { lan: lan.clone() }));
    engine.add_action(Arc::new(LanReplyAction { lan: lan.clone() }));
    engine.add_action(Arc::new(LanSendFileAction { lan }));
}

fn daemon_request(paths: &Paths, method: &str, params: &Value) -> Result<Option<Value>> {
    #[cfg(unix)]
    {
        Ok(crate::daemon::request(paths, method, params)?)
    }
    #[cfg(not(unix))]
    {
        let _ = (paths, method, params);
        Ok(None)
    }
}

fn with_mutating_service<T>(
    lan: &Option<Arc<LanHost>>,
    engine: &Mutex<Engine>,
    on_host: impl FnOnce(&LanService) -> Result<T>,
    on_daemon: impl FnOnce(&Paths) -> Result<Option<T>>,
) -> Result<T> {
    if let Some(host_lan) = lan {
        let svc = host_lan.service()?;
        return on_host(&svc);
    }
    let paths = duolo_engine::held::lock(engine).paths().clone();
    if let Some(result) = on_daemon(&paths)? {
        return Ok(result);
    }
    Err(UserError::LanHostRequired.into())
}

fn invalid_action(kind: &str, detail: impl Into<String>) -> anyhow::Error {
    UserError::ActionInvalid { kind: kind.into(), detail: detail.into() }.into()
}

fn receipt_exchange_ids(val: Value) -> Result<(String, String)> {
    let receipt: LanMutationReceipt = serde_json::from_value(val)?;
    Ok((receipt.exchange.exchange_id, receipt.exchange.peer_id))
}

fn resolve_forwarded_file_path_from(raw: &str, cwd: &Path) -> String {
    let path = Path::new(raw);
    if path.is_absolute() {
        raw.to_string()
    } else {
        cwd.join(path).to_string_lossy().into_owned()
    }
}

fn resolve_forwarded_file_path(raw: &str) -> Result<String> {
    if Path::new(raw).is_absolute() {
        return Ok(raw.to_string());
    }
    let cwd = std::env::current_dir().context("cannot read the current directory")?;
    Ok(resolve_forwarded_file_path_from(raw, &cwd))
}

fn format_peers_summary(snap: &LanSnapshotView) -> Result<String> {
    let peers: Vec<Value> = snap
        .peers
        .iter()
        .map(|p| {
            serde_json::json!({
                "peerId": p.peer_id,
                "displayName": p.display_name,
                "bio": p.bio,
                "online": p.online,
                "addrs": p.addrs,
            })
        })
        .collect();
    let discovered: Vec<Value> = snap
        .discovered
        .iter()
        .map(|d| {
            serde_json::json!({
                "peerId": d.peer_id,
                "displayName": d.display_name,
                "bio": d.bio,
                "addrs": d.addrs,
                "port": d.port,
                "lastSeen": d.last_seen,
                "alreadyPaired": d.already_paired,
            })
        })
        .collect();
    let summary = serde_json::json!({
        "enabled": snap.enabled,
        "online": snap.online,
        "profile": {
            "peerId": snap.peer_id,
            "displayName": snap.display_name,
            "bio": snap.bio,
            "allowedProjects": snap.allowed_projects,
            "listenPort": snap.listen_port,
            "candidateIps": snap.candidate_ips,
        },
        "peers": peers,
        "discovered": discovered,
    });
    Ok(serde_json::to_string_pretty(&summary)?)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyParams {}

struct LanPeersAction {
    lan: Option<Arc<LanHost>>,
}

impl Action for LanPeersAction {
    fn kind(&self) -> &str {
        "lan.peers"
    }

    fn risk(&self) -> Risk {
        Risk::Read
    }

    fn guide(&self) -> &str {
        "Inspect local LAN card state (enabled, online, profile, allowedProjects), paired peers, and nearby discovered peers. Params: {}."
    }

    fn check(&self, _engine: &Engine, params: &Value) -> Result<()> {
        if params.is_null() {
            return Ok(());
        }
        serde_json::from_value::<EmptyParams>(params.clone())
            .map(|_| ())
            .map_err(|e| invalid_action(self.kind(), e.to_string()))
    }

    fn describe(&self, _state: &State, _params: &Value) -> Described {
        Described { title: t("action.lanPeersTitle"), detail: String::new(), task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        if !params.is_null() {
            serde_json::from_value::<EmptyParams>(params.clone())
                .map_err(|e| invalid_action(self.kind(), e.to_string()))?;
        }
        if let Some(host_lan) = &self.lan {
            let snap = snapshot_view(host_lan.snapshot_lazy()?);
            return format_peers_summary(&snap);
        }
        let paths = duolo_engine::held::lock(engine).paths().clone();
        if let Some(val) = daemon_request(&paths, "lan_status", &Value::Null)? {
            let snap: LanSnapshotView = serde_json::from_value(val)?;
            return format_peers_summary(&snap);
        }
        let snap = snapshot_view(map_lan_err(duolo_lan::read_readonly_snapshot(&paths.lan_dir()))?);
        format_peers_summary(&snap)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LanProfileParams {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default, alias = "displayName")]
    display_name: Option<String>,
    #[serde(default)]
    bio: Option<String>,
    #[serde(default, alias = "allowedProjects")]
    allowed_projects: Option<Vec<String>>,
}

impl LanProfileParams {
    fn read(kind: &str, params: &Value) -> Result<Self> {
        let p: Self = serde_json::from_value(params.clone()).map_err(|e| invalid_action(kind, e.to_string()))?;
        if p.enabled.is_none() && p.display_name.is_none() && p.bio.is_none() && p.allowed_projects.is_none() {
            return Err(invalid_action(
                kind,
                "provide at least one of \"enabled\", \"display_name\", \"bio\", or \"allowed_projects\"",
            ));
        }
        if p.display_name.as_deref().is_some_and(|s| s.trim().is_empty()) {
            return Err(invalid_action(kind, "\"display_name\" must not be empty"));
        }
        if let Some(projects) = &p.allowed_projects {
            if projects.iter().any(|id| id.trim().is_empty()) {
                return Err(invalid_action(kind, "project id in \"allowed_projects\" must not be empty"));
            }
        }
        Ok(p)
    }

    fn check(kind: &str, engine: &Engine, params: &Value) -> Result<Self> {
        let p = Self::read(kind, params)?;
        if let Some(projects) = &p.allowed_projects {
            for raw_id in projects {
                let project_id = duolo_core::ProjectId(raw_id.trim().to_string());
                engine.state().project(&project_id).ok_or(UserError::ProjectNotFound)?;
                if engine.state().bot_project.as_ref() == Some(&project_id) {
                    return Err(UserError::BotTask.into());
                }
            }
        }
        Ok(p)
    }
}

struct LanProfileAction {
    lan: Option<Arc<LanHost>>,
}

impl Action for LanProfileAction {
    fn kind(&self) -> &str {
        "lan.profile"
    }

    fn risk(&self) -> Risk {
        Risk::External
    }

    fn mandatory_approval(&self) -> bool {
        true
    }

    fn guide(&self) -> &str {
        "Update local LAN card visibility and profile settings (requires user approval). \
Params: {\"enabled\": <optional bool>, \"display_name\": <optional string>, \"bio\": <optional string>, \
\"allowed_projects\": <optional list of local project IDs>}."
    }

    fn check(&self, engine: &Engine, params: &Value) -> Result<()> {
        LanProfileParams::check(self.kind(), engine, params).map(|_| ())
    }

    fn describe(&self, state: &State, params: &Value) -> Described {
        let Ok(p) = LanProfileParams::read(self.kind(), params) else {
            return Described { title: self.kind().into(), ..Described::default() };
        };

        let home = duolo_core::process::home_dir();
        let mut warning_keys: Vec<String> = Vec::new();
        for text in [p.display_name.as_deref(), p.bio.as_deref()].into_iter().flatten() {
            for key in duolo_core::redact::lan_warnings(text, Some(&home)) {
                if !warning_keys.contains(&key) {
                    warning_keys.push(key);
                }
            }
        }

        let mut parts: Vec<String> = Vec::new();
        if !warning_keys.is_empty() {
            let translated: Vec<String> = warning_keys.iter().map(|k| t(k)).collect();
            parts.push(tf("action.lanProfileWarnings", &[("warnings", &translated.join("; "))]));
        }
        if let Some(enabled) = p.enabled {
            parts.push(t(if enabled { "action.lanProfileEnableOn" } else { "action.lanProfileEnableOff" }));
        }
        if let Some(name) = p.display_name.as_deref() {
            parts.push(tf("action.lanProfileName", &[("name", &name.trim())]));
        }
        if let Some(bio) = p.bio.as_deref() {
            let trimmed = bio.trim();
            if trimmed.is_empty() {
                parts.push(t("action.lanProfileBioCleared"));
            } else {
                parts.push(tf("action.lanProfileBio", &[("bio", &trimmed)]));
            }
        }
        if let Some(projects) = p.allowed_projects.as_ref() {
            if projects.is_empty() {
                parts.push(t("action.lanProfileProjectsNone"));
            } else {
                let labels: Vec<String> = projects
                    .iter()
                    .map(|raw| {
                        let id = raw.trim();
                        state
                            .project(&duolo_core::ProjectId(id.to_string()))
                            .map_or_else(|| id.to_string(), |proj| format!("{} ({id})", proj.name))
                    })
                    .collect();
                parts.push(tf("action.lanProfileProjects", &[("projects", &labels.join(", "))]));
            }
        }

        Described { title: t("action.lanProfileTitle"), detail: parts.join("\n"), task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let (p, paths) = {
            let engine = duolo_engine::held::lock(engine);
            let p = LanProfileParams::check(self.kind(), &engine, params)?;
            (p, engine.paths().clone())
        };
        let allowed_projects = p.allowed_projects.map(|list| {
            let mut unique = Vec::new();
            for raw in list {
                let trimmed = raw.trim().to_string();
                if !unique.contains(&trimmed) {
                    unique.push(trimmed);
                }
            }
            unique
        });

        let snap = if let Some(host_lan) = &self.lan {
            update_profile_with_lan(host_lan, &paths, p.enabled, p.display_name, p.bio, allowed_projects)?
        } else {
            let mut latest: Option<LanSnapshotView> = None;
            if p.display_name.is_some() || p.bio.is_some() || allowed_projects.is_some() {
                let need_current = p.display_name.is_none() || p.bio.is_none() || allowed_projects.is_none();
                let current = if need_current {
                    let val = daemon_request(&paths, "lan_status", &Value::Null)?.ok_or(UserError::LanHostRequired)?;
                    Some(serde_json::from_value::<LanSnapshotView>(val)?)
                } else {
                    None
                };
                let next_name = p
                    .display_name
                    .unwrap_or_else(|| current.as_ref().map_or_else(String::new, |c| c.display_name.clone()));
                let next_bio = p.bio.unwrap_or_else(|| current.as_ref().map_or_else(String::new, |c| c.bio.clone()));
                let next_projects = allowed_projects
                    .unwrap_or_else(|| current.as_ref().map_or_else(Vec::new, |c| c.allowed_projects.clone()));
                let val = daemon_request(
                    &paths,
                    "lan_update_profile",
                    &serde_json::json!({
                        "displayName": next_name,
                        "bio": next_bio,
                        "allowedProjects": next_projects,
                    }),
                )?
                .ok_or(UserError::LanHostRequired)?;
                latest = Some(serde_json::from_value(val)?);
            }
            if let Some(flag) = p.enabled {
                let val = daemon_request(&paths, "lan_set_enabled", &serde_json::json!({ "enabled": flag }))?
                    .ok_or(UserError::LanHostRequired)?;
                latest = Some(serde_json::from_value(val)?);
            }
            latest.ok_or(UserError::LanHostRequired)?
        };

        if snap.enabled {
            Ok(tf("action.lanProfileUpdatedEnabled", &[("name", &snap.display_name)]))
        } else {
            Ok(tf("action.lanProfileUpdatedDisabled", &[("name", &snap.display_name)]))
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LanInviteParams {
    #[serde(default)]
    enable: Option<bool>,
    #[serde(default, alias = "willEnable")]
    will_enable: Option<bool>,
}

impl LanInviteParams {
    fn read(kind: &str, params: &Value) -> Result<Self> {
        if params.is_null() {
            return Ok(Self::default());
        }
        serde_json::from_value::<Self>(params.clone()).map_err(|e| invalid_action(kind, e.to_string()))
    }
}

struct LanInviteAction {
    lan: Option<Arc<LanHost>>,
}

impl LanInviteAction {
    fn is_currently_enabled(&self, engine: &Engine) -> bool {
        if let Some(host_lan) = &self.lan {
            if let Some(svc) = host_lan.service.get() {
                return svc.config().enabled;
            }
            return host_lan.config_enabled();
        }
        duolo_lan::read_readonly_snapshot(&engine.paths().lan_dir()).map(|s| s.enabled).unwrap_or(false)
    }
}

impl Action for LanInviteAction {
    fn kind(&self) -> &str {
        "lan.invite"
    }

    fn risk(&self) -> Risk {
        Risk::External
    }

    fn mandatory_approval(&self) -> bool {
        true
    }

    fn guide(&self) -> &str {
        "Generate a single-use LAN pairing invite (requires user approval). \
Params: {} or {\"enable\": <optional bool, defaults to true when LAN is off>}."
    }

    fn check(&self, _engine: &Engine, params: &Value) -> Result<()> {
        LanInviteParams::read(self.kind(), params).map(|_| ())
    }

    fn prepare(&self, engine: &Engine, params: &mut Value) -> Result<()> {
        let p = LanInviteParams::read(self.kind(), params)?;
        if params.is_null() {
            *params = serde_json::json!({});
        }
        let will_enable = p.enable != Some(false) && !self.is_currently_enabled(engine);
        if let Some(obj) = params.as_object_mut() {
            obj.insert("will_enable".into(), serde_json::json!(will_enable));
        }
        Ok(())
    }

    fn describe(&self, _state: &State, params: &Value) -> Described {
        let Ok(p) = LanInviteParams::read(self.kind(), params) else {
            return Described { title: self.kind().into(), ..Described::default() };
        };
        let detail = match (p.enable, p.will_enable) {
            (_, Some(true)) | (Some(true), None) => t("action.lanInviteEnableNotice"),
            (Some(false), _) | (_, Some(false)) => String::new(),
            (None, None) => t("action.lanInviteEnableIfOff"),
        };
        Described { title: t("action.lanInviteTitle"), detail, task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p = LanInviteParams::read(self.kind(), params)?;
        let should_enable = p.enable.unwrap_or(true);
        let inv = if let Some(host_lan) = &self.lan {
            let svc = host_lan.service()?;
            if !svc.config().enabled {
                if should_enable {
                    map_lan_err(svc.set_enabled(true))?;
                } else {
                    return Err(UserError::LanDisabled.into());
                }
            }
            invite_view(map_lan_err(svc.create_invite())?)
        } else {
            let paths = duolo_engine::held::lock(engine).paths().clone();
            let val = daemon_request(&paths, "lan_status", &Value::Null)?.ok_or(UserError::LanHostRequired)?;
            let snap: LanSnapshotView = serde_json::from_value(val)?;
            if !snap.enabled {
                if should_enable {
                    daemon_request(&paths, "lan_set_enabled", &serde_json::json!({ "enabled": true }))?
                        .ok_or(UserError::LanHostRequired)?;
                } else {
                    return Err(UserError::LanDisabled.into());
                }
            }
            let created_val =
                daemon_request(&paths, "lan_create_invite", &Value::Null)?.ok_or(UserError::LanHostRequired)?;
            let created: LanSnapshotView = serde_json::from_value(created_val)?;
            created.active_invite.context("LAN daemon did not return an active invite")?
        };
        let ttl_secs = (inv.expires_at.saturating_sub(inv.created_at) + 500) / 1000;
        Ok(tf(
            "action.lanInviteCreated",
            &[("invite", &inv.payload), ("code", &inv.code), ("ttl", &ttl_secs), ("attempts", &inv.attempts_left)],
        ))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LanPairParams {
    #[serde(default)]
    invite: Option<String>,
    #[serde(default)]
    peer: Option<String>,
    #[serde(default, alias = "resolvedPeerId")]
    resolved_peer_id: Option<String>,
    #[serde(default, alias = "resolvedPeerName")]
    resolved_peer_name: Option<String>,
    #[serde(default, alias = "resolvedAddr")]
    resolved_addr: Option<String>,
}

impl LanPairParams {
    fn read(kind: &str, params: &Value) -> Result<Self> {
        let p: Self = serde_json::from_value(params.clone()).map_err(|e| invalid_action(kind, e.to_string()))?;
        if p.invite.as_deref().is_some_and(|s| s.trim().is_empty()) {
            return Err(invalid_action(kind, "\"invite\" must not be empty"));
        }
        if p.peer.as_deref().is_some_and(|s| s.trim().is_empty()) {
            return Err(invalid_action(kind, "\"peer\" must not be empty"));
        }
        match (&p.invite, &p.peer) {
            (Some(_), Some(_)) => return Err(invalid_action(kind, "provide either \"invite\" or \"peer\", not both")),
            (None, None) => return Err(invalid_action(kind, "provide either \"invite\" or \"peer\"")),
            (Some(raw), None) => {
                if p.resolved_peer_id.is_some() || p.resolved_peer_name.is_some() || p.resolved_addr.is_some() {
                    return Err(invalid_action(kind, "resolved peer fields cannot be combined with \"invite\""));
                }
                map_lan_err(duolo_lan::net::parse_invite_input(raw, None))?;
            }
            (None, Some(_)) => {
                if let Some(addr) = p.resolved_addr.as_deref() {
                    map_lan_err(duolo_lan::net::parse_target_addrs(addr))?;
                }
            }
        }
        Ok(p)
    }
}

fn format_ed25519_fingerprint(pk: &[u8; 32]) -> String {
    let digest = Sha256::digest(pk);
    let pairs: Vec<String> = digest[..16].as_chunks::<2>().0.iter().map(|[a, b]| format!("{a:02x}{b:02x}")).collect();
    format!("sha256:{}", pairs.join(":"))
}

fn resolve_discovered_entry<'a, T>(
    kind: &str,
    items: &'a [T],
    query: &str,
    fields: impl Fn(&T) -> (&str, &str, &[String]),
) -> Result<&'a T> {
    let trimmed = query.trim();
    if let Some(exact_id) = items.iter().find(|item| fields(item).0 == trimmed) {
        let (peer_id, _, addrs) = fields(exact_id);
        if addrs.is_empty() {
            return Err(UserError::LanPeerUnreachable { peer: peer_id.to_string() }.into());
        }
        return Ok(exact_id);
    }
    let exact_names: Vec<&T> = items.iter().filter(|item| fields(item).1 == trimmed).collect();
    let matched = match exact_names.as_slice() {
        [single] => *single,
        [_, _, ..] => {
            return Err(invalid_action(kind, format!("multiple discovered peers match \"{trimmed}\"; specify peerId")));
        }
        [] => {
            let ci_names: Vec<&T> = items.iter().filter(|item| fields(item).1.eq_ignore_ascii_case(trimmed)).collect();
            match ci_names.as_slice() {
                [single] => *single,
                [_, _, ..] => {
                    return Err(invalid_action(
                        kind,
                        format!("multiple discovered peers match \"{trimmed}\"; specify peerId"),
                    ));
                }
                [] => return Err(UserError::LanPeerNotFound { peer: trimmed.to_string() }.into()),
            }
        }
    };
    let (peer_id, _, addrs) = fields(matched);
    if addrs.is_empty() {
        return Err(UserError::LanPeerUnreachable { peer: peer_id.to_string() }.into());
    }
    Ok(matched)
}

fn resolve_discovered_peer<'a>(
    kind: &str,
    discovered: &'a [DiscoveredPeer],
    query: &str,
) -> Result<&'a DiscoveredPeer> {
    resolve_discovered_entry(kind, discovered, query, |d| (&d.peer_id, &d.display_name, &d.addrs))
}

fn resolve_discovered_peer_view<'a>(
    kind: &str,
    discovered: &'a [LanDiscoveredPeerView],
    query: &str,
) -> Result<&'a LanDiscoveredPeerView> {
    resolve_discovered_entry(kind, discovered, query, |d| (&d.peer_id, &d.display_name, &d.addrs))
}

struct LanPairAction {
    lan: Option<Arc<LanHost>>,
}

impl Action for LanPairAction {
    fn kind(&self) -> &str {
        "lan.pair"
    }

    fn risk(&self) -> Risk {
        Risk::External
    }

    fn mandatory_approval(&self) -> bool {
        true
    }

    fn guide(&self) -> &str {
        "Pair with a LAN peer using either a 3-field/URI invite (Track B) or a discovered nearby peer ID or unambiguous display name (Track A) (requires user approval). \
Params: {\"invite\": \"<addrs> <code> <pk>\" | \"duolo-lan://invite?...\"} or {\"peer\": \"<peerId or displayName>\"}."
    }

    fn check(&self, _engine: &Engine, params: &Value) -> Result<()> {
        let p = LanPairParams::read(self.kind(), params)?;
        if let Some(peer_query) = p.peer.as_deref() {
            if let Some(host_lan) = &self.lan {
                let discovered = host_lan.cached_discovered();
                resolve_discovered_peer(self.kind(), &discovered, peer_query)?;
            }
        }
        Ok(())
    }

    fn prepare(&self, engine: &Engine, params: &mut Value) -> Result<()> {
        self.check(engine, params)?;
        let p = LanPairParams::read(self.kind(), params)?;
        if let Some(peer_query) = p.peer.as_deref() {
            if let Some(host_lan) = &self.lan {
                let discovered = host_lan.cached_discovered();
                if !discovered.is_empty() {
                    let matched = resolve_discovered_peer(self.kind(), &discovered, peer_query)?;
                    let addr = matched.addrs[0].clone();
                    if let Some(obj) = params.as_object_mut() {
                        obj.insert("resolved_peer_id".into(), serde_json::json!(matched.peer_id));
                        obj.insert("resolved_peer_name".into(), serde_json::json!(matched.display_name));
                        obj.insert("resolved_addr".into(), serde_json::json!(addr));
                    }
                }
            }
        }
        Ok(())
    }

    fn describe(&self, _state: &State, params: &Value) -> Described {
        let Ok(p) = LanPairParams::read(self.kind(), params) else {
            return Described { title: self.kind().into(), ..Described::default() };
        };
        if let Some(raw_invite) = p.invite.as_deref() {
            let Ok(parsed) = duolo_lan::net::parse_invite_input(raw_invite, None) else {
                return Described { title: self.kind().into(), ..Described::default() };
            };
            let addr = parsed.addrs.join(", ");
            let pk = format_ed25519_fingerprint(&parsed.inviter_ed_pk);
            return Described {
                title: tf("action.lanPairInviteTitle", &[("addr", &addr)]),
                detail: tf("action.lanPairInviteDetail", &[("addr", &addr), ("pk", &pk)]),
                task: None,
            };
        }
        let peer_name = p
            .resolved_peer_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| p.peer.as_deref().map(str::trim).unwrap_or_default());
        let detail =
            p.resolved_addr.as_deref().map(str::trim).filter(|s| !s.is_empty()).map_or_else(String::new, |addr| {
                tf("action.lanPairPeerDetail", &[("peer", &peer_name), ("addr", &addr)])
            });
        Described { title: tf("action.lanPairPeerTitle", &[("peer", &peer_name)]), detail, task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p = {
            let engine = duolo_engine::held::lock(engine);
            self.check(&engine, params)?;
            LanPairParams::read(self.kind(), params)?
        };
        if let Some(invite) = p.invite {
            let parsed = map_lan_err(duolo_lan::net::parse_invite_input(&invite, None))?;
            let (display_name, peer_id, addr) = if let Some(host_lan) = &self.lan {
                let svc = host_lan.service()?;
                let snap = map_lan_err(svc.redeem_invite(invite, None))?;
                let matched = snap
                    .peers
                    .iter()
                    .find(|peer| duolo_lan::crypto::decode_key32(&peer.ed25519_pk).ok() == Some(parsed.inviter_ed_pk))
                    .or_else(|| snap.peers.iter().max_by_key(|peer| peer.paired_at))
                    .context("paired peer missing after invite redemption")?;
                let addr = matched.addrs.first().cloned().unwrap_or_else(|| parsed.addrs[0].clone());
                (matched.display_name.clone(), matched.peer_id.clone(), addr)
            } else {
                let paths = duolo_engine::held::lock(engine).paths().clone();
                let val = daemon_request(
                    &paths,
                    "lan_redeem_invite",
                    &serde_json::json!({ "payload": invite, "code": Value::Null }),
                )?
                .ok_or(UserError::LanHostRequired)?;
                let snap: LanSnapshotView = serde_json::from_value(val)?;
                let matched = snap
                    .peers
                    .iter()
                    .filter(|peer| peer.addrs.iter().any(|a| parsed.addrs.contains(a)))
                    .max_by_key(|peer| peer.paired_at)
                    .or_else(|| snap.peers.iter().max_by_key(|peer| peer.paired_at))
                    .context("paired peer missing after invite redemption")?;
                let addr = matched.addrs.first().cloned().unwrap_or_else(|| parsed.addrs[0].clone());
                (matched.display_name.clone(), matched.peer_id.clone(), addr)
            };
            return Ok(tf("action.lanPairCompleted", &[("peer", &display_name), ("id", &peer_id), ("addr", &addr)]));
        }

        let peer_query = p.peer.as_deref().map(str::trim).unwrap_or_default();
        let req = if let Some(host_lan) = &self.lan {
            let svc = host_lan.service()?;
            if !svc.config().enabled {
                return Err(UserError::LanDisabled.into());
            }
            let snap = svc.snapshot();
            let target_query = p.resolved_peer_id.as_deref().unwrap_or(peer_query);
            let matched = resolve_discovered_peer(self.kind(), &snap.discovered, target_query)?;
            let addr = matched.addrs[0].clone();
            let raw = map_lan_err(svc.request_pair(matched.peer_id.clone(), addr))?;
            LanPairingChallenge {
                request_id: raw.request_id,
                peer_id: raw.peer_id,
                display_name: raw.display_name,
                addr: raw.addr,
                sas_code: raw.sas_code,
                expires_at: raw.expires_at,
            }
        } else {
            let paths = duolo_engine::held::lock(engine).paths().clone();
            let snap_val = daemon_request(&paths, "lan_status", &Value::Null)?.ok_or(UserError::LanHostRequired)?;
            let snap: LanSnapshotView = serde_json::from_value(snap_val)?;
            if !snap.enabled {
                return Err(UserError::LanDisabled.into());
            }
            let target_query = p.resolved_peer_id.as_deref().unwrap_or(peer_query);
            let matched = resolve_discovered_peer_view(self.kind(), &snap.discovered, target_query)?;
            let addr = matched.addrs[0].clone();
            let req_val = daemon_request(
                &paths,
                "lan_request_pair",
                &serde_json::json!({ "peerId": matched.peer_id, "addr": addr }),
            )?
            .ok_or(UserError::LanHostRequired)?;
            serde_json::from_value::<LanPairingChallenge>(req_val)?
        };
        Ok(tf(
            "action.lanPairChallengeSent",
            &[("peer", &req.display_name), ("id", &req.peer_id), ("addr", &req.addr), ("sas", &req.sas_code)],
        ))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LanAskParams {
    peer: String,
    question: String,
    #[serde(default)]
    project: Option<String>,
}

impl LanAskParams {
    fn read(kind: &str, params: &Value) -> Result<Self> {
        let p: Self = serde_json::from_value(params.clone()).map_err(|e| invalid_action(kind, e.to_string()))?;
        if p.peer.trim().is_empty() {
            return Err(invalid_action(kind, "\"peer\" must not be empty"));
        }
        if p.question.trim().is_empty() {
            return Err(invalid_action(kind, "\"question\" must not be empty"));
        }
        if p.question.len() > duolo_lan::MAX_TEXT_BYTES {
            return Err(UserError::LanTextTooLarge {
                size: p.question.len() as u64,
                max: duolo_lan::MAX_TEXT_BYTES as u64,
            }
            .into());
        }
        if let Some(proj) = &p.project {
            if proj.trim().is_empty() {
                return Err(invalid_action(kind, "\"project\" must not be empty when provided"));
            }
        }
        Ok(p)
    }
}

struct LanAskAction {
    lan: Option<Arc<LanHost>>,
}

impl Action for LanAskAction {
    fn kind(&self) -> &str {
        "lan.ask"
    }

    fn risk(&self) -> Risk {
        Risk::External
    }

    fn mandatory_approval(&self) -> bool {
        true
    }

    fn guide(&self) -> &str {
        "Send a question to a paired LAN peer's bot (requires user approval). \
Params: {\"peer\": \"<peerId>\", \"question\": \"...\", \"project\": \"<optional projectId>\"}."
    }

    fn check(&self, _engine: &Engine, params: &Value) -> Result<()> {
        LanAskParams::read(self.kind(), params).map(|_| ())
    }

    fn describe(&self, _state: &State, params: &Value) -> Described {
        let Ok(p) = LanAskParams::read(self.kind(), params) else {
            return Described { title: self.kind().into(), ..Described::default() };
        };
        let detail = match p.project {
            Some(proj) => format!("[{proj}] {}", p.question),
            None => p.question,
        };
        Described { title: tf("action.lanAskTitle", &[("peer", &p.peer)]), detail, task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p = LanAskParams::read(self.kind(), params)?;
        let peer = p.peer.trim().to_string();
        let question = p.question;
        let project = p.project;
        let (exchange_id, peer_id) = with_mutating_service(
            &self.lan,
            engine,
            |svc| {
                let res =
                    map_lan_err(svc.send_message(&peer, ExchangeKind::Ask, question.clone(), project.clone(), None))?;
                Ok((res.exchange.id, res.exchange.peer_id))
            },
            |paths| {
                let Some(val) = daemon_request(
                    paths,
                    "lan_send_message",
                    &serde_json::json!({
                        "peerId": peer,
                        "kind": "ask",
                        "text": question,
                        "projectId": project,
                        "replyToId": Value::Null,
                    }),
                )?
                else {
                    return Ok(None);
                };
                Ok(Some(receipt_exchange_ids(val)?))
            },
        )?;
        Ok(tf("action.lanAskQueued", &[("id", &exchange_id), ("peer", &peer_id)]))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LanReplyParams {
    #[serde(default)]
    exchange: Option<String>,
    #[serde(default)]
    peer: Option<String>,
    text: String,
    #[serde(default, alias = "expectedGeneration")]
    expected_generation: Option<u64>,
}

impl LanReplyParams {
    fn read(kind: &str, params: &Value) -> Result<Self> {
        let p: Self = serde_json::from_value(params.clone()).map_err(|e| invalid_action(kind, e.to_string()))?;
        if p.text.trim().is_empty() {
            return Err(invalid_action(kind, "\"text\" must not be empty"));
        }
        if p.text.len() > duolo_lan::MAX_TEXT_BYTES {
            return Err(UserError::LanTextTooLarge {
                size: p.text.len() as u64,
                max: duolo_lan::MAX_TEXT_BYTES as u64,
            }
            .into());
        }
        let has_exchange = p.exchange.as_deref().is_some_and(|s| !s.trim().is_empty());
        let has_peer = p.peer.as_deref().is_some_and(|s| !s.trim().is_empty());
        if !has_exchange && !has_peer {
            return Err(invalid_action(kind, "provide either \"exchange\" or \"peer\""));
        }
        Ok(p)
    }
}

struct LanReplyAction {
    lan: Option<Arc<LanHost>>,
}

impl LanReplyAction {
    fn lookup_exchange_generation(&self, engine: &Engine, exchange_id: &str) -> Option<u64> {
        if let Some(host_lan) = &self.lan {
            if let Some(svc) = host_lan.service.get() {
                return svc.get_exchange(exchange_id).map(|e| e.triage_generation);
            }
        }
        let lan_dir = engine.paths().lan_dir();
        if lan_dir.join("exchanges.json").exists() {
            if let Ok(snap) = duolo_lan::read_readonly_snapshot(&lan_dir) {
                return snap.exchanges.into_iter().find(|e| e.id == exchange_id).map(|e| e.triage_generation);
            }
        }
        None
    }
}

impl Action for LanReplyAction {
    fn kind(&self) -> &str {
        "lan.reply"
    }

    fn risk(&self) -> Risk {
        Risk::External
    }

    fn mandatory_approval(&self) -> bool {
        true
    }

    fn guide(&self) -> &str {
        "Send a reply to a LAN peer or inbound exchange (requires user approval). \
Params: {\"exchange\": \"<exchangeId>\", \"text\": \"...\", \"expected_generation\": <optional u64>} or {\"peer\": \"<peerId>\", \"text\": \"...\"}."
    }

    fn check(&self, _engine: &Engine, params: &Value) -> Result<()> {
        LanReplyParams::read(self.kind(), params).map(|_| ())
    }

    fn prepare(&self, engine: &Engine, params: &mut Value) -> Result<()> {
        let p = LanReplyParams::read(self.kind(), params)?;
        if p.expected_generation.is_none() {
            if let Some(ex_id) = p.exchange.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if let Some(gen) = self.lookup_exchange_generation(engine, ex_id) {
                    if let Some(obj) = params.as_object_mut() {
                        obj.insert("expected_generation".into(), serde_json::json!(gen));
                    }
                }
            }
        }
        Ok(())
    }

    fn describe(&self, _state: &State, params: &Value) -> Described {
        let Ok(p) = LanReplyParams::read(self.kind(), params) else {
            return Described { title: self.kind().into(), ..Described::default() };
        };
        let title = if let Some(id) = p.exchange.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            tf("action.lanReplyExchangeTitle", &[("id", &id)])
        } else {
            let peer = p.peer.as_deref().map(str::trim).unwrap_or_default();
            tf("action.lanReplyPeerTitle", &[("peer", &peer)])
        };
        Described { title, detail: p.text, task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p = LanReplyParams::read(self.kind(), params)?;
        let exchange_id = p.exchange.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let peer = p.peer.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let text = p.text;
        let expected_generation = p.expected_generation;
        let (reply_id, peer_id) = with_mutating_service(
            &self.lan,
            engine,
            |svc| {
                if let Some(ex_id) = &exchange_id {
                    let res = map_lan_err(svc.send_draft_reply(ex_id, text.clone(), expected_generation))?;
                    Ok((res.exchange.id, res.exchange.peer_id))
                } else {
                    let peer = peer.as_deref().unwrap_or_default();
                    let res = map_lan_err(svc.send_message(peer, ExchangeKind::Reply, text.clone(), None, None))?;
                    Ok((res.exchange.id, res.exchange.peer_id))
                }
            },
            |paths| {
                if let Some(ex_id) = &exchange_id {
                    let Some(val) = daemon_request(
                        paths,
                        "lan_send_draft_reply",
                        &serde_json::json!({
                            "exchangeId": ex_id,
                            "text": text,
                            "expectedGeneration": expected_generation,
                        }),
                    )?
                    else {
                        return Ok(None);
                    };
                    return Ok(Some(receipt_exchange_ids(val)?));
                }
                let peer_target = peer.as_deref().unwrap_or_default();
                let Some(val) = daemon_request(
                    paths,
                    "lan_send_message",
                    &serde_json::json!({
                        "peerId": peer_target,
                        "kind": "reply",
                        "text": text,
                        "projectId": Value::Null,
                        "replyToId": Value::Null,
                    }),
                )?
                else {
                    return Ok(None);
                };
                Ok(Some(receipt_exchange_ids(val)?))
            },
        )?;
        Ok(tf("action.lanReplyQueued", &[("id", &reply_id), ("peer", &peer_id)]))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LanSendFileParams {
    peer: String,
    path: String,
}

impl LanSendFileParams {
    fn read(kind: &str, params: &Value) -> Result<Self> {
        let p: Self = serde_json::from_value(params.clone()).map_err(|e| invalid_action(kind, e.to_string()))?;
        if p.peer.trim().is_empty() {
            return Err(invalid_action(kind, "\"peer\" must not be empty"));
        }
        if p.path.trim().is_empty() {
            return Err(invalid_action(kind, "\"path\" must not be empty"));
        }
        Ok(p)
    }
}

struct LanSendFileAction {
    lan: Option<Arc<LanHost>>,
}

impl Action for LanSendFileAction {
    fn kind(&self) -> &str {
        "lan.send_file"
    }

    fn risk(&self) -> Risk {
        Risk::External
    }

    fn mandatory_approval(&self) -> bool {
        true
    }

    fn guide(&self) -> &str {
        "Send a file to a paired LAN peer over encrypted streaming transfer (requires user approval). \
Params: {\"peer\": \"<peerId>\", \"path\": \"<file path>\"}."
    }

    fn check(&self, _engine: &Engine, params: &Value) -> Result<()> {
        LanSendFileParams::read(self.kind(), params).map(|_| ())
    }

    fn describe(&self, _state: &State, params: &Value) -> Described {
        let Ok(p) = LanSendFileParams::read(self.kind(), params) else {
            return Described { title: self.kind().into(), ..Described::default() };
        };
        Described { title: tf("action.lanSendFileTitle", &[("peer", &p.peer)]), detail: p.path, task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p = LanSendFileParams::read(self.kind(), params)?;
        let peer = p.peer.trim().to_string();
        let path = p.path;
        let (exchange_id, peer_id) = with_mutating_service(
            &self.lan,
            engine,
            |svc| {
                let res = map_lan_err(svc.send_file(&peer, Path::new(&path)))?;
                Ok((res.exchange.id, res.exchange.peer_id))
            },
            |paths| {
                let resolved_path = resolve_forwarded_file_path(&path)?;
                let Some(val) = daemon_request(
                    paths,
                    "lan_send_file",
                    &serde_json::json!({ "peerId": peer, "path": resolved_path }),
                )?
                else {
                    return Ok(None);
                };
                Ok(Some(receipt_exchange_ids(val)?))
            },
        )?;
        Ok(tf("action.lanSendFileQueued", &[("id", &exchange_id), ("peer", &peer_id)]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_engine::actions::run_direct;
    use serde_json::json;

    #[test]
    fn host_state_stays_lazy_when_lan_unused_and_registers_actions() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(Paths::at(dir.path().join(".duolo"))).unwrap();
        let host = HostState::new(engine);
        assert!(!host.lan.is_initialized());
        host.lan.warm_if_enabled();
        assert!(!host.lan.is_initialized(), "warm_if_enabled must stay lazy when disabled");

        let engine = host.engine();
        let kinds: Vec<String> = engine.actions().into_iter().map(|a| a.kind().to_string()).collect();
        for expected in ["lan.peers", "lan.profile", "lan.invite", "lan.pair", "lan.ask", "lan.reply", "lan.send_file"]
        {
            assert!(kinds.contains(&expected.to_string()), "missing {expected} in {kinds:?}");
        }
        assert_eq!(engine.action("lan.peers").unwrap().risk(), Risk::Read);
        for external in ["lan.profile", "lan.invite", "lan.pair", "lan.ask", "lan.reply", "lan.send_file"] {
            assert_eq!(engine.action(external).unwrap().risk(), Risk::External);
        }
    }

    #[test]
    fn action_checks_are_fast_with_zero_slow_calls_under_engine_lock() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(Paths::at(dir.path().join(".duolo"))).unwrap();
        let host = HostState::new(engine);

        let before = duolo_engine::held::slow_calls();
        {
            let engine = host.engine();
            assert!(engine.action("lan.peers").unwrap().check(&engine, &json!({})).is_ok());
            assert!(engine.action("lan.peers").unwrap().check(&engine, &json!({"extra": 1})).is_err());

            assert!(engine
                .action("lan.ask")
                .unwrap()
                .check(&engine, &json!({"peer": "p1", "question": "Status?"}))
                .is_ok());
            assert!(engine.action("lan.ask").unwrap().check(&engine, &json!({"peer": "", "question": "x"})).is_err());

            assert!(engine
                .action("lan.reply")
                .unwrap()
                .check(&engine, &json!({"exchange": "ex1", "text": "Sure"}))
                .is_ok());
            assert!(engine.action("lan.reply").unwrap().check(&engine, &json!({"text": "No target"})).is_err());

            assert!(engine
                .action("lan.send_file")
                .unwrap()
                .check(&engine, &json!({"peer": "p1", "path": "/tmp/a.txt"}))
                .is_ok());
            assert!(engine.action("lan.send_file").unwrap().check(&engine, &json!({"peer": "p1"})).is_err());
        }
        assert_eq!(duolo_engine::held::slow_calls(), before);

        let out = run_direct(&host.engine, "lan.peers", json!({}), None, false).unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["enabled"], json!(false));
        assert_eq!(parsed["peers"], json!([]));
        assert_eq!(parsed["discovered"], json!([]));
        assert!(parsed["profile"].is_object());
        assert!(!host.lan.is_initialized(), "lan.peers must remain lazy when LAN is disabled");
        assert!(!host.paths().lan_dir().join("identity.json").exists());
    }

    #[test]
    fn lazy_status_does_not_initialize_service_or_create_identity_when_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join(".duolo"));
        let engine = Engine::open(paths.clone()).unwrap();
        let host = HostState::new(engine);

        // Absent lan.json: status stays lazy and writes nothing.
        let snap = status(&host).unwrap();
        assert!(!snap.enabled);
        assert!(!snap.online);
        assert!(!host.lan.is_initialized());
        assert!(!paths.lan_dir().join("identity.json").exists());
        assert!(!duolo_lan::is_lan_locked(&paths.lan_dir()).unwrap());

        // Disabled lan.json with 0 paired peers: status still stays lazy and writes nothing.
        std::fs::create_dir_all(paths.lan_dir()).unwrap();
        std::fs::write(
            paths.lan_dir().join("lan.json"),
            serde_json::to_vec(&duolo_lan::LanConfig { enabled: false, ..Default::default() }).unwrap(),
        )
        .unwrap();
        let snap2 = status(&host).unwrap();
        assert!(!snap2.enabled);
        assert!(!host.lan.is_initialized());
        assert!(!paths.lan_dir().join("identity.json").exists());
        assert!(!duolo_lan::is_lan_locked(&paths.lan_dir()).unwrap());
    }

    #[test]
    fn standalone_cli_lan_peers_is_strictly_readonly_and_mutating_requires_host() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join(".duolo"));

        // Simulate a running Desktop/Host owning lan.lock on the same lan_dir.
        let owner_engine = Engine::open(paths.clone()).unwrap();
        let owner_host = HostState::new(owner_engine);
        let owner_snap = set_enabled(&owner_host, true).unwrap();
        assert!(owner_snap.enabled);
        assert!(paths.lan_dir().join("lan.lock").exists());

        // Second LanService in the same lan_dir must be rejected by lan.lock.
        let err = LanService::start(LanOptions::new(paths.lan_dir())).unwrap_err();
        assert!(matches!(err, LanError::AlreadyRunning(_)), "unexpected error: {err:?}");

        // Standalone CLI engine (lan: None) can read lan.peers without spawning a racing LanService.
        let mut cli_engine = Engine::open(paths).unwrap();
        register_actions(&mut cli_engine, None);
        let cli_engine = Mutex::new(cli_engine);
        let peers_out = run_direct(&cli_engine, "lan.peers", json!({}), None, false).unwrap();
        let peers_json: Value = serde_json::from_str(&peers_out).unwrap();
        assert_eq!(peers_json["enabled"], json!(true));
        assert_eq!(peers_json["peers"], json!([]));
        assert_eq!(peers_json["discovered"], json!([]));

        // Mutating CLI actions must not spawn a second LanService when lan: None and no daemon socket is reachable.
        for (kind, params) in [
            ("lan.profile", json!({ "display_name": "CLI Bot" })),
            ("lan.invite", json!({})),
            ("lan.pair", json!({ "peer": "peer-1" })),
            ("lan.ask", json!({ "peer": "peer-1", "question": "Status?" })),
            ("lan.reply", json!({ "peer": "peer-1", "text": "Reply" })),
            ("lan.send_file", json!({ "peer": "peer-1", "path": "/tmp/a.txt" })),
        ] {
            let err = run_direct(&cli_engine, kind, params, None, false).unwrap_err();
            assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::LanHostRequired), "{kind}: {err}");
        }
    }

    #[test]
    fn lan_mutating_actions_require_mandatory_approval_even_with_external_override() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join(".duolo"))).unwrap();
        duolo_core::Settings::update(&engine.paths().settings_file(), |s| {
            s.bot_autonomy = Some(duolo_core::Autonomy::Open);
            s.bot_approval.insert(Risk::External, false);
        })
        .unwrap();
        register_actions(&mut engine, None);

        for kind in ["lan.ask", "lan.reply", "lan.send_file"] {
            let act = engine.action(kind).unwrap();
            assert!(act.mandatory_approval(), "{kind} must declare mandatory_approval");
            assert!(engine.action_needs_approval(act.as_ref()), "{kind} must require approval");
        }

        let long_question = "x".repeat(200);
        let ask_desc = engine
            .action("lan.ask")
            .unwrap()
            .describe(engine.state(), &json!({ "peer": "peer-1", "question": long_question }));
        assert!(ask_desc.detail.ends_with(&long_question), "describe must not truncate payload");

        let reply_desc = engine
            .action("lan.reply")
            .unwrap()
            .describe(engine.state(), &json!({ "exchange": "ex-1", "text": long_question }));
        assert_eq!(reply_desc.detail, long_question, "describe must not truncate reply");

        let ask_action: duolo_core::PlanAction = serde_json::from_value(json!({
            "kind": "lan.ask",
            "params": { "peer": "peer-1", "question": "How does auth work?" }
        }))
        .unwrap();
        let submitted = engine
            .submit_plan(
                duolo_engine::dispatch::PlanDraft {
                    title: "Ask peer".into(),
                    actions: vec![ask_action],
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert!(submitted.started.is_none());
        let plan_id = submitted.waiting.expect("lan.ask must wait for approval");
        assert_eq!(engine.state().plan(plan_id).unwrap().status, duolo_core::PlanStatus::Proposed);

        let engine = Mutex::new(engine);
        for (kind, params) in [
            ("lan.ask", json!({ "peer": "peer-1", "question": "Hi" })),
            ("lan.reply", json!({ "peer": "peer-1", "text": "Reply" })),
            ("lan.send_file", json!({ "peer": "peer-1", "path": "/tmp/a.txt" })),
        ] {
            let err = run_direct(&engine, kind, params, None, true).unwrap_err();
            assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("actionNeedsApproval"));
        }
    }

    #[test]
    fn lan_error_maps_to_localized_host_user_error() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(Paths::at(dir.path().join(".duolo"))).unwrap();
        let host = HostState::new(engine);

        let err = crate::commands::dispatch(&host, "lan_create_invite", json!(null)).unwrap().unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::LanDisabled));
        let host_err = crate::Error::from(err);
        assert_eq!(host_err.code(), "lanDisabled");
    }

    #[test]
    fn host_commands_dispatch_lan_lifecycle_and_profile() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(Paths::at(dir.path().join(".duolo"))).unwrap();
        let host = HostState::new(engine);

        let snap: LanSnapshotView =
            serde_json::from_value(crate::commands::dispatch(&host, "lan_status", json!(null)).unwrap().unwrap())
                .unwrap();
        assert!(!snap.enabled);
        assert!(!snap.online);
        assert!(snap.allowed_projects.is_empty());

        let updated: LanSnapshotView = serde_json::from_value(
            crate::commands::dispatch(
                &host,
                "lan_update_profile",
                json!({ "displayName": "Alice Bot", "bio": "Rust helper", "allowedProjects": ["shop"] }),
            )
            .unwrap()
            .unwrap(),
        )
        .unwrap();
        assert_eq!(updated.display_name, "Alice Bot");
        assert_eq!(updated.bio, "Rust helper");
        assert_eq!(updated.allowed_projects, vec!["shop".to_string()]);
        assert!(!updated.enabled);
        assert!(!updated.instance_id.is_empty());
        assert!(!host.lan.is_initialized(), "updating profile while LAN is disabled must not initialize LanService");
        assert!(!host.paths().lan_dir().join("identity.json").exists());
        assert!(!duolo_lan::is_lan_locked(&host.paths().lan_dir()).unwrap());

        // Subsequent readonly status reads back the persisted disabled config.
        let reloaded: LanSnapshotView =
            serde_json::from_value(crate::commands::dispatch(&host, "lan_status", json!(null)).unwrap().unwrap())
                .unwrap();
        assert_eq!(reloaded.display_name, "Alice Bot");
        assert_eq!(reloaded.bio, "Rust helper");
        assert_eq!(reloaded.allowed_projects, vec!["shop".to_string()]);
        assert!(!reloaded.enabled);
        assert!(!host.lan.is_initialized());
    }

    #[test]
    fn disabled_update_profile_persists_without_starting_service_or_probing() {
        use std::sync::atomic::AtomicUsize;

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join(".duolo"));
        let engine = Engine::open(paths.clone()).unwrap();
        let host = HostState::new(engine);

        let notifications = Arc::new(AtomicUsize::new(0));
        let notifications_clone = notifications.clone();
        host.lan.add_listener(Arc::new(move || {
            notifications_clone.fetch_add(1, Ordering::SeqCst);
        }));

        let initial = status(&host).unwrap();
        assert_eq!(initial.revision, 0);

        let updated = update_profile(&host, "Offline Bot".into(), "Local only".into(), vec!["p1".into()]).unwrap();
        assert!(!host.lan.is_initialized());
        assert!(!updated.enabled);
        assert!(!updated.online);
        assert!(updated.listen_port.is_none());
        assert!(updated.candidate_ips.is_empty());
        assert!(!updated.instance_id.is_empty());
        assert_eq!(updated.revision, 1);
        assert_eq!(notifications.load(Ordering::SeqCst), 1);
        assert_eq!(updated.display_name, "Offline Bot");
        assert_eq!(updated.bio, "Local only");
        assert_eq!(updated.allowed_projects, vec!["p1".to_string()]);
        assert!(!paths.lan_dir().join("identity.json").exists());
        assert!(!duolo_lan::is_lan_locked(&paths.lan_dir()).unwrap());

        // Same HostState's lazy status retains the bumped offline revision for refresh ordering.
        let reloaded = status(&host).unwrap();
        assert_eq!(reloaded.instance_id, updated.instance_id);
        assert_eq!(reloaded.revision, 1);

        let updated_again =
            update_profile(&host, "Offline Bot 2".into(), "Updated bio".into(), vec!["p1".into(), "p2".into()])
                .unwrap();
        assert_eq!(updated_again.revision, 2);
        assert_eq!(notifications.load(Ordering::SeqCst), 2);
        assert_eq!(status(&host).unwrap().revision, 2);

        // Fresh HostState sees the persisted disabled profile without initializing LanService.
        let fresh_host = HostState::new(Engine::open(paths).unwrap());
        let fresh_snap = status(&fresh_host).unwrap();
        assert!(!fresh_host.lan.is_initialized());
        assert_eq!(fresh_snap.display_name, "Offline Bot 2");
        assert_eq!(fresh_snap.bio, "Updated bio");
        assert_eq!(fresh_snap.allowed_projects, vec!["p1".to_string(), "p2".to_string()]);
    }

    #[test]
    fn exchange_view_maps_error_codes_and_peer_view_maps_manual_addrs() {
        let raw = RawSnapshot {
            instance_id: "inst-abc".into(),
            revision: 7,
            peers: vec![PeerRecord {
                peer_id: "peer-1".into(),
                display_name: "Peer 1".into(),
                addrs: vec!["10.0.0.2:7777".into()],
                manual_addrs: vec!["10.0.0.2:7777".into()],
                ..Default::default()
            }],
            exchanges: vec![LanExchange {
                id: "ex-1".into(),
                peer_id: "peer-1".into(),
                direction: ExchangeDirection::Outbound,
                kind: ExchangeKind::Chat,
                text: "hi".into(),
                status: DeliveryStatus::Failed,
                error: Some("peer unreachable".into()),
                error_code: Some("peer_unreachable".into()),
                triage_status: TriageStatus::Failed,
                triage_error: Some("timed out".into()),
                triage_error_code: Some("triage_timed_out".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let view = snapshot_view(raw);
        assert_eq!(view.instance_id, "inst-abc");
        assert_eq!(view.revision, 7);
        assert_eq!(view.peers.len(), 1);
        assert_eq!(view.peers[0].manual_addrs, vec!["10.0.0.2:7777".to_string()]);
        assert_eq!(view.exchanges.len(), 1);
        assert_eq!(view.exchanges[0].delivery_error_code.as_deref(), Some("peer_unreachable"));
        assert_eq!(view.exchanges[0].triage_error_code.as_deref(), Some("triage_timed_out"));
    }

    #[cfg(unix)]
    #[test]
    fn forwarded_cli_mutations_deserialize_receipt_and_resolve_relative_path() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("cli-cwd");
        assert_eq!(
            resolve_forwarded_file_path_from("notes/summary.md", &cwd),
            cwd.join("notes/summary.md").to_string_lossy()
        );
        assert_eq!(resolve_forwarded_file_path_from("/abs/file.txt", &cwd), "/abs/file.txt");

        let paths = Paths::at(dir.path().join(".duolo"));
        let run_dir = paths.root().join("run");
        duolo_core::private_dir::private_dir(&run_dir).unwrap();
        let sock_path = run_dir.join("serve.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();

        let captured = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let captured_clone = captured.clone();
        let handle = std::thread::spawn(move || {
            for (ex_id, kind) in [("ex-file-1", "file"), ("ex-ask-1", "ask"), ("ex-reply-1", "reply")] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                let method = req["method"].as_str().unwrap().to_string();
                captured_clone.lock().unwrap().push((method, req["params"].clone()));
                let receipt = LanMutationReceipt {
                    instance_id: "daemon-1".into(),
                    revision: 3,
                    exchange: exchange_view(
                        LanExchange {
                            id: ex_id.into(),
                            peer_id: "peer-1".into(),
                            direction: ExchangeDirection::Outbound,
                            kind: ExchangeKind::parse(kind),
                            status: DeliveryStatus::Queued,
                            ..Default::default()
                        },
                        &HashMap::new(),
                    ),
                    related_exchange: None,
                };
                let resp = serde_json::json!({ "jsonrpc": "2.0", "id": req["id"], "result": receipt });
                writeln!(stream, "{resp}").unwrap();
            }
        });

        let mut cli_engine = Engine::open(paths).unwrap();
        register_actions(&mut cli_engine, None);
        let cli_engine = Mutex::new(cli_engine);

        let file_out = run_direct(
            &cli_engine,
            "lan.send_file",
            json!({ "peer": "peer-1", "path": "sub/report.txt" }),
            None,
            false,
        )
        .unwrap();
        let ask_out =
            run_direct(&cli_engine, "lan.ask", json!({ "peer": "peer-1", "question": "Status?" }), None, false)
                .unwrap();
        let reply_out =
            run_direct(&cli_engine, "lan.reply", json!({ "exchange": "ex-in-1", "text": "All good" }), None, false)
                .unwrap();
        handle.join().unwrap();

        let recorded = captured.lock().unwrap();
        let expected_path = std::env::current_dir().unwrap().join("sub/report.txt").to_string_lossy().into_owned();
        assert_eq!(recorded[0].0, "lan_send_file");
        assert_eq!(recorded[0].1["path"].as_str(), Some(expected_path.as_str()));
        assert_eq!(recorded[1].0, "lan_send_message");
        assert_eq!(recorded[2].0, "lan_send_draft_reply");
        assert_eq!(recorded[2].1["exchangeId"].as_str(), Some("ex-in-1"));

        assert!(file_out.contains("ex-file-1") || file_out == "action.lanSendFileQueued", "{file_out}");
        assert!(ask_out.contains("ex-ask-1") || ask_out == "action.lanAskQueued", "{ask_out}");
        assert!(reply_out.contains("ex-reply-1") || reply_out == "action.lanReplyQueued", "{reply_out}");
    }

    #[cfg(unix)]
    #[test]
    fn localhost_ask_triage_and_draft_reply_round_trip() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let home_a = dir.path().join("a");
        let home_b = dir.path().join("b");
        let repo_b = dir.path().join("repo-b");
        std::fs::create_dir_all(&repo_b).unwrap();
        duolo_git::init_repo(&repo_b).unwrap();

        let agent_dir = home_b.join("agents/mockro");
        std::fs::create_dir_all(&agent_dir).unwrap();
        let script = agent_dir.join("run.sh");
        std::fs::write(&script, "#!/bin/sh\ncat >/dev/null\necho \"Inspecting ~/.duolo/lan/key: auth uses JWT\"\n")
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(
            agent_dir.join("agent.toml"),
            format!(
                "schema = 1\nid = \"mockro\"\nname = \"MockRO\"\ncommand = \"{}\"\n[review]\nargs = []\n",
                script.display()
            ),
        )
        .unwrap();

        let engine_a = Engine::open(Paths::at(&home_a)).unwrap();
        let host_a = HostState::new(engine_a);

        let mut engine_b = Engine::open(Paths::at(&home_b)).unwrap();
        engine_b.set_agent_packages(|_| false);
        let project_b = engine_b.add_project(&repo_b).unwrap();
        duolo_core::Settings::update(&Paths::at(&home_b).settings_file(), |s| {
            s.bot_agent = Some(duolo_core::AgentKind("mockro".into()));
        })
        .unwrap();
        let host_b = HostState::new(engine_b);

        let updates_b = Arc::new(AtomicUsize::new(0));
        let updates_b_clone = updates_b.clone();
        host_b.lan.add_listener(Arc::new(move || {
            updates_b_clone.fetch_add(1, Ordering::SeqCst);
        }));

        let snap_a = set_enabled(&host_a, true).unwrap();
        let snap_b = set_enabled(&host_b, true).unwrap();
        update_profile(&host_b, "Peer B".into(), "Repo host".into(), vec![project_b.0.clone()]).unwrap();

        let invite_snap = create_invite(&host_b).unwrap();
        assert!(!invite_snap.instance_id.is_empty());
        let invite = invite_snap.active_invite.expect("active invite");
        let port_b = snap_b.listen_port.unwrap();
        let pk = invite.payload.split_whitespace().nth(2).expect("invite payload includes pk");
        let payload = format!("127.0.0.1:{port_b} {} {pk}", invite.code);
        redeem_invite(&host_a, payload, None).unwrap();

        let ask_note = run_direct(
            &host_a.engine,
            "lan.ask",
            json!({
                "peer": snap_b.peer_id,
                "question": "How does auth work?",
                "project": project_b.0,
            }),
            Some("Check auth with peer".into()),
            false,
        )
        .unwrap();
        assert!(
            ask_note.contains(&snap_b.peer_id) || ask_note == "action.lanAskQueued",
            "unexpected ask_note: {ask_note}"
        );

        let mut inbound_id = None;
        for _ in 0..50 {
            let s = status(&host_b).unwrap();
            if let Some(ex) = s.exchanges.iter().find(|e| e.direction == "inbound" && e.kind == "ask") {
                inbound_id = Some(ex.exchange_id.clone());
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let inbound_id = inbound_id.expect("peer B should receive inbound ask");
        assert!(updates_b.load(Ordering::SeqCst) > 0);

        let triaged_snap = investigate_exchange(&host_b, inbound_id.clone()).unwrap();
        assert!(!triaged_snap.instance_id.is_empty());
        let triaged = triaged_snap
            .exchanges
            .iter()
            .find(|e| e.exchange_id == inbound_id)
            .expect("triaged exchange present in snapshot");
        assert_eq!(triaged.triage_status, "ready");
        assert!(triaged.triage_generation >= 1);
        assert!(triaged.draft_reply.as_deref().unwrap_or_default().contains("auth uses JWT"));
        assert!(!triaged.redaction_warnings.is_empty());
        assert!(triaged.redaction_warnings.iter().all(|w| w.starts_with("lan.redaction.")));

        assert_eq!(host_b.engine().state().tasks.len(), 0);

        // Stale expected_generation on send_draft_reply and dismiss_exchange must be rejected cleanly.
        let stale_send =
            send_draft_reply(&host_b, inbound_id.clone(), "Stale".into(), Some(triaged.triage_generation + 1))
                .unwrap_err();
        assert_eq!(
            stale_send.downcast_ref::<UserError>(),
            Some(&UserError::LanExchangeStaleGeneration { exchange: inbound_id.clone() })
        );
        let stale_dismiss =
            dismiss_exchange(&host_b, inbound_id.clone(), Some(triaged.triage_generation + 1)).unwrap_err();
        assert_eq!(
            stale_dismiss.downcast_ref::<UserError>(),
            Some(&UserError::LanExchangeStaleGeneration { exchange: inbound_id.clone() })
        );

        let sent: LanMutationReceipt = serde_json::from_value(
            crate::commands::dispatch(
                &host_b,
                "lan_send_draft_reply",
                json!({
                    "exchangeId": inbound_id,
                    "text": "Auth uses JWT tokens.",
                    "expectedGeneration": triaged.triage_generation,
                }),
            )
            .unwrap()
            .unwrap(),
        )
        .unwrap();
        assert!(!sent.instance_id.is_empty());
        assert!(sent.revision > 0);
        assert_eq!(sent.exchange.direction, "outbound");
        assert_eq!(sent.exchange.kind, "reply");
        assert_eq!(sent.exchange.reply_to_id.as_deref(), Some(inbound_id.as_str()));
        let related = sent.related_exchange.expect("send_draft_reply receipt includes updated inbound exchange");
        assert_eq!(related.exchange_id, inbound_id);
        assert_eq!(related.triage_status, "sent");
        assert_eq!(status(&host_b).unwrap().pending_count, 0);

        // Versioned send_message returns LanMutationReceipt with incremented revision and instance_id.
        let msg_receipt =
            send_message(&host_a, snap_b.peer_id.clone(), "chat".into(), "Ping".into(), None, None).unwrap();
        assert!(!msg_receipt.instance_id.is_empty());
        assert!(msg_receipt.revision > 0);
        assert_eq!(msg_receipt.exchange.direction, "outbound");
        assert_eq!(msg_receipt.exchange.kind, "chat");
        assert_eq!(msg_receipt.exchange.text, "Ping");
        assert!(msg_receipt.related_exchange.is_none());

        // Late triage completion for an already-sent ask must be ignored and never resurrect it.
        let svc_b = host_b.lan.service().unwrap();
        let late = svc_b
            .finish_triage(
                &inbound_id,
                triaged.triage_generation,
                TriageStatus::Ready,
                Some("Stale draft".into()),
                vec![],
                None,
            )
            .unwrap();
        assert!(late.is_none());
        assert_eq!(svc_b.get_exchange(&inbound_id).unwrap().triage_status, TriageStatus::Sent);

        let mut got_reply = false;
        for _ in 0..50 {
            let s = status(&host_a).unwrap();
            if s.exchanges.iter().any(|e| e.peer_id == snap_b.peer_id && e.direction == "inbound" && e.kind == "reply")
            {
                got_reply = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(got_reply, "peer A should receive encrypted reply from peer B");
        let _ = snap_a;
    }

    #[test]
    fn w5_1_send_message_rejects_oversized_text_and_bounds_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(Paths::at(dir.path().join(".duolo"))).unwrap();
        let host = HostState::new(engine);
        set_enabled(&host, true).unwrap();

        let oversized = "x".repeat(duolo_lan::MAX_TEXT_BYTES + 1);
        let err = send_message(&host, "peer-1".into(), "chat".into(), oversized, None, None).unwrap_err();
        assert_eq!(
            err.downcast_ref::<UserError>(),
            Some(&UserError::LanTextTooLarge {
                size: (duolo_lan::MAX_TEXT_BYTES + 1) as u64,
                max: duolo_lan::MAX_TEXT_BYTES as u64,
            })
        );

        let huge_inbound = LanExchange {
            id: "ex-huge-in".into(),
            peer_id: "peer-1".into(),
            direction: ExchangeDirection::Inbound,
            kind: ExchangeKind::Ask,
            text: "a".repeat(duolo_lan::MAX_TEXT_BYTES * 3),
            draft_reply: Some("b".repeat(duolo_lan::MAX_TEXT_BYTES * 3)),
            triage_error: Some("c".repeat(duolo_lan::MAX_TEXT_BYTES * 2)),
            ..Default::default()
        };
        let bounded_in = bound_receipt_exchange(exchange_view(huge_inbound, &HashMap::new()));
        assert!(bounded_in.text.len() <= duolo_lan::MAX_TEXT_BYTES);
        assert!(bounded_in.draft_reply.as_deref().unwrap().len() <= duolo_lan::MAX_TEXT_BYTES);
        assert!(bounded_in.triage_error.as_deref().unwrap().len() <= MAX_RECEIPT_TRIAGE_ERROR_BYTES);

        let outbound_reply = exchange_view(
            LanExchange {
                id: "ex-out".into(),
                peer_id: "peer-1".into(),
                direction: ExchangeDirection::Outbound,
                kind: ExchangeKind::Reply,
                text: "b".repeat(duolo_lan::MAX_TEXT_BYTES),
                ..Default::default()
            },
            &HashMap::new(),
        );
        let reply_receipt = LanMutationReceipt {
            instance_id: "inst-1".into(),
            revision: 1,
            exchange: bound_receipt_exchange(outbound_reply),
            related_exchange: Some(bounded_in.clone()),
        };
        let reply_json_len = serde_json::to_vec(&reply_receipt).unwrap().len();
        assert!(
            reply_json_len < 256 * 1024,
            "reply receipt JSON ({reply_json_len} bytes) must fit below 256 KiB RPC cache"
        );

        let dismiss_receipt = LanMutationReceipt {
            instance_id: "inst-1".into(),
            revision: 2,
            exchange: bounded_in,
            related_exchange: None,
        };
        let dismiss_json_len = serde_json::to_vec(&dismiss_receipt).unwrap().len();
        assert!(
            dismiss_json_len < 256 * 1024,
            "dismiss receipt JSON ({dismiss_json_len} bytes) must fit below 256 KiB RPC cache"
        );
    }

    #[cfg(unix)]
    #[test]
    fn n10_lan_reply_captures_and_forwards_expected_generation() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join(".duolo"));
        let lan_dir = paths.lan_dir();
        std::fs::create_dir_all(&lan_dir).unwrap();
        duolo_lan::store::save_exchanges(
            &duolo_lan::LanPaths::new(&lan_dir).exchanges_file(),
            &duolo_lan::store::ExchangesFile {
                exchanges: vec![LanExchange {
                    id: "ex-ask-1".into(),
                    peer_id: "peer-1".into(),
                    direction: ExchangeDirection::Inbound,
                    kind: ExchangeKind::Ask,
                    text: "Question?".into(),
                    triage_status: TriageStatus::Ready,
                    triage_generation: 4,
                    ..Default::default()
                }],
            },
        )
        .unwrap();

        // Proposal time (submit_plan / propose_plan) captures expected_generation=4 into action.params.
        let mut engine = Engine::open(paths.clone()).unwrap();
        register_actions(&mut engine, None);
        let action: duolo_core::PlanAction = serde_json::from_value(json!({
            "kind": "lan.reply",
            "params": { "exchange": "ex-ask-1", "text": "Proposed reply" }
        }))
        .unwrap();
        let plan_id = engine
            .propose_plan(duolo_engine::dispatch::PlanDraft {
                title: "Reply to peer".into(),
                actions: vec![action],
                ..Default::default()
            })
            .unwrap();
        let stored_params = &engine.state().plan(plan_id).unwrap().actions[0].params;
        assert_eq!(stored_params["expected_generation"].as_u64(), Some(4));

        // Daemon execution path forwards captured expectedGeneration=4 via lan_send_draft_reply.
        let run_dir = paths.root().join("run");
        duolo_core::private_dir::private_dir(&run_dir).unwrap();
        let sock_path = run_dir.join("serve.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let captured = Arc::new(Mutex::new(Vec::<Value>::new()));
        let captured_clone = captured.clone();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            captured_clone.lock().unwrap().push(req["params"].clone());
            let receipt = LanMutationReceipt {
                instance_id: "daemon-1".into(),
                revision: 5,
                exchange: exchange_view(
                    LanExchange {
                        id: "ex-reply-9".into(),
                        peer_id: "peer-1".into(),
                        direction: ExchangeDirection::Outbound,
                        kind: ExchangeKind::Reply,
                        status: DeliveryStatus::Queued,
                        ..Default::default()
                    },
                    &HashMap::new(),
                ),
                related_exchange: None,
            };
            let resp = serde_json::json!({ "jsonrpc": "2.0", "id": req["id"], "result": receipt });
            writeln!(stream, "{resp}").unwrap();
        });

        let cli_engine = Mutex::new(engine);
        run_direct(&cli_engine, "lan.reply", json!({ "exchange": "ex-ask-1", "text": "Direct reply" }), None, false)
            .unwrap();
        handle.join().unwrap();
        let recorded = captured.lock().unwrap();
        assert_eq!(recorded[0]["expectedGeneration"].as_u64(), Some(4));

        // Direct host execution path captures expected_generation at proposal time and rejects stale generation.
        let dir2 = tempfile::tempdir().unwrap();
        let paths2 = Paths::at(dir2.path().join(".duolo"));
        let lan_dir2 = paths2.lan_dir();
        std::fs::create_dir_all(&lan_dir2).unwrap();
        duolo_lan::store::save_config(
            &duolo_lan::LanPaths::new(&lan_dir2).config_file(),
            &duolo_lan::LanConfig { enabled: true, ..Default::default() },
        )
        .unwrap();
        duolo_lan::store::save_exchanges(
            &duolo_lan::LanPaths::new(&lan_dir2).exchanges_file(),
            &duolo_lan::store::ExchangesFile {
                exchanges: vec![LanExchange {
                    id: "ex-host-1".into(),
                    peer_id: "peer-1".into(),
                    direction: ExchangeDirection::Inbound,
                    kind: ExchangeKind::Ask,
                    text: "Question?".into(),
                    triage_status: TriageStatus::Ready,
                    triage_generation: 2,
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let host2 = HostState::new(Engine::open(paths2).unwrap());
        let host2_plan_id = host2
            .engine()
            .propose_plan(duolo_engine::dispatch::PlanDraft {
                title: "Reply host".into(),
                actions: vec![serde_json::from_value(json!({
                    "kind": "lan.reply",
                    "params": { "exchange": "ex-host-1", "text": "Reply" }
                }))
                .unwrap()],
                ..Default::default()
            })
            .unwrap();
        let captured_action = host2.engine().state().plan(host2_plan_id).unwrap().actions[0].clone();
        assert_eq!(captured_action.params["expected_generation"].as_u64(), Some(2));

        // Advance generation via begin_triage -> running captured action must fail with LanExchangeStaleGeneration.
        let _ = host2.lan.service().unwrap().begin_triage("ex-host-1").unwrap();
        let act = host2.engine().action("lan.reply").unwrap();
        let stale_err = act.run(&host2.engine, &captured_action.params).unwrap_err();
        assert_eq!(
            stale_err.downcast_ref::<UserError>(),
            Some(&UserError::LanExchangeStaleGeneration { exchange: "ex-host-1".into() })
        );
    }

    #[test]
    fn lan_peers_includes_discovered_and_profile_summary() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(Paths::at(dir.path().join(".duolo"))).unwrap();
        let host = HostState::new(engine);

        set_enabled(&host, true).unwrap();
        update_profile(&host, "Alice Bot".into(), "Backend helper".into(), vec![]).unwrap();
        host.lan.service().unwrap().process_beacon(duolo_lan::DiscoveryBeacon {
            v: duolo_lan::WIRE_VERSION,
            peer_id: "disc-peer-1".into(),
            display_name: "Bob Bot".into(),
            bio: "Frontend specialist".into(),
            addrs: vec!["192.168.1.55:47421".into()],
            port: 47421,
            ts_ms: u64::try_from(
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis(),
            )
            .unwrap_or(0),
            leaving: false,
            sig: None,
        });

        let out = run_direct(&host.engine, "lan.peers", json!({}), None, false).unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["enabled"], json!(true));
        assert_eq!(parsed["profile"]["displayName"], json!("Alice Bot"));
        assert_eq!(parsed["profile"]["bio"], json!("Backend helper"));
        assert_eq!(parsed["discovered"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["discovered"][0]["peerId"], json!("disc-peer-1"));
        assert_eq!(parsed["discovered"][0]["displayName"], json!("Bob Bot"));
        assert_eq!(parsed["discovered"][0]["bio"], json!("Frontend specialist"));
        assert_eq!(parsed["discovered"][0]["addrs"], json!(["192.168.1.55:47421"]));
    }

    #[test]
    fn lan_profile_checks_projects_surfaces_redaction_warnings_and_updates_offline_or_online() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        duolo_git::init_repo(&repo).unwrap();

        let mut engine = Engine::open(Paths::at(dir.path().join(".duolo"))).unwrap();
        let project = engine.add_project(&repo).unwrap();
        duolo_core::Settings::update(&engine.paths().settings_file(), |s| {
            s.bot_autonomy = Some(duolo_core::Autonomy::Open);
            s.bot_approval.insert(Risk::External, false);
        })
        .unwrap();
        let host = HostState::new(engine);

        let notifications = Arc::new(AtomicUsize::new(0));
        let notifications_clone = notifications.clone();
        host.lan.add_listener(Arc::new(move || {
            notifications_clone.fetch_add(1, Ordering::SeqCst);
        }));

        let before = duolo_engine::held::slow_calls();
        {
            let engine = host.engine();
            let act = engine.action("lan.profile").unwrap();
            assert!(act.mandatory_approval());
            assert!(engine.action_needs_approval(act.as_ref()));

            // Rejects empty update, unknown fields, empty display_name, and unknown project IDs.
            assert!(act.check(&engine, &json!({})).is_err());
            assert!(act.check(&engine, &json!({ "extra": 1 })).is_err());
            assert!(act.check(&engine, &json!({ "display_name": "   " })).is_err());
            let missing = act.check(&engine, &json!({ "allowed_projects": ["does-not-exist"] })).unwrap_err();
            assert_eq!(missing.downcast_ref::<UserError>(), Some(&UserError::ProjectNotFound));
            assert!(act
                .check(
                    &engine,
                    &json!({
                        "display_name": "Alice Bot",
                        "bio": "Safe bio",
                        "allowed_projects": [project.0],
                    }),
                )
                .is_ok());

            // describe() runs redact::lan_warnings on bio and display_name.
            let desc = act.describe(
                engine.state(),
                &json!({
                    "enabled": true,
                    "display_name": "Bot at /Users/alice/secret",
                    "bio": "Using GITHUB_TOKEN=ghp_0123456789abcdefghijABCDEFGHIJ012345",
                    "allowed_projects": [project.0],
                }),
            );
            assert!(desc.detail.contains(&t("lan.redaction.homePath")), "detail={}", desc.detail);
            assert!(desc.detail.contains(&t("lan.redaction.secret")), "detail={}", desc.detail);
            assert!(desc.detail.contains(&project.0), "detail={}", desc.detail);
        }
        assert_eq!(duolo_engine::held::slow_calls(), before);

        // Mandatory approval enforced even with Risk::External override.
        let err = run_direct(&host.engine, "lan.profile", json!({ "display_name": "Alice" }), None, true).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("actionNeedsApproval"));

        // Direct offline execution persists config without starting LanService and fires lan-updated listener.
        run_direct(
            &host.engine,
            "lan.profile",
            json!({
                "display_name": "Offline Alice",
                "bio": "Rust helper",
                "allowed_projects": [project.0],
            }),
            None,
            false,
        )
        .unwrap();
        assert!(!host.lan.is_initialized(), "offline lan.profile must not initialize LanService");
        assert_eq!(notifications.load(Ordering::SeqCst), 1);
        let snap = status(&host).unwrap();
        assert_eq!(snap.display_name, "Offline Alice");
        assert_eq!(snap.bio, "Rust helper");
        assert_eq!(snap.allowed_projects, vec![project.0.clone()]);

        // Enabling via lan.profile starts LanService with the updated profile.
        run_direct(&host.engine, "lan.profile", json!({ "enabled": true, "bio": "Online helper" }), None, false)
            .unwrap();
        assert!(host.lan.is_initialized());
        let snap2 = status(&host).unwrap();
        assert!(snap2.enabled);
        assert_eq!(snap2.display_name, "Offline Alice");
        assert_eq!(snap2.bio, "Online helper");
    }

    #[test]
    fn lan_invite_describes_enable_checks_unknown_fields_and_returns_invite_details() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(Paths::at(dir.path().join(".duolo"))).unwrap();
        duolo_core::Settings::update(&engine.paths().settings_file(), |s| {
            s.bot_autonomy = Some(duolo_core::Autonomy::Open);
            s.bot_approval.insert(Risk::External, false);
        })
        .unwrap();
        let host = HostState::new(engine);

        let before = duolo_engine::held::slow_calls();
        {
            let engine = host.engine();
            let act = engine.action("lan.invite").unwrap();
            assert!(act.mandatory_approval());
            assert!(engine.action_needs_approval(act.as_ref()));
            assert!(act.check(&engine, &json!({})).is_ok());
            assert!(act.check(&engine, &json!({ "enable": false })).is_ok());
            assert!(act.check(&engine, &json!({ "extra": 1 })).is_err());

            let mut params = json!({});
            act.prepare(&engine, &mut params).unwrap();
            assert_eq!(params["will_enable"], json!(true));
            let desc = act.describe(engine.state(), &params);
            assert_eq!(desc.detail, t("action.lanInviteEnableNotice"));
        }
        assert_eq!(duolo_engine::held::slow_calls(), before);

        // Mandatory approval enforced.
        let err = run_direct(&host.engine, "lan.invite", json!({}), None, true).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("actionNeedsApproval"));

        // enable=false fails with LanDisabled when LAN is turned off.
        let disabled_err = run_direct(&host.engine, "lan.invite", json!({ "enable": false }), None, false).unwrap_err();
        assert_eq!(disabled_err.downcast_ref::<UserError>(), Some(&UserError::LanDisabled));

        // Default enable=true turns LAN on and returns copyable 3-field invite, code, TTL, and attempts.
        let out = run_direct(&host.engine, "lan.invite", json!({}), None, false).unwrap();
        let snap = status(&host).unwrap();
        assert!(snap.enabled);
        let inv = snap.active_invite.expect("active invite");
        assert!(out.contains(&inv.payload) || out == "action.lanInviteCreated", "{out}");
        assert!(out.contains(&inv.code) || out == "action.lanInviteCreated", "{out}");

        // When LAN is already enabled, prepare sets will_enable=false.
        let engine = host.engine();
        let act = engine.action("lan.invite").unwrap();
        let mut params = json!({});
        act.prepare(&engine, &mut params).unwrap();
        assert_eq!(params["will_enable"], json!(false));
        assert!(act.describe(engine.state(), &params).detail.is_empty());
    }

    #[test]
    fn lan_pair_validates_describes_and_pairs_via_invite_and_discovered_peer() {
        let dir = tempfile::tempdir().unwrap();
        let engine_a = Engine::open(Paths::at(dir.path().join("a"))).unwrap();
        duolo_core::Settings::update(&engine_a.paths().settings_file(), |s| {
            s.bot_autonomy = Some(duolo_core::Autonomy::Open);
            s.bot_approval.insert(Risk::External, false);
        })
        .unwrap();
        let host_a = HostState::new(engine_a);
        let host_b = HostState::new(Engine::open(Paths::at(dir.path().join("b"))).unwrap());

        update_profile(&host_b, "Peer B".into(), "Repo host".into(), vec![]).unwrap();
        set_enabled(&host_a, true).unwrap();
        let snap_b = set_enabled(&host_b, true).unwrap();
        let port_b = snap_b.listen_port.unwrap();
        let addr_b = format!("127.0.0.1:{port_b}");

        let svc_a = host_a.lan.service().unwrap();
        svc_a.process_beacon(duolo_lan::DiscoveryBeacon {
            v: duolo_lan::WIRE_VERSION,
            peer_id: snap_b.peer_id.clone(),
            display_name: "Peer B".into(),
            bio: "Repo host".into(),
            addrs: vec![addr_b.clone()],
            port: port_b,
            ts_ms: u64::try_from(
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis(),
            )
            .unwrap_or(0),
            leaving: false,
            sig: None,
        });

        let inv_snap = create_invite(&host_b).unwrap();
        let inv = inv_snap.active_invite.unwrap();
        let pk_part = inv.payload.split_whitespace().nth(2).unwrap();
        let invite_str = format!("{addr_b} {} {pk_part}", inv.code);

        let before = duolo_engine::held::slow_calls();
        {
            let engine = host_a.engine();
            let act = engine.action("lan.pair").unwrap();
            assert!(act.mandatory_approval());
            assert!(engine.action_needs_approval(act.as_ref()));

            // Rejects empty, mutually-set, unknown fields, bad invite, and unknown discovered peer.
            assert!(act.check(&engine, &json!({})).is_err());
            assert!(act.check(&engine, &json!({ "invite": invite_str, "peer": "Peer B" })).is_err());
            assert!(act.check(&engine, &json!({ "peer": "Peer B", "extra": 1 })).is_err());
            assert!(act.check(&engine, &json!({ "invite": "bad invite" })).is_err());
            let not_found = act.check(&engine, &json!({ "peer": "Unknown Peer" })).unwrap_err();
            assert_eq!(
                not_found.downcast_ref::<UserError>(),
                Some(&UserError::LanPeerNotFound { peer: "Unknown Peer".into() })
            );

            // Track B describe() includes full target address and pinned PK fingerprint.
            let desc_b = act.describe(engine.state(), &json!({ "invite": invite_str }));
            let parsed = duolo_lan::net::parse_invite_input(&invite_str, None).unwrap();
            let fp = format_ed25519_fingerprint(&parsed.inviter_ed_pk);
            assert!(desc_b.title.contains(&addr_b) || desc_b.title == "action.lanPairInviteTitle", "{}", desc_b.title);
            assert!(
                desc_b.detail.contains(&addr_b) || desc_b.detail == "action.lanPairInviteDetail",
                "{}",
                desc_b.detail
            );
            assert!(desc_b.detail.contains(&fp) || desc_b.detail == "action.lanPairInviteDetail", "{}", desc_b.detail);

            // Track A prepare() + describe() includes discovered peer name + address.
            let mut params_a = json!({ "peer": "Peer B" });
            act.prepare(&engine, &mut params_a).unwrap();
            assert_eq!(params_a["resolved_peer_id"], json!(snap_b.peer_id));
            let resolved_addr = params_a["resolved_addr"].as_str().expect("resolved_addr");
            assert!(resolved_addr.ends_with(&format!(":{port_b}")), "unexpected resolved_addr: {resolved_addr}");
            let desc_a = act.describe(engine.state(), &params_a);
            assert!(desc_a.title.contains("Peer B") || desc_a.title == "action.lanPairPeerTitle", "{}", desc_a.title);
            assert!(
                desc_a.detail.contains(resolved_addr) || desc_a.detail == "action.lanPairPeerDetail",
                "{}",
                desc_a.detail
            );

            // Ambiguous display name rejected.
            for dup_id in ["duplicate-peer-1", "duplicate-peer-2"] {
                svc_a.process_beacon(duolo_lan::DiscoveryBeacon {
                    v: duolo_lan::WIRE_VERSION,
                    peer_id: dup_id.into(),
                    display_name: "Ambiguous Bot".into(),
                    bio: String::new(),
                    addrs: vec!["127.0.0.1:49999".into()],
                    port: 49999,
                    ts_ms: u64::try_from(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis(),
                    )
                    .unwrap_or(0),
                    leaving: false,
                    sig: None,
                });
            }
            assert!(act.check(&engine, &json!({ "peer": "Ambiguous Bot" })).is_err());
            // Specifying exact peerId disambiguates cleanly.
            assert!(act.check(&engine, &json!({ "peer": "duplicate-peer-1" })).is_ok());
        }
        assert_eq!(duolo_engine::held::slow_calls(), before);

        // Mandatory approval enforced even with External override.
        let err = run_direct(&host_a.engine, "lan.pair", json!({ "invite": invite_str }), None, true).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("actionNeedsApproval"));

        // Track A execution sends pairing request and returns 6-digit SAS code matching host B's incoming request.
        let sas_out = run_direct(&host_a.engine, "lan.pair", json!({ "peer": snap_b.peer_id }), None, false).unwrap();
        let snap_b_after = status(&host_b).unwrap();
        let incoming = snap_b_after.incoming_pair_requests.first().expect("incoming pair request on B");
        assert!(sas_out.contains(&incoming.sas_code) || sas_out == "action.lanPairChallengeSent", "{sas_out}");

        // Track B execution redeems invite and pairs B on A.
        let paired_out = run_direct(&host_a.engine, "lan.pair", json!({ "invite": invite_str }), None, false).unwrap();
        assert!(paired_out.contains(&snap_b.peer_id) || paired_out == "action.lanPairCompleted", "{paired_out}");
        assert!(status(&host_a).unwrap().peers.iter().any(|p| p.peer_id == snap_b.peer_id));
    }

    #[cfg(unix)]
    #[test]
    fn forwarded_cli_profile_invite_and_pair_via_daemon_socket() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join(".duolo"));
        let run_dir = paths.root().join("run");
        duolo_core::private_dir::private_dir(&run_dir).unwrap();
        let sock_path = run_dir.join("serve.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();

        let captured = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let captured_clone = captured.clone();
        let fake_pk = duolo_lan::crypto::encode_key32_url(&[7u8; 32]);
        let fake_payload = format!("127.0.0.1:47421 123456 {fake_pk}");
        let fake_payload_resp = fake_payload.clone();

        let handle = std::thread::spawn(move || {
            for idx in 0..8 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                let method = req["method"].as_str().unwrap().to_string();
                captured_clone.lock().unwrap().push((method.clone(), req["params"].clone()));
                let result = match (idx, method.as_str()) {
                    (0, "lan_status") => serde_json::to_value(LanSnapshotView {
                        instance_id: "d1".into(),
                        revision: 1,
                        enabled: false,
                        online: false,
                        peer_id: "local-1".into(),
                        display_name: "Old Name".into(),
                        bio: "Old Bio".into(),
                        allowed_projects: vec![],
                        listen_port: None,
                        candidate_ips: vec![],
                        peers: vec![],
                        discovered: vec![],
                        incoming_pair_requests: vec![],
                        exchanges: vec![],
                        active_invite: None,
                        pending_count: 0,
                    })
                    .unwrap(),
                    (1, "lan_update_profile") | (2, "lan_set_enabled") | (3, "lan_status") => {
                        serde_json::to_value(LanSnapshotView {
                            instance_id: "d1".into(),
                            revision: 2,
                            enabled: idx >= 2,
                            online: idx >= 2,
                            peer_id: "local-1".into(),
                            display_name: "New Name".into(),
                            bio: "Old Bio".into(),
                            allowed_projects: vec![],
                            listen_port: Some(47421),
                            candidate_ips: vec!["127.0.0.1".into()],
                            peers: vec![],
                            discovered: vec![LanDiscoveredPeerView {
                                peer_id: "disc-9".into(),
                                display_name: "Colleague".into(),
                                bio: "Helper".into(),
                                addrs: vec!["127.0.0.1:47422".into()],
                                port: 47422,
                                last_seen: 100,
                                already_paired: false,
                            }],
                            incoming_pair_requests: vec![],
                            exchanges: vec![],
                            active_invite: None,
                            pending_count: 0,
                        })
                        .unwrap()
                    }
                    (4, "lan_create_invite") => serde_json::to_value(LanSnapshotView {
                        instance_id: "d1".into(),
                        revision: 3,
                        enabled: true,
                        online: true,
                        peer_id: "local-1".into(),
                        display_name: "New Name".into(),
                        bio: "Old Bio".into(),
                        allowed_projects: vec![],
                        listen_port: Some(47421),
                        candidate_ips: vec!["127.0.0.1".into()],
                        peers: vec![],
                        discovered: vec![],
                        incoming_pair_requests: vec![],
                        exchanges: vec![],
                        active_invite: Some(LanInviteView {
                            invite_id: "inv-1".into(),
                            payload: fake_payload_resp.clone(),
                            addrs: vec!["127.0.0.1:47421".into()],
                            code: "123456".into(),
                            qr_svg: String::new(),
                            created_at: 1000,
                            expires_at: 601_000,
                            attempts_left: 5,
                        }),
                        pending_count: 0,
                    })
                    .unwrap(),
                    (5, "lan_redeem_invite") => serde_json::to_value(LanSnapshotView {
                        instance_id: "d1".into(),
                        revision: 4,
                        enabled: true,
                        online: true,
                        peer_id: "local-1".into(),
                        display_name: "New Name".into(),
                        bio: "Old Bio".into(),
                        allowed_projects: vec![],
                        listen_port: Some(47421),
                        candidate_ips: vec!["127.0.0.1".into()],
                        peers: vec![LanPeerView {
                            peer_id: "inviter-1".into(),
                            display_name: "Inviter Bot".into(),
                            bio: String::new(),
                            online: true,
                            addrs: vec!["127.0.0.1:47421".into()],
                            manual_addrs: vec![],
                            paired_at: 2000,
                            last_seen: Some(2000),
                        }],
                        discovered: vec![],
                        incoming_pair_requests: vec![],
                        exchanges: vec![],
                        active_invite: None,
                        pending_count: 0,
                    })
                    .unwrap(),
                    (6, "lan_status") => serde_json::to_value(LanSnapshotView {
                        instance_id: "d1".into(),
                        revision: 5,
                        enabled: true,
                        online: true,
                        peer_id: "local-1".into(),
                        display_name: "New Name".into(),
                        bio: "Old Bio".into(),
                        allowed_projects: vec![],
                        listen_port: Some(47421),
                        candidate_ips: vec!["127.0.0.1".into()],
                        peers: vec![],
                        discovered: vec![LanDiscoveredPeerView {
                            peer_id: "disc-9".into(),
                            display_name: "Colleague".into(),
                            bio: "Helper".into(),
                            addrs: vec!["127.0.0.1:47422".into()],
                            port: 47422,
                            last_seen: 100,
                            already_paired: false,
                        }],
                        incoming_pair_requests: vec![],
                        exchanges: vec![],
                        active_invite: None,
                        pending_count: 0,
                    })
                    .unwrap(),
                    (7, "lan_request_pair") => serde_json::to_value(LanPairingChallenge {
                        request_id: "req-1".into(),
                        peer_id: "disc-9".into(),
                        display_name: "Colleague".into(),
                        addr: "127.0.0.1:47422".into(),
                        sas_code: "654321".into(),
                        expires_at: 9000,
                    })
                    .unwrap(),
                    other => panic!("unexpected RPC call: {other:?}"),
                };
                let resp = serde_json::json!({ "jsonrpc": "2.0", "id": req["id"], "result": result });
                writeln!(stream, "{resp}").unwrap();
            }
        });

        let mut cli_engine = Engine::open(paths).unwrap();
        register_actions(&mut cli_engine, None);
        let cli_engine = Mutex::new(cli_engine);

        let prof_out =
            run_direct(&cli_engine, "lan.profile", json!({ "display_name": "New Name", "enabled": true }), None, false)
                .unwrap();
        assert!(prof_out.contains("New Name") || prof_out == "action.lanProfileUpdatedEnabled", "{prof_out}");

        let inv_out = run_direct(&cli_engine, "lan.invite", json!({}), None, false).unwrap();
        assert!(inv_out.contains("123456") || inv_out == "action.lanInviteCreated", "{inv_out}");

        let pair_b_out = run_direct(&cli_engine, "lan.pair", json!({ "invite": fake_payload }), None, false).unwrap();
        assert!(pair_b_out.contains("inviter-1") || pair_b_out == "action.lanPairCompleted", "{pair_b_out}");

        let pair_a_out = run_direct(&cli_engine, "lan.pair", json!({ "peer": "Colleague" }), None, false).unwrap();
        assert!(pair_a_out.contains("654321") || pair_a_out == "action.lanPairChallengeSent", "{pair_a_out}");

        handle.join().unwrap();
        let recorded = captured.lock().unwrap();
        assert_eq!(recorded.len(), 8);
        assert_eq!(recorded[1].0, "lan_update_profile");
        assert_eq!(recorded[1].1["displayName"], json!("New Name"));
        assert_eq!(recorded[1].1["bio"], json!("Old Bio"));
        assert_eq!(recorded[2].0, "lan_set_enabled");
        assert_eq!(recorded[4].0, "lan_create_invite");
        assert_eq!(recorded[5].0, "lan_redeem_invite");
        assert_eq!(recorded[7].0, "lan_request_pair");
        assert_eq!(recorded[7].1["peerId"], json!("disc-9"));
        assert_eq!(recorded[7].1["addr"], json!("127.0.0.1:47422"));
    }
}

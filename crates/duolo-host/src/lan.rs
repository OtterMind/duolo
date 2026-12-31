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

    /// Returns a snapshot without starting `LanService` when LAN is disabled and has no paired peers.
    fn snapshot_lazy(&self) -> Result<RawSnapshot> {
        if let Some(svc) = self.service.get() {
            return Ok(svc.snapshot());
        }
        if self.should_warm() {
            return Ok(self.service()?.snapshot());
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
        svc.on_event(move |_event: LanEvent| {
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
    if !host.lan.is_initialized() && (!host.lan.should_warm() || !host.lan.config_enabled()) {
        match duolo_lan::update_disabled_config(
            &host.paths().lan_dir(),
            display_name.clone(),
            bio.clone(),
            allowed_projects.clone(),
        ) {
            Ok(mut snap) => {
                let rev = host.lan.offline_revision.fetch_add(1, Ordering::SeqCst) + 1;
                snap.revision = snap.revision.max(rev);
                host.lan.notify_listeners();
                return Ok(snapshot_view(snap));
            }
            // If lan.json was externally enabled after checking disk, fall through to service().
            Err(LanError::AlreadyRunning(_)) if host.lan.config_enabled() => {}
            Err(err) => return Err(map_lan_err::<RawSnapshot>(Err(err)).unwrap_err()),
        }
    }
    Ok(snapshot_view(map_lan_err(host.lan.service()?.update_profile(display_name, bio, allowed_projects))?))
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

/// Registers `lan.peers`, `lan.ask`, `lan.reply`, and `lan.send_file` on `engine`.
///
/// When `lan` is `Some`, action execution reuses the host's long-lived [`LanHost`].
/// When `lan` is `None` (standalone CLI process), `lan.peers` reads strictly read-only from
/// the running daemon or disk, and mutating actions forward to a reachable daemon or return
/// [`UserError::LanHostRequired`] without spawning a racing [`LanService`].
pub fn register_actions(engine: &mut Engine, lan: Option<Arc<LanHost>>) {
    engine.add_action(Arc::new(LanPeersAction { lan: lan.clone() }));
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

fn format_peers_json(peers: impl IntoIterator<Item = (String, String, String, bool)>) -> Result<String> {
    let list: Vec<Value> = peers
        .into_iter()
        .map(|(peer_id, display_name, bio, online)| {
            serde_json::json!({
                "peerId": peer_id,
                "displayName": display_name,
                "bio": bio,
                "online": online,
            })
        })
        .collect();
    Ok(serde_json::to_string_pretty(&list)?)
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
        "List paired LAN peers with their online status, peerId, displayName, and bio. Params: {}."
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
            let snap = host_lan.snapshot_lazy()?;
            return format_peers_json(snap.peers.into_iter().map(|p| (p.peer_id, p.display_name, p.bio, p.online)));
        }
        let paths = duolo_engine::held::lock(engine).paths().clone();
        if let Some(val) = daemon_request(&paths, "lan_status", &Value::Null)? {
            let snap: LanSnapshotView = serde_json::from_value(val)?;
            return format_peers_json(snap.peers.into_iter().map(|p| (p.peer_id, p.display_name, p.bio, p.online)));
        }
        let snap = map_lan_err(duolo_lan::read_readonly_snapshot(&paths.lan_dir()))?;
        format_peers_json(snap.peers.into_iter().map(|p| (p.peer_id, p.display_name, p.bio, p.online)))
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
        for expected in ["lan.peers", "lan.ask", "lan.reply", "lan.send_file"] {
            assert!(kinds.contains(&expected.to_string()), "missing {expected} in {kinds:?}");
        }
        assert_eq!(engine.action("lan.peers").unwrap().risk(), Risk::Read);
        for external in ["lan.ask", "lan.reply", "lan.send_file"] {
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
        assert_eq!(out, "[]");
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
        assert_eq!(peers_out, "[]");

        // Mutating CLI actions must not spawn a second LanService when lan: None and no daemon socket is reachable.
        for (kind, params) in [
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
}

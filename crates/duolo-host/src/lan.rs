//! Host lifecycle, IPC views, outbound bot actions, and isolated read-only triage for `duolo-lan`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{bail, Result};
use duolo_core::{text::truncate_chars, Paths, Risk, State, UserError};
use duolo_engine::actions::{Action, Described};
use duolo_engine::lan_triage::{investigate, TriageRequest};
use duolo_engine::Engine;
use duolo_lan::{
    DeliveryStatus, DiscoveredPeer, ExchangeDirection, ExchangeKind, LanEvent, LanExchange, LanInviteView as RawInvite,
    LanOptions, LanService, LanSnapshot as RawSnapshot, PairRequestDirection, PairRequestView, PeerRecord,
    TriageStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::HostState;

type UpdateCallback = Arc<dyn Fn() + Send + Sync>;

/// Long-lived host wrapper around [`LanService`].
///
/// Lazy opt-in: initializes on demand or at startup only if `lan.json` has `enabled: true`
/// or `peers.json` has paired peers, and binds zero TCP/UDP sockets when `enabled == false`.
pub struct LanHost {
    paths: Paths,
    service: OnceLock<Arc<LanService>>,
    init_lock: Mutex<()>,
    callbacks: Arc<Mutex<Vec<UpdateCallback>>>,
}

impl std::fmt::Debug for LanHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanHost").field("initialized", &self.service.get().is_some()).finish_non_exhaustive()
    }
}

impl LanHost {
    pub fn new(paths: Paths) -> Self {
        Self { paths, service: OnceLock::new(), init_lock: Mutex::new(()), callbacks: Arc::new(Mutex::new(Vec::new())) }
    }

    /// Registers a push notification listener invoked whenever `LanService` emits a [`LanEvent`].
    pub fn add_listener(&self, cb: UpdateCallback) {
        self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).push(cb);
    }

    /// Starts `LanService` automatically at host boot only if LAN was previously enabled or paired peers exist.
    pub fn warm_if_enabled(&self) {
        let lan_dir = self.paths.lan_dir();
        let cfg_path = lan_dir.join("lan.json");
        let peers_path = lan_dir.join("peers.json");
        let enabled = std::fs::read(&cfg_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<duolo_lan::LanConfig>(&b).ok())
            .is_some_and(|c| c.enabled);
        let has_peers = std::fs::read(&peers_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("peers").and_then(Value::as_array).map(|a| !a.is_empty()))
            .unwrap_or(false);
        if enabled || has_peers {
            if let Err(err) = self.service() {
                eprintln!("lan: failed to warm service: {err:#}");
            }
        }
    }

    /// Returns whether `LanService` has been initialized in memory.
    pub fn is_initialized(&self) -> bool {
        self.service.get().is_some()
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
        let svc = Arc::new(
            LanService::start(LanOptions::new(self.paths.lan_dir()))
                .map_err(|e| anyhow::anyhow!("failed to start LAN service: {e}"))?,
        );
        let callbacks = self.callbacks.clone();
        svc.on_event(move |_event: LanEvent| {
            let list = callbacks.lock().unwrap_or_else(|p| p.into_inner()).clone();
            for cb in list {
                cb();
            }
        });
        let _ = self.service.set(svc.clone());
        Ok(svc)
    }
}

/// Complete LAN snapshot returned to the desktop and web UI (`camelCase`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanSnapshotView {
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
    pub file_name: Option<String>,
    pub file_size: Option<u64>,
    pub file_path: Option<String>,
    pub file_sha256: Option<String>,
    pub triage_status: String,
    pub draft_reply: Option<String>,
    pub redaction_warnings: Vec<String>,
    pub triage_error: Option<String>,
}

fn peer_view(p: PeerRecord) -> LanPeerView {
    LanPeerView {
        peer_id: p.peer_id,
        display_name: p.display_name,
        bio: p.bio,
        online: p.online,
        addrs: p.addrs,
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
        file_name: ex.file_name,
        file_size: ex.file_size,
        file_path: ex.file_path,
        file_sha256: ex.file_sha256,
        triage_status: triage_str(ex.triage_status).to_string(),
        draft_reply: ex.draft_reply,
        redaction_warnings: ex.redaction_warnings,
        triage_error: ex.triage_error,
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

fn peer_names_map(svc: &LanService) -> HashMap<String, String> {
    svc.snapshot().peers.into_iter().map(|p| (p.peer_id, p.display_name)).collect()
}

pub fn status(host: &HostState) -> Result<LanSnapshotView> {
    Ok(snapshot_view(host.lan.service()?.snapshot()))
}

pub fn set_enabled(host: &HostState, enabled: bool) -> Result<LanSnapshotView> {
    Ok(snapshot_view(host.lan.service()?.set_enabled(enabled)?))
}

pub fn update_profile(
    host: &HostState,
    display_name: String,
    bio: String,
    allowed_projects: Vec<String>,
) -> Result<LanSnapshotView> {
    Ok(snapshot_view(host.lan.service()?.update_profile(display_name, bio, allowed_projects)?))
}

pub fn create_invite(host: &HostState) -> Result<LanInviteView> {
    Ok(invite_view(host.lan.service()?.create_invite()?))
}

pub fn redeem_invite(host: &HostState, payload: String, code: Option<String>) -> Result<LanSnapshotView> {
    Ok(snapshot_view(host.lan.service()?.redeem_invite(payload, code)?))
}

pub fn request_pair(host: &HostState, peer_id: String, addr: String) -> Result<LanPairingChallenge> {
    let req = host.lan.service()?.request_pair(peer_id, addr)?;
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
    Ok(snapshot_view(host.lan.service()?.respond_pair(request_id, accept)?))
}

pub fn update_peer_addr(host: &HostState, peer_id: String, addr: String) -> Result<LanSnapshotView> {
    Ok(snapshot_view(host.lan.service()?.update_peer_addr(&peer_id, addr)?))
}

pub fn unpair(host: &HostState, peer_id: String) -> Result<LanSnapshotView> {
    Ok(snapshot_view(host.lan.service()?.unpair(&peer_id)?))
}

pub fn send_message(
    host: &HostState,
    peer_id: String,
    kind: String,
    text: String,
    project_id: Option<String>,
    reply_to_id: Option<String>,
) -> Result<LanExchangeView> {
    let svc = host.lan.service()?;
    let parsed_kind = match ExchangeKind::parse(&kind) {
        ExchangeKind::Unknown => bail!("invalid exchange kind: {kind}"),
        other => other,
    };
    let ex = svc.send_message(&peer_id, parsed_kind, text, project_id, reply_to_id)?;
    Ok(exchange_view(ex, &peer_names_map(&svc)))
}

pub fn send_file(host: &HostState, peer_id: String, path: String) -> Result<LanExchangeView> {
    let svc = host.lan.service()?;
    let ex = svc.send_file(&peer_id, Path::new(&path))?;
    Ok(exchange_view(ex, &peer_names_map(&svc)))
}

/// Runs an isolated, ephemeral, read-only triage session for an inbound peer exchange.
///
/// Produces an editable `draft_reply` plus local secret/path `redaction_warnings`; never
/// auto-sends a reply, never creates visible tasks or git worktrees, and never injects
/// peer content into the main Duolo Bot conversation.
pub fn investigate_exchange(host: &HostState, exchange_id: String) -> Result<LanExchangeView> {
    let svc = host.lan.service()?;
    let ex = svc.get_exchange(&exchange_id).ok_or_else(|| anyhow::anyhow!("exchange '{exchange_id}' not found"))?;
    let config = svc.config();
    let names = peer_names_map(&svc);
    let peer_name = names.get(&ex.peer_id).cloned().unwrap_or_else(|| ex.peer_id.clone());

    let _ = svc.set_exchange_triage(
        &exchange_id,
        TriageStatus::Running,
        ex.draft_reply.clone(),
        ex.redaction_warnings.clone(),
        None,
    );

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
            let updated = svc.set_exchange_triage(
                &exchange_id,
                TriageStatus::Ready,
                Some(outcome.draft_reply),
                outcome.redaction_warnings,
                None,
            )?;
            Ok(exchange_view(updated, &names))
        }
        Err(err) => {
            let _ = svc.set_exchange_triage(
                &exchange_id,
                TriageStatus::Failed,
                ex.draft_reply,
                ex.redaction_warnings,
                Some(err.to_string()),
            );
            Err(err)
        }
    }
}

pub fn send_draft_reply(host: &HostState, exchange_id: String, text: String) -> Result<LanExchangeView> {
    let svc = host.lan.service()?;
    let ex = svc.send_draft_reply(&exchange_id, text)?;
    Ok(exchange_view(ex, &peer_names_map(&svc)))
}

pub fn dismiss_exchange(host: &HostState, exchange_id: String) -> Result<LanSnapshotView> {
    Ok(snapshot_view(host.lan.service()?.dismiss_exchange(&exchange_id)?))
}

// ---- Outbound Bot Actions via Engine::add_action ----

/// Registers `lan.peers`, `lan.ask`, `lan.reply`, and `lan.send_file` on `engine`.
///
/// When `lan` is `Some`, action execution reuses the host's long-lived [`LanHost`].
/// When `lan` is `None` (standalone CLI process), actions open `LanService` on `paths.lan_dir()`.
pub fn register_actions(engine: &mut Engine, lan: Option<Arc<LanHost>>) {
    engine.add_action(Arc::new(LanPeersAction { lan: lan.clone() }));
    engine.add_action(Arc::new(LanAskAction { lan: lan.clone() }));
    engine.add_action(Arc::new(LanReplyAction { lan: lan.clone() }));
    engine.add_action(Arc::new(LanSendFileAction { lan }));
}

fn with_service<T>(
    lan: &Option<Arc<LanHost>>,
    engine: &Mutex<Engine>,
    f: impl FnOnce(&LanService) -> Result<T>,
) -> Result<T> {
    if let Some(host_lan) = lan {
        let svc = host_lan.service()?;
        return f(&svc);
    }
    let lan_dir = duolo_engine::held::lock(engine).paths().lan_dir();
    let svc =
        LanService::start(LanOptions::new(lan_dir)).map_err(|e| anyhow::anyhow!("failed to start LAN service: {e}"))?;
    f(&svc)
}

fn invalid_action(kind: &str, detail: impl Into<String>) -> anyhow::Error {
    UserError::ActionInvalid { kind: kind.into(), detail: detail.into() }.into()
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
        Described { title: "List paired LAN peers".into(), detail: String::new(), task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        if !params.is_null() {
            serde_json::from_value::<EmptyParams>(params.clone())
                .map_err(|e| invalid_action(self.kind(), e.to_string()))?;
        }
        with_service(&self.lan, engine, |svc| {
            let snap = svc.snapshot();
            let list: Vec<Value> = snap
                .peers
                .into_iter()
                .map(|p| {
                    serde_json::json!({
                        "peerId": p.peer_id,
                        "displayName": p.display_name,
                        "bio": p.bio,
                        "online": p.online,
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&list)?)
        })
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
            Some(proj) => format!("[{proj}] {}", truncate_chars(&p.question, 120)),
            None => truncate_chars(&p.question, 120),
        };
        Described { title: format!("Ask LAN peer {}", p.peer), detail, task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p = LanAskParams::read(self.kind(), params)?;
        with_service(&self.lan, engine, |svc| {
            let ex = svc.send_message(p.peer.trim(), ExchangeKind::Ask, p.question, p.project, None)?;
            Ok(format!("Queued LAN question {} for peer {}", ex.id, ex.peer_id))
        })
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
}

impl LanReplyParams {
    fn read(kind: &str, params: &Value) -> Result<Self> {
        let p: Self = serde_json::from_value(params.clone()).map_err(|e| invalid_action(kind, e.to_string()))?;
        if p.text.trim().is_empty() {
            return Err(invalid_action(kind, "\"text\" must not be empty"));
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

impl Action for LanReplyAction {
    fn kind(&self) -> &str {
        "lan.reply"
    }

    fn risk(&self) -> Risk {
        Risk::External
    }

    fn guide(&self) -> &str {
        "Send a reply to a LAN peer or inbound exchange (requires user approval). \
Params: {\"exchange\": \"<exchangeId>\", \"text\": \"...\"} or {\"peer\": \"<peerId>\", \"text\": \"...\"}."
    }

    fn check(&self, _engine: &Engine, params: &Value) -> Result<()> {
        LanReplyParams::read(self.kind(), params).map(|_| ())
    }

    fn describe(&self, _state: &State, params: &Value) -> Described {
        let Ok(p) = LanReplyParams::read(self.kind(), params) else {
            return Described { title: self.kind().into(), ..Described::default() };
        };
        let target = p
            .exchange
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|id| format!("exchange {id}"))
            .unwrap_or_else(|| format!("peer {}", p.peer.as_deref().unwrap_or_default()));
        Described { title: format!("Reply to LAN {target}"), detail: truncate_chars(&p.text, 120), task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p = LanReplyParams::read(self.kind(), params)?;
        with_service(&self.lan, engine, |svc| {
            let ex = if let Some(ex_id) = p.exchange.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                svc.send_draft_reply(ex_id, p.text)?
            } else {
                let peer = p.peer.as_deref().map(str::trim).unwrap_or_default();
                svc.send_message(peer, ExchangeKind::Reply, p.text, None, None)?
            };
            Ok(format!("Queued LAN reply {} for peer {}", ex.id, ex.peer_id))
        })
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
        Described { title: format!("Send file to LAN peer {}", p.peer), detail: p.path, task: None }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p = LanSendFileParams::read(self.kind(), params)?;
        with_service(&self.lan, engine, |svc| {
            let ex = svc.send_file(p.peer.trim(), Path::new(&p.path))?;
            Ok(format!("Queued encrypted file transfer {} for peer {}", ex.id, ex.peer_id))
        })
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

        // `lan.peers` runs cleanly and returns an empty JSON array when no peers are paired.
        let out = run_direct(&host.engine, "lan.peers", json!({}), None, false).unwrap();
        assert_eq!(out, "[]");
        assert!(host.lan.is_initialized());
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

        // Prepare mock read-only agent on node B before opening Engine B.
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

        // Enable both hosts and pair via Track B invite.
        let snap_a = set_enabled(&host_a, true).unwrap();
        let snap_b = set_enabled(&host_b, true).unwrap();
        update_profile(&host_b, "Peer B".into(), "Repo host".into(), vec![project_b.0.clone()]).unwrap();

        let invite = create_invite(&host_b).unwrap();
        let port_b = snap_b.listen_port.unwrap();
        let payload = format!("127.0.0.1:{port_b} {}", invite.code);
        redeem_invite(&host_a, payload, None).unwrap();

        // Peer A asks Peer B via `lan.ask` action.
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
        assert!(ask_note.contains("Queued LAN question"));

        // Wait for Peer B to receive the inbound Ask exchange.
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

        // Run isolated read-only triage on Peer B.
        let triaged = investigate_exchange(&host_b, inbound_id.clone()).unwrap();
        assert_eq!(triaged.triage_status, "ready");
        assert!(triaged.draft_reply.as_deref().unwrap_or_default().contains("auth uses JWT"));
        assert!(!triaged.redaction_warnings.is_empty());

        // Verify zero visible tasks were created on Peer B.
        assert_eq!(host_b.engine().state().tasks.len(), 0);

        // Human reviews, edits out the path, and sends reply.
        let sent = send_draft_reply(&host_b, inbound_id, "Auth uses JWT tokens.".into()).unwrap();
        assert_eq!(sent.kind, "reply");

        // Wait for Peer A to receive the reply.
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
}

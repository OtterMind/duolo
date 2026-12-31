//! Long-lived `LanService` lifecycle, dedicated async runtime, and sync/async APIs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use tokio::sync::{broadcast, mpsc, oneshot, watch, Notify};
use uuid::Uuid;
use x25519_dalek::{EphemeralSecret, PublicKey};

use crate::crypto::{
    decode_key32, derive_invite_key, derive_sas_code, open_aead_packed, random_file_cipher, random_nonce_b64,
    sanitize_file_name, seal_aead_packed, verify_b64, verify_peer_id,
};
use crate::error::LanError;
use crate::net::{parse_invite_input, parse_target_addrs};
use crate::outbox::{hash_file_streaming, run_outbox_loop};
use crate::protocol::{
    FileOfferMeta, InviteChallengeRequestWire, InviteRedeemAccepted, InviteRedeemProof, InviteRedeemRequestWire,
    PairDecisionWire, PairRequestWire, PlainPayload, WIRE_VERSION,
};
use crate::server::{bind_tcp_listener, run_http_server, run_multicast_loop};
use crate::state::{
    invite_challenge_sig_bytes, invite_proof_sig_bytes, pair_challenge_sig_bytes, pair_decision_sig_bytes,
    pair_req_sig_bytes, sanitize_exposed_bots, sanitize_optional_bot_field, validate_and_normalize_bot_cards,
    LanCoreState, LanOptions, PairChallengeSig, PendingPair, ProfileSyncRequest, MAX_TEXT_BYTES,
};
use crate::store::{now_ms, save_config, save_peers, try_acquire_lan_lock, LanOwnerLock, OutboxItem};
use crate::transport::{DirectLanTransport, PeerTarget, Transport};
use crate::types::{
    BotCard, DeliveryStatus, ExchangeDirection, ExchangeKind, LanConfig, LanEvent, LanExchange, LanInviteView,
    LanMutationResult, LanSnapshot, LocalBotCard, PairRequestDirection, PairRequestView, PeerRecord,
    TriageFallbackReason, TriageStatus,
};

const PAIR_REQUEST_TTL_MS: u64 = 10 * 60 * 1000;
const MAX_BOT_ID_LEN: usize = 64;
const MAX_BOT_NAME_LEN: usize = 80;

/// Thread-safe handle to the LAN peer-to-peer service.
///
/// Lazy opt-in: binds zero TCP or UDP sockets when `enabled == false`.
#[derive(Clone)]
pub struct LanService {
    state: Arc<RwLock<LanCoreState>>,
    transport: Arc<dyn Transport>,
    client: DirectLanTransport,
    cmd_tx: mpsc::UnboundedSender<ServiceCmd>,
    enabled_tx: watch::Sender<bool>,
    outbox_wake: Arc<Notify>,
    _runtime: Arc<RuntimeGuard>,
}

impl std::fmt::Debug for LanService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let st = self.state.read().unwrap_or_else(|p| p.into_inner());
        f.debug_struct("LanService")
            .field("peer_id", &st.identity.peer_id)
            .field("enabled", &st.config.enabled)
            .field("listen_port", &st.listen_port)
            .finish_non_exhaustive()
    }
}

struct RuntimeGuard {
    shutdown_tx: Mutex<Option<watch::Sender<bool>>>,
    thread: Mutex<Option<thread::JoinHandle<()>>>,
    owner_lock: Mutex<Option<LanOwnerLock>>,
}

impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = tx.send(true);
        }
        if let Some(handle) = self.thread.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = handle.join();
        }
        // Release lan.lock only after the actor runtime thread has fully stopped.
        drop(self.owner_lock.lock().unwrap_or_else(|p| p.into_inner()).take());
    }
}

enum ServiceCmd {
    StartListeners(std::sync::mpsc::SyncSender<Result<u16, LanError>>),
    StopListeners(std::sync::mpsc::SyncSender<()>),
    RedeemInvite { payload: String, code: Option<String>, reply: oneshot::Sender<Result<LanSnapshot, LanError>> },
    RequestPair { peer_id: String, addr: String, reply: oneshot::Sender<Result<PairRequestView, LanError>> },
    RespondPair { request_id: String, accept: bool, reply: oneshot::Sender<Result<LanSnapshot, LanError>> },
    SendFile { peer_id: String, path: PathBuf, reply: oneshot::Sender<Result<LanMutationResult, LanError>> },
}

impl LanService {
    pub fn start(options: LanOptions) -> Result<Self, LanError> {
        Self::start_with_transport(options, Arc::new(DirectLanTransport::new()))
    }

    pub fn start_with_transport(options: LanOptions, transport: Arc<dyn Transport>) -> Result<Self, LanError> {
        let owner_lock = try_acquire_lan_lock(&options.data_dir)?
            .ok_or_else(|| LanError::AlreadyRunning(options.data_dir.display().to_string()))?;
        let (event_tx, _) = broadcast::channel(256);
        let (profile_sync_tx, profile_sync_rx) = mpsc::unbounded_channel();
        let mut core = LanCoreState::load(options, event_tx)?;
        core.profile_sync_tx = Some(profile_sync_tx);
        let initially_enabled = core.config.enabled;
        let state = Arc::new(RwLock::new(core));
        let client = DirectLanTransport::new();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (enabled_tx, enabled_rx) = watch::channel(initially_enabled);
        let outbox_wake = Arc::new(Notify::new());

        let rt_state = state.clone();
        let rt_transport = transport.clone();
        let rt_client = client.clone();
        let rt_wake = outbox_wake.clone();

        let thread = thread::Builder::new().name("duolo-lan".into()).spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build duolo-lan tokio runtime");
            rt.block_on(run_actor(
                rt_state,
                rt_transport,
                rt_client,
                rt_wake,
                cmd_rx,
                profile_sync_rx,
                shutdown_rx,
                enabled_rx,
            ));
        })?;

        let service = Self {
            state,
            transport,
            client,
            cmd_tx,
            enabled_tx,
            outbox_wake,
            _runtime: Arc::new(RuntimeGuard {
                shutdown_tx: Mutex::new(Some(shutdown_tx)),
                thread: Mutex::new(Some(thread)),
                owner_lock: Mutex::new(Some(owner_lock)),
            }),
        };

        if initially_enabled {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let _ = service.cmd_tx.send(ServiceCmd::StartListeners(tx));
            rx.recv().map_err(|_| LanError::Transport("service stopped".into()))??;
        }

        Ok(service)
    }

    /// Async-friendly version of [`LanService::start`] for callers running inside a Tokio runtime.
    pub async fn start_async(options: LanOptions) -> Result<Self, LanError> {
        let owner_lock = try_acquire_lan_lock(&options.data_dir)?
            .ok_or_else(|| LanError::AlreadyRunning(options.data_dir.display().to_string()))?;
        let (event_tx, _) = broadcast::channel(256);
        let (profile_sync_tx, profile_sync_rx) = mpsc::unbounded_channel();
        let mut core = LanCoreState::load(options, event_tx)?;
        core.profile_sync_tx = Some(profile_sync_tx);
        let initially_enabled = core.config.enabled;
        let state = Arc::new(RwLock::new(core));
        let client = DirectLanTransport::new();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (enabled_tx, enabled_rx) = watch::channel(initially_enabled);
        let outbox_wake = Arc::new(Notify::new());

        let rt_state = state.clone();
        let rt_transport = Arc::new(DirectLanTransport::new());
        let rt_client = client.clone();
        let rt_wake = outbox_wake.clone();

        let thread = thread::Builder::new().name("duolo-lan".into()).spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build duolo-lan tokio runtime");
            rt.block_on(run_actor(
                rt_state,
                rt_transport,
                rt_client,
                rt_wake,
                cmd_rx,
                profile_sync_rx,
                shutdown_rx,
                enabled_rx,
            ));
        })?;

        let service = Self {
            state,
            transport: Arc::new(DirectLanTransport::new()),
            client,
            cmd_tx,
            enabled_tx,
            outbox_wake,
            _runtime: Arc::new(RuntimeGuard {
                shutdown_tx: Mutex::new(Some(shutdown_tx)),
                thread: Mutex::new(Some(thread)),
                owner_lock: Mutex::new(Some(owner_lock)),
            }),
        };

        if initially_enabled {
            service.set_enabled_async(true).await?;
        }
        Ok(service)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<LanEvent> {
        self.state.read().unwrap_or_else(|p| p.into_inner()).event_tx.subscribe()
    }

    pub fn on_event(&self, cb: impl Fn(LanEvent) + Send + Sync + 'static) {
        self.state.write().unwrap_or_else(|p| p.into_inner()).callbacks.push(Arc::new(cb));
    }

    pub fn snapshot(&self) -> LanSnapshot {
        self.state.write().unwrap_or_else(|p| p.into_inner()).snapshot()
    }

    pub fn config(&self) -> LanConfig {
        self.state.read().unwrap_or_else(|p| p.into_inner()).config.clone()
    }

    pub fn bot_card(&self) -> BotCard {
        self.state.read().unwrap_or_else(|p| p.into_inner()).bot_card()
    }

    pub fn get_exchange(&self, exchange_id: &str) -> Option<LanExchange> {
        self.state
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .exchanges
            .exchanges
            .iter()
            .find(|e| e.id == exchange_id)
            .cloned()
    }

    pub fn is_peer_paired(&self, peer_id: &str) -> bool {
        self.state.read().unwrap_or_else(|p| p.into_inner()).is_peer_paired(peer_id)
    }

    pub fn begin_triage(&self, exchange_id: &str) -> Result<(LanExchange, u64), LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).begin_triage(exchange_id)
    }

    pub fn begin_auto_triage(&self, exchange_id: &str) -> Result<(LanExchange, u64), LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).begin_auto_triage(exchange_id)
    }

    pub fn set_triage_fallback(
        &self,
        exchange_id: &str,
        fallback: TriageFallbackReason,
    ) -> Result<Option<LanExchange>, LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).set_triage_fallback(exchange_id, fallback)
    }

    pub fn finish_auto_triage(
        &self,
        exchange_id: &str,
        generation: u64,
        draft_reply: String,
        redaction_warnings: Vec<String>,
    ) -> Result<Option<LanExchange>, LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).finish_auto_triage(
            exchange_id,
            generation,
            draft_reply,
            redaction_warnings,
        )
    }

    pub fn fail_auto_triage(
        &self,
        exchange_id: &str,
        generation: u64,
        error_code: String,
        error_detail: String,
    ) -> Result<Option<LanExchange>, LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).fail_auto_triage(
            exchange_id,
            generation,
            error_code,
            error_detail,
        )
    }

    pub fn finish_triage(
        &self,
        exchange_id: &str,
        generation: u64,
        status: TriageStatus,
        draft_reply: Option<String>,
        redaction_warnings: Vec<String>,
        triage_error: Option<String>,
    ) -> Result<Option<LanExchange>, LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).finish_triage(
            exchange_id,
            generation,
            status,
            draft_reply,
            redaction_warnings,
            triage_error,
        )
    }

    pub fn set_exchange_triage(
        &self,
        exchange_id: &str,
        status: TriageStatus,
        draft_reply: Option<String>,
        redaction_warnings: Vec<String>,
        triage_error: Option<String>,
    ) -> Result<LanExchange, LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).set_exchange_triage(
            exchange_id,
            status,
            draft_reply,
            redaction_warnings,
            triage_error,
        )
    }

    pub fn dismiss_exchange(
        &self,
        exchange_id: &str,
        expected_generation: Option<u64>,
    ) -> Result<LanMutationResult, LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).dismiss_exchange(exchange_id, expected_generation)
    }

    pub fn update_profile(
        &self,
        display_name: String,
        bio: String,
        allowed_projects: Vec<String>,
        bots: Option<Vec<LocalBotCard>>,
    ) -> Result<LanSnapshot, LanError> {
        let normalized_bots = bots.map(validate_and_normalize_bot_cards).transpose()?;
        let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
        let mut profile_changed = false;
        let name = display_name.trim();
        if !name.is_empty() && st.config.display_name != name {
            st.config.display_name = name.to_string();
            profile_changed = true;
        }
        let trimmed_bio = bio.trim().to_string();
        if st.config.bio != trimmed_bio {
            st.config.bio = trimmed_bio;
            profile_changed = true;
        }
        st.config.allowed_projects = allowed_projects;
        if let Some(cards) = normalized_bots {
            if st.config.bots != cards {
                st.config.bots = cards;
                profile_changed = true;
            }
        }
        save_config(&st.paths.config_file(), &st.config)?;
        if profile_changed {
            st.local_profile_gen = st.local_profile_gen.saturating_add(1);
        }
        st.bump_revision();
        st.emit(LanEvent::StateChanged);
        if profile_changed && st.config.enabled {
            st.request_profile_sync(ProfileSyncRequest::OnlinePeers);
        }
        Ok(st.snapshot())
    }

    pub fn update_bots(&self, bots: Vec<LocalBotCard>) -> Result<LanSnapshot, LanError> {
        let cards = validate_and_normalize_bot_cards(bots)?;
        let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
        let changed = st.config.bots != cards;
        st.config.bots = cards;
        save_config(&st.paths.config_file(), &st.config)?;
        if changed {
            st.local_profile_gen = st.local_profile_gen.saturating_add(1);
        }
        st.bump_revision();
        st.emit(LanEvent::StateChanged);
        if changed && st.config.enabled {
            st.request_profile_sync(ProfileSyncRequest::OnlinePeers);
        }
        Ok(st.snapshot())
    }

    pub fn create_invite(&self) -> Result<LanInviteView, LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).create_invite()
    }

    pub fn update_peer_addr(&self, peer_id: &str, addr: String) -> Result<LanSnapshot, LanError> {
        let trimmed = addr.trim();
        let parsed = if trimmed.is_empty() { None } else { Some(parse_target_addrs(trimmed)?) };
        let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
        let Some(peer) = st.peers.peers.iter_mut().find(|p| p.peer_id == peer_id) else {
            return Err(LanError::PeerNotFound(peer_id.to_string()));
        };
        match parsed {
            Some(addrs) => peer.manual_addrs = addrs,
            None => peer.manual_addrs.clear(),
        }
        peer.refresh_effective_addrs();
        save_peers(&st.paths.peers_file(), &st.peers)?;
        st.bump_revision();
        st.emit(LanEvent::StateChanged);
        Ok(st.snapshot())
    }

    pub fn unpair(&self, peer_id: &str) -> Result<LanSnapshot, LanError> {
        self.state.write().unwrap_or_else(|p| p.into_inner()).unpair_peer(peer_id)
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<LanSnapshot, LanError> {
        self.apply_enabled_flag(enabled)?;
        if enabled {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            self.cmd_tx
                .send(ServiceCmd::StartListeners(tx))
                .map_err(|_| LanError::Transport("service stopped".into()))?;
            rx.recv().map_err(|_| LanError::Transport("service stopped".into()))??;
        } else {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            self.cmd_tx
                .send(ServiceCmd::StopListeners(tx))
                .map_err(|_| LanError::Transport("service stopped".into()))?;
            let _ = rx.recv();
        }
        Ok(self.snapshot())
    }

    pub async fn set_enabled_async(&self, enabled: bool) -> Result<LanSnapshot, LanError> {
        self.apply_enabled_flag(enabled)?;
        let cmd_tx = self.cmd_tx.clone();
        if enabled {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            cmd_tx.send(ServiceCmd::StartListeners(tx)).map_err(|_| LanError::Transport("service stopped".into()))?;
            tokio::task::spawn_blocking(move || rx.recv())
                .await
                .map_err(|e| LanError::Transport(e.to_string()))?
                .map_err(|_| LanError::Transport("service stopped".into()))??;
        } else {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            cmd_tx.send(ServiceCmd::StopListeners(tx)).map_err(|_| LanError::Transport("service stopped".into()))?;
            let _ = tokio::task::spawn_blocking(move || rx.recv()).await;
        }
        Ok(self.snapshot())
    }

    fn apply_enabled_flag(&self, enabled: bool) -> Result<(), LanError> {
        let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
        st.config.enabled = enabled;
        save_config(&st.paths.config_file(), &st.config)?;
        if !enabled {
            st.active_invite = None;
            st.online_peers.clear();
            st.synced_profile_gen.clear();
        }
        let _ = self.enabled_tx.send(enabled);
        st.bump_revision();
        st.emit(LanEvent::StateChanged);
        Ok(())
    }

    pub fn redeem_invite(&self, payload: String, code: Option<String>) -> Result<LanSnapshot, LanError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(ServiceCmd::RedeemInvite { payload, code, reply: tx })
            .map_err(|_| LanError::Transport("service stopped".into()))?;
        rx.blocking_recv().map_err(|_| LanError::Transport("service stopped".into()))?
    }

    pub async fn redeem_invite_async(&self, payload: String, code: Option<String>) -> Result<LanSnapshot, LanError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(ServiceCmd::RedeemInvite { payload, code, reply: tx })
            .map_err(|_| LanError::Transport("service stopped".into()))?;
        rx.await.map_err(|_| LanError::Transport("service stopped".into()))?
    }

    pub fn request_pair(&self, peer_id: String, addr: String) -> Result<PairRequestView, LanError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(ServiceCmd::RequestPair { peer_id, addr, reply: tx })
            .map_err(|_| LanError::Transport("service stopped".into()))?;
        rx.blocking_recv().map_err(|_| LanError::Transport("service stopped".into()))?
    }

    pub async fn request_pair_async(&self, peer_id: String, addr: String) -> Result<PairRequestView, LanError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(ServiceCmd::RequestPair { peer_id, addr, reply: tx })
            .map_err(|_| LanError::Transport("service stopped".into()))?;
        rx.await.map_err(|_| LanError::Transport("service stopped".into()))?
    }

    pub fn respond_pair(&self, request_id: String, accept: bool) -> Result<LanSnapshot, LanError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(ServiceCmd::RespondPair { request_id, accept, reply: tx })
            .map_err(|_| LanError::Transport("service stopped".into()))?;
        rx.blocking_recv().map_err(|_| LanError::Transport("service stopped".into()))?
    }

    pub async fn respond_pair_async(&self, request_id: String, accept: bool) -> Result<LanSnapshot, LanError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(ServiceCmd::RespondPair { request_id, accept, reply: tx })
            .map_err(|_| LanError::Transport("service stopped".into()))?;
        rx.await.map_err(|_| LanError::Transport("service stopped".into()))?
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_message(
        &self,
        peer_id: &str,
        kind: ExchangeKind,
        text: String,
        project_id: Option<String>,
        reply_to_id: Option<String>,
        target_bot_id: Option<String>,
        target_bot_name: Option<String>,
    ) -> Result<LanMutationResult, LanError> {
        let res = self.queue_message(peer_id, kind, text, project_id, reply_to_id, target_bot_id, target_bot_name)?;
        self.outbox_wake.notify_one();
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_message_async(
        &self,
        peer_id: &str,
        kind: ExchangeKind,
        text: String,
        project_id: Option<String>,
        reply_to_id: Option<String>,
        target_bot_id: Option<String>,
        target_bot_name: Option<String>,
    ) -> Result<LanMutationResult, LanError> {
        let res = self.queue_message(peer_id, kind, text, project_id, reply_to_id, target_bot_id, target_bot_name)?;
        self.outbox_wake.notify_one();
        Ok(res)
    }

    pub fn send_ask(
        &self,
        peer_id: &str,
        text: String,
        project_id: Option<String>,
        target_bot_id: Option<String>,
        target_bot_name: Option<String>,
    ) -> Result<LanMutationResult, LanError> {
        self.send_message(peer_id, ExchangeKind::Ask, text, project_id, None, target_bot_id, target_bot_name)
    }

    pub async fn send_ask_async(
        &self,
        peer_id: &str,
        text: String,
        project_id: Option<String>,
        target_bot_id: Option<String>,
        target_bot_name: Option<String>,
    ) -> Result<LanMutationResult, LanError> {
        self.send_message_async(peer_id, ExchangeKind::Ask, text, project_id, None, target_bot_id, target_bot_name)
            .await
    }

    pub fn send_draft_reply(
        &self,
        exchange_id: &str,
        text: String,
        expected_generation: Option<u64>,
    ) -> Result<LanMutationResult, LanError> {
        let res = self.state.write().unwrap_or_else(|p| p.into_inner()).send_draft_reply_tx(
            exchange_id,
            text,
            expected_generation,
        )?;
        self.outbox_wake.notify_one();
        Ok(res)
    }

    pub fn send_file(&self, peer_id: &str, path: &Path) -> Result<LanMutationResult, LanError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(ServiceCmd::SendFile { peer_id: peer_id.to_string(), path: path.to_path_buf(), reply: tx })
            .map_err(|_| LanError::Transport("service stopped".into()))?;
        rx.blocking_recv().map_err(|_| LanError::Transport("service stopped".into()))?
    }

    pub async fn send_file_async(&self, peer_id: &str, path: &Path) -> Result<LanMutationResult, LanError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(ServiceCmd::SendFile { peer_id: peer_id.to_string(), path: path.to_path_buf(), reply: tx })
            .map_err(|_| LanError::Transport("service stopped".into()))?;
        rx.await.map_err(|_| LanError::Transport("service stopped".into()))?
    }

    /// Injects an unsigned or signed beacon directly (useful for testing or external discovery).
    pub fn process_beacon(&self, beacon: crate::protocol::DiscoveryBeacon) {
        self.state.write().unwrap_or_else(|p| p.into_inner()).handle_beacon(beacon);
    }

    pub fn transport(&self) -> &Arc<dyn Transport> {
        &self.transport
    }

    pub fn direct_client(&self) -> &DirectLanTransport {
        &self.client
    }

    #[allow(clippy::too_many_arguments)]
    fn queue_message(
        &self,
        peer_id: &str,
        kind: ExchangeKind,
        text: String,
        project_id: Option<String>,
        reply_to_id: Option<String>,
        target_bot_id: Option<String>,
        target_bot_name: Option<String>,
    ) -> Result<LanMutationResult, LanError> {
        if matches!(kind, ExchangeKind::ProfileSync | ExchangeKind::Unknown) {
            return Err(LanError::Other(anyhow::anyhow!("unsupported outbound exchange kind")));
        }
        let target_bot_id = sanitize_optional_bot_field(target_bot_id, MAX_BOT_ID_LEN);
        let target_bot_name = sanitize_optional_bot_field(target_bot_name, MAX_BOT_NAME_LEN);
        let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
        if !st.config.enabled {
            return Err(LanError::Disabled);
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err(LanError::TextTooLarge { size: text.len() as u64, max: MAX_TEXT_BYTES as u64 });
        }
        let (peer, seq) = st.next_tx_seq(peer_id)?;
        let message_id = Uuid::new_v4().to_string();
        let now = now_ms();
        let payload = PlainPayload {
            v: WIRE_VERSION,
            kind,
            text: text.clone(),
            project_id: project_id.clone(),
            reply_to_id: reply_to_id.clone(),
            target_bot_id: target_bot_id.clone(),
            target_bot_name: target_bot_name.clone(),
            display_name: None,
            bio: None,
            bots: Vec::new(),
            file: None,
            sender_addrs: st.advertised_addrs(),
            sender_port: st.listen_port.unwrap_or(0),
        };
        let envelope = st.identity.seal_envelope(&message_id, &peer.peer_id, &peer.x25519_pk, seq, now, &payload)?;
        let max_attempts = st.options.outbox_max_attempts.max(1);
        let item = OutboxItem {
            id: message_id.clone(),
            peer_id: peer.peer_id.clone(),
            kind,
            text: text.clone(),
            project_id: project_id.clone(),
            reply_to_id: reply_to_id.clone(),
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
        let exchange = LanExchange {
            id: message_id,
            peer_id: peer.peer_id,
            direction: ExchangeDirection::Outbound,
            kind,
            text,
            project_id,
            reply_to_id,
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
        st.enqueue_outbox(item, exchange)
    }
}

struct ListenerHandles {
    stop_tx: watch::Sender<bool>,
    stop_rx: watch::Receiver<bool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl ListenerHandles {
    async fn stop(self) {
        let _ = self.stop_tx.send(true);
        for task in self.tasks {
            let _ = task.await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_actor(
    state: Arc<RwLock<LanCoreState>>,
    transport: Arc<dyn Transport>,
    client: DirectLanTransport,
    outbox_wake: Arc<Notify>,
    mut cmd_rx: mpsc::UnboundedReceiver<ServiceCmd>,
    mut profile_sync_rx: mpsc::UnboundedReceiver<ProfileSyncRequest>,
    mut shutdown_rx: watch::Receiver<bool>,
    enabled_rx: watch::Receiver<bool>,
) {
    let mut listeners: Option<ListenerHandles> = None;

    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            Some(sync_req) = profile_sync_rx.recv() => {
                if let Some(handles) = &mut listeners {
                    handles.tasks.retain(|t| !t.is_finished());
                    spawn_profile_sync(&state, &client, sync_req, &handles.stop_rx, &mut handles.tasks);
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    ServiceCmd::StartListeners(reply) => {
                        if let Some(port) = state.read().unwrap_or_else(|p| p.into_inner()).listen_port {
                            let _ = reply.send(Ok(port));
                            continue;
                        }
                        let (bind_ip, preferred_port, multicast_addr, enable_multicast, interval) = {
                            let st = state.read().unwrap_or_else(|p| p.into_inner());
                            (
                                st.options.bind_ip,
                                st.config.listen_port,
                                st.options.multicast_addr,
                                st.options.enable_multicast,
                                st.options.beacon_interval,
                            )
                        };
                        match bind_tcp_listener(bind_ip, preferred_port).await {
                            Ok((tcp_listener, port)) => {
                                {
                                    let mut st = state.write().unwrap_or_else(|p| p.into_inner());
                                    st.listen_port = Some(port);
                                    if st.config.listen_port != Some(port) {
                                        st.config.listen_port = Some(port);
                                        let _ = save_config(&st.paths.config_file(), &st.config);
                                    }
                                    st.bump_revision();
                                    st.emit(LanEvent::StateChanged);
                                }
                                let (stop_tx, stop_rx) = watch::channel(false);
                                let mut tasks = Vec::new();
                                tasks.push(tokio::spawn(run_http_server(tcp_listener, state.clone(), stop_rx.clone())));
                                if enable_multicast {
                                    tasks.push(tokio::spawn(run_multicast_loop(
                                        state.clone(),
                                        multicast_addr,
                                        interval,
                                        stop_rx.clone(),
                                    )));
                                }
                                tasks.push(tokio::spawn(run_outbox_loop(
                                    state.clone(),
                                    transport.clone(),
                                    outbox_wake.clone(),
                                    stop_rx.clone(),
                                    enabled_rx.clone(),
                                )));
                                spawn_profile_sync(
                                    &state,
                                    &client,
                                    ProfileSyncRequest::AllKnownPeers,
                                    &stop_rx,
                                    &mut tasks,
                                );
                                listeners = Some(ListenerHandles { stop_tx, stop_rx, tasks });
                                let _ = reply.send(Ok(port));
                            }
                            Err(err) => {
                                let _ = reply.send(Err(err));
                            }
                        }
                    }
                    ServiceCmd::StopListeners(reply) => {
                        if let Some(handles) = listeners.take() {
                            handles.stop().await;
                        }
                        {
                            let mut st = state.write().unwrap_or_else(|p| p.into_inner());
                            st.listen_port = None;
                            st.bump_revision();
                            st.emit(LanEvent::StateChanged);
                        }
                        let _ = reply.send(());
                    }
                    ServiceCmd::RedeemInvite { payload, code, reply } => {
                        let res = execute_redeem_invite(&state, &client, &payload, code.as_deref()).await;
                        let _ = reply.send(res);
                    }
                    ServiceCmd::RequestPair { peer_id, addr, reply } => {
                        let res = execute_request_pair(&state, &client, &peer_id, &addr).await;
                        let _ = reply.send(res);
                    }
                    ServiceCmd::RespondPair { request_id, accept, reply } => {
                        let res = execute_respond_pair(&state, &client, &request_id, accept).await;
                        let _ = reply.send(res);
                    }
                    ServiceCmd::SendFile { peer_id, path, reply } => {
                        let res = execute_queue_file(&state, &outbox_wake, &peer_id, &path).await;
                        let _ = reply.send(res);
                    }
                }
            }
        }
    }

    if let Some(handles) = listeners.take() {
        handles.stop().await;
    }
}

async fn execute_redeem_invite(
    state: &Arc<RwLock<LanCoreState>>,
    client: &DirectLanTransport,
    payload: &str,
    code_override: Option<&str>,
) -> Result<LanSnapshot, LanError> {
    let parsed = parse_invite_input(payload, code_override)?;
    {
        let st = state.read().unwrap_or_else(|p| p.into_inner());
        if !st.config.enabled {
            return Err(LanError::Disabled);
        }
    }

    let client_eph_sk = EphemeralSecret::random_from_rng(rand_core::OsRng);
    let client_eph_pk = STANDARD.encode(PublicKey::from(&client_eph_sk).to_bytes());
    let client_nonce = random_nonce_b64();

    let (chosen_addr, challenge) = client
        .invite_challenge(
            &parsed.addrs,
            &InviteChallengeRequestWire {
                v: WIRE_VERSION,
                client_eph_pk: client_eph_pk.clone(),
                client_nonce: client_nonce.clone(),
            },
        )
        .await?;

    if challenge.v != WIRE_VERSION {
        return Err(LanError::InvalidInvite("unsupported wire version".into()));
    }
    // Pin the inviter's Ed25519 key from the invite payload BEFORE deriving the code-bound key.
    let challenge_ed_bytes = decode_key32(&challenge.inviter_ed_pk).map_err(|_| LanError::SignatureInvalid)?;
    if challenge_ed_bytes != parsed.inviter_ed_pk {
        return Err(LanError::SignatureInvalid);
    }
    verify_peer_id(&challenge.inviter_peer_id, &challenge.inviter_ed_pk, &challenge.inviter_x_pk)?;
    {
        let st = state.read().unwrap_or_else(|p| p.into_inner());
        if st.is_revoked_peer(
            Some(&challenge.inviter_peer_id),
            Some(&challenge.inviter_ed_pk),
            Some(&challenge.inviter_x_pk),
        ) {
            return Err(LanError::PeerRevoked(challenge.inviter_peer_id));
        }
    }
    let challenge_sig_bytes = invite_challenge_sig_bytes(
        &challenge.challenge_id,
        &challenge.server_eph_pk,
        &challenge.server_nonce,
        &client_eph_pk,
        &client_nonce,
    );
    verify_b64(
        &challenge.inviter_ed_pk,
        "duolo-lan/invite-challenge/v1",
        &challenge_sig_bytes,
        &challenge.inviter_sig,
    )?;

    let server_eph_bytes = decode_key32(&challenge.server_eph_pk)?;
    let shared = client_eph_sk.diffie_hellman(&PublicKey::from(server_eph_bytes));
    if !shared.was_contributory() {
        return Err(LanError::CryptoFailed("non-contributory DH key".into()));
    }
    let invite_key = derive_invite_key(
        shared.as_bytes(),
        &parsed.code,
        &challenge.challenge_id,
        &client_nonce,
        &challenge.server_nonce,
    )?;

    let proof_ciphertext = {
        let st = state.read().unwrap_or_else(|p| p.into_inner());
        let proof_sig_bytes = invite_proof_sig_bytes(
            &challenge.challenge_id,
            &client_nonce,
            &challenge.server_nonce,
            &challenge.inviter_peer_id,
        );
        let sig = st.identity.sign("duolo-lan/invite-proof/v1", &proof_sig_bytes);
        let proof = InviteRedeemProof {
            v: WIRE_VERSION,
            peer_id: st.identity.peer_id.clone(),
            display_name: st.config.display_name.clone(),
            bio: st.config.bio.clone(),
            bots: st.exposed_bots(),
            ed25519_pk: st.identity.ed25519_pk_b64().to_string(),
            x25519_pk: st.identity.x25519_pk_b64().to_string(),
            addrs: st.advertised_addrs(),
            port: st.listen_port.unwrap_or(0),
            client_nonce: client_nonce.clone(),
            challenge_id: challenge.challenge_id.clone(),
            sig,
        };
        let proof_json = serde_json::to_vec(&proof).map_err(|e| LanError::CryptoFailed(e.to_string()))?;
        let aad = format!("duolo-lan/invite-client/v1\n{}", challenge.challenge_id);
        seal_aead_packed(&invite_key, &proof_json, aad.as_bytes())?
    };

    let resp = client
        .invite_redeem(
            &chosen_addr,
            &InviteRedeemRequestWire {
                v: WIRE_VERSION,
                challenge_id: challenge.challenge_id.clone(),
                ciphertext: proof_ciphertext,
            },
        )
        .await?;

    let server_aad = format!("duolo-lan/invite-server/v1\n{}", challenge.challenge_id);
    let plain = open_aead_packed(&invite_key, &resp.ciphertext, server_aad.as_bytes())?;
    let accepted: InviteRedeemAccepted =
        serde_json::from_slice(&plain).map_err(|e| LanError::CryptoFailed(e.to_string()))?;
    if !accepted.accepted {
        return Err(LanError::InvalidCode);
    }

    let mut peer_addrs = accepted.addrs;
    if !peer_addrs.contains(&chosen_addr) {
        peer_addrs.insert(0, chosen_addr);
    }
    let now = now_ms();
    let inviter_peer_id = challenge.inviter_peer_id.clone();
    let peer = PeerRecord {
        peer_id: challenge.inviter_peer_id,
        display_name: accepted.display_name,
        bio: accepted.bio,
        bots: sanitize_exposed_bots(accepted.bots),
        ed25519_pk: challenge.inviter_ed_pk,
        x25519_pk: challenge.inviter_x_pk,
        addrs: peer_addrs.clone(),
        manual_addrs: Vec::new(),
        learned_addrs: peer_addrs,
        last_learned_route_ts_ms: 0,
        paired_at: now,
        last_seen: now,
        online: true,
        tx_seq: 0,
        rx_high_seq: 0,
        last_profile_sync_seq: 0,
    };

    let mut st = state.write().unwrap_or_else(|p| p.into_inner());
    st.upsert_paired_peer(peer).map_err(|(_, _, m)| LanError::Other(anyhow::anyhow!(m)))?;
    let sync_gen = st.local_profile_gen;
    st.synced_profile_gen.insert(inviter_peer_id, sync_gen);
    Ok(st.snapshot())
}

async fn execute_request_pair(
    state: &Arc<RwLock<LanCoreState>>,
    client: &DirectLanTransport,
    peer_id: &str,
    addr: &str,
) -> Result<PairRequestView, LanError> {
    let target_addrs = parse_target_addrs(addr)?;
    let chosen_addr = target_addrs[0].clone();
    let request_id = Uuid::new_v4().to_string();
    let nonce_a = random_nonce_b64();
    let ts_ms = now_ms();

    let (req_wire, my_peer_id, my_ed, my_x) = {
        let st = state.read().unwrap_or_else(|p| p.into_inner());
        if !st.config.enabled {
            return Err(LanError::Disabled);
        }
        if st.is_revoked_peer(Some(peer_id), None, None) {
            return Err(LanError::PeerRevoked(peer_id.to_string()));
        }
        let sig_bytes = pair_req_sig_bytes(
            &request_id,
            &st.identity.peer_id,
            st.identity.ed25519_pk_b64(),
            st.identity.x25519_pk_b64(),
            &nonce_a,
            ts_ms,
        );
        let sig = st.identity.sign("duolo-lan/pair-req/v1", &sig_bytes);
        let wire = PairRequestWire {
            v: WIRE_VERSION,
            request_id: request_id.clone(),
            from_peer_id: st.identity.peer_id.clone(),
            display_name: st.config.display_name.clone(),
            bio: st.config.bio.clone(),
            ed25519_pk: st.identity.ed25519_pk_b64().to_string(),
            x25519_pk: st.identity.x25519_pk_b64().to_string(),
            addrs: st.advertised_addrs(),
            port: st.listen_port.unwrap_or(0),
            nonce: nonce_a.clone(),
            ts_ms,
            sig,
        };
        (
            wire,
            st.identity.peer_id.clone(),
            st.identity.ed25519_pk_b64().to_string(),
            st.identity.x25519_pk_b64().to_string(),
        )
    };

    let resp = client.send_pair_request(&chosen_addr, &req_wire).await?;
    if !peer_id.is_empty() && resp.responder_peer_id != peer_id {
        return Err(LanError::SignatureInvalid);
    }
    verify_peer_id(&resp.responder_peer_id, &resp.ed25519_pk, &resp.x25519_pk)?;
    {
        let st = state.read().unwrap_or_else(|p| p.into_inner());
        if st.is_revoked_peer(Some(&resp.responder_peer_id), Some(&resp.ed25519_pk), Some(&resp.x25519_pk)) {
            return Err(LanError::PeerRevoked(resp.responder_peer_id));
        }
    }
    let challenge_sig_bytes = pair_challenge_sig_bytes(&PairChallengeSig {
        request_id: &resp.request_id,
        responder_peer_id: &resp.responder_peer_id,
        ed25519_pk: &resp.ed25519_pk,
        x25519_pk: &resp.x25519_pk,
        initiator_peer_id: &my_peer_id,
        nonce_a: &nonce_a,
        nonce_b: &resp.nonce_b,
        ts_ms: resp.ts_ms,
    });
    verify_b64(&resp.ed25519_pk, "duolo-lan/pair-challenge/v1", &challenge_sig_bytes, &resp.sig)?;

    let sas_code = derive_sas_code(
        crate::crypto::SasPeer {
            peer_id: &my_peer_id,
            ed25519_pk_b64: &my_ed,
            x25519_pk_b64: &my_x,
            nonce_b64: &nonce_a,
        },
        crate::crypto::SasPeer {
            peer_id: &resp.responder_peer_id,
            ed25519_pk_b64: &resp.ed25519_pk,
            x25519_pk_b64: &resp.x25519_pk,
            nonce_b64: &resp.nonce_b,
        },
    )?;

    let mut addrs = resp.addrs;
    if !addrs.contains(&chosen_addr) {
        addrs.insert(0, chosen_addr.clone());
    }
    let now = now_ms();
    let view = PairRequestView {
        request_id: request_id.clone(),
        direction: PairRequestDirection::Outgoing,
        peer_id: resp.responder_peer_id,
        display_name: resp.display_name,
        bio: resp.bio,
        addr: chosen_addr,
        addrs,
        sas_code,
        created_at: now,
        expires_at: now + PAIR_REQUEST_TTL_MS,
    };

    let mut st = state.write().unwrap_or_else(|p| p.into_inner());
    st.pair_requests
        .insert(request_id, PendingPair { view: view.clone(), ed25519_pk: resp.ed25519_pk, x25519_pk: resp.x25519_pk });
    st.bump_revision();
    st.emit(LanEvent::StateChanged);
    Ok(view)
}

async fn execute_respond_pair(
    state: &Arc<RwLock<LanCoreState>>,
    client: &DirectLanTransport,
    request_id: &str,
    accept: bool,
) -> Result<LanSnapshot, LanError> {
    let (pending, decision_wire) = {
        let mut st = state.write().unwrap_or_else(|p| p.into_inner());
        let now = now_ms();
        st.prune_expired(now);
        if !st.config.enabled {
            return Err(LanError::Disabled);
        }
        let Some(pending) = st.pair_requests.get(request_id).cloned() else {
            return Err(LanError::PairRequestNotFound(request_id.to_string()));
        };
        if pending.view.direction == PairRequestDirection::Incoming && accept {
            if st.is_revoked_peer(Some(&pending.view.peer_id), Some(&pending.ed25519_pk), Some(&pending.x25519_pk)) {
                return Err(LanError::PeerRevoked(pending.view.peer_id));
            }
            if pending.view.addrs.is_empty() {
                return Err(LanError::PeerUnreachable("peer has no reachable address".into()));
            }
        }

        let my_addrs = st.advertised_addrs();
        let my_port = st.listen_port.unwrap_or(0);
        let ts_ms = now_ms();
        let sig_bytes = pair_decision_sig_bytes(request_id, &st.identity.peer_id, accept, &my_addrs, my_port, ts_ms);
        let sig = st.identity.sign("duolo-lan/pair-decision/v1", &sig_bytes);
        let wire = PairDecisionWire {
            v: WIRE_VERSION,
            request_id: request_id.to_string(),
            from_peer_id: st.identity.peer_id.clone(),
            accepted: accept,
            addrs: my_addrs,
            port: my_port,
            ts_ms,
            sig,
        };
        (pending, wire)
    };

    if pending.view.direction == PairRequestDirection::Incoming {
        if accept {
            // Surface delivery errors and keep the request retryable until the initiator confirms.
            client.send_pair_decision(&pending.view.addrs, &decision_wire).await?;
        } else if !pending.view.addrs.is_empty() {
            let _ = client.send_pair_decision(&pending.view.addrs, &decision_wire).await;
        }
    }

    let mut st = state.write().unwrap_or_else(|p| p.into_inner());
    if pending.view.direction == PairRequestDirection::Incoming && accept {
        let now = now_ms();
        let peer_id = pending.view.peer_id.clone();
        let existing_bots =
            st.peers.peers.iter().find(|p| p.peer_id == peer_id).map(|p| p.bots.clone()).unwrap_or_default();
        let peer = PeerRecord {
            peer_id: pending.view.peer_id,
            display_name: pending.view.display_name,
            bio: pending.view.bio,
            bots: existing_bots,
            ed25519_pk: pending.ed25519_pk,
            x25519_pk: pending.x25519_pk,
            addrs: pending.view.addrs.clone(),
            manual_addrs: Vec::new(),
            learned_addrs: pending.view.addrs,
            last_learned_route_ts_ms: 0,
            paired_at: now,
            last_seen: now,
            online: true,
            tx_seq: 0,
            rx_high_seq: 0,
            last_profile_sync_seq: 0,
        };
        st.upsert_paired_peer(peer).map_err(|(_, _, m)| LanError::Other(anyhow::anyhow!(m)))?;
        st.pair_requests.remove(request_id);
        st.request_profile_sync(ProfileSyncRequest::Peers { peer_ids: vec![peer_id], force: true });
    } else {
        st.pair_requests.remove(request_id);
        st.bump_revision();
        st.emit(LanEvent::StateChanged);
    }

    Ok(st.snapshot())
}

async fn execute_queue_file(
    state: &Arc<RwLock<LanCoreState>>,
    outbox_wake: &Arc<Notify>,
    peer_id: &str,
    path: &Path,
) -> Result<LanMutationResult, LanError> {
    let max_bytes = state.read().unwrap_or_else(|p| p.into_inner()).options.max_file_bytes;
    let raw_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| LanError::InvalidFileName(path.display().to_string()))?;
    let file_name = sanitize_file_name(raw_name)?;
    let (file_size, file_sha256) = hash_file_streaming(path, max_bytes).await?;

    let (file_key, nonce_prefix) = random_file_cipher();
    let transfer_id = Uuid::new_v4().to_string();
    let file_meta = FileOfferMeta {
        transfer_id,
        file_name: file_name.clone(),
        size: file_size,
        sha256: file_sha256.clone(),
        file_key: STANDARD.encode(file_key),
        nonce_prefix: STANDARD.encode(nonce_prefix),
    };

    let mut st = state.write().unwrap_or_else(|p| p.into_inner());
    if !st.config.enabled {
        return Err(LanError::Disabled);
    }
    let (peer, seq) = st.next_tx_seq(peer_id)?;
    let message_id = Uuid::new_v4().to_string();
    let now = now_ms();
    let payload = PlainPayload {
        v: WIRE_VERSION,
        kind: ExchangeKind::File,
        text: file_name.clone(),
        project_id: None,
        reply_to_id: None,
        target_bot_id: None,
        target_bot_name: None,
        display_name: None,
        bio: None,
        bots: Vec::new(),
        file: Some(file_meta.clone()),
        sender_addrs: st.advertised_addrs(),
        sender_port: st.listen_port.unwrap_or(0),
    };
    let envelope = st.identity.seal_envelope(&message_id, &peer.peer_id, &peer.x25519_pk, seq, now, &payload)?;
    let max_attempts = st.options.outbox_max_attempts.max(1);
    let item = OutboxItem {
        id: message_id.clone(),
        peer_id: peer.peer_id.clone(),
        kind: ExchangeKind::File,
        text: file_name.clone(),
        project_id: None,
        reply_to_id: None,
        target_bot_id: None,
        target_bot_name: None,
        file_path: Some(path.display().to_string()),
        status: DeliveryStatus::Queued,
        attempts: 0,
        max_attempts,
        next_retry_ms: now,
        created_at: now,
        updated_at: now,
        last_error: None,
        last_error_code: None,
        envelope: Some(envelope),
        file_meta: Some(file_meta),
    };
    let exchange = LanExchange {
        id: message_id,
        peer_id: peer.peer_id,
        direction: ExchangeDirection::Outbound,
        kind: ExchangeKind::File,
        text: file_name.clone(),
        project_id: None,
        reply_to_id: None,
        target_bot_id: None,
        target_bot_name: None,
        created_at: now,
        status: DeliveryStatus::Queued,
        error: None,
        error_code: None,
        file_name: Some(file_name),
        file_size: Some(file_size),
        file_sha256: Some(file_sha256),
        file_path: Some(path.display().to_string()),
        triage_status: TriageStatus::None,
        draft_reply: None,
        redaction_warnings: Vec::new(),
        triage_error: None,
        triage_error_code: None,
        triage_fallback: None,
        triage_generation: 0,
    };
    let result = st.enqueue_outbox(item, exchange)?;
    outbox_wake.notify_one();
    Ok(result)
}

fn spawn_profile_sync(
    state: &Arc<RwLock<LanCoreState>>,
    client: &DirectLanTransport,
    req: ProfileSyncRequest,
    stop_rx: &watch::Receiver<bool>,
    tasks: &mut Vec<tokio::task::JoinHandle<()>>,
) {
    let batch = prepare_profile_sync_batch(state, req);
    for (target, envelope, profile_gen) in batch {
        let st = state.clone();
        let cl = client.clone();
        let mut stop = stop_rx.clone();
        tasks.push(tokio::spawn(async move {
            send_profile_sync_one(&st, &cl, target, envelope, profile_gen, &mut stop).await;
        }));
    }
}

fn prepare_profile_sync_batch(
    state: &Arc<RwLock<LanCoreState>>,
    req: ProfileSyncRequest,
) -> Vec<(PeerTarget, crate::protocol::EncryptedEnvelope, u64)> {
    let mut st = state.write().unwrap_or_else(|p| p.into_inner());
    if !st.config.enabled {
        return Vec::new();
    }
    let current_gen = st.local_profile_gen;
    let exposed_bots = st.exposed_bots();
    let display_name = st.config.display_name.clone();
    let bio = st.config.bio.clone();
    let sender_addrs = st.advertised_addrs();
    let sender_port = st.listen_port.unwrap_or(0);
    let now = now_ms();

    let (target_ids, force) = match req {
        ProfileSyncRequest::Peers { peer_ids, force } => (Some(peer_ids), force),
        ProfileSyncRequest::OnlinePeers => {
            let ids: Vec<String> = st.online_peers.iter().cloned().collect();
            (Some(ids), false)
        }
        ProfileSyncRequest::AllKnownPeers => (None, false),
    };

    let selected_indices: Vec<usize> = st
        .peers
        .peers
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            if p.addrs.is_empty() {
                return false;
            }
            if st.revoked.is_revoked(Some(&p.peer_id), Some(&p.ed25519_pk), Some(&p.x25519_pk)) {
                return false;
            }
            if let Some(ids) = &target_ids {
                if !ids.iter().any(|id| id == &p.peer_id) {
                    return false;
                }
            }
            force || st.synced_profile_gen.get(&p.peer_id) != Some(&current_gen)
        })
        .map(|(idx, _)| idx)
        .collect();

    if selected_indices.is_empty() {
        return Vec::new();
    }

    let mut batch = Vec::with_capacity(selected_indices.len());
    let mut peers_dirty = false;
    for idx in selected_indices {
        let (peer_id, peer_addrs, ed_pk, x_pk, seq) = {
            let peer = &mut st.peers.peers[idx];
            peer.tx_seq += 1;
            peers_dirty = true;
            (peer.peer_id.clone(), peer.addrs.clone(), peer.ed25519_pk.clone(), peer.x25519_pk.clone(), peer.tx_seq)
        };
        let message_id = Uuid::new_v4().to_string();
        let payload = PlainPayload {
            v: WIRE_VERSION,
            kind: ExchangeKind::ProfileSync,
            text: String::new(),
            project_id: None,
            reply_to_id: None,
            target_bot_id: None,
            target_bot_name: None,
            display_name: Some(display_name.clone()),
            bio: Some(bio.clone()),
            bots: exposed_bots.clone(),
            file: None,
            sender_addrs: sender_addrs.clone(),
            sender_port,
        };
        if let Ok(envelope) = st.identity.seal_envelope(&message_id, &peer_id, &x_pk, seq, now, &payload) {
            st.synced_profile_gen.insert(peer_id.clone(), current_gen);
            batch.push((
                PeerTarget { peer_id, addrs: peer_addrs, ed25519_pk: ed_pk, x25519_pk: x_pk },
                envelope,
                current_gen,
            ));
        }
    }

    if peers_dirty && save_peers(&st.paths.peers_file(), &st.peers).is_err() {
        st.ancillary_peers_dirty = true;
    }
    batch
}

async fn send_profile_sync_one(
    state: &Arc<RwLock<LanCoreState>>,
    client: &DirectLanTransport,
    target: PeerTarget,
    envelope: crate::protocol::EncryptedEnvelope,
    profile_gen: u64,
    stop_rx: &mut watch::Receiver<bool>,
) {
    if *stop_rx.borrow() {
        return;
    }
    let mut result = tokio::select! {
        biased;
        _ = stop_rx.changed() => return,
        res = client.send_envelope(&target, &envelope) => res,
    };
    if let Err(LanError::Transport(ref msg)) = result {
        if msg.contains("[unknown_peer]") {
            tokio::select! {
                biased;
                _ = stop_rx.changed() => return,
                _ = tokio::time::sleep(std::time::Duration::from_millis(75)) => {}
            }
            result = tokio::select! {
                biased;
                _ = stop_rx.changed() => return,
                res = client.send_envelope(&target, &envelope) => res,
            };
        }
    }

    let mut st = state.write().unwrap_or_else(|p| p.into_inner());
    match result {
        Ok(_) => {
            let was_online = st.online_peers.contains(&target.peer_id);
            st.online_peers.insert(target.peer_id.clone());
            if let Some(peer) = st.peers.peers.iter_mut().find(|p| p.peer_id == target.peer_id) {
                peer.last_seen = now_ms();
            }
            if !was_online {
                st.bump_revision();
                st.emit(LanEvent::StateChanged);
            }
        }
        Err(_) => {
            if st.synced_profile_gen.get(&target.peer_id) == Some(&profile_gen) {
                st.synced_profile_gen.remove(&target.peer_id);
            }
        }
    }
}

//! Persistent transactional outbox worker with exponential backoff and dead-letter handling.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::sync::{watch, Notify};

use crate::crypto::{decode_key32, decode_nonce4, hex_encode};
use crate::error::{classify_delivery_error, is_non_retryable_delivery_error, LanError};
use crate::state::{restore_failed_reply_ask, LanCoreState};
use crate::store::{now_ms, save_exchanges, save_outbox, save_peers, OutboxItem};
use crate::transport::{FileStreamSpec, PeerTarget, Transport, FILE_CHUNK_SIZE};
use crate::types::{DeliveryStatus, ExchangeKind, LanEvent};

const MAX_BACKOFF_MS: u64 = 60_000;

pub(crate) async fn run_outbox_loop(
    state: Arc<RwLock<LanCoreState>>,
    transport: Arc<dyn Transport>,
    wake: Arc<Notify>,
    mut stop_rx: watch::Receiver<bool>,
    mut enabled_rx: watch::Receiver<bool>,
) {
    let base_backoff = {
        let st = state.read().unwrap_or_else(|p| p.into_inner());
        st.options.outbox_base_backoff
    };
    let poll_interval = base_backoff.clamp(Duration::from_millis(20), Duration::from_millis(500));

    loop {
        if *stop_rx.borrow() || !*enabled_rx.borrow() {
            break;
        }
        {
            let mut st = state.write().unwrap_or_else(|p| p.into_inner());
            let _ = st.prune_expired(now_ms());
        }
        process_due_items(&state, &transport, &mut stop_rx, &mut enabled_rx).await;

        tokio::select! {
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    break;
                }
            }
            changed = enabled_rx.changed() => {
                if changed.is_err() || !*enabled_rx.borrow() {
                    break;
                }
            }
            _ = wake.notified() => {}
            _ = tokio::time::sleep(poll_interval) => {}
        }
    }
}

pub(crate) async fn process_due_items(
    state: &Arc<RwLock<LanCoreState>>,
    transport: &Arc<dyn Transport>,
    stop_rx: &mut watch::Receiver<bool>,
    enabled_rx: &mut watch::Receiver<bool>,
) {
    let due_ids: Vec<String> = {
        let st = state.read().unwrap_or_else(|p| p.into_inner());
        if !st.config.enabled {
            return;
        }
        let now = now_ms();
        st.outbox
            .items
            .iter()
            .filter(|item| item.status == DeliveryStatus::Queued && item.next_retry_ms <= now)
            .map(|item| item.id.clone())
            .collect()
    };

    for id in due_ids {
        if *stop_rx.borrow() || !*enabled_rx.borrow() {
            break;
        }
        {
            let st = state.read().unwrap_or_else(|p| p.into_inner());
            if !st.config.enabled {
                break;
            }
        }
        deliver_one(state, transport, &id, stop_rx, enabled_rx).await;
    }
}

async fn deliver_one(
    state: &Arc<RwLock<LanCoreState>>,
    transport: &Arc<dyn Transport>,
    item_id: &str,
    stop_rx: &mut watch::Receiver<bool>,
    enabled_rx: &mut watch::Receiver<bool>,
) {
    let job: Option<(OutboxItem, PeerTarget, u64)> = {
        let mut st = state.write().unwrap_or_else(|p| p.into_inner());
        if !st.config.enabled {
            return;
        }
        let Some(pos) = st.outbox.items.iter().position(|i| i.id == item_id && i.status == DeliveryStatus::Queued)
        else {
            return;
        };
        if st.outbox.items[pos].attempts >= st.outbox.items[pos].max_attempts.max(1) {
            let code =
                st.outbox.items[pos].last_error_code.clone().unwrap_or_else(|| "max_retries_exceeded".to_string());
            let reason = st.outbox.items[pos].last_error.clone().unwrap_or_else(|| "max retries exceeded".to_string());
            mark_dead_letter(&mut st, pos, &code, &reason);
            return;
        }
        let peer_id = st.outbox.items[pos].peer_id.clone();

        if st.is_revoked_peer(Some(&peer_id), None, None) {
            mark_dead_letter(&mut st, pos, "peer_revoked", "peer is revoked");
            return;
        }
        let Some(peer) = st.peers.peers.iter().find(|p| p.peer_id == peer_id).cloned() else {
            mark_dead_letter(&mut st, pos, "peer_unpaired", "peer not found");
            return;
        };
        if st.is_revoked_peer(Some(&peer.peer_id), Some(&peer.ed25519_pk), Some(&peer.x25519_pk)) {
            mark_dead_letter(&mut st, pos, "peer_revoked", "peer key is revoked");
            return;
        }

        let now = now_ms();
        let mut next_outbox = st.outbox.clone();
        next_outbox.items[pos].status = DeliveryStatus::Sending;
        next_outbox.items[pos].updated_at = now;
        let cloned_item = next_outbox.items[pos].clone();

        let mut next_exchanges = st.exchanges.clone();
        if let Some(ex) = next_exchanges.exchanges.iter_mut().find(|e| e.id == item_id) {
            ex.status = DeliveryStatus::Sending;
        }

        if save_outbox(&st.paths.outbox_file(), &next_outbox).is_err() {
            return;
        }
        if save_exchanges(&st.paths.exchanges_file(), &next_exchanges).is_err() {
            let _ = save_outbox(&st.paths.outbox_file(), &st.outbox);
            return;
        }
        st.outbox = next_outbox;
        st.exchanges = next_exchanges;
        st.bump_revision();
        st.emit(LanEvent::OutboxUpdated {
            exchange_id: item_id.to_string(),
            status: DeliveryStatus::Sending,
            error: None,
        });

        let target = PeerTarget {
            peer_id: peer.peer_id,
            addrs: peer.addrs,
            ed25519_pk: peer.ed25519_pk,
            x25519_pk: peer.x25519_pk,
        };
        let base_backoff_ms = u64::try_from(st.options.outbox_base_backoff.as_millis()).unwrap_or(2000);
        Some((cloned_item, target, base_backoff_ms))
    };

    let Some((item, target, base_backoff_ms)) = job else {
        return;
    };
    let Some(envelope) = item.envelope.as_ref() else {
        let mut st = state.write().unwrap_or_else(|p| p.into_inner());
        if let Some(pos) = st.outbox.items.iter().position(|i| i.id == item_id) {
            mark_dead_letter(&mut st, pos, "transport_error", "missing sealed envelope");
        }
        return;
    };

    enum Outcome {
        Done(Result<crate::transport::DeliveryAck, LanError>),
        Cancelled,
    }

    let outcome = if item.kind == ExchangeKind::File {
        let Some(file_path_str) = item.file_path.as_deref() else {
            let mut st = state.write().unwrap_or_else(|p| p.into_inner());
            if let Some(pos) = st.outbox.items.iter().position(|i| i.id == item_id) {
                mark_dead_letter(&mut st, pos, "file_missing", "missing source file path");
            }
            return;
        };
        let file_meta = item
            .file_meta
            .as_ref()
            .ok_or_else(|| LanError::Transport("missing file transfer metadata".into()))
            .and_then(|meta| {
                Ok((
                    meta.transfer_id.clone(),
                    meta.size,
                    decode_key32(&meta.file_key)?,
                    decode_nonce4(&meta.nonce_prefix)?,
                ))
            });
        match file_meta {
            Ok((transfer_id, size, file_key, nonce_prefix)) => {
                let fut = transport.send_file_stream(
                    &target,
                    FileStreamSpec {
                        offer: envelope,
                        transfer_id: &transfer_id,
                        file_path: Path::new(file_path_str),
                        file_size: size,
                        file_key: &file_key,
                        base_nonce_prefix: nonce_prefix,
                    },
                );
                tokio::select! {
                    biased;
                    _ = wait_cancelled(stop_rx, enabled_rx) => Outcome::Cancelled,
                    res = fut => Outcome::Done(res),
                }
            }
            Err(err) => Outcome::Done(Err(err)),
        }
    } else {
        let fut = transport.send_envelope(&target, envelope);
        tokio::select! {
            biased;
            _ = wait_cancelled(stop_rx, enabled_rx) => Outcome::Cancelled,
            res = fut => Outcome::Done(res),
        }
    };

    let mut st = state.write().unwrap_or_else(|p| p.into_inner());
    let Some(pos) = st.outbox.items.iter().position(|i| i.id == item_id) else {
        return;
    };
    let now = now_ms();

    let result = match outcome {
        Outcome::Cancelled => {
            requeue_interrupted(&mut st, pos, now);
            return;
        }
        Outcome::Done(res) => res,
    };

    match result {
        Ok(_ack) => {
            let mut next_exchanges = st.exchanges.clone();
            let updated_ex = next_exchanges.exchanges.iter_mut().find(|e| e.id == item_id).map(|ex| {
                ex.status = DeliveryStatus::Delivered;
                ex.error = None;
                ex.error_code = None;
                ex.clone()
            });
            // Persist exchanges(Delivered) BEFORE removing from outbox so crash recovery never re-sends.
            if save_exchanges(&st.paths.exchanges_file(), &next_exchanges).is_err() {
                requeue_interrupted(&mut st, pos, now);
                return;
            }

            let mut next_outbox = st.outbox.clone();
            next_outbox.items.remove(pos);
            if let Err(err) = save_outbox(&st.paths.outbox_file(), &next_outbox) {
                eprintln!("lan: outbox cleanup save failed after Delivered commit: {err:#}");
            }

            st.exchanges = next_exchanges;
            st.outbox = next_outbox;
            st.online_peers.insert(target.peer_id.clone());
            if let Some(peer) = st.peers.peers.iter_mut().find(|p| p.peer_id == target.peer_id) {
                peer.last_seen = now;
                let _ = save_peers(&st.paths.peers_file(), &st.peers);
            }
            st.bump_revision();
            st.emit(LanEvent::OutboxUpdated {
                exchange_id: item_id.to_string(),
                status: DeliveryStatus::Delivered,
                error: None,
            });
            if let Some(ex) = updated_ex {
                st.emit(LanEvent::ExchangeUpdated(ex));
            }
        }
        Err(err) => {
            let err_msg = err.to_string();
            let err_code = classify_delivery_error(&err);
            let non_retryable = is_non_retryable_delivery_error(&err);
            let next_attempts = st.outbox.items[pos].attempts + 1;
            let max_attempts = st.outbox.items[pos].max_attempts.max(1);

            if non_retryable {
                st.outbox.items[pos].attempts = max_attempts;
                mark_dead_letter(&mut st, pos, err_code, &err_msg);
            } else if next_attempts >= max_attempts {
                st.outbox.items[pos].attempts = next_attempts;
                mark_dead_letter(&mut st, pos, "max_retries_exceeded", &err_msg);
            } else {
                let shift = (next_attempts - 1).min(10);
                let backoff = base_backoff_ms.saturating_mul(1u64 << shift).min(MAX_BACKOFF_MS);
                let mut next_outbox = st.outbox.clone();
                next_outbox.items[pos].attempts = next_attempts;
                next_outbox.items[pos].status = DeliveryStatus::Queued;
                next_outbox.items[pos].next_retry_ms = now + backoff;
                next_outbox.items[pos].updated_at = now;
                next_outbox.items[pos].last_error = Some(err_msg.clone());
                next_outbox.items[pos].last_error_code = Some(err_code.to_string());

                let mut next_exchanges = st.exchanges.clone();
                if let Some(ex) = next_exchanges.exchanges.iter_mut().find(|e| e.id == item_id) {
                    ex.status = DeliveryStatus::Queued;
                    ex.error = Some(err_msg.clone());
                    ex.error_code = Some(err_code.to_string());
                }

                if let Err(err) = save_outbox(&st.paths.outbox_file(), &next_outbox) {
                    eprintln!("lan: outbox retry save failed, keeping queued in memory: {err:#}");
                } else if let Err(err) = save_exchanges(&st.paths.exchanges_file(), &next_exchanges) {
                    eprintln!("lan: exchanges retry save failed, keeping queued in memory: {err:#}");
                }
                // Never leave live items stuck in Sending if persistence failed.
                st.outbox = next_outbox;
                st.exchanges = next_exchanges;
                st.bump_revision();
                st.emit(LanEvent::OutboxUpdated {
                    exchange_id: item_id.to_string(),
                    status: DeliveryStatus::Queued,
                    error: Some(err_msg),
                });
            }
        }
    }
}

async fn wait_cancelled(stop_rx: &mut watch::Receiver<bool>, enabled_rx: &mut watch::Receiver<bool>) {
    loop {
        if *stop_rx.borrow() || !*enabled_rx.borrow() {
            return;
        }
        tokio::select! {
            res = stop_rx.changed() => {
                if res.is_err() || *stop_rx.borrow() {
                    return;
                }
            }
            res = enabled_rx.changed() => {
                if res.is_err() || !*enabled_rx.borrow() {
                    return;
                }
            }
        }
    }
}

fn requeue_interrupted(st: &mut LanCoreState, pos: usize, now: u64) {
    let item_id = st.outbox.items[pos].id.clone();
    let mut next_outbox = st.outbox.clone();
    next_outbox.items[pos].status = DeliveryStatus::Queued;
    next_outbox.items[pos].updated_at = now;

    let mut next_exchanges = st.exchanges.clone();
    let updated_ex = next_exchanges.exchanges.iter_mut().find(|e| e.id == item_id).map(|ex| {
        ex.status = DeliveryStatus::Queued;
        ex.clone()
    });
    if let Err(err) = save_outbox(&st.paths.outbox_file(), &next_outbox) {
        eprintln!("lan: requeue outbox save failed, resetting in memory: {err:#}");
    } else if let Err(err) = save_exchanges(&st.paths.exchanges_file(), &next_exchanges) {
        eprintln!("lan: requeue exchanges save failed, resetting in memory: {err:#}");
    }
    st.outbox = next_outbox;
    st.exchanges = next_exchanges;
    st.bump_revision();
    st.emit(LanEvent::OutboxUpdated { exchange_id: item_id, status: DeliveryStatus::Queued, error: None });
    if let Some(ex) = updated_ex {
        st.emit(LanEvent::ExchangeUpdated(ex));
    }
}

fn mark_dead_letter(st: &mut LanCoreState, pos: usize, error_code: &str, reason: &str) {
    let now = now_ms();
    let item_id = st.outbox.items[pos].id.clone();
    let mut next_outbox = st.outbox.clone();
    next_outbox.items[pos].status = DeliveryStatus::Failed;
    next_outbox.items[pos].updated_at = now;
    next_outbox.items[pos].last_error = Some(reason.to_string());
    next_outbox.items[pos].last_error_code = Some(error_code.to_string());

    let mut next_exchanges = st.exchanges.clone();
    let mut ask_to_restore: Option<String> = None;
    let updated_ex = next_exchanges.exchanges.iter_mut().find(|e| e.id == item_id).map(|ex| {
        ex.status = DeliveryStatus::Failed;
        ex.error = Some(reason.to_string());
        ex.error_code = Some(error_code.to_string());
        if ex.kind == ExchangeKind::Reply {
            ask_to_restore = ex.reply_to_id.clone();
        }
        ex.clone()
    });
    let restored_ask = ask_to_restore
        .and_then(|ask_id| restore_failed_reply_ask(&mut next_exchanges.exchanges, &ask_id, error_code, reason));

    if let Err(err) = save_outbox(&st.paths.outbox_file(), &next_outbox) {
        eprintln!("lan: dead-letter outbox save failed, reverting to queued for retry: {err:#}");
        fallback_queue_dead_letter(st, pos, now, error_code, reason);
        return;
    }
    if let Err(err) = save_exchanges(&st.paths.exchanges_file(), &next_exchanges) {
        eprintln!("lan: dead-letter exchanges save failed, reverting outbox to queued: {err:#}");
        fallback_queue_dead_letter(st, pos, now, error_code, reason);
        return;
    }

    st.outbox = next_outbox;
    st.exchanges = next_exchanges;
    st.bump_revision();
    st.emit(LanEvent::OutboxUpdated {
        exchange_id: item_id,
        status: DeliveryStatus::Failed,
        error: Some(reason.to_string()),
    });
    if let Some(ex) = updated_ex {
        st.emit(LanEvent::ExchangeUpdated(ex));
    }
    if let Some(ask) = restored_ask {
        st.emit(LanEvent::ExchangeUpdated(ask));
    }
}

fn fallback_queue_dead_letter(st: &mut LanCoreState, pos: usize, now: u64, error_code: &str, reason: &str) {
    let item_id = st.outbox.items[pos].id.clone();
    let backoff = u64::try_from(st.options.outbox_base_backoff.as_millis()).unwrap_or(200).clamp(50, 2_000);
    let max_attempts = st.outbox.items[pos].max_attempts.max(1);
    st.outbox.items[pos].attempts = st.outbox.items[pos].attempts.max(max_attempts);
    st.outbox.items[pos].status = DeliveryStatus::Queued;
    st.outbox.items[pos].next_retry_ms = now + backoff;
    st.outbox.items[pos].updated_at = now;
    st.outbox.items[pos].last_error = Some(reason.to_string());
    st.outbox.items[pos].last_error_code = Some(error_code.to_string());
    if let Some(ex) = st.exchanges.exchanges.iter_mut().find(|e| e.id == item_id) {
        ex.status = DeliveryStatus::Queued;
        ex.error = Some(reason.to_string());
        ex.error_code = Some(error_code.to_string());
    }
    let _ = save_outbox(&st.paths.outbox_file(), &st.outbox);
    st.bump_revision();
    st.emit(LanEvent::OutboxUpdated {
        exchange_id: item_id,
        status: DeliveryStatus::Queued,
        error: Some(reason.to_string()),
    });
}

pub(crate) async fn hash_file_streaming(path: &Path, max_bytes: u64) -> Result<(u64, String), LanError> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let meta = std::fs::metadata(&path)?;
        if !meta.is_file() {
            return Err(LanError::InvalidFileName(format!("{} is not a regular file", path.display())));
        }
        let size = meta.len();
        if size > max_bytes {
            return Err(LanError::FileTooLarge { size, max: max_bytes });
        }
        let mut file = File::open(&path)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; FILE_CHUNK_SIZE];
        let mut total = 0u64;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total = total.checked_add(n as u64).ok_or(LanError::FileTooLarge { size: u64::MAX, max: max_bytes })?;
            if total > max_bytes {
                return Err(LanError::FileTooLarge { size: total, max: max_bytes });
            }
            hasher.update(&buf[..n]);
        }
        Ok((total, hex_encode(&hasher.finalize())))
    })
    .await
    .map_err(|e| LanError::Transport(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::broadcast;

    use super::*;
    use crate::state::LanOptions;
    use crate::transport::{BoxFuture, DeliveryAck};
    use crate::types::{ExchangeDirection, LanExchange, PeerRecord};

    #[derive(Debug)]
    struct FailAndBreakDiskTransport {
        calls: AtomicUsize,
        break_path: std::path::PathBuf,
        break_on_call: usize,
    }

    impl Transport for FailAndBreakDiskTransport {
        fn send_envelope<'a>(
            &'a self,
            _target: &'a PeerTarget,
            _envelope: &'a crate::protocol::EncryptedEnvelope,
        ) -> BoxFuture<'a, Result<DeliveryAck, LanError>> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if n == self.break_on_call {
                let _ = std::fs::remove_file(&self.break_path);
                let _ = std::fs::create_dir_all(&self.break_path);
            }
            Box::pin(async move { Err(LanError::PeerUnreachable("offline".into())) })
        }

        fn send_file_stream<'a>(
            &'a self,
            _target: &'a PeerTarget,
            _spec: FileStreamSpec<'a>,
        ) -> BoxFuture<'a, Result<DeliveryAck, LanError>> {
            Box::pin(async move { Err(LanError::PeerUnreachable("offline".into())) })
        }
    }

    #[tokio::test]
    async fn p1_7_persistence_failure_never_leaves_item_stuck_in_sending() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = LanOptions::new(dir.path().join("lan"));
        opts.enable_multicast = false;
        opts.candidate_ips_override = Some(vec!["127.0.0.1".to_string()]);
        opts.outbox_base_backoff = Duration::from_millis(1);
        opts.outbox_max_attempts = 2;
        let (tx, _rx) = broadcast::channel(32);
        let mut core = LanCoreState::load(opts, tx).unwrap();
        core.config.enabled = true;
        core.peers.peers.push(PeerRecord {
            peer_id: "peer-1".into(),
            addrs: vec!["127.0.0.1:47422".into()],
            ..PeerRecord::default()
        });
        let item = OutboxItem {
            id: "msg-1".into(),
            peer_id: "peer-1".into(),
            kind: ExchangeKind::Chat,
            text: "hi".into(),
            status: DeliveryStatus::Queued,
            attempts: 0,
            max_attempts: 2,
            next_retry_ms: 0,
            envelope: Some(crate::protocol::EncryptedEnvelope::default()),
            ..OutboxItem::default()
        };
        let ex = LanExchange {
            id: "msg-1".into(),
            peer_id: "peer-1".into(),
            direction: ExchangeDirection::Outbound,
            kind: ExchangeKind::Chat,
            text: "hi".into(),
            status: DeliveryStatus::Queued,
            ..LanExchange::default()
        };
        core.enqueue_outbox(item, ex).unwrap();

        let exchanges_path = core.paths.exchanges_file();
        let state = Arc::new(RwLock::new(core));
        let transport_impl = Arc::new(FailAndBreakDiskTransport {
            calls: AtomicUsize::new(0),
            break_path: exchanges_path.clone(),
            break_on_call: 1,
        });
        let transport: Arc<dyn Transport> = transport_impl.clone();
        let (_stop_tx, mut stop_rx) = watch::channel(false);
        let (_en_tx, mut en_rx) = watch::channel(true);

        // Attempt 1 (retryable): exchanges.json becomes a directory mid-flight -> retry persistence fails.
        // Item must revert to Queued (never stuck in Sending).
        deliver_one(&state, &transport, "msg-1", &mut stop_rx, &mut en_rx).await;
        {
            let st = state.read().unwrap();
            assert_eq!(st.outbox.items[0].status, DeliveryStatus::Queued);
            assert_eq!(st.outbox.items[0].attempts, 1);
            assert_eq!(st.outbox.items[0].last_error_code.as_deref(), Some("peer_unreachable"));
        }

        // Restore exchanges.json, then break it again on attempt 2 (dead-letter path).
        std::fs::remove_dir_all(&exchanges_path).unwrap();
        save_exchanges(&exchanges_path, &state.read().unwrap().exchanges).unwrap();
        let transport2_impl = Arc::new(FailAndBreakDiskTransport {
            calls: AtomicUsize::new(0),
            break_path: exchanges_path.clone(),
            break_on_call: 1,
        });
        let transport2: Arc<dyn Transport> = transport2_impl.clone();
        state.write().unwrap().outbox.items[0].next_retry_ms = 0;

        deliver_one(&state, &transport2, "msg-1", &mut stop_rx, &mut en_rx).await;
        {
            let st = state.read().unwrap();
            assert_eq!(st.outbox.items[0].status, DeliveryStatus::Queued, "must NOT remain stuck in Sending");
            assert_eq!(st.outbox.items[0].last_error_code.as_deref(), Some("max_retries_exceeded"));
        }

        // Restore exchanges.json writability; next tick must dead-letter without re-calling transport.
        std::fs::remove_dir_all(&exchanges_path).unwrap();
        save_exchanges(&exchanges_path, &state.read().unwrap().exchanges).unwrap();
        state.write().unwrap().outbox.items[0].next_retry_ms = 0;
        let calls_before = transport2_impl.calls.load(Ordering::SeqCst);
        deliver_one(&state, &transport2, "msg-1", &mut stop_rx, &mut en_rx).await;
        assert_eq!(transport2_impl.calls.load(Ordering::SeqCst), calls_before, "must not re-send after max_attempts");
        {
            let st = state.read().unwrap();
            assert_eq!(st.outbox.items[0].status, DeliveryStatus::Failed);
            assert_eq!(st.exchanges.exchanges[0].status, DeliveryStatus::Failed);
            assert_eq!(st.exchanges.exchanges[0].error_code.as_deref(), Some("max_retries_exceeded"));
        }
    }

    #[derive(Debug)]
    struct PermanentFileErrorTransport {
        calls: AtomicUsize,
        kind: &'static str,
    }

    impl Transport for PermanentFileErrorTransport {
        fn send_envelope<'a>(
            &'a self,
            _target: &'a PeerTarget,
            _envelope: &'a crate::protocol::EncryptedEnvelope,
        ) -> BoxFuture<'a, Result<DeliveryAck, LanError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { Err(LanError::Transport("unexpected envelope call".into())) })
        }

        fn send_file_stream<'a>(
            &'a self,
            _target: &'a PeerTarget,
            _spec: FileStreamSpec<'a>,
        ) -> BoxFuture<'a, Result<DeliveryAck, LanError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let err = match self.kind {
                "too_large" => LanError::FileTooLarge { size: 1024, max: 128 },
                "checksum_mismatch" => LanError::ChecksumMismatch,
                _ => LanError::Transport("HTTP 400 [transfer_failed]: corrupt stream".into()),
            };
            Box::pin(async move { Err(err) })
        }
    }

    #[tokio::test]
    async fn w5_6_permanent_file_failures_dead_letter_without_retry() {
        for (kind, expected_code) in [
            ("too_large", "file_too_large"),
            ("checksum_mismatch", "checksum_mismatch"),
            ("transfer_failed", "rejected"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut opts = LanOptions::new(dir.path().join("lan"));
            opts.enable_multicast = false;
            opts.candidate_ips_override = Some(vec!["127.0.0.1".to_string()]);
            opts.outbox_max_attempts = 5;
            let (tx, _rx) = broadcast::channel(16);
            let mut core = LanCoreState::load(opts, tx).unwrap();
            core.config.enabled = true;
            core.peers.peers.push(PeerRecord {
                peer_id: "peer-1".into(),
                addrs: vec!["127.0.0.1:47422".into()],
                ..PeerRecord::default()
            });
            let src = dir.path().join("data.bin");
            std::fs::write(&src, b"payload").unwrap();
            let item = OutboxItem {
                id: "file-1".into(),
                peer_id: "peer-1".into(),
                kind: ExchangeKind::File,
                text: "data.bin".into(),
                file_path: Some(src.display().to_string()),
                status: DeliveryStatus::Queued,
                attempts: 0,
                max_attempts: 5,
                next_retry_ms: 0,
                envelope: Some(crate::protocol::EncryptedEnvelope::default()),
                file_meta: Some(crate::protocol::FileOfferMeta {
                    transfer_id: "t1".into(),
                    file_name: "data.bin".into(),
                    size: 7,
                    sha256: "00".repeat(32),
                    file_key: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [1u8; 32]),
                    nonce_prefix: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [2u8; 4]),
                }),
                ..OutboxItem::default()
            };
            let ex = LanExchange {
                id: "file-1".into(),
                peer_id: "peer-1".into(),
                direction: ExchangeDirection::Outbound,
                kind: ExchangeKind::File,
                text: "data.bin".into(),
                status: DeliveryStatus::Queued,
                ..LanExchange::default()
            };
            core.enqueue_outbox(item, ex).unwrap();

            let state = Arc::new(RwLock::new(core));
            let transport_impl = Arc::new(PermanentFileErrorTransport { calls: AtomicUsize::new(0), kind });
            let transport: Arc<dyn Transport> = transport_impl.clone();
            let (_stop_tx, mut stop_rx) = watch::channel(false);
            let (_en_tx, mut en_rx) = watch::channel(true);

            deliver_one(&state, &transport, "file-1", &mut stop_rx, &mut en_rx).await;
            assert_eq!(transport_impl.calls.load(Ordering::SeqCst), 1, "{kind} must not retry");
            let st = state.read().unwrap();
            assert_eq!(st.outbox.items[0].status, DeliveryStatus::Failed);
            assert_eq!(st.outbox.items[0].attempts, 5);
            assert_eq!(st.outbox.items[0].last_error_code.as_deref(), Some(expected_code));
            assert_eq!(st.exchanges.exchanges[0].status, DeliveryStatus::Failed);
            assert_eq!(st.exchanges.exchanges[0].error_code.as_deref(), Some(expected_code));
        }
    }
}

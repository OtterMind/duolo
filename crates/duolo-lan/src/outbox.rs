//! Persistent transactional outbox worker with exponential backoff and dead-letter handling.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::sync::{watch, Notify};

use crate::crypto::{decode_key32, decode_nonce4, hex_encode};
use crate::error::LanError;
use crate::state::LanCoreState;
use crate::store::{now_ms, save_exchanges, save_outbox, OutboxItem};
use crate::transport::{FileStreamSpec, PeerTarget, Transport, FILE_CHUNK_SIZE};
use crate::types::{DeliveryStatus, ExchangeKind, LanEvent};

const MAX_BACKOFF_MS: u64 = 60_000;

/// Runs the background outbox delivery loop until `stop_rx` signals shutdown.
pub(crate) async fn run_outbox_loop(
    state: Arc<RwLock<LanCoreState>>,
    transport: Arc<dyn Transport>,
    wake: Arc<Notify>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let base_backoff = {
        let st = state.read().unwrap_or_else(|p| p.into_inner());
        st.options.outbox_base_backoff
    };
    let poll_interval = base_backoff.clamp(Duration::from_millis(20), Duration::from_millis(500));

    loop {
        if *stop_rx.borrow() {
            break;
        }
        process_due_items(&state, &transport).await;

        tokio::select! {
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    break;
                }
            }
            _ = wake.notified() => {}
            _ = tokio::time::sleep(poll_interval) => {}
        }
    }
}

pub(crate) async fn process_due_items(state: &Arc<RwLock<LanCoreState>>, transport: &Arc<dyn Transport>) {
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
        deliver_one(state, transport, &id).await;
    }
}

async fn deliver_one(state: &Arc<RwLock<LanCoreState>>, transport: &Arc<dyn Transport>, item_id: &str) {
    let job: Option<(OutboxItem, PeerTarget, u64)> = {
        let mut st = state.write().unwrap_or_else(|p| p.into_inner());
        let Some(pos) = st.outbox.items.iter().position(|i| i.id == item_id && i.status == DeliveryStatus::Queued)
        else {
            return;
        };
        let peer_id = st.outbox.items[pos].peer_id.clone();

        if st.is_revoked_peer(Some(&peer_id), None, None) {
            mark_dead_letter(&mut st, pos, "peer is revoked");
            return;
        }
        let Some(peer) = st.peers.peers.iter().find(|p| p.peer_id == peer_id).cloned() else {
            mark_dead_letter(&mut st, pos, "peer not found");
            return;
        };
        if st.is_revoked_peer(Some(&peer.peer_id), Some(&peer.ed25519_pk), Some(&peer.x25519_pk)) {
            mark_dead_letter(&mut st, pos, "peer key is revoked");
            return;
        }

        let now = now_ms();
        st.outbox.items[pos].status = DeliveryStatus::Sending;
        st.outbox.items[pos].updated_at = now;
        let cloned_item = st.outbox.items[pos].clone();
        if let Some(ex) = st.exchanges.exchanges.iter_mut().find(|e| e.id == item_id) {
            ex.status = DeliveryStatus::Sending;
        }
        let _ = save_outbox(&st.paths.outbox_file(), &st.outbox);
        let _ = save_exchanges(&st.paths.exchanges_file(), &st.exchanges);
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
            mark_dead_letter(&mut st, pos, "missing sealed envelope");
        }
        return;
    };

    let result = if item.kind == ExchangeKind::File {
        let Some(file_path_str) = item.file_path.as_deref() else {
            let mut st = state.write().unwrap_or_else(|p| p.into_inner());
            if let Some(pos) = st.outbox.items.iter().position(|i| i.id == item_id) {
                mark_dead_letter(&mut st, pos, "missing source file path");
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
                transport
                    .send_file_stream(
                        &target,
                        FileStreamSpec {
                            offer: envelope,
                            transfer_id: &transfer_id,
                            file_path: Path::new(file_path_str),
                            file_size: size,
                            file_key: &file_key,
                            base_nonce_prefix: nonce_prefix,
                        },
                    )
                    .await
            }
            Err(err) => Err(err),
        }
    } else {
        transport.send_envelope(&target, envelope).await
    };

    let mut st = state.write().unwrap_or_else(|p| p.into_inner());
    let Some(pos) = st.outbox.items.iter().position(|i| i.id == item_id) else {
        return;
    };
    let now = now_ms();

    match result {
        Ok(_ack) => {
            st.outbox.items.remove(pos);
            st.online_peers.insert(target.peer_id.clone());
            if let Some(peer) = st.peers.peers.iter_mut().find(|p| p.peer_id == target.peer_id) {
                peer.last_seen = now;
                let _ = crate::store::save_peers(&st.paths.peers_file(), &st.peers);
            }
            let updated_ex = st.exchanges.exchanges.iter_mut().find(|e| e.id == item_id).map(|ex| {
                ex.status = DeliveryStatus::Delivered;
                ex.error = None;
                ex.clone()
            });
            let _ = save_outbox(&st.paths.outbox_file(), &st.outbox);
            let _ = save_exchanges(&st.paths.exchanges_file(), &st.exchanges);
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
            let non_retryable = matches!(err, LanError::PeerRevoked(_) | LanError::SignatureInvalid);
            let next_attempts = st.outbox.items[pos].attempts + 1;
            let max_attempts = st.outbox.items[pos].max_attempts.max(1);

            if non_retryable || next_attempts >= max_attempts {
                st.outbox.items[pos].attempts = next_attempts;
                mark_dead_letter(&mut st, pos, &err_msg);
            } else {
                let shift = (next_attempts - 1).min(10);
                let backoff = base_backoff_ms.saturating_mul(1u64 << shift).min(MAX_BACKOFF_MS);
                st.outbox.items[pos].attempts = next_attempts;
                st.outbox.items[pos].status = DeliveryStatus::Queued;
                st.outbox.items[pos].next_retry_ms = now + backoff;
                st.outbox.items[pos].updated_at = now;
                st.outbox.items[pos].last_error = Some(err_msg.clone());
                if let Some(ex) = st.exchanges.exchanges.iter_mut().find(|e| e.id == item_id) {
                    ex.status = DeliveryStatus::Queued;
                    ex.error = Some(err_msg.clone());
                }
                let _ = save_outbox(&st.paths.outbox_file(), &st.outbox);
                let _ = save_exchanges(&st.paths.exchanges_file(), &st.exchanges);
                st.emit(LanEvent::OutboxUpdated {
                    exchange_id: item_id.to_string(),
                    status: DeliveryStatus::Queued,
                    error: Some(err_msg),
                });
            }
        }
    }
}

fn mark_dead_letter(st: &mut LanCoreState, pos: usize, reason: &str) {
    let now = now_ms();
    let item_id = st.outbox.items[pos].id.clone();
    st.outbox.items[pos].status = DeliveryStatus::Failed;
    st.outbox.items[pos].updated_at = now;
    st.outbox.items[pos].last_error = Some(reason.to_string());
    let updated_ex = st.exchanges.exchanges.iter_mut().find(|e| e.id == item_id).map(|ex| {
        ex.status = DeliveryStatus::Failed;
        ex.error = Some(reason.to_string());
        ex.clone()
    });
    let _ = save_outbox(&st.paths.outbox_file(), &st.outbox);
    let _ = save_exchanges(&st.paths.exchanges_file(), &st.exchanges);
    st.emit(LanEvent::OutboxUpdated {
        exchange_id: item_id,
        status: DeliveryStatus::Failed,
        error: Some(reason.to_string()),
    });
    if let Some(ex) = updated_ex {
        st.emit(LanEvent::ExchangeUpdated(ex));
    }
}

/// Streams a local file to compute `(size, sha256_hex)` without buffering the file in RAM.
pub(crate) async fn hash_file_streaming(path: &Path, max_bytes: u64) -> Result<(u64, String), LanError> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let meta = std::fs::metadata(&path)?;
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
            hasher.update(&buf[..n]);
            total += n as u64;
        }
        Ok((total, hex_encode(&hasher.finalize())))
    })
    .await
    .map_err(|e| LanError::Transport(e.to_string()))?
}

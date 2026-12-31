//! TCP/HTTP1.1 peer server and UDP multicast discovery beacon/listener.

use std::fs::{self, File};
use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{watch, Semaphore};
use tokio::time::timeout;
use uuid::Uuid;

use crate::crypto::{
    decode_key32, decode_nonce4, hex_encode, open_file_chunk, sanitize_file_name, unique_download_path,
};
use crate::error::LanError;
use crate::protocol::{
    DiscoveryBeacon, EncryptedEnvelope, InviteChallengeRequestWire, InviteRedeemRequestWire, PairDecisionWire,
    PairRequestWire, WireAck, WIRE_VERSION,
};
use crate::state::LanCoreState;
use crate::store::now_ms;
use crate::transport::FILE_CHUNK_SIZE;

const MAX_HTTP_HEAD_BYTES: usize = 32 * 1024;
const MAX_JSON_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 64;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(5);
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(15);
const STREAM_IO_TIMEOUT: Duration = Duration::from_secs(30);
const RESPONSE_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const AEAD_TAG_LEN: usize = 16;

pub(crate) async fn bind_tcp_listener(
    bind_ip: IpAddr,
    preferred_port: Option<u16>,
) -> Result<(TcpListener, u16), LanError> {
    if let Some(port) = preferred_port.filter(|p| *p != 0) {
        let addr = SocketAddr::new(bind_ip, port);
        match TcpListener::bind(addr).await {
            Ok(listener) => {
                let bound_port = listener.local_addr()?.port();
                return Ok((listener, bound_port));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {}
            Err(err) => return Err(LanError::Io(err)),
        }
    }
    let listener = TcpListener::bind(SocketAddr::new(bind_ip, 0)).await?;
    let bound_port = listener.local_addr()?.port();
    Ok((listener, bound_port))
}

pub(crate) async fn run_http_server(
    listener: TcpListener,
    state: Arc<RwLock<LanCoreState>>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let conn_limit = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));
    loop {
        tokio::select! {
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _peer_addr)) => {
                        let Ok(permit) = conn_limit.clone().try_acquire_owned() else {
                            drop(stream);
                            continue;
                        };
                        let st = state.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let _ = handle_connection(stream, st).await;
                        });
                    }
                    Err(_) => break,
                }
            }
        }
    }
}

pub(crate) async fn run_multicast_loop(
    state: Arc<RwLock<LanCoreState>>,
    multicast_addr: SocketAddrV4,
    interval: Duration,
    mut stop_rx: watch::Receiver<bool>,
) {
    let recv_sock = bind_multicast_receiver(multicast_addr).ok();
    let send_sock = bind_multicast_sender(multicast_addr).ok();

    if let Some(sock) = &send_sock {
        let beacon = { read_state(&state).build_beacon(false) };
        if let Some(beacon) = beacon {
            if let Ok(bytes) = serde_json::to_vec(&beacon) {
                let _ = sock.send_to(&bytes, multicast_addr).await;
            }
        }
    }

    let mut ticker = tokio::time::interval(interval);
    let mut buf = [0u8; 8192];

    loop {
        tokio::select! {
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    break;
                }
            }
            _ = ticker.tick() => {
                {
                    let _ = write_state(&state).prune_expired(now_ms());
                }
                if let Some(sock) = &send_sock {
                    let beacon = { read_state(&state).build_beacon(false) };
                    if let Some(beacon) = beacon {
                        if let Ok(bytes) = serde_json::to_vec(&beacon) {
                            let _ = sock.send_to(&bytes, multicast_addr).await;
                        }
                    }
                }
            }
            recv = async {
                match &recv_sock {
                    Some(sock) => sock.recv_from(&mut buf).await,
                    None => std::future::pending().await,
                }
            } => {
                if let Ok((len, _from)) = recv {
                    if let Ok(beacon) = serde_json::from_slice::<DiscoveryBeacon>(&buf[..len]) {
                        write_state(&state).handle_beacon(beacon);
                    }
                }
            }
        }
    }

    if let Some(sock) = &send_sock {
        let beacon = { read_state(&state).build_beacon(true) };
        if let Some(beacon) = beacon {
            if let Ok(bytes) = serde_json::to_vec(&beacon) {
                let _ = sock.send_to(&bytes, multicast_addr).await;
            }
        }
    }
}

fn bind_multicast_receiver(multicast_addr: SocketAddrV4) -> Result<UdpSocket, std::io::Error> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    let _ = socket.set_reuse_port(true);
    socket.set_nonblocking(true)?;
    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, multicast_addr.port());
    socket.bind(&bind_addr.into())?;
    let _ = socket.join_multicast_v4(multicast_addr.ip(), &Ipv4Addr::UNSPECIFIED);
    let _ = socket.set_multicast_loop_v4(true);
    UdpSocket::from_std(socket.into())
}

fn bind_multicast_sender(multicast_addr: SocketAddrV4) -> Result<UdpSocket, std::io::Error> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0).into())?;
    let _ = socket.set_multicast_loop_v4(true);
    let _ = multicast_addr;
    UdpSocket::from_std(socket.into())
}

async fn handle_connection(mut stream: TcpStream, state: Arc<RwLock<LanCoreState>>) -> Result<(), LanError> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    let header_end = match timeout(HEADER_READ_TIMEOUT, async {
        loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4) {
                return Ok(Some(pos));
            }
            if buf.len() > MAX_HTTP_HEAD_BYTES {
                return Ok(None);
            }
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Ok(Some(0));
            }
            buf.extend_from_slice(&tmp[..n]);
        }
    })
    .await
    {
        Ok(Ok(Some(0))) => return Ok(()),
        Ok(Ok(Some(pos))) => pos,
        Ok(Ok(None)) => {
            return write_json_response(
                &mut stream,
                431,
                "Headers Too Large",
                &err_json("bad_request", "headers too large"),
            )
            .await;
        }
        Ok(Err(err)) => return Err(LanError::Io(err)),
        Err(_) => return Err(LanError::Transport("HTTP header read timeout".into())),
    };

    let (method, path, content_length) = {
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut req = httparse::Request::new(&mut headers);
        if req.parse(&buf[..header_end]) != Ok(httparse::Status::Complete(header_end)) {
            return write_json_response(&mut stream, 400, "Bad Request", &err_json("bad_request", "malformed HTTP"))
                .await;
        }
        let method = req.method.unwrap_or("").to_string();
        let path = req.path.unwrap_or("").split('?').next().unwrap_or("").to_string();
        let cl_header = req.headers.iter().find(|h| h.name.eq_ignore_ascii_case("content-length"));
        let content_length = match cl_header {
            None => 0u64,
            Some(h) => match std::str::from_utf8(h.value).ok().and_then(|v| v.trim().parse::<u64>().ok()) {
                Some(len) => len,
                None => {
                    return write_json_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        &err_json("bad_request", "invalid Content-Length"),
                    )
                    .await;
                }
            },
        };
        (method, path, content_length)
    };

    let leftover = buf[header_end..].to_vec();

    if method == "GET" && path == "/v1/card" {
        let card = read_state(&state).bot_card();
        return write_json_response(&mut stream, 200, "OK", &card).await;
    }

    if method == "POST" && path == "/v1/file" {
        return handle_streaming_file(&mut stream, state, leftover, content_length).await;
    }

    if method != "POST" {
        return write_json_response(&mut stream, 404, "Not Found", &err_json("not_found", "unknown endpoint")).await;
    }

    if content_length > MAX_JSON_BODY_BYTES as u64 {
        return write_json_response(&mut stream, 413, "Payload Too Large", &err_json("too_large", "body too large"))
            .await;
    }
    let body = read_exact_body(&mut stream, leftover, content_length as usize).await?;

    match path.as_str() {
        "/v1/pair/request" => {
            let Ok(req) = serde_json::from_slice::<PairRequestWire>(&body) else {
                return write_json_response(&mut stream, 400, "Bad Request", &err_json("bad_request", "invalid JSON"))
                    .await;
            };
            let res = write_state(&state).handle_incoming_pair_request(req);
            match res {
                Ok(resp) => write_json_response(&mut stream, 200, "OK", &resp).await,
                Err((status, code, msg)) => {
                    write_json_response(&mut stream, status, status_text(status), &err_json(code, &msg)).await
                }
            }
        }
        "/v1/pair/decision" => {
            let Ok(req) = serde_json::from_slice::<PairDecisionWire>(&body) else {
                return write_json_response(&mut stream, 400, "Bad Request", &err_json("bad_request", "invalid JSON"))
                    .await;
            };
            let res = write_state(&state).handle_pair_decision(req);
            match res {
                Ok(()) => write_json_response(&mut stream, 200, "OK", &serde_json::json!({"v": 1, "ok": true})).await,
                Err((status, code, msg)) => {
                    write_json_response(&mut stream, status, status_text(status), &err_json(code, &msg)).await
                }
            }
        }
        "/v1/invite/challenge" => {
            let Ok(req) = serde_json::from_slice::<InviteChallengeRequestWire>(&body) else {
                return write_json_response(&mut stream, 400, "Bad Request", &err_json("bad_request", "invalid JSON"))
                    .await;
            };
            let res = write_state(&state).handle_invite_challenge(req);
            match res {
                Ok(resp) => write_json_response(&mut stream, 200, "OK", &resp).await,
                Err((status, code, msg)) => {
                    write_json_response(&mut stream, status, status_text(status), &err_json(code, &msg)).await
                }
            }
        }
        "/v1/invite/redeem" => {
            let Ok(req) = serde_json::from_slice::<InviteRedeemRequestWire>(&body) else {
                return write_json_response(&mut stream, 400, "Bad Request", &err_json("bad_request", "invalid JSON"))
                    .await;
            };
            let res = write_state(&state).handle_invite_redeem(req);
            match res {
                Ok(resp) => write_json_response(&mut stream, 200, "OK", &resp).await,
                Err((status, code, msg)) => {
                    write_json_response(&mut stream, status, status_text(status), &err_json(code, &msg)).await
                }
            }
        }
        "/v1/message" => {
            let Ok(env) = serde_json::from_slice::<EncryptedEnvelope>(&body) else {
                return write_json_response(&mut stream, 400, "Bad Request", &err_json("bad_request", "invalid JSON"))
                    .await;
            };
            let opened = read_state(&state).verify_and_open_envelope(&env);
            let (_peer, payload) = match opened {
                Ok(ok) => ok,
                Err((status, code, msg)) => {
                    return write_json_response(&mut stream, status, status_text(status), &err_json(code, &msg)).await;
                }
            };
            let msg_id = env.message_id.clone();
            let status_res = write_state(&state).record_inbound_message(&env, payload, None);
            match status_res {
                Ok((status, _)) => {
                    write_json_response(
                        &mut stream,
                        200,
                        "OK",
                        &WireAck { v: WIRE_VERSION, message_id: msg_id, status: status.to_string() },
                    )
                    .await
                }
                Err(err) => {
                    write_json_response(
                        &mut stream,
                        500,
                        "Internal Server Error",
                        &err_json("internal", &err.to_string()),
                    )
                    .await
                }
            }
        }
        _ => write_json_response(&mut stream, 404, "Not Found", &err_json("not_found", "unknown endpoint")).await,
    }
}

async fn handle_streaming_file(
    stream: &mut TcpStream,
    state: Arc<RwLock<LanCoreState>>,
    leftover: Vec<u8>,
    content_length: u64,
) -> Result<(), LanError> {
    if content_length < 4 {
        return write_json_response(stream, 400, "Bad Request", &err_json("bad_request", "missing file preamble"))
            .await;
    }

    let mut reader = BodyReader::new(stream, leftover, content_length);
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let env_len = u32::from_be_bytes(len_buf) as usize;
    if env_len == 0 || env_len > 64 * 1024 {
        return write_json_response(
            reader.stream,
            400,
            "Bad Request",
            &err_json("bad_request", "invalid envelope header length"),
        )
        .await;
    }
    let mut env_bytes = vec![0u8; env_len];
    reader.read_exact(&mut env_bytes).await?;
    let Ok(env) = serde_json::from_slice::<EncryptedEnvelope>(&env_bytes) else {
        return write_json_response(
            reader.stream,
            400,
            "Bad Request",
            &err_json("bad_request", "invalid envelope JSON"),
        )
        .await;
    };

    let (max_file_bytes, peer_dl_dir, already_seen, opened) = {
        let st = read_state(&state);
        let seen = st.is_inbound_duplicate(&env.from_peer_id, &env.message_id);
        let opened = st.verify_and_open_envelope(&env);
        let dir = st.paths.peer_downloads_dir(&env.from_peer_id);
        (st.options.max_file_bytes, dir, seen, opened)
    };

    let (_peer, payload) = match opened {
        Ok(ok) => ok,
        Err((status, code, msg)) => {
            return write_early_json_response(reader.stream, status, status_text(status), &err_json(code, &msg)).await;
        }
    };

    if already_seen {
        return write_early_json_response(
            reader.stream,
            200,
            "OK",
            &WireAck { v: WIRE_VERSION, message_id: env.message_id, status: "duplicate".into() },
        )
        .await;
    }

    let Some(file_meta) = payload.file.clone() else {
        return write_early_json_response(
            reader.stream,
            400,
            "Bad Request",
            &err_json("bad_request", "missing file meta"),
        )
        .await;
    };
    if file_meta.size > max_file_bytes {
        return write_early_json_response(
            reader.stream,
            413,
            "Payload Too Large",
            &serde_json::json!({
                "v": WIRE_VERSION,
                "code": "too_large",
                "error": "file exceeds max allowed size",
                "size": file_meta.size,
                "max": max_file_bytes,
            }),
        )
        .await;
    }
    let sanitized_name = match sanitize_file_name(&file_meta.file_name) {
        Ok(name) => name,
        Err(_) => {
            return write_early_json_response(
                reader.stream,
                400,
                "Bad Request",
                &err_json("invalid_file_name", "invalid file name"),
            )
            .await;
        }
    };
    let peer_dl_dir = peer_dl_dir?;
    fs::create_dir_all(&peer_dl_dir)?;

    let file_key = decode_key32(&file_meta.file_key)?;
    let nonce_prefix = decode_nonce4(&file_meta.nonce_prefix)?;
    let tmp_path = peer_dl_dir.join(format!(".tmp-{}", Uuid::new_v4()));

    let transfer_res = stream_chunks_to_file(
        &mut reader,
        &tmp_path,
        &file_meta.transfer_id,
        file_meta.size,
        &file_meta.sha256,
        &file_key,
        &nonce_prefix,
    )
    .await;

    if let Err(err) = transfer_res {
        let _ = fs::remove_file(&tmp_path);
        let (status, code) = match &err {
            LanError::ChecksumMismatch => (400, "checksum_mismatch"),
            LanError::CryptoFailed(_) => (400, "transfer_failed"),
            LanError::Io(_) => (500, "io_error"),
            LanError::Transport(msg)
                if msg.contains("timeout") || msg.contains("EOF") || msg.contains("truncated HTTP") =>
            {
                (408, "timeout")
            }
            LanError::Transport(_) => (400, "transfer_failed"),
            _ => (400, "transfer_failed"),
        };
        return write_early_json_response(
            reader.stream,
            status,
            status_text(status),
            &err_json(code, &err.to_string()),
        )
        .await;
    }

    let final_path = unique_download_path(&peer_dl_dir, &sanitized_name);
    fs::rename(&tmp_path, &final_path)?;
    let final_path_str = final_path.display().to_string();

    let msg_id = env.message_id.clone();
    write_state(&state).record_inbound_message(
        &env,
        payload,
        Some((sanitized_name, file_meta.size, file_meta.sha256, final_path_str)),
    )?;

    write_json_response(
        reader.stream,
        200,
        "OK",
        &WireAck { v: WIRE_VERSION, message_id: msg_id, status: "delivered".into() },
    )
    .await
}

async fn stream_chunks_to_file(
    reader: &mut BodyReader<'_>,
    tmp_path: &std::path::Path,
    transfer_id: &str,
    expected_size: u64,
    expected_sha256: &str,
    file_key: &[u8; 32],
    nonce_prefix: &[u8; 4],
) -> Result<(), LanError> {
    let mut out = File::create(tmp_path)?;
    let mut hasher = Sha256::new();
    let mut expected_idx: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut seen_final = false;

    while reader.remaining > 0 {
        let mut frame_len_buf = [0u8; 4];
        reader.read_exact(&mut frame_len_buf).await?;
        let frame_len = u32::from_be_bytes(frame_len_buf) as usize;
        if !(9 + AEAD_TAG_LEN..=9 + FILE_CHUNK_SIZE + AEAD_TAG_LEN).contains(&frame_len) {
            return Err(LanError::Transport("invalid file chunk frame length".into()));
        }

        let mut frame = vec![0u8; frame_len];
        reader.read_exact(&mut frame).await?;
        let chunk_idx = u64::from_be_bytes(frame[..8].try_into().unwrap());
        let is_final = frame[8] == 1;
        if chunk_idx != expected_idx {
            return Err(LanError::CryptoFailed("file chunk out of order".into()));
        }
        let plain = open_file_chunk(file_key, nonce_prefix, transfer_id, chunk_idx, is_final, &frame[9..])?;
        total_bytes = total_bytes
            .checked_add(plain.len() as u64)
            .ok_or_else(|| LanError::Transport("file size overflow".into()))?;
        if total_bytes > expected_size {
            return Err(LanError::Transport("file exceeds declared size".into()));
        }

        hasher.update(&plain);
        out.write_all(&plain)?;
        expected_idx += 1;
        if is_final {
            seen_final = true;
            break;
        }
    }

    if !seen_final || reader.remaining != 0 || total_bytes != expected_size {
        return Err(LanError::Transport("truncated or trailing file stream".into()));
    }
    out.flush()?;
    out.sync_all()?;

    let actual_sha = hex_encode(&hasher.finalize());
    if actual_sha != expected_sha256 {
        return Err(LanError::ChecksumMismatch);
    }
    Ok(())
}

struct BodyReader<'a> {
    stream: &'a mut TcpStream,
    leftover: Vec<u8>,
    offset: usize,
    remaining: u64,
}

impl<'a> BodyReader<'a> {
    fn new(stream: &'a mut TcpStream, leftover: Vec<u8>, content_length: u64) -> Self {
        Self { stream, leftover, offset: 0, remaining: content_length }
    }

    async fn read_exact(&mut self, dst: &mut [u8]) -> Result<(), LanError> {
        if (dst.len() as u64) > self.remaining {
            return Err(LanError::Transport("unexpected EOF in HTTP body".into()));
        }
        let mut filled = 0;
        if self.offset < self.leftover.len() {
            let take = (self.leftover.len() - self.offset).min(dst.len());
            dst[..take].copy_from_slice(&self.leftover[self.offset..self.offset + take]);
            self.offset += take;
            filled += take;
        }
        while filled < dst.len() {
            let n = timeout(STREAM_IO_TIMEOUT, self.stream.read(&mut dst[filled..]))
                .await
                .map_err(|_| LanError::Transport("HTTP stream read timeout".into()))??;
            if n == 0 {
                return Err(LanError::Transport("truncated HTTP stream".into()));
            }
            filled += n;
        }
        self.remaining -= dst.len() as u64;
        Ok(())
    }
}

async fn read_exact_body(
    stream: &mut TcpStream,
    leftover: Vec<u8>,
    content_length: usize,
) -> Result<Vec<u8>, LanError> {
    let mut body = leftover;
    if body.len() >= content_length {
        body.truncate(content_length);
        return Ok(body);
    }
    timeout(BODY_READ_TIMEOUT, async {
        let mut tmp = [0u8; 8192];
        while body.len() < content_length {
            let need = (content_length - body.len()).min(tmp.len());
            let n = stream.read(&mut tmp[..need]).await?;
            if n == 0 {
                return Err(LanError::Transport("truncated HTTP request body".into()));
            }
            body.extend_from_slice(&tmp[..n]);
        }
        Ok(body)
    })
    .await
    .map_err(|_| LanError::Transport("HTTP request body read timeout".into()))?
}

async fn write_early_json_response<T: Serialize>(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &T,
) -> Result<(), LanError> {
    write_json_response(stream, status, reason, body).await?;
    // Drain bounded inbound bytes after flushing and shutting down the write half so
    // peers streaming a large body can read the early HTTP response without hitting TCP RST.
    let mut drain_buf = [0u8; 4096];
    let mut drained = 0usize;
    let _ = timeout(Duration::from_millis(250), async {
        while drained < 2 * 1024 * 1024 {
            match stream.read(&mut drain_buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => drained += n,
            }
        }
    })
    .await;
    Ok(())
}

async fn write_json_response<T: Serialize>(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &T,
) -> Result<(), LanError> {
    let bytes = serde_json::to_vec(body).map_err(|e| LanError::Transport(e.to_string()))?;
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    timeout(RESPONSE_WRITE_TIMEOUT, async {
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&bytes).await?;
        stream.flush().await?;
        let _ = stream.shutdown().await;
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|_| LanError::Transport("HTTP response write timeout".into()))??;
    Ok(())
}

fn err_json(code: &str, error: &str) -> serde_json::Value {
    serde_json::json!({ "v": WIRE_VERSION, "code": code, "error": error })
}

fn status_text(code: u16) -> &'static str {
    match code {
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

fn read_state(state: &Arc<RwLock<LanCoreState>>) -> std::sync::RwLockReadGuard<'_, LanCoreState> {
    state.read().unwrap_or_else(|p| p.into_inner())
}

fn write_state(state: &Arc<RwLock<LanCoreState>>) -> std::sync::RwLockWriteGuard<'_, LanCoreState> {
    state.write().unwrap_or_else(|p| p.into_inner())
}

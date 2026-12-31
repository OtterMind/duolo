//! Pluggable `Transport` trait and V1 `DirectLanTransport` (HTTP/1.1 over TCP).

use std::fs::File;
use std::future::Future;
use std::io::Read as _;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::crypto::seal_file_chunk;
use crate::error::LanError;
use crate::protocol::{
    EncryptedEnvelope, InviteChallengeRequestWire, InviteChallengeResponseWire, InviteRedeemRequestWire,
    InviteRedeemResponseWire, PairChallengeResponseWire, PairDecisionWire, PairRequestWire, WireAck,
};

/// Chunk size (64 KiB) used for streaming AEAD file transfers.
pub const FILE_CHUNK_SIZE: usize = 64 * 1024;
const AEAD_TAG_LEN: usize = 16;
const MAX_HTTP_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const STREAM_TIMEOUT: Duration = Duration::from_secs(120);

/// Boxed future returned by [`Transport`] trait methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Target peer routing and identity info passed to a [`Transport`].
#[derive(Debug, Clone)]
pub struct PeerTarget {
    pub peer_id: String,
    pub addrs: Vec<String>,
    pub ed25519_pk: String,
    pub x25519_pk: String,
}

/// Result of delivering an envelope or file stream to a peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryAck {
    pub message_id: String,
    pub remote_addr: String,
}

/// Parameters describing an encrypted streaming file transfer.
#[derive(Debug, Clone, Copy)]
pub struct FileStreamSpec<'a> {
    pub offer: &'a EncryptedEnvelope,
    pub transfer_id: &'a str,
    pub file_path: &'a Path,
    pub file_size: u64,
    pub file_key: &'a [u8; 32],
    pub base_nonce_prefix: [u8; 4],
}

/// Pluggable transport seam for delivering E2E encrypted envelopes and streams to peers.
///
/// V1 implements [`DirectLanTransport`] over direct HTTP/1.1 + TCP; future versions can add
/// a `duolo-server` ciphertext relay implementation behind this same trait.
pub trait Transport: Send + Sync + std::fmt::Debug {
    fn send_envelope<'a>(
        &'a self,
        target: &'a PeerTarget,
        envelope: &'a EncryptedEnvelope,
    ) -> BoxFuture<'a, Result<DeliveryAck, LanError>>;

    fn send_file_stream<'a>(
        &'a self,
        target: &'a PeerTarget,
        spec: FileStreamSpec<'a>,
    ) -> BoxFuture<'a, Result<DeliveryAck, LanError>>;
}

/// Direct V1 LAN transport over TCP/HTTP1.1.
#[derive(Debug, Clone, Default)]
pub struct DirectLanTransport;

impl DirectLanTransport {
    pub fn new() -> Self {
        Self
    }

    /// Sends a Track A pairing request to `addr` and returns the responder's signed SAS challenge.
    pub async fn send_pair_request(
        &self,
        addr: &str,
        req: &PairRequestWire,
    ) -> Result<PairChallengeResponseWire, LanError> {
        post_json(addr, "/v1/pair/request", req).await
    }

    /// Sends a Track A pairing Accept/Reject decision back to the initiator.
    pub async fn send_pair_decision(&self, addrs: &[String], decision: &PairDecisionWire) -> Result<(), LanError> {
        let mut last_err = LanError::PeerUnreachable("no candidate address".into());
        for addr in addrs {
            match post_json::<_, serde_json::Value>(addr, "/v1/pair/decision", decision).await {
                Ok(_) => return Ok(()),
                Err(err) => last_err = err,
            }
        }
        Err(last_err)
    }

    /// Track B Step 1: requests an ephemeral X25519 challenge from an inviter.
    pub async fn invite_challenge(
        &self,
        addrs: &[String],
        req: &InviteChallengeRequestWire,
    ) -> Result<(String, InviteChallengeResponseWire), LanError> {
        let mut last_err = LanError::PeerUnreachable("no invite address".into());
        for addr in addrs {
            match post_json::<_, InviteChallengeResponseWire>(addr, "/v1/invite/challenge", req).await {
                Ok(resp) => return Ok((addr.clone(), resp)),
                Err(err) => last_err = err,
            }
        }
        Err(last_err)
    }

    /// Track B Step 2: sends AEAD-encrypted proof (never the raw 6-digit code).
    pub async fn invite_redeem(
        &self,
        addr: &str,
        req: &InviteRedeemRequestWire,
    ) -> Result<InviteRedeemResponseWire, LanError> {
        post_json(addr, "/v1/invite/redeem", req).await
    }

    /// Checks whether a peer HTTP endpoint is reachable.
    pub async fn ping(&self, addrs: &[String]) -> Option<String> {
        for addr in addrs {
            if let Ok(mut stream) = connect_with_timeout(addr).await {
                let req = format!("GET /v1/card HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
                if timeout(REQUEST_TIMEOUT, stream.write_all(req.as_bytes())).await.is_ok() {
                    if let Ok((status, _)) = read_http_response(&mut stream).await {
                        if status == 200 {
                            return Some(addr.clone());
                        }
                    }
                }
            }
        }
        None
    }
}

impl Transport for DirectLanTransport {
    fn send_envelope<'a>(
        &'a self,
        target: &'a PeerTarget,
        envelope: &'a EncryptedEnvelope,
    ) -> BoxFuture<'a, Result<DeliveryAck, LanError>> {
        Box::pin(async move {
            let mut last_err = LanError::PeerUnreachable(target.peer_id.clone());
            for addr in &target.addrs {
                match post_json::<_, WireAck>(addr, "/v1/message", envelope).await {
                    Ok(ack) => {
                        return Ok(DeliveryAck { message_id: ack.message_id, remote_addr: addr.clone() });
                    }
                    Err(err) => last_err = err,
                }
            }
            Err(last_err)
        })
    }

    fn send_file_stream<'a>(
        &'a self,
        target: &'a PeerTarget,
        spec: FileStreamSpec<'a>,
    ) -> BoxFuture<'a, Result<DeliveryAck, LanError>> {
        Box::pin(async move {
            let mut last_err = LanError::PeerUnreachable(target.peer_id.clone());
            for addr in &target.addrs {
                match stream_encrypted_file(
                    addr,
                    spec.offer,
                    spec.transfer_id,
                    spec.file_path,
                    spec.file_size,
                    spec.file_key,
                    spec.base_nonce_prefix,
                )
                .await
                {
                    Ok(ack) => {
                        return Ok(DeliveryAck { message_id: ack.message_id, remote_addr: addr.clone() });
                    }
                    Err(err) => last_err = err,
                }
            }
            Err(last_err)
        })
    }
}

async fn connect_with_timeout(addr: &str) -> Result<TcpStream, LanError> {
    timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| LanError::PeerUnreachable(format!("connect timeout to {addr}")))?
        .map_err(|e| LanError::PeerUnreachable(format!("connect failed to {addr}: {e}")))
}

async fn post_json<Req: Serialize, Resp: DeserializeOwned>(
    addr: &str,
    path: &str,
    body: &Req,
) -> Result<Resp, LanError> {
    let payload = serde_json::to_vec(body).map_err(|e| LanError::Transport(e.to_string()))?;
    let mut stream = connect_with_timeout(addr).await?;
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    timeout(REQUEST_TIMEOUT, async {
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&payload).await?;
        stream.flush().await?;
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|_| LanError::Transport(format!("write timeout to {addr}")))??;

    let (status, resp_body) = timeout(REQUEST_TIMEOUT, read_http_response(&mut stream))
        .await
        .map_err(|_| LanError::Transport(format!("read timeout from {addr}")))??;

    if !(200..300).contains(&status) {
        return Err(map_http_error(status, &resp_body));
    }
    serde_json::from_slice(&resp_body)
        .map_err(|e| LanError::Transport(format!("invalid JSON response from {addr}: {e}")))
}

async fn stream_encrypted_file(
    addr: &str,
    offer: &EncryptedEnvelope,
    transfer_id: &str,
    file_path: &Path,
    file_size: u64,
    file_key: &[u8; 32],
    base_nonce_prefix: [u8; 4],
) -> Result<WireAck, LanError> {
    let env_bytes = serde_json::to_vec(offer).map_err(|e| LanError::Transport(e.to_string()))?;
    let num_chunks = if file_size == 0 { 1 } else { file_size.div_ceil(FILE_CHUNK_SIZE as u64) };
    let body_len = 4u64 + env_bytes.len() as u64 + num_chunks * (4 + 8 + 1 + AEAD_TAG_LEN as u64) + file_size;

    let mut file = File::open(file_path)?;
    let mut stream = connect_with_timeout(addr).await?;
    let head = format!(
        "POST /v1/file HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/octet-stream\r\nContent-Length: {body_len}\r\nConnection: close\r\n\r\n"
    );

    timeout(STREAM_TIMEOUT, async {
        stream.write_all(head.as_bytes()).await?;
        let env_len =
            u32::try_from(env_bytes.len()).map_err(|_| LanError::Transport("envelope header too large".into()))?;
        stream.write_all(&env_len.to_be_bytes()).await?;
        stream.write_all(&env_bytes).await?;

        let mut buf = vec![0u8; FILE_CHUNK_SIZE];
        let mut remaining = file_size;
        let mut chunk_index: u64 = 0;

        if file_size == 0 {
            let sealed = seal_file_chunk(file_key, &base_nonce_prefix, transfer_id, 0, true, &[])?;
            write_chunk_frame(&mut stream, 0, true, &sealed).await?;
        } else {
            while remaining > 0 {
                let to_read = usize::try_from(remaining.min(FILE_CHUNK_SIZE as u64)).unwrap_or(FILE_CHUNK_SIZE);
                let n = read_exact_or_eof(&mut file, &mut buf[..to_read])?;
                if n == 0 {
                    return Err(LanError::Transport("file truncated while sending".into()));
                }
                remaining -= n as u64;
                let is_final = remaining == 0;
                let sealed =
                    seal_file_chunk(file_key, &base_nonce_prefix, transfer_id, chunk_index, is_final, &buf[..n])?;
                write_chunk_frame(&mut stream, chunk_index, is_final, &sealed).await?;
                chunk_index += 1;
            }
        }
        stream.flush().await?;
        Ok::<(), LanError>(())
    })
    .await
    .map_err(|_| LanError::Transport(format!("file stream timeout to {addr}")))??;

    let (status, resp_body) = timeout(REQUEST_TIMEOUT, read_http_response(&mut stream))
        .await
        .map_err(|_| LanError::Transport(format!("read ack timeout from {addr}")))??;

    if !(200..300).contains(&status) {
        return Err(map_http_error(status, &resp_body));
    }
    serde_json::from_slice(&resp_body)
        .map_err(|e| LanError::Transport(format!("invalid file ack JSON from {addr}: {e}")))
}

async fn write_chunk_frame(
    stream: &mut TcpStream,
    chunk_index: u64,
    is_final: bool,
    sealed: &[u8],
) -> Result<(), LanError> {
    let frame_len =
        u32::try_from(8 + 1 + sealed.len()).map_err(|_| LanError::Transport("chunk frame overflow".into()))?;
    stream.write_all(&frame_len.to_be_bytes()).await?;
    stream.write_all(&chunk_index.to_be_bytes()).await?;
    stream.write_all(&[u8::from(is_final)]).await?;
    stream.write_all(sealed).await?;
    Ok(())
}

fn read_exact_or_eof(file: &mut File, buf: &mut [u8]) -> Result<usize, std::io::Error> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = file.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

async fn read_http_response(stream: &mut TcpStream) -> Result<(u16, Vec<u8>), LanError> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 2048];
    let header_end;
    loop {
        if let Some(pos) = find_double_crlf(&buf) {
            header_end = pos;
            break;
        }
        if buf.len() > 32 * 1024 {
            return Err(LanError::Transport("HTTP response headers too large".into()));
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Err(LanError::Transport("unexpected EOF reading HTTP response".into()));
        }
        buf.extend_from_slice(&tmp[..n]);
    }

    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut resp = httparse::Response::new(&mut headers);
    let status = match resp.parse(&buf[..header_end]) {
        Ok(httparse::Status::Complete(_)) => resp.code.unwrap_or(500),
        _ => return Err(LanError::Transport("malformed HTTP response".into())),
    };
    let content_length = resp
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-length"))
        .and_then(|h| std::str::from_utf8(h.value).ok())
        .and_then(|v| v.trim().parse::<usize>().ok());

    let body_start = header_end;
    let mut body = buf[body_start..].to_vec();
    if let Some(len) = content_length {
        if len > MAX_HTTP_RESPONSE_BYTES {
            return Err(LanError::Transport("HTTP response body too large".into()));
        }
        while body.len() < len {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Err(LanError::Transport("truncated HTTP response body".into()));
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(len);
    } else {
        while body.len() < MAX_HTTP_RESPONSE_BYTES {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
        }
    }
    Ok((status, body))
}

fn find_double_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

#[derive(serde::Deserialize)]
struct ErrorBody {
    #[serde(default)]
    code: String,
    #[serde(default)]
    error: String,
}

fn map_http_error(status: u16, body: &[u8]) -> LanError {
    if let Ok(parsed) = serde_json::from_slice::<ErrorBody>(body) {
        match parsed.code.as_str() {
            "revoked" => return LanError::PeerRevoked(parsed.error),
            "invite_expired" => return LanError::InviteExpired,
            "invite_locked" => return LanError::InviteLocked,
            "invalid_code" => return LanError::InvalidCode,
            "signature_invalid" => return LanError::SignatureInvalid,
            _ => {
                if !parsed.error.is_empty() {
                    return LanError::Transport(format!("HTTP {status}: {}", parsed.error));
                }
            }
        }
    }
    let text = String::from_utf8_lossy(body);
    LanError::Transport(format!("HTTP {status}: {}", text.trim()))
}

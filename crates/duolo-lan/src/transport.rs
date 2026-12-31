//! Pluggable `Transport` trait and V1 `DirectLanTransport` (HTTP/1.1 over TCP).

use std::fs::File;
use std::future::Future;
use std::io::Read as _;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::crypto::seal_file_chunk;
use crate::error::{is_non_retryable_delivery_error, LanError};
use crate::protocol::{
    EncryptedEnvelope, InviteChallengeRequestWire, InviteChallengeResponseWire, InviteRedeemRequestWire,
    InviteRedeemResponseWire, PairChallengeResponseWire, PairDecisionWire, PairRequestWire, WireAck,
};

pub const FILE_CHUNK_SIZE: usize = 64 * 1024;
const AEAD_TAG_LEN: usize = 16;
const MAX_HTTP_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const STREAM_TIMEOUT: Duration = Duration::from_secs(120);

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone)]
pub struct PeerTarget {
    pub peer_id: String,
    pub addrs: Vec<String>,
    pub ed25519_pk: String,
    pub x25519_pk: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryAck {
    pub message_id: String,
    pub remote_addr: String,
}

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

#[derive(Debug, Clone, Default)]
pub struct DirectLanTransport;

impl DirectLanTransport {
    pub fn new() -> Self {
        Self
    }

    pub async fn send_pair_request(
        &self,
        addr: &str,
        req: &PairRequestWire,
    ) -> Result<PairChallengeResponseWire, LanError> {
        post_json(addr, "/v1/pair/request", req).await
    }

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

    pub async fn ping(&self, addrs: &[String]) -> Option<String> {
        for addr in addrs {
            if let Ok(mut stream) = connect_with_timeout(addr).await {
                let req = format!("GET /v1/card HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
                if timeout(REQUEST_TIMEOUT, stream.write_all(req.as_bytes())).await.is_ok() {
                    if let Ok(Ok((status, _))) = timeout(REQUEST_TIMEOUT, read_http_response(&mut stream)).await {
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
                    Err(err) => {
                        if is_non_retryable_delivery_error(&err) {
                            return Err(err);
                        }
                        last_err = err;
                    }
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
                    Err(err) => {
                        if is_non_retryable_delivery_error(&err) {
                            return Err(err);
                        }
                        last_err = err;
                    }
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
    let meta = std::fs::metadata(file_path)?;
    if !meta.is_file() {
        return Err(LanError::InvalidFileName("source path is not a regular file".into()));
    }
    let env_bytes = serde_json::to_vec(offer).map_err(|e| LanError::Transport(e.to_string()))?;
    let num_chunks = if file_size == 0 { 1 } else { file_size.div_ceil(FILE_CHUNK_SIZE as u64) };
    let body_len = 4u64 + env_bytes.len() as u64 + num_chunks * (4 + 8 + 1 + AEAD_TAG_LEN as u64) + file_size;

    let mut file = File::open(file_path)?;
    let stream = connect_with_timeout(addr).await?;
    let (rd, wr) = tokio::io::split(stream);
    let head = format!(
        "POST /v1/file HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/octet-stream\r\nContent-Length: {body_len}\r\nConnection: close\r\n\r\n"
    );
    stream_encrypted_file_with_io(
        addr,
        rd,
        wr,
        &head,
        &env_bytes,
        &mut file,
        transfer_id,
        file_size,
        file_key,
        base_nonce_prefix,
    )
    .await
}

enum WriteOutcome {
    Completed,
    PeerClosed(LanError),
}

fn is_peer_close_write_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
    )
}

#[allow(clippy::too_many_arguments)]
async fn stream_encrypted_file_with_io<R, W>(
    addr: &str,
    mut rd: R,
    mut wr: W,
    head: &str,
    env_bytes: &[u8],
    file: &mut File,
    transfer_id: &str,
    file_size: u64,
    file_key: &[u8; 32],
    base_nonce_prefix: [u8; 4],
) -> Result<WireAck, LanError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let write_fut = timeout(STREAM_TIMEOUT, async {
        let write_res: Result<(), LanError> = async {
            wr.write_all(head.as_bytes()).await?;
            let env_len =
                u32::try_from(env_bytes.len()).map_err(|_| LanError::Transport("envelope header too large".into()))?;
            wr.write_all(&env_len.to_be_bytes()).await?;
            wr.write_all(env_bytes).await?;

            let mut buf = vec![0u8; FILE_CHUNK_SIZE];
            let mut remaining = file_size;
            let mut chunk_index: u64 = 0;

            if file_size == 0 {
                let sealed = seal_file_chunk(file_key, &base_nonce_prefix, transfer_id, 0, true, &[])?;
                write_chunk_frame(&mut wr, 0, true, &sealed).await?;
            } else {
                while remaining > 0 {
                    let to_read = usize::try_from(remaining.min(FILE_CHUNK_SIZE as u64)).unwrap_or(FILE_CHUNK_SIZE);
                    let n = read_exact_or_eof(file, &mut buf[..to_read])?;
                    if n == 0 {
                        return Err(LanError::Transport("file truncated while sending".into()));
                    }
                    remaining -= n as u64;
                    let is_final = remaining == 0;
                    let sealed =
                        seal_file_chunk(file_key, &base_nonce_prefix, transfer_id, chunk_index, is_final, &buf[..n])?;
                    write_chunk_frame(&mut wr, chunk_index, is_final, &sealed).await?;
                    chunk_index += 1;
                    if remaining > 0 {
                        tokio::task::yield_now().await;
                    }
                }
            }
            wr.flush().await?;
            Ok(())
        }
        .await;

        match write_res {
            Ok(()) => Ok(WriteOutcome::Completed),
            Err(LanError::Io(io_err)) if is_peer_close_write_error(&io_err) => {
                // Treat Windows ConnectionAborted (10053) identically to BrokenPipe/ConnectionReset:
                // exit the write loop cleanly and await the concurrent HTTP response reader.
                Ok(WriteOutcome::PeerClosed(LanError::Io(io_err)))
            }
            Err(err) => Err(err),
        }
    });

    tokio::pin!(write_fut);
    let read_fut = read_http_response(&mut rd);
    tokio::pin!(read_fut);

    let (status, resp_body) = tokio::select! {
        resp = &mut read_fut => {
            resp?
        }
        write_res = &mut write_fut => {
            match write_res {
                Ok(Ok(WriteOutcome::Completed)) => {
                    timeout(REQUEST_TIMEOUT, &mut read_fut)
                        .await
                        .map_err(|_| LanError::Transport(format!("read ack timeout from {addr}")))??
                }
                Ok(Ok(WriteOutcome::PeerClosed(write_err))) | Ok(Err(write_err)) => {
                    if let Ok(Ok(resp)) = timeout(Duration::from_secs(5), &mut read_fut).await {
                        resp
                    } else {
                        return Err(write_err);
                    }
                }
                Err(_) => return Err(LanError::Transport(format!("file stream timeout to {addr}"))),
            }
        }
    };

    if !(200..300).contains(&status) {
        return Err(map_http_error(status, &resp_body));
    }
    serde_json::from_slice(&resp_body)
        .map_err(|e| LanError::Transport(format!("invalid file ack JSON from {addr}: {e}")))
}

async fn write_chunk_frame<W: AsyncWrite + Unpin>(
    stream: &mut W,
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

async fn read_http_response<R: AsyncRead + Unpin>(stream: &mut R) -> Result<(u16, Vec<u8>), LanError> {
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
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    max: Option<u64>,
}

fn map_http_error(status: u16, body: &[u8]) -> LanError {
    if let Ok(parsed) = serde_json::from_slice::<ErrorBody>(body) {
        match parsed.code.as_str() {
            "revoked" => return LanError::PeerRevoked(parsed.error),
            "invite_expired" => return LanError::InviteExpired,
            "invite_locked" => return LanError::InviteLocked,
            "invalid_code" => return LanError::InvalidCode,
            "signature_invalid" => return LanError::SignatureInvalid,
            "checksum_mismatch" => return LanError::ChecksumMismatch,
            "too_large" => {
                return LanError::FileTooLarge { size: parsed.size.unwrap_or(0), max: parsed.max.unwrap_or(0) };
            }
            "invalid_file_name" => return LanError::InvalidFileName(parsed.error),
            _ => {
                if !parsed.error.is_empty() {
                    if parsed.code.is_empty() {
                        return LanError::Transport(format!("HTTP {status}: {}", parsed.error));
                    }
                    return LanError::Transport(format!("HTTP {status} [{}]: {}", parsed.code, parsed.error));
                }
            }
        }
    }
    let text = String::from_utf8_lossy(body);
    LanError::Transport(format!("HTTP {status}: {}", text.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn spawn_one_shot_http_error(status_line: &'static str, body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut sink = [0u8; 4096];
                let _ = stream.read(&mut sink).await;
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        addr
    }

    async fn spawn_silent_listener() -> (String, tokio::sync::oneshot::Sender<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            if let Ok((_stream, _)) = listener.accept().await {
                let _ = rx.await;
            }
        });
        (addr, tx)
    }

    #[tokio::test]
    async fn w5_6_permanent_file_and_envelope_errors_stop_before_next_address_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("sample.bin");
        std::fs::write(&file_path, b"hello world").unwrap();

        let dummy_env = EncryptedEnvelope {
            v: 1,
            message_id: "m-1".into(),
            from_peer_id: "p-from".into(),
            to_peer_id: "p-to".into(),
            counter: 1,
            ts_ms: 1_000,
            eph_pk: "pk".into(),
            nonce: "nonce".into(),
            ciphertext: "ct".into(),
            sig: "sig".into(),
        };

        for (status_line, json_body, check) in [
            (
                "413 Payload Too Large",
                r#"{"code":"too_large","error":"too large","size":99,"max":10}"#,
                Box::new(|e: &LanError| matches!(e, LanError::FileTooLarge { size: 99, max: 10 }))
                    as Box<dyn Fn(&LanError) -> bool>,
            ),
            (
                "400 Bad Request",
                r#"{"code":"checksum_mismatch","error":"bad sha256"}"#,
                Box::new(|e: &LanError| matches!(e, LanError::ChecksumMismatch)),
            ),
            (
                "403 Forbidden",
                r#"{"code":"revoked","error":"peer-1"}"#,
                Box::new(|e: &LanError| matches!(e, LanError::PeerRevoked(_))),
            ),
            (
                "401 Unauthorized",
                r#"{"code":"unauthorized","error":"bad auth"}"#,
                Box::new(|e: &LanError| matches!(e, LanError::Transport(m) if m.contains("[unauthorized]"))),
            ),
            (
                "400 Bad Request",
                r#"{"code":"invalid_payload","error":"malformed"}"#,
                Box::new(|e: &LanError| matches!(e, LanError::Transport(m) if m.contains("[invalid_payload]"))),
            ),
        ] {
            let err_addr = spawn_one_shot_http_error(status_line, json_body).await;
            let (silent_addr, _keep_open) = spawn_silent_listener().await;
            let target = PeerTarget {
                peer_id: "peer-1".into(),
                addrs: vec![err_addr, silent_addr],
                ed25519_pk: String::new(),
                x25519_pk: String::new(),
            };
            let transport = DirectLanTransport::new();
            let started = std::time::Instant::now();
            let err = transport
                .send_file_stream(
                    &target,
                    FileStreamSpec {
                        offer: &dummy_env,
                        transfer_id: "tx-1",
                        file_path: &file_path,
                        file_size: 11,
                        file_key: &[7u8; 32],
                        base_nonce_prefix: [1, 2, 3, 4],
                    },
                )
                .await
                .unwrap_err();
            assert!(check(&err), "unexpected error for {json_body}: {err:?}");
            assert!(started.elapsed() < Duration::from_secs(2), "must stop immediately without hitting silent timeout");
        }

        // Also verify send_envelope stops immediately on permanent error before silent address timeout.
        let revoked_addr = spawn_one_shot_http_error("403 Forbidden", r#"{"code":"revoked","error":"peer-1"}"#).await;
        let (silent_addr, _keep_open) = spawn_silent_listener().await;
        let target = PeerTarget {
            peer_id: "peer-1".into(),
            addrs: vec![revoked_addr, silent_addr],
            ed25519_pk: String::new(),
            x25519_pk: String::new(),
        };
        let started = std::time::Instant::now();
        let err = DirectLanTransport::new().send_envelope(&target, &dummy_env).await.unwrap_err();
        assert!(matches!(err, LanError::PeerRevoked(_)), "unexpected error: {err:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    struct AbortingWriter {
        written: usize,
        abort_after: usize,
        aborted_tx: Option<tokio::sync::oneshot::Sender<()>>,
    }

    impl AsyncWrite for AbortingWriter {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<Result<usize, std::io::Error>> {
            if self.written >= self.abort_after {
                if let Some(tx) = self.aborted_tx.take() {
                    let _ = tx.send(());
                }
                return std::task::Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionAborted,
                    "simulated winsock 10053",
                )));
            }
            let take = buf.len().min(self.abort_after - self.written);
            self.written += take;
            std::task::Poll::Ready(Ok(take))
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), std::io::Error>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), std::io::Error>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn connection_aborted_on_write_resolves_to_concurrent_duplicate_ack() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("large.bin");
        let payload = vec![0xABu8; 256 * 1024];
        std::fs::write(&file_path, &payload).unwrap();
        let mut file = File::open(&file_path).unwrap();

        let (rd, mut server_wr) = tokio::io::duplex(4096);
        let (aborted_tx, aborted_rx) = tokio::sync::oneshot::channel();
        let wr = AbortingWriter { written: 0, abort_after: 512, aborted_tx: Some(aborted_tx) };

        tokio::spawn(async move {
            let _ = aborted_rx.await;
            tokio::time::sleep(Duration::from_millis(10)).await;
            let body =
                serde_json::to_string(&WireAck { v: 1, message_id: "dup-10053".into(), status: "duplicate".into() })
                    .unwrap();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = server_wr.write_all(resp.as_bytes()).await;
            let _ = server_wr.shutdown().await;
        });

        let ack = stream_encrypted_file_with_io(
            "127.0.0.1:0",
            rd,
            wr,
            "POST /v1/file HTTP/1.1\r\nHost: 127.0.0.1:0\r\nContent-Length: 262144\r\n\r\n",
            b"{}",
            &mut file,
            "tx-dup-10053",
            payload.len() as u64,
            &[9u8; 32],
            [1, 2, 3, 4],
        )
        .await
        .unwrap();

        assert_eq!(ack.message_id, "dup-10053");
        assert_eq!(ack.status, "duplicate");
    }
}

//! 用 Duolo 服务器识别：录麦克风，16 kHz PCM 通过 WebSocket 发给服务器，服务器转给识别服务，
//! 把识别中和最终的文字发回来。协议见 `server/src/voice.ts`。
//!
//! 开始时等服务器说"可以"（`ready`）才算开始成功；服务器不可用、没额度、连不上时返回错误，
//! 调用方改用本机的识别。

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use duolo_core::UserError;
use serde::Deserialize;
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector, Message, WebSocket};

use crate::hints::fix_names;
use crate::mic::{Chunk, Mic, RecordingControl};

/// 连服务器、等它说"可以"最长多久；超过就改用本机识别，免得用户等。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long to wait for the final result after the user stops, once something was heard live: that text is on screen
/// already and goes as it is when the final one is late (long recordings got none within 15 s, so waiting longer
/// only delays).
const FINAL_TIMEOUT: Duration = Duration::from_secs(3);
/// How long to wait when nothing was heard live yet (the service may give the words only with its last result):
/// longer than the server waits (15 s) plus recording the usage before it answers.
const FINAL_TIMEOUT_UNHEARD: Duration = Duration::from_secs(20);
/// 收发循环里每次读消息最多等多久。
const POLL: Duration = Duration::from_millis(20);
/// 服务器用这个关闭码表示登录凭据无效。
const CLOSE_UNAUTHORIZED: u16 = 4401;

/// 开始一次识别要的东西。
#[derive(Debug, Clone, Default)]
pub struct CloudRequest {
    /// 服务器地址（`https://…`），识别接口是 `/v1/voice`。
    pub server: String,
    pub token: String,
    /// 热词：文件名、函数名等（重要的在前）。
    pub hotwords: Vec<String>,
    /// 让服务器把结果整理成指令。
    pub organize: bool,
}

/// 识别结果：原话，以及服务器整理过的（要求整理且整理出来了时）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub raw: String,
    pub organized: Option<String>,
}

/// 服务器拒绝了这次识别。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudError {
    /// 登录凭据无效：重新登录再试。
    Unauthorized,
    /// 服务器给的错误码（`voiceUnavailable`、`voiceQuotaExceeded`……）。
    Refused(String),
}

impl std::fmt::Display for CloudError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized => write!(f, "the voice server rejected the sign-in"),
            Self::Refused(code) => write!(f, "the voice server refused: {code}"),
        }
    }
}

impl std::error::Error for CloudError {}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ServerMessage {
    Ready,
    Partial {
        text: String,
    },
    Final {
        text: String,
        #[serde(default)]
        organized: Option<String>,
    },
    Error {
        error: String,
    },
}

/// 识别中的状态，收发线程写，界面轮询读。
#[derive(Debug, Default)]
struct Shared {
    partial: String,
    /// The longest live result so far: the service sometimes drops earlier sentences from a later one.
    longest: String,
    level: Option<f32>,
    /// 收发线程结束时的结果。
    result: Option<Result<Transcript, String>>,
}

#[derive(Debug)]
pub struct Recorder {
    started: Instant,
    /// 识别完按这些名字改正拆开说的词。
    hotwords: Vec<String>,
    shared: Arc<Mutex<Shared>>,
    control: Arc<RecordingControl>,
    worker: Option<JoinHandle<()>>,
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

impl Recorder {
    /// Buffer microphone audio while connecting to the voice server.
    pub fn start(request: &CloudRequest) -> Result<Self> {
        let control = Arc::new(RecordingControl::default());
        let mic = Mic::start(control.clone());
        Self::start_with_audio(request, control, mic, None)
    }

    pub(crate) fn start_with_audio(
        request: &CloudRequest,
        control: Arc<RecordingControl>,
        mic: Result<(Mic, Receiver<Chunk>)>,
        renew: Option<&dyn Fn() -> Result<String>>,
    ) -> Result<Self> {
        // Authentication retries must keep the same microphone and queued audio.
        let mut socket = match (handshake(request, &control), renew) {
            (Err(err), Some(renew))
                if err.downcast_ref::<CloudError>() == Some(&CloudError::Unauthorized) && !control.is_cancelled() =>
            {
                let retry = CloudRequest { token: renew()?, ..request.clone() };
                handshake(&retry, &control)?
            }
            (result, _) => result?,
        };
        // Prefer the server's error if both the microphone and the handshake failed.
        let (mic, chunks) = mic?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let worker = {
            let (shared, control) = (shared.clone(), control.clone());
            thread::spawn(move || {
                let result = pump(&mut socket, mic, &chunks, &shared, &control);
                let _ = socket.close(None);
                let _ = socket.flush();
                lock(&shared).result = Some(result.map_err(|e| format!("{e:#}")));
            })
        };
        Ok(Self { started: Instant::now(), hotwords: request.hotwords.clone(), shared, control, worker: Some(worker) })
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn partial(&self) -> String {
        lock(&self.shared).partial.clone()
    }

    pub fn level(&self) -> Option<f32> {
        lock(&self.shared).level
    }

    /// 结束录音，等最终结果。阻塞，请在后台线程调用。
    pub fn finish(mut self) -> Result<Transcript> {
        self.control.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let shared = lock(&self.shared);
        let heard = heard_live(&shared.partial, &shared.longest);
        let transcript = match shared.result.clone() {
            Some(Ok(transcript)) => transcript,
            // Cut off but something was heard: use it (the longest result when the latest is shorter, even empty).
            _ if !heard.trim().is_empty() => {
                eprintln!(
                    "voice: no final result, using the {} chars heard live (latest {}, longest {})",
                    heard.chars().count(),
                    shared.partial.chars().count(),
                    shared.longest.chars().count()
                );
                Transcript { raw: heard.to_string(), organized: None }
            }
            Some(Err(err)) => {
                eprintln!("voice: {err}");
                return Err(UserError::VoiceFailed.into());
            }
            None => return Err(UserError::VoiceFailed.into()),
        };
        let raw = fix_names(transcript.raw.trim(), &self.hotwords);
        if raw.is_empty() {
            return Err(UserError::NothingRecognized.into());
        }
        let organized =
            transcript.organized.map(|o| fix_names(o.trim(), &self.hotwords)).filter(|o| !o.is_empty() && *o != raw);
        Ok(Transcript { raw, organized })
    }

    /// 放弃这次录音。
    pub fn cancel(mut self) {
        self.control.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|p| p.into_inner())
}

/// `https://host/path` → `wss://host/path/v1/voice`（http 对应 ws）。
fn voice_url(server: &str) -> Result<String> {
    let server = server.trim_end_matches('/');
    let url = if let Some(rest) = server.strip_prefix("https://") {
        format!("wss://{rest}/v1/voice")
    } else if let Some(rest) = server.strip_prefix("http://") {
        format!("ws://{rest}/v1/voice")
    } else {
        bail!("invalid server address: {server}");
    };
    Ok(url)
}

fn voice_start(organize: bool) -> serde_json::Value {
    serde_json::json!({"type":"start", "organize":organize})
}

fn handshake(request: &CloudRequest, control: &RecordingControl) -> Result<Socket> {
    if control.is_cancelled() {
        return Err(UserError::NotRecording.into());
    }
    let mut socket = connect(request)?;
    if control.is_cancelled() {
        return Err(UserError::NotRecording.into());
    }
    let hello = voice_start(request.organize);
    socket.send(Message::text(hello.to_string()))?;
    wait_ready(&mut socket)?;
    set_poll(&socket, Some(POLL))?;
    Ok(socket)
}

fn connect(request: &CloudRequest) -> Result<Socket> {
    let mut req = voice_url(&request.server)?.into_client_request()?;
    req.headers_mut().insert("authorization", format!("Bearer {}", request.token).parse()?);
    let uri = req.uri().clone();
    let host = uri.host().context("server address has no host")?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    // 逐个地址试：`localhost` 常常先解析成 IPv6，而服务器可能只听 IPv4。
    let mut last = None;
    let mut connected = None;
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => {
                connected = Some(stream);
                break;
            }
            Err(err) => last = Some(err),
        }
    }
    let stream = match (connected, last) {
        (Some(stream), _) => stream,
        (None, Some(err)) => return Err(err.into()),
        (None, None) => bail!("cannot resolve the server address"),
    };
    stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
    stream.set_nodelay(true)?;
    let (socket, _) = tungstenite::client_tls_with_config(req, stream, None, Some(Connector::Rustls(tls_config())))
        .map_err(|e| anyhow!("cannot connect to the voice server: {e}"))?;
    Ok(socket)
}

/// 用 ring 和内置的根证书，不依赖进程里装了哪个加密实现。
fn tls_config() -> Arc<rustls::ClientConfig> {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports the default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

fn set_poll(socket: &Socket, timeout: Option<Duration>) -> Result<()> {
    let tcp = match socket.get_ref() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::Rustls(s) => &s.sock,
        _ => bail!("unexpected stream"),
    };
    tcp.set_read_timeout(timeout)?;
    Ok(())
}

/// 读超时：Unix 上是 WouldBlock，Windows 上是 TimedOut。
fn timed_out(err: &tungstenite::Error) -> bool {
    matches!(err, tungstenite::Error::Io(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
}

fn closed_unauthorized(message: &Message) -> bool {
    matches!(message, Message::Close(Some(frame)) if frame.code == CloseCode::from(CLOSE_UNAUTHORIZED))
}

fn wait_ready(socket: &mut Socket) -> Result<()> {
    loop {
        let message = socket.read().map_err(|e| {
            if timed_out(&e) {
                anyhow!("the voice server did not answer in time")
            } else {
                anyhow!("voice server: {e}")
            }
        })?;
        if closed_unauthorized(&message) {
            return Err(CloudError::Unauthorized.into());
        }
        let Message::Text(text) = message else { continue };
        match serde_json::from_str::<ServerMessage>(&text) {
            Ok(ServerMessage::Ready) => return Ok(()),
            Ok(ServerMessage::Error { error }) => return Err(CloudError::Refused(error).into()),
            _ => {}
        }
    }
}

/// 收发循环：把麦克风的声音发出去，收识别结果；说完后发 stop 等最终结果。
fn pump(
    socket: &mut Socket,
    mic: Mic,
    chunks: &Receiver<Chunk>,
    shared: &Mutex<Shared>,
    control: &RecordingControl,
) -> Result<Transcript> {
    let mut mic = Some(mic);
    let mut deadline = None;
    let mut stopped_at: Option<Instant> = None;
    // 诊断：发了多少声音、最大音量（全是 0 说明系统给的是静音，多半是没有麦克风权限）。
    let mut sent = 0usize;
    let mut peak = 0f32;
    loop {
        if control.is_cancelled() {
            bail!("cancelled");
        }
        // 先把攒下的声音发完。
        loop {
            match chunks.recv_timeout(Duration::ZERO) {
                Ok(chunk) => {
                    if control.is_cancelled() {
                        bail!("cancelled");
                    }
                    sent += chunk.pcm.len();
                    peak = peak.max(chunk.level);
                    lock(shared).level = Some(chunk.level);
                    let bytes: Vec<u8> = chunk.pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
                    socket.send(Message::binary(bytes))?;
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    // 麦克风停了（设备拔掉）：当作说完了。
                    control.stop();
                    break;
                }
            }
        }
        if control.is_stopped() && deadline.is_none() {
            // 关麦克风会把最后一块声音交出来，发完再说结束。
            drop(mic.take());
            if control.is_cancelled() {
                bail!("cancelled");
            }
            for chunk in chunks.try_iter() {
                let bytes: Vec<u8> = chunk.pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
                socket.send(Message::binary(bytes))?;
            }
            socket.send(Message::text(r#"{"type":"stop"}"#))?;
            #[allow(clippy::cast_precision_loss)]
            let seconds = sent as f32 / crate::mic::RATE as f32;
            eprintln!("voice: sent {seconds:.1} s of audio, peak level {peak:.2}");
            stopped_at = Some(Instant::now());
            deadline = Some(Instant::now() + FINAL_TIMEOUT);
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            let heard = {
                let shared = lock(shared);
                !heard_live(&shared.partial, &shared.longest).trim().is_empty()
            };
            if let (false, Some(stopped)) = (heard, stopped_at.filter(|t| t.elapsed() < FINAL_TIMEOUT_UNHEARD)) {
                deadline = Some(stopped + FINAL_TIMEOUT_UNHEARD);
                eprintln!("voice: nothing heard live yet, waiting longer for the final result");
            } else {
                let waited = stopped_at.map_or(0, |t| t.elapsed().as_millis());
                eprintln!("voice: no final result within {waited} ms of the stop");
                bail!("no final result from the voice server");
            }
        }
        match socket.read() {
            Ok(Message::Text(text)) => match serde_json::from_str::<ServerMessage>(&text) {
                Ok(ServerMessage::Partial { text }) => {
                    let mut shared = lock(shared);
                    if text.chars().count() > shared.longest.chars().count() {
                        shared.longest = text.clone();
                    }
                    shared.partial = text;
                }
                Ok(ServerMessage::Final { text, organized }) => {
                    let after = stopped_at.map_or_else(
                        || "before the stop".into(),
                        |t| format!("{} ms after the stop", t.elapsed().as_millis()),
                    );
                    eprintln!(
                        "voice: final result {after}, {} chars (live text had {})",
                        text.chars().count(),
                        lock(shared).partial.chars().count()
                    );
                    return Ok(Transcript { raw: text, organized });
                }
                Ok(ServerMessage::Error { error }) => return Err(CloudError::Refused(error).into()),
                _ => {}
            },
            Ok(Message::Close(_)) => bail!("the voice server closed the connection"),
            Ok(_) => {}
            Err(e) if timed_out(&e) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// What was heard live, when the final result doesn't come: the latest result, unless it lost much of what an
/// earlier one had (by a fifth or more; the service then dropped earlier sentences, not just corrected a word).
fn heard_live<'a>(latest: &'a str, longest: &'a str) -> &'a str {
    match latest.chars().count() * 5 < longest.chars().count() * 4 {
        true => longest,
        false => latest,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn heard_live_keeps_what_a_later_result_dropped() {
        use super::heard_live;
        assert_eq!(heard_live("fix the login page", "fix the login"), "fix the login page");
        assert_eq!(heard_live("fix the log-in page", "fix the login pages"), "fix the log-in page", "a word corrected");
        let all = "First sentence here. Second sentence here.";
        assert_eq!(heard_live("Second sentence here.", all), all, "earlier sentences dropped");
        assert_eq!(heard_live("", all), all, "an empty last result");
        // The phones' cases, so all three agree.
        let contract: serde_json::Value =
            serde_json::from_str(include_str!("../../../mobile/contract/behavior.json")).unwrap();
        for case in contract["voiceHeardLive"]["cases"].as_array().unwrap() {
            let (latest, longest) = (case["latest"].as_str().unwrap(), case["longest"].as_str().unwrap());
            assert_eq!(heard_live(latest, longest), case["out"].as_str().unwrap(), "{case}");
        }
    }

    #[test]
    fn voice_request_has_no_task_data() {
        let contract: serde_json::Value =
            serde_json::from_str(include_str!("../../../mobile/contract/behavior.json")).unwrap();
        assert_eq!(super::voice_start(true), contract["voiceStart"]);
    }

    use super::*;

    #[test]
    fn voice_url_follows_the_scheme() {
        assert_eq!(voice_url("https://duolo.example/").unwrap(), "wss://duolo.example/v1/voice");
        assert_eq!(voice_url("http://localhost:8787").unwrap(), "ws://localhost:8787/v1/voice");
        assert!(voice_url("duolo.example").is_err());
    }

    #[test]
    fn parses_server_messages() {
        let m: ServerMessage = serde_json::from_str(r#"{"type":"partial","text":"hi"}"#).unwrap();
        assert!(matches!(m, ServerMessage::Partial { text } if text == "hi"));
        let m: ServerMessage = serde_json::from_str(r#"{"type":"final","text":"a","organized":"b"}"#).unwrap();
        assert!(
            matches!(m, ServerMessage::Final { text, organized } if text == "a" && organized.as_deref() == Some("b"))
        );
        let m: ServerMessage = serde_json::from_str(r#"{"type":"final","text":"a"}"#).unwrap();
        assert!(matches!(m, ServerMessage::Final { organized: None, .. }));
        let m: ServerMessage = serde_json::from_str(r#"{"type":"error","error":"voiceUnavailable"}"#).unwrap();
        assert!(matches!(m, ServerMessage::Error { error } if error == "voiceUnavailable"));
    }

    /// 没有服务器在听的端口：连接很快失败，调用方好改用本机识别。只给连接计时：`Recorder::start` 还要开麦克风，
    /// 机器忙时它自己就可能要好几秒。
    #[test]
    fn unreachable_server_fails_fast() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let request = CloudRequest { server: format!("http://127.0.0.1:{port}"), ..CloudRequest::default() };
        let started = Instant::now();
        assert!(connect(&request).is_err());
        assert!(started.elapsed() < CONNECT_TIMEOUT);
        assert!(Recorder::start(&request).is_err());
    }

    /// 服务器说没有识别服务：返回它的错误码。
    #[test]
    fn refused_by_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.send(Message::text(r#"{"type":"error","error":"voiceUnavailable"}"#)).unwrap();
            let _ = ws.close(None);
            while ws.read().is_ok() {}
        });
        let request =
            CloudRequest { server: format!("http://127.0.0.1:{port}"), token: "t".into(), ..CloudRequest::default() };
        let err = Recorder::start(&request).err().unwrap();
        assert_eq!(err.downcast_ref::<CloudError>(), Some(&CloudError::Refused("voiceUnavailable".into())));
        server.join().unwrap();
    }

    #[test]
    fn stop_during_handshake_closes_input_and_delivers_buffered_audio_after_retry() {
        use std::sync::mpsc;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let control = Arc::new(RecordingControl::default());
        let (closed, closed_rx) = mpsc::channel();
        struct Input {
            closed: mpsc::Sender<()>,
            chunks: mpsc::Sender<Chunk>,
        }
        impl Drop for Input {
            fn drop(&mut self) {
                self.chunks.send(Chunk { pcm: vec![3], level: 0.5 }).unwrap();
                self.closed.send(()).unwrap();
            }
        }
        let mic = Mic::start_with(control.clone(), move |chunks, _| {
            chunks.send(Chunk { pcm: vec![1, 2], level: 0.5 }).unwrap();
            Ok(Input { closed, chunks })
        });
        let stop = control.clone();
        let server = thread::spawn(move || {
            let accept = || {
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(CONNECT_TIMEOUT)).unwrap();
                let mut ws = tungstenite::accept(stream).unwrap();
                assert!(ws.read().unwrap().is_text());
                ws
            };
            let mut first = accept();
            stop.stop();
            // No ready reply has been sent. Input must close independently of the network.
            closed_rx.recv_timeout(CONNECT_TIMEOUT).unwrap();
            first
                .close(Some(tungstenite::protocol::CloseFrame {
                    code: CloseCode::from(CLOSE_UNAUTHORIZED),
                    reason: "unauthorized".into(),
                }))
                .unwrap();
            let mut ws = accept();
            ws.send(Message::text(r#"{"type":"ready"}"#)).unwrap();
            assert_eq!(ws.read().unwrap(), Message::binary(vec![1, 0, 2, 0]));
            assert_eq!(ws.read().unwrap(), Message::binary(vec![3, 0]));
            assert_eq!(ws.read().unwrap(), Message::text(r#"{"type":"stop"}"#));
            ws.send(Message::text(r#"{"type":"final","text":"hello"}"#)).unwrap();
        });
        let request =
            CloudRequest { server: format!("http://{address}"), token: "expired".into(), ..CloudRequest::default() };
        let recorder = Recorder::start_with_audio(&request, control, mic, Some(&|| Ok("new".into()))).unwrap();
        assert_eq!(recorder.finish().unwrap().raw, "hello");
        server.join().unwrap();
    }

    #[test]
    fn unauthorized_close() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            let frame = tungstenite::protocol::CloseFrame {
                code: CloseCode::from(CLOSE_UNAUTHORIZED),
                reason: "unauthorized".into(),
            };
            ws.close(Some(frame)).unwrap();
            while ws.read().is_ok() {}
        });
        let request =
            CloudRequest { server: format!("http://127.0.0.1:{port}"), token: "bad".into(), ..CloudRequest::default() };
        let err = Recorder::start(&request).err().unwrap();
        assert_eq!(err.downcast_ref::<CloudError>(), Some(&CloudError::Unauthorized));
        server.join().unwrap();
    }
}

//! Transport-agnostic JSON-RPC message framing for [`crate::server`].
//!
//! A server connection exchanges complete UTF-8 JSON-RPC message payloads without tying the host or tenant router to
//! a particular wire medium: standard input/output pipes (`--stdio`), Unix domain sockets, TCP streams, WebSocket text
//! frames, or in-memory channels in tests.

use std::collections::VecDeque;
use std::io::{self, BufRead, Write};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::rpc::SERVER_ERROR;
use crate::Error;

/// Maximum UTF-8 byte length of a single newline-delimited JSON-RPC message accepted by [`LineReader`].
pub const MAX_LINE_BYTES: usize = 32 * 1024 * 1024;

/// Maximum buffered outbound JSON-RPC payload bytes per connected peer before a stalled reader is disconnected.
/// Sized comfortably above [`MAX_LINE_BYTES`] so any single valid JSON-RPC message (such as a 20 MiB image upload)
/// fits in an idle queue without triggering slow-consumer disconnection.
const MAX_OUTBOUND_QUEUE_BYTES: usize = 40 * 1024 * 1024;

/// Optional callback shutting down the underlying OS socket/pipe to unblock stalled reads or writes immediately.
pub type TransportAbort = Arc<dyn Fn() + Send + Sync>;

/// Receives one JSON-RPC message payload at a time from a connected peer.
pub trait TransportRead {
    /// Reads the next message payload, or returns `Ok(None)` when the peer cleanly closed the connection.
    fn recv(&mut self) -> io::Result<Option<String>>;

    /// Clears any initial handshake read deadline and lifts pre-auth frame size caps once authentication has succeeded.
    fn finish_handshake(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Optional handle that immediately interrupts a blocked `recv()` when shutting down.
    fn abort_handle(&self) -> Option<TransportAbort> {
        None
    }
}

/// Sends one JSON-RPC message payload at a time to a connected peer.
pub trait TransportWrite: Send + 'static {
    /// Writes and flushes a single complete JSON-RPC message payload.
    fn send(&mut self, message: &str) -> io::Result<()>;

    /// Optional handle that immediately interrupts a blocked `send()` when shutting down.
    fn abort_handle(&self) -> Option<TransportAbort> {
        None
    }
}

impl<T: TransportRead + ?Sized> TransportRead for Box<T> {
    fn recv(&mut self) -> io::Result<Option<String>> {
        (**self).recv()
    }

    fn finish_handshake(&mut self) -> io::Result<()> {
        (**self).finish_handshake()
    }

    fn abort_handle(&self) -> Option<TransportAbort> {
        (**self).abort_handle()
    }
}

impl<T: TransportWrite + ?Sized> TransportWrite for Box<T> {
    fn send(&mut self, message: &str) -> io::Result<()> {
        (**self).send(message)
    }

    fn abort_handle(&self) -> Option<TransportAbort> {
        (**self).abort_handle()
    }
}

/// Newline-delimited JSON-RPC reader over any [`BufRead`] stream (`stdio`, pipes, TCP or Unix sockets).
#[derive(Debug)]
pub struct LineReader<R> {
    inner: R,
    buf: Vec<u8>,
}

impl<R> LineReader<R> {
    pub fn new(inner: R) -> Self {
        Self { inner, buf: Vec::new() }
    }
}

impl<R: BufRead> TransportRead for LineReader<R> {
    fn recv(&mut self) -> io::Result<Option<String>> {
        loop {
            let n = read_bounded_line(&mut self.inner, &mut self.buf)?;
            if n == 0 {
                return Ok(None);
            }
            let Ok(text) = std::str::from_utf8(&self.buf) else {
                eprintln!("server: ignoring non-UTF-8 line");
                continue;
            };
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            return Ok(Some(trimmed.to_string()));
        }
    }
}

fn read_bounded_line<R: BufRead>(reader: &mut R, buf: &mut Vec<u8>) -> io::Result<usize> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let available = match reader.fill_buf() {
            Ok(b) => b,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > MAX_LINE_BYTES {
                reader.consume(take);
                return Err(io::Error::new(io::ErrorKind::InvalidData, "JSON-RPC message exceeds maximum line size"));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            total += take;
            return Ok(total);
        }
        let take = available.len();
        if buf.len() + take > MAX_LINE_BYTES {
            reader.consume(take);
            drain_until_newline(reader)?;
            return Err(io::Error::new(io::ErrorKind::InvalidData, "JSON-RPC message exceeds maximum line size"));
        }
        buf.extend_from_slice(available);
        reader.consume(take);
        total += take;
    }
}

fn drain_until_newline<R: BufRead>(reader: &mut R) -> io::Result<()> {
    loop {
        let available = match reader.fill_buf() {
            Ok(b) => b,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            reader.consume(pos + 1);
            return Ok(());
        }
        let len = available.len();
        reader.consume(len);
    }
}

/// Newline-delimited JSON-RPC writer over any [`Write`] stream (`stdio`, pipes, TCP or Unix sockets).
#[derive(Debug)]
pub struct LineWriter<W> {
    inner: W,
}

impl<W> LineWriter<W> {
    pub fn new(inner: W) -> Self {
        Self { inner }
    }
}

impl<W: Write + Send + 'static> TransportWrite for LineWriter<W> {
    fn send(&mut self, message: &str) -> io::Result<()> {
        self.inner.write_all(message.as_bytes())?;
        if !message.ends_with('\n') {
            self.inner.write_all(b"\n")?;
        }
        self.inner.flush()
    }
}

/// Reading half of an in-memory message channel ([`channel_pair`]).
#[derive(Debug)]
pub struct ChannelReader {
    rx: mpsc::Receiver<String>,
}

impl ChannelReader {
    pub fn new(rx: mpsc::Receiver<String>) -> Self {
        Self { rx }
    }
}

impl TransportRead for ChannelReader {
    fn recv(&mut self) -> io::Result<Option<String>> {
        Ok(self.rx.recv().ok())
    }
}

/// Writing half of an in-memory message channel ([`channel_pair`]).
#[derive(Debug, Clone)]
pub struct ChannelWriter {
    tx: mpsc::Sender<String>,
}

impl TransportWrite for ChannelWriter {
    fn send(&mut self, message: &str) -> io::Result<()> {
        self.tx
            .send(message.to_string())
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "channel peer disconnected"))
    }
}

/// Creates a connected full-duplex pair of in-memory JSON-RPC transports: `(client_side, server_side)`.
pub fn channel_pair() -> ((ChannelReader, ChannelWriter), (ChannelReader, ChannelWriter)) {
    let (c_to_s_tx, c_to_s_rx) = mpsc::channel();
    let (s_to_c_tx, s_to_c_rx) = mpsc::channel();
    (
        (ChannelReader { rx: s_to_c_rx }, ChannelWriter { tx: c_to_s_tx }),
        (ChannelReader { rx: c_to_s_rx }, ChannelWriter { tx: s_to_c_tx }),
    )
}

struct OutboundQueue {
    queue: VecDeque<String>,
    queued_bytes: usize,
    closing: bool,
    closed: bool,
}

struct OutboundShared {
    state: Mutex<OutboundQueue>,
    cvar: Condvar,
    abort: Option<TransportAbort>,
}

/// Non-blocking, bounded JSON-RPC 2.0 outbound message sender for one connected peer.
///
/// Messages are enqueued into a bounded byte buffer and flushed by a dedicated writer thread so PTY readers and
/// multi-client broadcasts never block on a stalled network peer. If a peer stops reading past
/// [`MAX_OUTBOUND_QUEUE_BYTES`], its writer is dropped immediately to close the underlying transport.
pub struct PeerOut {
    shared: Arc<OutboundShared>,
}

impl std::fmt::Debug for PeerOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PeerOut")
    }
}

impl PeerOut {
    pub fn new(mut writer: impl TransportWrite) -> Self {
        let abort = writer.abort_handle();
        let shared = Arc::new(OutboundShared {
            state: Mutex::new(OutboundQueue { queue: VecDeque::new(), queued_bytes: 0, closing: false, closed: false }),
            cvar: Condvar::new(),
            abort,
        });
        let worker_shared = shared.clone();
        let _ = thread::Builder::new().name("duolo-peer-out".into()).spawn(move || {
            loop {
                let next = {
                    let mut guard = worker_shared.state.lock().unwrap_or_else(|p| p.into_inner());
                    while guard.queue.is_empty() && !guard.closing && !guard.closed {
                        guard = worker_shared.cvar.wait(guard).unwrap_or_else(|p| p.into_inner());
                    }
                    if guard.closed {
                        break;
                    }
                    match guard.queue.pop_front() {
                        Some(msg) => {
                            guard.queued_bytes = guard.queued_bytes.saturating_sub(msg.len());
                            Some(msg)
                        }
                        None => {
                            guard.closed = true;
                            worker_shared.cvar.notify_all();
                            break;
                        }
                    }
                };
                if let Some(msg) = next {
                    if writer.send(&msg).is_err() {
                        let mut guard = worker_shared.state.lock().unwrap_or_else(|p| p.into_inner());
                        guard.closed = true;
                        guard.queue.clear();
                        guard.queued_bytes = 0;
                        worker_shared.cvar.notify_all();
                        break;
                    }
                }
            }
            drop(writer);
        });
        Self { shared }
    }

    fn send_json(&self, message: &Value) -> io::Result<()> {
        let text = serde_json::to_string(message)?;
        // Reject a single oversized message without tearing down an otherwise healthy transport (so an oversized paste
        // on a client never kills its WSL `--stdio` pipe or active remote server connection).
        if text.len() > MAX_LINE_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "JSON-RPC message exceeds maximum payload size"));
        }
        let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed || guard.closing {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "peer outbound closed"));
        }
        if guard.queued_bytes > 0 && guard.queued_bytes.saturating_add(text.len()) > MAX_OUTBOUND_QUEUE_BYTES {
            guard.closing = true;
            guard.closed = true;
            guard.queue.clear();
            guard.queued_bytes = 0;
            self.shared.cvar.notify_all();
            drop(guard);
            if let Some(abort) = &self.shared.abort {
                abort();
            }
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "peer outbound queue overflow"));
        }
        guard.queued_bytes += text.len();
        guard.queue.push_back(text);
        self.shared.cvar.notify_one();
        Ok(())
    }

    /// Immediately shuts down the underlying transport without waiting for queued frames to drain.
    pub fn force_close(&self) {
        {
            let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.closing = true;
            guard.closed = true;
            guard.queue.clear();
            guard.queued_bytes = 0;
            self.shared.cvar.notify_all();
        }
        if let Some(abort) = &self.shared.abort {
            abort();
        }
    }

    /// Drains queued outbound messages for up to `timeout` and closes the writer.
    pub fn flush_close(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut timed_out = false;
        {
            let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.closing = true;
            self.shared.cvar.notify_all();
            while !guard.closed {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    guard.closed = true;
                    guard.queue.clear();
                    guard.queued_bytes = 0;
                    self.shared.cvar.notify_all();
                    timed_out = true;
                    break;
                }
                let (next, _) = self.shared.cvar.wait_timeout(guard, remaining).unwrap_or_else(|p| p.into_inner());
                guard = next;
            }
        }
        if timed_out {
            if let Some(abort) = &self.shared.abort {
                abort();
            }
        }
    }

    pub fn request(&self, id: u64, method: &str, params: Value) -> io::Result<()> {
        self.send_json(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
    }

    pub fn respond(&self, id: u64, result: Result<Value, Error>) -> io::Result<()> {
        match result {
            Ok(result) => self.send_json(&json!({ "jsonrpc": "2.0", "id": id, "result": result })),
            Err(error) => {
                let error = json!({ "code": SERVER_ERROR, "message": error.to_string(), "data": error });
                self.send_json(&json!({ "jsonrpc": "2.0", "id": id, "error": error }))
            }
        }
    }

    pub fn notify(&self, method: &str, params: Value) -> io::Result<()> {
        self.send_json(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }
}

impl Drop for PeerOut {
    fn drop(&mut self) {
        let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.closing {
            guard.closing = true;
            self.shared.cvar.notify_all();
        }
    }
}

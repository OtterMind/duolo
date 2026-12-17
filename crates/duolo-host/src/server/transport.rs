//! Transport-agnostic JSON-RPC message framing for [`crate::server`].
//!
//! A server connection exchanges complete UTF-8 JSON-RPC message payloads without tying the host or tenant router to
//! a particular wire medium: standard input/output pipes (`--stdio`), Unix domain sockets, TCP streams, WebSocket text
//! frames, or in-memory channels in tests.

use std::io::{self, BufRead, Write};
use std::sync::{mpsc, Mutex};

use serde_json::{json, Value};

use crate::rpc::SERVER_ERROR;
use crate::Error;

/// Receives one JSON-RPC message payload at a time from a connected peer.
pub trait TransportRead {
    /// Reads the next message payload, or returns `Ok(None)` when the peer cleanly closed the connection.
    fn recv(&mut self) -> io::Result<Option<String>>;
}

/// Sends one JSON-RPC message payload at a time to a connected peer.
pub trait TransportWrite: Send + 'static {
    /// Writes and flushes a single complete JSON-RPC message payload.
    fn send(&mut self, message: &str) -> io::Result<()>;
}

impl<T: TransportRead + ?Sized> TransportRead for Box<T> {
    fn recv(&mut self) -> io::Result<Option<String>> {
        (**self).recv()
    }
}

impl<T: TransportWrite + ?Sized> TransportWrite for Box<T> {
    fn send(&mut self, message: &str) -> io::Result<()> {
        (**self).send(message)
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
            self.buf.clear();
            let n = self.inner.read_until(b'\n', &mut self.buf)?;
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

/// Thread-safe JSON-RPC 2.0 outbound message sender for one connected peer.
pub struct PeerOut(Mutex<Box<dyn TransportWrite>>);

impl std::fmt::Debug for PeerOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PeerOut")
    }
}

impl PeerOut {
    pub fn new(writer: impl TransportWrite) -> Self {
        Self(Mutex::new(Box::new(writer)))
    }

    fn send_json(&self, message: &Value) -> io::Result<()> {
        let text = serde_json::to_string(message)?;
        let mut writer = self.0.lock().unwrap_or_else(|p| p.into_inner());
        writer.send(&text)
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

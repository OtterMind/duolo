//! TCP connections carried over a remote host's connection, so a dev server on the host's `localhost` opens in this
//! computer's browser. The same on both ends: what a socket reads goes out as `tunnel_data`, what comes in as
//! `tunnel_data` is written to it, and `tunnel_ack` says how much was written, so a fast sender waits for a slow
//! reader instead of filling memory (and terminals sharing the connection keep moving).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};

/// Bytes a side sends before it hears that some were written.
const WINDOW: usize = 256 * 1024;
const CHUNK: usize = 16 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Sends a message to the other end: false once the connection is gone.
pub type Send = Arc<dyn Fn(&str, Value) -> bool + std::marker::Send + Sync>;

struct Pipe {
    socket: TcpStream,
    /// To its writing thread; `None` is the other end's end.
    incoming: mpsc::Sender<Option<Vec<u8>>>,
    credit: Arc<Credit>,
}

#[derive(Default)]
struct Credit {
    /// Bytes sent and not yet written there; `None` once closed.
    state: Mutex<(usize, bool)>,
    changed: Condvar,
}

impl Credit {
    fn lock(&self) -> MutexGuard<'_, (usize, bool)> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Waits for room for `bytes`; false once closed.
    fn take(&self, bytes: usize) -> bool {
        let mut state = self.lock();
        while !state.1 && state.0 + bytes > WINDOW {
            state = self.changed.wait(state).unwrap_or_else(|p| p.into_inner());
        }
        state.0 += bytes;
        !state.1
    }

    fn give(&self, bytes: usize) {
        let mut state = self.lock();
        state.0 = state.0.saturating_sub(bytes);
        self.changed.notify_all();
    }

    fn close(&self) {
        self.lock().1 = true;
        self.changed.notify_all();
    }
}

/// The tunnels of one connection.
#[derive(Default, Clone)]
pub struct Tunnels(Arc<Mutex<HashMap<u64, Pipe>>>);

impl std::fmt::Debug for Tunnels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnels").field("open", &self.lock().len()).finish()
    }
}

#[derive(Deserialize)]
struct Message {
    tunnel: u64,
    #[serde(default)]
    data: String,
    #[serde(default)]
    bytes: usize,
}

/// Whether a notification is a tunnel's.
pub fn is_message(method: &str) -> bool {
    matches!(method, "tunnel_data" | "tunnel_ack" | "tunnel_end" | "tunnel_close")
}

/// Connects to `port` on this computer's own `localhost` (IPv4 or IPv6, whichever a server listens on).
pub fn connect_local(port: u16) -> std::io::Result<TcpStream> {
    let mut last = std::io::Error::from(std::io::ErrorKind::NotFound);
    for address in ("localhost", port).to_socket_addrs()?.filter(|a| a.ip().is_loopback()) {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(socket) => return Ok(socket),
            Err(err) => last = err,
        }
    }
    Err(last)
}

impl Tunnels {
    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Pipe>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Carries `socket` as tunnel `id`, over `send`. What the other end sends is taken from now on; what the socket
    /// reads goes out once the returned [`Opened`] is started, when the other end is known to take it.
    pub fn carry(&self, id: u64, socket: TcpStream, send: Send) -> std::io::Result<Opened> {
        let _ = socket.set_nodelay(true);
        let (reads, mut writes) = (socket.try_clone()?, socket.try_clone()?);
        let (incoming, queued) = mpsc::channel::<Option<Vec<u8>>>();
        let credit = Arc::new(Credit::default());
        // How many of its two directions ended; it is forgotten with the second.
        let ended = Arc::new(AtomicUsize::new(0));
        self.lock().insert(id, Pipe { socket, incoming, credit: credit.clone() });

        let acks = send.clone();
        let (tunnels, both) = (self.clone(), ended.clone());
        thread::spawn(move || {
            while let Ok(Some(bytes)) = queued.recv() {
                if writes.write_all(&bytes).is_err()
                    || !acks("tunnel_ack", json!({ "tunnel": id, "bytes": bytes.len() }))
                {
                    // Nobody reads any more (a closed browser tab): the other end would wait for room for good.
                    acks("tunnel_close", json!({ "tunnel": id }));
                    return tunnels.close(id);
                }
            }
            let _ = writes.shutdown(Shutdown::Write);
            tunnels.ended(id, &ended);
        });
        Ok(Opened { tunnels: self.clone(), id, ended: both, reads, credit, send })
    }

    /// Takes a tunnel's message from the other end. Never waits.
    pub fn on_message(&self, method: &str, params: Value) {
        let Ok(message) = serde_json::from_value::<Message>(params) else { return };
        if method == "tunnel_close" {
            return self.close(message.tunnel);
        }
        let pipes = self.lock();
        let Some(pipe) = pipes.get(&message.tunnel) else { return };
        match method {
            "tunnel_data" => {
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(message.data) {
                    let _ = pipe.incoming.send(Some(bytes));
                }
            }
            "tunnel_ack" => pipe.credit.give(message.bytes),
            "tunnel_end" => {
                let _ = pipe.incoming.send(None);
            }
            _ => {}
        }
    }

    fn ended(&self, id: u64, directions: &AtomicUsize) {
        if directions.fetch_add(1, Ordering::SeqCst) == 1 {
            self.close(id);
        }
    }

    pub fn close(&self, id: u64) {
        if let Some(pipe) = self.lock().remove(&id) {
            pipe.credit.close();
            let _ = pipe.socket.shutdown(Shutdown::Both);
        }
    }

    /// The connection is gone, and every tunnel with it.
    pub fn close_all(&self) {
        for (_, pipe) in self.lock().drain() {
            pipe.credit.close();
            let _ = pipe.socket.shutdown(Shutdown::Both);
        }
    }
}

/// A tunnel taking what the other end sends, whose own socket isn't read yet.
#[must_use]
pub struct Opened {
    tunnels: Tunnels,
    id: u64,
    ended: Arc<AtomicUsize>,
    reads: TcpStream,
    credit: Arc<Credit>,
    send: Send,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened").field("tunnel", &self.id).finish_non_exhaustive()
    }
}

impl Opened {
    pub fn start(self) {
        let Self { tunnels, id, ended: both, mut reads, credit, send } = self;
        thread::spawn(move || {
            let mut buffer = vec![0; CHUNK];
            let ended = loop {
                match reads.read(&mut buffer) {
                    Ok(0) => break true,
                    Err(_) => break false,
                    Ok(n) => {
                        let data = base64::engine::general_purpose::STANDARD.encode(&buffer[..n]);
                        if !credit.take(n) || !send("tunnel_data", json!({ "tunnel": id, "data": data })) {
                            break false;
                        }
                    }
                }
            };
            // A socket that only finished sending still reads its answer.
            send(if ended { "tunnel_end" } else { "tunnel_close" }, json!({ "tunnel": id }));
            match ended {
                true => tunnels.ended(id, &both),
                false => tunnels.close(id),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::OnceLock;

    /// Two ends joined directly, as the connection joins them.
    fn joined() -> (Tunnels, Send, Tunnels, Send) {
        let (here, there) = (Tunnels::default(), Tunnels::default());
        let to = |end: &Tunnels| -> Send {
            let end = end.clone();
            Arc::new(move |method: &str, params: Value| {
                end.on_message(method, params);
                true
            })
        };
        let (to_there, to_here) = (to(&there), to(&here));
        (here, to_there, there, to_here)
    }

    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (near, listener.accept().unwrap().0)
    }

    /// More than the window both ways, with the browser's side finishing first, as an HTTP client may.
    #[test]
    fn carries_everything_both_ways() {
        let (here, to_there, there, to_here) = joined();
        let (mut browser, near) = pair();
        let (far, mut server) = pair();
        let opened = here.carry(1, near, to_there).unwrap();
        there.carry(1, far, to_here).unwrap().start();
        opened.start();
        let sent: Vec<u8> = (0..WINDOW * 5).map(|n| (n % 251) as u8).collect();
        let expected = sent.clone();
        let echo = thread::spawn(move || {
            let mut got = Vec::new();
            server.read_to_end(&mut got).unwrap();
            server.write_all(&got).unwrap();
        });
        let mut writer = browser.try_clone().unwrap();
        thread::spawn(move || {
            writer.write_all(&sent).unwrap();
            writer.shutdown(Shutdown::Write).unwrap();
        });
        let mut back = Vec::new();
        browser.read_to_end(&mut back).unwrap();
        echo.join().unwrap();
        assert!(back == expected, "{} of {}", back.len(), expected.len());
    }

    /// A browser that goes away in the middle of an answer ends the server's side too, however much is still to come.
    #[test]
    fn a_reader_that_left_ends_the_sender() {
        let (here, to_there, there, to_here) = joined();
        let (mut browser, near) = pair();
        let (far, mut server) = pair();
        let opened = here.carry(1, near, to_there).unwrap();
        there.carry(1, far, to_here).unwrap().start();
        opened.start();
        // It says it is done sending, then stops reading, as a closed tab does.
        browser.write_all(b"GET").unwrap();
        browser.shutdown(Shutdown::Write).unwrap();
        let mut asked = Vec::new();
        server.read_to_end(&mut asked).unwrap();
        server.write_all(&[0; CHUNK]).unwrap();
        browser.read_exact(&mut [0; 1024]).unwrap();
        drop(browser);
        server.set_write_timeout(Some(Duration::from_secs(10))).unwrap();
        let ended = loop {
            if let Err(err) = server.write_all(&[0; CHUNK]) {
                break err;
            }
        };
        assert!(!matches!(ended.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut), "{ended}");
        // This end forgets it just after telling the other.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !here.lock().is_empty() || !there.lock().is_empty() {
            assert!(std::time::Instant::now() < deadline, "{here:?} {there:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// A reader that takes nothing holds the sender at the window rather than filling memory.
    #[test]
    fn a_slow_reader_holds_the_sender_back() {
        static SENT: OnceLock<Mutex<usize>> = OnceLock::new();
        let sent = SENT.get_or_init(Mutex::default);
        let tunnels = Tunnels::default();
        let (mut fast, near) = pair();
        let send: Send = Arc::new(move |method: &str, params: Value| {
            if method == "tunnel_data" {
                *sent.lock().unwrap() += params["data"].as_str().unwrap().len() * 3 / 4;
            }
            true
        });
        tunnels.carry(1, near, send).unwrap().start();
        thread::spawn(move || {
            let _ = fast.write_all(&vec![0; WINDOW * 4]);
            thread::sleep(Duration::from_secs(5));
        });
        thread::sleep(Duration::from_millis(500));
        assert!(*sent.lock().unwrap() <= WINDOW + 64, "{}", sent.lock().unwrap());
        tunnels.close_all();
    }
}

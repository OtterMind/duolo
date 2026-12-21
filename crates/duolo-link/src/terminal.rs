//! A phone mirrors a task's terminal and types into it (docs/mobile.md, "Terminal on the phone"; samples in
//! mobile/contract/terminal.json). Modeled on Orca's mobile terminal stream: a snapshot to start from, then the live
//! output in frames the phone acknowledges, so a slow phone never makes the computer buffer without end; input in
//! numbered messages, so one sent again after a reconnect is typed once.
//!
//! - `terminal_open`: the computer starts watching the writer's terminal (beside the desktop's own view) and sends
//!   what it shows now, scrollback included, as the first frames (`reset`).
//! - `terminal_fit`: the phone wants the terminal at its own size, so programs lay themselves out for it and its text
//!   is readable (Orca's phone fit); 0 × 0 gives the desktop its size back. The desktop's terminal takes that size
//!   until the phone closes the stream or the user types on the desktop; typing on the phone takes it again.
//! - `terminal_output`: the output since, coalesced. At most [`WINDOW_BYTES`] go unacknowledged; past
//!   [`BUFFER_BYTES`] waiting, the waiting output is dropped and the phone gets a fresh snapshot instead (as Orca's
//!   paused-output drop).
//! - `terminal_input`: keys typed on the phone, in `seq` order; one at or below the last typed is not typed again.
//!   Frames carry the last `input` typed, so the phone knows what to send again.
//! - `terminal_end`: the stream is over (the agent exited or restarted, the setting was turned off, a write failed).
//!
//! All of these go `transient`: the server doesn't keep them for a phone that isn't there.
//!
//! Locks: the terminal's output arrives under the terminal's own locks, and calls into the host take them, so the
//! streams' lock is never held while calling the host.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use duolo_core::wire::{Packet, VERSION};
use duolo_core::TaskId;
use serde::{Deserialize, Serialize};

/// Output bytes in one frame (before base64): with the rest of the message well under [`crate::desk::MAX_PLAIN`].
pub const FRAME_BYTES: usize = 48 * 1024;
/// Output sent and not yet acknowledged by the phone, at most.
pub const WINDOW_BYTES: usize = 192 * 1024;
/// Output waiting to be sent, at most: past it the phone gets a fresh snapshot rather than all of it.
pub const BUFFER_BYTES: usize = 1024 * 1024;
/// Output arriving within this long goes in one frame.
pub const COALESCE: Duration = Duration::from_millis(16);
/// A stream the phone hasn't said anything about in this long is closed (it acknowledges, or says it is still
/// there, every [`crate::terminal::HEARTBEAT`] while it shows the terminal).
pub const QUIET: Duration = Duration::from_secs(45);
/// How often a phone showing a terminal says it is still there (the phone's side, for the contract).
pub const HEARTBEAT: Duration = Duration::from_secs(15);
/// How often streams look whether their terminal is still there and the same size.
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// Streams for one phone, and for all phones, at most.
pub const PER_PHONE: usize = 4;
pub const STREAMS: usize = 12;
/// The most one `terminal_input` types (a paste).
pub const MAX_INPUT: usize = 32 * 1024;
/// How far a `terminal_open`'s `at` may be from this computer's time (as the localhost tunnel's).
pub const WINDOW_MS: u64 = crate::localhost::WINDOW_MS;

/// Error codes (`error.<code>`).
pub mod code {
    /// Turned off in the computer's settings.
    pub const OFF: &str = "terminalOff";
    /// The process the phone watched is gone (it exited, or was restarted as another).
    pub const ENDED: &str = "terminalEnded";
    pub const BUSY: &str = "terminalBusy";
    /// An open too old or too new to be the phone's own (a replay).
    pub const STALE: &str = "terminalStale";
    pub const BAD: &str = "terminalBadRequest";
    /// The task is on another host (WSL), whose terminals aren't mirrored yet.
    pub const REMOTE: &str = "terminalRemoteHost";
}

/// From the phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PhoneTerminal {
    TerminalOpen {
        id: String,
        /// When the phone sent it (Unix ms), to refuse replays.
        at: u64,
        task: TaskId,
    },
    TerminalInput {
        id: String,
        seq: u64,
        data: String,
        /// Scrolling a program that scrolls itself (wheel reports, or arrows in a full-screen one), not typing: as
        /// the desktop's wheel, it doesn't take over the agent's input box.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        scroll: bool,
    },
    /// The phone has every frame up to `seq`; also its heartbeat. `resync`: it missed a frame (it reconnected) and
    /// wants a fresh snapshot.
    TerminalAck {
        id: String,
        seq: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        resync: bool,
    },
    TerminalClose {
        id: String,
    },
    /// Show the terminal at `cols` × `rows`, the phone's size; 0 × 0: at the desktop's.
    TerminalFit {
        id: String,
        cols: u16,
        rows: u16,
    },
}

/// The sizes a phone may ask for (a narrow phone with a large font, up to a tablet's).
pub const FIT_COLS: std::ops::RangeInclusive<u16> = 20..=400;
pub const FIT_ROWS: std::ops::RangeInclusive<u16> = 5..=200;

/// To the phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DesktopTerminal {
    TerminalOutput(Output),
    TerminalEnd {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// A frame of output. Numbered from 1 with no gaps; `reset`: start over from an empty terminal of `cols`×`rows`
/// (the first frame of a snapshot); `cols`/`rows` alone: the terminal changed size. `data` is base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    pub id: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cols: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u16>,
    #[serde(default)]
    pub data: String,
    /// The last `terminal_input` typed.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub input: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Decodes a terminal message from a phone; None for other messages and newer versions.
pub fn decode(plaintext: &[u8]) -> Option<PhoneTerminal> {
    let packet: Packet<PhoneTerminal> = serde_json::from_slice(plaintext).ok()?;
    (packet.v == VERSION).then_some(packet.message)
}

pub fn encode(message: DesktopTerminal) -> Vec<u8> {
    serde_json::to_vec(&Packet::new(message)).expect("messages serialize")
}

/// The terminal a stream watches, as the host knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watched {
    pub task: TaskId,
    pub agent: u32,
    pub watch: u64,
}

/// What a terminal shows now ([`duolo_pty::Mirror`] as the host gives it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub bytes: Vec<u8>,
    pub cols: u16,
    pub rows: u16,
}

/// Where the output of a watched terminal goes.
pub type Sink = Box<dyn FnMut(&[u8]) + Send>;

/// What streams need from the computer ([`crate::desk::Host`]'s terminal part).
pub trait Terminals: Send + Sync {
    fn terminal_enabled(&self) -> bool;
    /// Watch `task`'s writer's terminal: what it shows now, and `sink` gets every byte after. `Err` is an error code.
    fn watch(&self, task: TaskId, sink: Sink) -> Result<(Watched, Snapshot), String>;
    fn unwatch(&self, watched: Watched);
    /// The watched terminal's size (cols, rows); None once its process is gone.
    fn size(&self, watched: Watched) -> Option<(u16, u16)>;
    /// Types into the watched terminal (`scroll`: what scrolling sends, see [`PhoneTerminal::TerminalInput`]). `Err`
    /// is an error code.
    fn write(&self, watched: Watched, bytes: &[u8], scroll: bool) -> Result<(), String>;
    /// The watched terminal at the phone's size (cols, rows), or None: back at the desktop's (only if this watch had
    /// changed it). Unwatching gives it back too.
    fn fit(&self, watched: Watched, size: Option<(u16, u16)>);
    /// Whether the terminal is at this watch's size now ([`Terminals::fit`]): not once the desktop took its size back
    /// (the user typed there) or another watch gave it its own.
    fn fitted(&self, watched: Watched) -> bool;
}

/// Sends a message to a phone (transient).
pub type Sender = Arc<dyn Fn(&str, Vec<u8>) + Send + Sync>;

struct Stream {
    task: TaskId,
    /// None while opening.
    watched: Option<Watched>,
    /// Bumped when it starts watching again: output from an earlier watch is dropped.
    generation: u64,
    pending: Vec<u8>,
    /// The next frame starts over (`reset`) at this size.
    reset: Option<(u16, u16)>,
    /// Output was dropped: watch again for a fresh snapshot once the window allows.
    stale: bool,
    size: (u16, u16),
    /// The size the phone asked for (`terminal_fit`), applied whenever it watches.
    fit: Option<(u16, u16)>,
    /// The size changed: say so in the next frame.
    resized: bool,
    seq: u64,
    acked: u64,
    in_flight: VecDeque<(u64, usize)>,
    input: u64,
    input_told: u64,
    heard: Instant,
    checked: Instant,
}

impl Stream {
    fn in_flight_bytes(&self) -> usize {
        self.in_flight.iter().map(|(_, n)| n).sum()
    }
}

type Key = (String, String);

#[derive(Default)]
struct State {
    streams: HashMap<Key, Stream>,
    flusher: bool,
}

/// The phones' terminal streams.
pub struct Streams {
    state: Mutex<State>,
    wake: Condvar,
    host: Arc<dyn Terminals>,
    send: Sender,
    /// Messages from phones, handled in order on a thread of their own: opening one takes the engine's lock, which
    /// the connection to the server must not wait for.
    inbox: Mutex<Option<std::sync::mpsc::Sender<(String, PhoneTerminal, u64)>>>,
}

impl std::fmt::Debug for Streams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Streams").field("streams", &self.lock().streams.len()).finish_non_exhaustive()
    }
}

impl Streams {
    pub fn new(host: Arc<dyn Terminals>, send: Sender) -> Arc<Self> {
        Arc::new(Self { state: Mutex::default(), wake: Condvar::new(), host, send, inbox: Mutex::default() })
    }

    /// Hands a message from `phone` to the streams' own thread (see [`Streams::handle`]).
    pub fn post(self: &Arc<Self>, phone: &str, message: PhoneTerminal, now_ms: u64) {
        let mut inbox = self.inbox.lock().unwrap_or_else(|p| p.into_inner());
        if inbox.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<(String, PhoneTerminal, u64)>();
            let streams = Arc::downgrade(self);
            thread::Builder::new()
                .name("duolo-link-terminal-in".into())
                .spawn(move || {
                    for (phone, message, now_ms) in rx {
                        let Some(streams) = streams.upgrade() else { return };
                        streams.handle(&phone, message, now_ms);
                    }
                })
                .expect("cannot spawn terminal thread");
            *inbox = Some(tx);
        }
        if let Some(tx) = inbox.as_ref() {
            let _ = tx.send((phone.to_string(), message, now_ms));
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn end(&self, phone: &str, id: &str, error: Option<&str>) {
        let message = DesktopTerminal::TerminalEnd { id: id.into(), error: error.map(str::to_owned) };
        (self.send)(phone, encode(message));
    }

    /// Handles a terminal message from `phone`.
    pub fn handle(self: &Arc<Self>, phone: &str, message: PhoneTerminal, now_ms: u64) {
        match message {
            PhoneTerminal::TerminalOpen { id, at, task } => self.open(phone, id, at, task, now_ms),
            PhoneTerminal::TerminalInput { id, seq, data, scroll } => self.input(phone, &id, seq, &data, scroll),
            PhoneTerminal::TerminalAck { id, seq, resync } => {
                let mut state = self.lock();
                if let Some(stream) = state.streams.get_mut(&(phone.to_string(), id)) {
                    stream.heard = Instant::now();
                    if seq > stream.acked && seq <= stream.seq {
                        stream.acked = seq;
                        while stream.in_flight.front().is_some_and(|(s, _)| *s <= seq) {
                            stream.in_flight.pop_front();
                        }
                    }
                    if resync {
                        // The phone drops every frame after `seq` until a reset: none of them will be acknowledged.
                        stream.acked = stream.seq;
                        stream.in_flight.clear();
                        stream.stale = true;
                        stream.pending.clear();
                    }
                    self.wake.notify_one();
                }
            }
            PhoneTerminal::TerminalFit { id, cols, rows } => self.fit(phone, &id, cols, rows),
            PhoneTerminal::TerminalClose { id } => {
                let removed = self.lock().streams.remove(&(phone.to_string(), id));
                if let Some(watched) = removed.and_then(|s| s.watched) {
                    self.host.unwatch(watched);
                }
            }
        }
    }

    fn open(self: &Arc<Self>, phone: &str, id: String, at: u64, task: TaskId, now_ms: u64) {
        if !self.host.terminal_enabled() {
            return self.end(phone, &id, Some(code::OFF));
        }
        if at.saturating_add(WINDOW_MS) < now_ms || at > now_ms.saturating_add(WINDOW_MS) {
            return self.end(phone, &id, Some(code::STALE));
        }
        if id.is_empty() || id.len() > 100 {
            return self.end(phone, &id, Some(code::BAD));
        }
        let key = (phone.to_string(), id.clone());
        let generation = {
            let mut state = self.lock();
            if state.streams.contains_key(&key) {
                // The same open again (sent twice): the stream is already on its way.
                return;
            }
            let mine = state.streams.keys().filter(|(p, _)| p == phone).count();
            if mine >= PER_PHONE || state.streams.len() >= STREAMS {
                drop(state);
                return self.end(phone, &id, Some(code::BUSY));
            }
            let now = Instant::now();
            state.streams.insert(
                key.clone(),
                Stream {
                    task,
                    watched: None,
                    generation: 1,
                    pending: Vec::new(),
                    reset: None,
                    stale: false,
                    size: (0, 0),
                    fit: None,
                    resized: false,
                    seq: 0,
                    acked: 0,
                    in_flight: VecDeque::new(),
                    input: 0,
                    input_told: 0,
                    heard: now,
                    checked: now,
                },
            );
            1
        };
        match self.host.watch(task, self.sink(&key, generation)) {
            Ok((watched, snapshot)) => {
                self.started(&key, generation, watched, snapshot, true);
                self.ensure_flusher();
            }
            Err(error) => {
                self.lock().streams.remove(&key);
                self.end(phone, &id, Some(&error));
            }
        }
    }

    /// Output of watch `generation` goes to the stream's pending output; once it stops being the stream's (it
    /// watched again, or closed), it is dropped. Called under the terminal's locks: only touches the streams' lock.
    fn sink(self: &Arc<Self>, key: &Key, generation: u64) -> Sink {
        let streams: Weak<Self> = Arc::downgrade(self);
        let key = key.clone();
        Box::new(move |bytes: &[u8]| {
            let Some(streams) = streams.upgrade() else { return };
            let mut state = streams.lock();
            let Some(stream) = state.streams.get_mut(&key).filter(|s| s.generation == generation) else { return };
            if stream.stale {
                return;
            }
            if stream.pending.len() + bytes.len() > BUFFER_BYTES {
                stream.pending.clear();
                stream.stale = true;
            } else {
                stream.pending.extend_from_slice(bytes);
            }
            drop(state);
            streams.wake.notify_one();
        })
    }

    /// Watching started: the snapshot goes first, then what came since. At the phone's size if it asked for it and
    /// `refit` (watching again: only if the old watch still had it, so the desktop keeps a size it took back).
    fn started(&self, key: &Key, generation: u64, watched: Watched, snapshot: Snapshot, refit: bool) {
        let mut state = self.lock();
        match state.streams.get_mut(key).filter(|s| s.generation == generation) {
            Some(stream) => {
                // The size change follows the snapshot (the program then lays itself out again). Also told when the
                // terminal is at that size already, so the computer knows this watch has it.
                let fit = stream.fit.filter(|_| refit);
                stream.watched = Some(watched);
                let mut bytes = snapshot.bytes;
                bytes.append(&mut stream.pending);
                stream.pending = bytes;
                stream.size = (snapshot.cols, snapshot.rows);
                stream.reset = Some(stream.size);
                stream.resized = false;
                drop(state);
                if fit.is_some() {
                    self.host.fit(watched, fit);
                    self.check_soon(key);
                }
                self.wake.notify_one();
            }
            // Closed meanwhile.
            None => {
                drop(state);
                self.host.unwatch(watched);
            }
        }
    }

    /// The phone's size (`terminal_fit`); out of [`FIT_COLS`] × [`FIT_ROWS`] (or 0 × 0) is the desktop's.
    fn fit(&self, phone: &str, id: &str, cols: u16, rows: u16) {
        let fit = (FIT_COLS.contains(&cols) && FIT_ROWS.contains(&rows)).then_some((cols, rows));
        let watched = {
            let mut state = self.lock();
            let Some(stream) = state.streams.get_mut(&(phone.to_string(), id.to_string())) else { return };
            stream.heard = Instant::now();
            if stream.fit == fit {
                return;
            }
            stream.fit = fit;
            stream.watched
        };
        // Still opening: applied once it watches (`started`).
        if let Some(watched) = watched {
            self.host.fit(watched, fit);
            self.check_soon(&(phone.to_string(), id.to_string()));
        }
    }

    /// The size is looked at in the next round, not up to [`CHECK_EVERY`] later: the phone redraws at once.
    fn check_soon(&self, key: &Key) {
        if let Some(stream) = self.lock().streams.get_mut(key) {
            stream.checked = Instant::now().checked_sub(CHECK_EVERY).unwrap_or(stream.checked);
        }
        self.wake.notify_one();
    }

    fn input(&self, phone: &str, id: &str, seq: u64, data: &str, scroll: bool) {
        let key = (phone.to_string(), id.to_string());
        let (watched, refit) = {
            let mut state = self.lock();
            let Some(stream) = state.streams.get_mut(&key) else { return };
            stream.heard = Instant::now();
            if seq <= stream.input {
                // Typed already (sent again after a reconnect): say so again.
                stream.input_told = 0;
                self.wake.notify_one();
                return;
            }
            // Only the next one: an earlier one was lost (while watching again), so the phone sends both again.
            if seq != stream.input + 1 {
                return;
            }
            let Some(watched) = stream.watched else { return };
            (watched, stream.fit.filter(|_| !scroll))
        };
        // Typing on the phone takes the phone's size back from the desktop (where typing took it), asked of the
        // computer: the size the stream last saw may not have caught up yet.
        let refit = refit.filter(|_| !self.host.fitted(watched));
        if refit.is_some() {
            self.host.fit(watched, refit);
            self.check_soon(&key);
        }
        if data.len() > MAX_INPUT {
            return self.close(&key, Some(code::BAD));
        }
        if !self.host.terminal_enabled() {
            return self.close(&key, Some(code::OFF));
        }
        match self.host.write(watched, data.as_bytes(), scroll) {
            Ok(()) => {
                if let Some(stream) = self.lock().streams.get_mut(&key) {
                    stream.input = seq;
                }
                self.wake.notify_one();
            }
            Err(error) => self.close(&key, Some(&error)),
        }
    }

    fn close(&self, key: &Key, error: Option<&str>) {
        let removed = self.lock().streams.remove(key);
        if let Some(stream) = removed {
            if let Some(watched) = stream.watched {
                self.host.unwatch(watched);
            }
            self.end(&key.0, &key.1, error);
        }
    }

    /// A phone went offline, was removed, or the connection to the server dropped (`None`: every phone): its
    /// streams end without a word (it opens new ones when it is back).
    pub fn forget(&self, phone: Option<&str>) {
        let removed: Vec<Stream> = {
            let mut state = self.lock();
            let keys: Vec<Key> =
                state.streams.keys().filter(|(p, _)| phone.is_none_or(|phone| p == phone)).cloned().collect();
            keys.into_iter().filter_map(|k| state.streams.remove(&k)).collect()
        };
        for watched in removed.into_iter().filter_map(|s| s.watched) {
            self.host.unwatch(watched);
        }
    }

    /// Whether any phone watches `task`'s terminal (the desktop says so).
    pub fn watching(&self, task: TaskId) -> bool {
        self.lock().streams.values().any(|s| s.task == task)
    }

    pub fn count(&self) -> usize {
        self.lock().streams.len()
    }

    fn ensure_flusher(self: &Arc<Self>) {
        let mut state = self.lock();
        if state.flusher {
            return;
        }
        state.flusher = true;
        drop(state);
        let streams = Arc::downgrade(self);
        thread::Builder::new()
            .name("duolo-link-terminal".into())
            .spawn(move || flush_loop(streams))
            .expect("cannot spawn terminal thread");
    }

    /// One round: frames to send, streams to end, streams to watch again. Doesn't wait.
    fn round(self: &Arc<Self>) -> bool {
        let now = Instant::now();
        let mut frames: Vec<(String, Output)> = Vec::new();
        let mut ended: Vec<(Key, Option<Watched>, Option<&'static str>)> = Vec::new();
        let mut rewatch: Vec<(Key, TaskId, Option<Watched>, u64)> = Vec::new();
        let mut check: Vec<(Key, Watched)> = Vec::new();
        // Asked before taking the streams' lock (the host is never called under it). Turned off on the computer: the
        // streams end now, not at the phone's next key.
        let enabled = self.host.terminal_enabled();
        {
            let mut state = self.lock();
            let keys: Vec<Key> = state.streams.keys().cloned().collect();
            for key in keys {
                let stream = state.streams.get_mut(&key).expect("listed");
                if !enabled {
                    let stream = state.streams.remove(&key).expect("listed");
                    ended.push((key, stream.watched, Some(code::OFF)));
                    continue;
                }
                if now.duration_since(stream.heard) > QUIET {
                    let stream = state.streams.remove(&key).expect("listed");
                    ended.push((key, stream.watched, None));
                    continue;
                }
                let Some(watched) = stream.watched else { continue };
                if stream.stale && stream.in_flight.is_empty() {
                    stream.stale = false;
                    stream.generation += 1;
                    stream.pending.clear();
                    stream.watched = None;
                    rewatch.push((key, stream.task, Some(watched), stream.generation));
                    continue;
                }
                if now.duration_since(stream.checked) >= CHECK_EVERY {
                    stream.checked = now;
                    check.push((key.clone(), watched));
                }
                frames.extend(take_frames(stream).into_iter().map(|f| (key.0.clone(), with_id(f, &key.1))));
            }
        }
        for (phone, frame) in frames {
            (self.send)(&phone, encode(DesktopTerminal::TerminalOutput(frame)));
        }
        for ((phone, id), watched, error) in ended {
            if let Some(watched) = watched {
                self.host.unwatch(watched);
            }
            // Also one the phone stopped talking about: if it is still there, it knows to open another.
            self.end(&phone, &id, error);
        }
        for (key, watched) in check {
            match self.host.size(watched) {
                None => self.close(&key, Some(code::ENDED)),
                Some(size) => {
                    if let Some(stream) = self.lock().streams.get_mut(&key) {
                        if stream.size != size && stream.reset.is_none() {
                            stream.size = size;
                            stream.resized = true;
                            self.wake.notify_one();
                        }
                    }
                }
            }
        }
        for (key, task, old, generation) in rewatch {
            // The new watch takes the phone's size over before the old one goes, which would give the desktop its
            // size back: the terminal isn't resized twice, and a size the desktop took back stays the desktop's.
            let held = old.is_some_and(|old| self.host.fitted(old));
            let watching = self.host.watch(task, self.sink(&key, generation));
            match watching {
                Ok((watched, snapshot)) => self.started(&key, generation, watched, snapshot, held),
                Err(error) => self.close(&key, Some(&error)),
            }
            if let Some(old) = old {
                self.host.unwatch(old);
            }
        }
        !self.lock().streams.is_empty()
    }
}

/// The frames a stream can send now: its pending output while the window has room, a size change, or the last
/// input typed when nothing else would carry it.
fn take_frames(stream: &mut Stream) -> Vec<Output> {
    let mut frames = Vec::new();
    loop {
        let room = WINDOW_BYTES.saturating_sub(stream.in_flight_bytes());
        let say_input = stream.input != stream.input_told;
        if (stream.pending.is_empty() && stream.reset.is_none() && !stream.resized && !say_input)
            || (room == 0 && !stream.pending.is_empty())
        {
            break;
        }
        let n = stream.pending.len().min(FRAME_BYTES).min(room.max(1));
        let chunk: Vec<u8> = stream.pending.drain(..n.min(stream.pending.len())).collect();
        let reset = stream.reset.take();
        let size = reset.or(stream.resized.then_some(stream.size));
        stream.resized = false;
        stream.seq += 1;
        stream.in_flight.push_back((stream.seq, chunk.len()));
        stream.input_told = stream.input;
        frames.push(Output {
            id: String::new(),
            seq: stream.seq,
            reset: reset.is_some(),
            cols: size.map(|s| s.0),
            rows: size.map(|s| s.1),
            data: base64::engine::general_purpose::STANDARD.encode(&chunk),
            input: stream.input,
        });
    }
    frames
}

fn flush_loop(streams: Weak<Streams>) {
    loop {
        let Some(this) = streams.upgrade() else { return };
        {
            let state = this.lock();
            if !state.flusher {
                return;
            }
            let busy = state.streams.values().any(|s| {
                (!s.pending.is_empty() && s.in_flight_bytes() < WINDOW_BYTES)
                    || s.reset.is_some()
                    || s.resized
                    || s.input != s.input_told
                    || (s.stale && s.in_flight.is_empty())
            });
            if !busy {
                let _ = this.wake.wait_timeout(state, CHECK_EVERY).unwrap_or_else(|p| p.into_inner());
            }
        }
        // Let the rest of a burst of output arrive.
        thread::sleep(COALESCE);
        if !this.round() {
            let mut state = this.lock();
            if state.streams.is_empty() {
                state.flusher = false;
                return;
            }
        }
    }
}

/// Fills in the stream id of frames (they are built without it, see [`take_frames`]).
fn with_id(mut frame: Output, id: &str) -> Output {
    frame.id = id.to_string();
    frame
}

#[cfg(test)]
mod tests;

//! The holder's side (see the module above).

use std::collections::BTreeMap;
use std::io;
use std::net::Shutdown;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use duolo_core::log::Log;
use duolo_core::proctree::ProcessTree;
use duolo_core::UserError;
use portable_pty::{Child, CommandBuilder, MasterPty};
use serde::Serialize;
use serde_json::Value;

use super::place::{UnixListener, UnixStream};
use super::wire::{self, Ask, Ended, Launch, Listed, Opened, Refusal, Resize, Status, Took};
use crate::session::{new_parser, open_pty, process_or_reset, process_tree, Mirror, Size, Terminal};
use crate::session::{without_cursor_query, CURSOR_REPLY, GRACE, STOP_TIMEOUT, WRITE_CHUNK};
use crate::status::{Message, Reported, Scanner, QUERY_REPLY};

/// Without a terminal running or anyone connected, a holder ends after this long.
const LINGER: Duration = Duration::from_secs(60);
/// How long it stays for programs that ended while no app was there to be told.
const UNTOLD: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How long an app that doesn't read may keep a program from being ended.
const SLOW_APP: Duration = Duration::from_secs(1);
/// How much of what a program printed is kept as it is; what came before is kept as the screen it made.
const PAST_BYTES: usize = if cfg!(test) { 64 << 10 } else { 4 << 20 };
/// Lines above that screen.
const PAST_LINES: usize = 2_000;
/// An app that asked for a terminal to be started and doesn't say it has it: it gave up, or is gone.
const TAKEN_WITHIN: Duration = Duration::from_secs(10);
/// What was printed last may still be on its way when the program has exited.
const LAST_WORDS: Duration = Duration::from_millis(300);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

fn ms_since(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The holder's log of starts, `hold-starts.log`: when each terminal was asked for and what starting it took, to tell afterwards which
/// step an app waited for. Not `hold.log`, where its stderr goes: a log is moved aside once it is big, and what a holder
/// says at its end would go along. Written on a thread of its own: a disk that hangs is one reason a start may take long.
struct Notes(Option<Sender<String>>);

impl Notes {
    fn new(log: Option<Log>) -> Self {
        let Some(log) = log else { return Self(None) };
        let (sender, lines) = mpsc::channel::<String>();
        let id = std::process::id();
        thread::spawn(move || lines.iter().for_each(|line| log.write(&format!("holder {id}: {line}"))));
        Self(Some(sender))
    }

    fn write(&self, line: String) {
        if let Some(sender) = &self.0 {
            let _ = sender.send(line);
        }
    }
}

/// What a program printed so far, for an app to show the terminal again.
struct Past {
    /// All but `tail`, once that was too much to keep.
    screen: Option<Terminal>,
    tail: Vec<u8>,
    size: Size,
}

impl Past {
    fn push(&mut self, bytes: &[u8]) {
        if self.tail.len() + bytes.len() > PAST_BYTES {
            self.fold();
        }
        self.tail.extend_from_slice(bytes);
    }

    /// What isn't whole yet at the end stays in `tail`: printed after the screen, half a sequence would be text.
    fn fold(&mut self) {
        let size = self.size;
        let whole = match whole_until(&self.tail) {
            // A string that never ends (or an image): not kept for long.
            whole if self.tail.len() - whole > PAST_BYTES / 2 => self.tail.len(),
            whole => whole,
        };
        let rest = self.tail.split_off(whole);
        let screen = self.screen.get_or_insert_with(|| new_parser(size, PAST_LINES));
        process_or_reset(screen, &self.tail, PAST_LINES);
        self.tail = rest;
    }

    fn resize(&mut self, size: Size) {
        if self.screen.is_some() {
            self.fold();
        }
        if let Some(screen) = &mut self.screen {
            let (rows, cols) = size.dims();
            screen.screen_mut().set_size(rows, cols);
        }
        self.size = size;
    }

    /// Printed again in an empty terminal of the same size, this shows what the program's shows.
    fn replay(&mut self) -> Vec<u8> {
        let mut bytes = Vec::new();
        if let Some(screen) = &mut self.screen {
            let title = screen.callbacks().text();
            if !title.is_empty() {
                bytes.extend_from_slice(format!("\x1b]2;{title}\x1b\\").as_bytes());
            }
            bytes.extend(Mirror::latest(screen).bytes);
        }
        bytes.extend_from_slice(&self.tail);
        bytes
    }
}

/// How much of `bytes`, which start between two characters, are whole characters and escape sequences.
fn whole_until(bytes: &[u8]) -> usize {
    enum At {
        Text,
        Escape,
        /// After `ESC [`.
        Control,
        /// An operating system command, which a bell ends too.
        Command,
        /// Another string, ended by `ESC \` only.
        Str,
    }
    let (mut at, mut whole) = (At::Text, 0);
    for (i, &byte) in bytes.iter().enumerate() {
        at = match (at, byte) {
            // Starts another, whatever it was in; in a string it is most likely its end.
            (At::Command | At::Str, 0x1b) if bytes.get(i + 1).is_none_or(|next| *next == b'\\') => {
                if i + 2 > bytes.len() {
                    return whole;
                }
                At::Escape
            }
            (_, 0x1b) => {
                whole = i;
                At::Escape
            }
            // These two break off any sequence.
            (_, 0x18 | 0x1a) => At::Text,
            (At::Escape, b'[') => At::Control,
            (At::Escape, b']') => At::Command,
            (At::Escape, b'P' | b'X' | b'^' | b'_') => At::Str,
            (At::Escape, 0x30..=0x7e) | (At::Control, 0x40..=0x7e) | (At::Command, 0x07) => At::Text,
            (at, _) => at,
        };
        if matches!(at, At::Text) {
            whole = i + 1;
        }
    }
    // A character cut off at the end: at most three bytes of it are there.
    let end = &bytes[..whole];
    let lead = end.iter().rposition(|byte| byte & 0xc0 != 0x80).filter(|lead| whole - lead < 4);
    match lead.map(|lead| (lead, std::str::from_utf8(&end[lead..]))) {
        Some((lead, Err(err))) if err.error_len().is_none() => lead,
        _ => whole,
    }
}

/// One app's connection to a terminal.
struct Client {
    connection: u64,
    stream: UnixStream,
}

/// Locked while the app is written to, which waits for an app that doesn't read. What others must be able to look at
/// meanwhile is in [`Standing`].
struct State {
    past: Past,
    client: Option<Client>,
    reported: Option<Reported>,
    working_reports: u64,
    note: Value,
}

/// How a terminal stands. Never locked for longer than a look.
struct Standing {
    /// The connection in [`State`], to end it from outside.
    connected: Option<Client>,
    away_since: Option<u64>,
    exit: Option<(u32, bool)>,
    /// An app was told of `exit`.
    exit_told: bool,
}

impl State {
    /// To the app connected, if any. One that no longer reads is let go.
    fn tell(&mut self, kind: u8, body: &[u8]) -> bool {
        let Some(client) = &mut self.client else { return false };
        let sent = wire::send(&mut client.stream, kind, body).is_ok();
        if !sent {
            self.client = None;
        }
        sent
    }
}

/// What goes to a program, and which connection sent it (none: the holder's own answers).
type Input = (Option<u64>, Vec<u8>);

/// A program and its terminal.
struct Held {
    id: u64,
    label: Value,
    pid: Option<u32>,
    started: Instant,
    took: Took,
    tree: ProcessTree,
    /// None once let go ([`Held::close`]).
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    input: Sender<Input>,
    stopping: AtomicBool,
    state: Mutex<State>,
    /// Locked after `state` when both are.
    standing: Mutex<Standing>,
    /// `exit` in `standing` was set.
    exited: Condvar,
}

impl Held {
    /// `wanted` is asked once more before the program runs.
    fn start(id: u64, launch: Launch, wanted: impl Fn() -> bool) -> Result<Arc<Self>, Refusal> {
        let failed = |err: anyhow::Error| Refusal {
            not_found: matches!(err.downcast_ref(), Some(UserError::CommandNotFound { .. })),
            message: format!("{err:#}"),
        };
        let size = Size::new(launch.rows, launch.cols);
        let opening = Instant::now();
        let pair = open_pty(size.to_pty()).map_err(failed)?;
        let console = ms_since(opening);
        let program = launch.argv.first().cloned().unwrap_or_default();
        let mut cmd = CommandBuilder::from_argv(launch.argv.into_iter().map(Into::into).collect());
        cmd.cwd(&launch.cwd);
        cmd.env_clear();
        for (name, value) in &launch.env {
            cmd.env(name, value);
        }
        // The task's folder may be gone by now.
        if !wanted() {
            return Err(Refusal { not_found: false, message: "no longer wanted".into() });
        }
        let spawning = Instant::now();
        let child = pair.slave.spawn_command(cmd).map_err(|_| failed(UserError::CommandNotFound { program }.into()))?;
        let took = Took { console, program: ms_since(spawning) };
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().map_err(failed)?;
        let writer = pair.master.take_writer().map_err(failed)?;
        let (input, inputs) = mpsc::channel();
        let held = Arc::new(Self {
            id,
            label: launch.label,
            pid: child.process_id(),
            started: Instant::now(),
            took,
            tree: process_tree(child.as_ref()),
            master: Mutex::new(Some(pair.master)),
            input,
            stopping: AtomicBool::new(false),
            state: Mutex::new(State {
                past: Past { screen: None, tail: Vec::new(), size },
                client: None,
                reported: None,
                working_reports: 0,
                note: Value::Null,
            }),
            standing: Mutex::new(Standing { connected: None, away_since: Some(now()), exit: None, exit_told: false }),
            exited: Condvar::new(),
        });
        let (ended, output_ended) = mpsc::channel::<()>();
        let reading = held.clone();
        thread::spawn(move || {
            reading.read(reader);
            drop(ended);
        });
        // Not kept alive by its own writer: that ends with the last sender, which is in it.
        let writing = Arc::downgrade(&held);
        thread::spawn(move || write(writer, &inputs, &writing));
        let waiting = held.clone();
        thread::spawn(move || waiting.wait(child, &output_ended));
        Ok(held)
    }

    /// Reads what the program prints until its terminal closes.
    fn read(&self, mut reader: Box<dyn io::Read + Send>) {
        let mut buf = [0; 16 * 1024];
        let mut status = Scanner::default();
        // Windows' pseudo console waits for it, as in `crate::session`'s reader.
        let mut asks_cursor = cfg!(windows);
        loop {
            let bytes = match reader.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => &buf[..n],
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            };
            let answered = if asks_cursor { without_cursor_query(bytes) } else { None };
            if answered.is_some() {
                asks_cursor = false;
                let _ = self.input.send((None, CURSOR_REPLY.to_vec()));
            }
            let bytes = answered.as_deref().unwrap_or(bytes);
            let messages = status.scan(bytes);
            let mut state = lock(&self.state);
            for message in messages {
                match message {
                    // Always answered here: the app may not be there.
                    Message::Query => {
                        let _ = self.input.send((None, QUERY_REPLY.to_vec()));
                    }
                    Message::Report(reported) => {
                        state.working_reports += u64::from(reported == Some(Reported::Working));
                        state.reported = reported;
                    }
                }
            }
            state.past.push(bytes);
            state.tell(wire::OUTPUT, bytes);
        }
    }

    fn wait(&self, mut child: Box<dyn Child + Send + Sync>, output_ended: &mpsc::Receiver<()>) {
        let (code, success) = child.wait().map_or((1, false), |status| (status.exit_code(), status.success()));
        // Something it left running may keep the terminal open.
        let _ = output_ended.recv_timeout(LAST_WORDS);
        lock(&self.standing).exit = Some((code, success));
        self.exited.notify_all();
        self.say_exit(&mut lock(&self.state));
    }

    fn say_exit(&self, state: &mut State) {
        let Some((code, success)) = lock(&self.standing).exit else { return };
        if let Ok(body) = serde_json::to_vec(&Ended { code, success }) {
            if state.tell(wire::EXIT, &body) {
                lock(&self.standing).exit_told = true;
            }
        }
    }

    fn has_exited(&self, within: Duration) -> bool {
        let running = |standing: &mut Standing| standing.exit.is_none();
        let (standing, _) =
            self.exited.wait_timeout_while(lock(&self.standing), within, running).unwrap_or_else(|p| p.into_inner());
        standing.exit.is_some()
    }

    /// Ends the program and all it started, as [`crate::Session::stop`] does.
    fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| self.let_go_of_a_slow_app(&done));
            self.end();
            done.store(true, Ordering::Relaxed);
        });
    }

    /// Until `done`: what the program prints must be read for it to end (on Windows its terminal doesn't close before),
    /// and nothing is while an app that doesn't read is written to.
    fn let_go_of_a_slow_app(&self, done: &AtomicBool) {
        let mut stuck_since = Instant::now();
        while !done.load(Ordering::Relaxed) {
            if self.state.try_lock().is_ok() {
                stuck_since = Instant::now();
            } else if stuck_since.elapsed() >= SLOW_APP {
                if let Some(client) = &lock(&self.standing).connected {
                    let _ = client.stream.shutdown(Shutdown::Both);
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn end(&self) {
        let members = self.tree.members();
        if !self.has_exited(Duration::ZERO) {
            // On Windows this is the hang-up.
            #[cfg(windows)]
            self.close();
            self.tree.hang_up();
            self.has_exited(GRACE);
        }
        self.tree.kill(Some(members), STOP_TIMEOUT);
        self.has_exited(STOP_TIMEOUT);
        self.close();
    }

    /// Lets go of the terminal. A pseudo console on Windows goes on, and reading from it waits, until this.
    fn close(&self) {
        let master = lock(&self.master).take();
        // Waits for what is still printed to be read, which must not wait for this.
        drop(master);
    }

    fn listed(&self) -> Listed {
        let standing = lock(&self.standing);
        Listed {
            id: self.id,
            label: self.label.clone(),
            running: standing.exit.is_none(),
            attached: standing.connected.is_some(),
            away_since: standing.away_since,
        }
    }

    /// Answers the app and shows it the terminal; what the program prints goes to it from here on.
    fn connect(&self, connection: u64, stream: &UnixStream) -> io::Result<()> {
        let mut state = lock(&self.state);
        // First, as it may not read what it is sent below.
        {
            let mut standing = lock(&self.standing);
            standing.connected = Some(Client { connection, stream: stream.try_clone()? });
            standing.away_since = None;
        }
        let size = state.past.size;
        let opened = Opened {
            id: self.id,
            pid: self.pid,
            rows: size.rows,
            cols: size.cols,
            age: u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
            reported: state.reported,
            working_reports: state.working_reports,
            note: state.note.clone(),
            took: Some(self.took),
        };
        let mut to = stream.try_clone()?;
        answer(&mut to, Ok(opened))?;
        wire::send(&mut to, wire::PAST, &state.past.replay())?;
        state.client = Some(Client { connection, stream: to });
        self.say_exit(&mut state);
        Ok(())
    }

    fn disconnect(&self, connection: u64) {
        {
            let mut standing = lock(&self.standing);
            if standing.connected.take_if(|c| c.connection == connection).is_some() {
                standing.away_since = Some(now());
            }
        }
        lock(&self.state).client.take_if(|c| c.connection == connection);
    }

    fn resize(&self, to: Resize) {
        let size = Size::new(to.rows, to.cols);
        if let Some(master) = &*lock(&self.master) {
            let _ = master.resize(size.to_pty());
        }
        lock(&self.state).past.resize(size);
    }
}

/// Writes to a program, telling the app how far that got. Gives up the rest once it is being stopped (see
/// [`crate::session`]'s writer).
fn write(mut writer: Box<dyn io::Write + Send>, inputs: &mpsc::Receiver<Input>, held: &std::sync::Weak<Held>) {
    for (connection, bytes) in inputs {
        for chunk in bytes.chunks(WRITE_CHUNK) {
            let Some(held) = held.upgrade() else { return };
            if held.stopping.load(Ordering::Relaxed) || writer.write_all(chunk).is_err() {
                return;
            }
            let mut state = lock(&held.state);
            if connection.is_some() && state.client.as_ref().map(|c| c.connection) == connection {
                state.tell(wire::WRITTEN, &(chunk.len() as u32).to_be_bytes());
            }
        }
        if writer.flush().is_err() {
            return;
        }
    }
}

struct Server {
    build: String,
    held: Mutex<BTreeMap<u64, Arc<Held>>>,
    next: AtomicU64,
    connections: AtomicUsize,
    notes: Notes,
}

/// Whether the app at the other end still waits for its answer, before which it sends nothing.
fn is_there(mut stream: &UnixStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return true;
    }
    let gone = match io::Read::read(&mut stream, &mut [0]) {
        Ok(read) => read == 0,
        Err(err) => !matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted),
    };
    !gone && stream.set_nonblocking(false).is_ok()
}

fn answer(to: &mut UnixStream, result: Result<impl Serialize, Refusal>) -> io::Result<()> {
    wire::send(to, wire::ANSWER, &serde_json::to_vec(&result)?)
}

/// Holds terminals for the apps connecting to `socket`, until nobody needs it any more. What it does is noted in `log`.
pub fn run(socket: &Path, build: &str, log: Option<Log>) -> io::Result<()> {
    serve(socket, build, log, LINGER, UNTOLD)
}

fn serve(socket: &Path, build: &str, log: Option<Log>, linger: Duration, untold: Duration) -> io::Result<()> {
    let listener = UnixListener::bind(socket)?;
    // On Windows nobody else gets into its folder.
    #[cfg(unix)]
    std::fs::set_permissions(socket, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    let server = Arc::new(Server {
        build: build.to_string(),
        held: Mutex::default(),
        next: AtomicU64::new(1),
        connections: AtomicUsize::new(0),
        notes: Notes::new(log),
    });
    server.notes.write(format!("listens, build {build}"));
    let accepting = server.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                // Out of file descriptors, perhaps: not a loop that takes a whole processor.
                thread::sleep(Duration::from_millis(200));
                continue;
            };
            let server = accepting.clone();
            server.connections.fetch_add(1, Ordering::SeqCst);
            thread::spawn(move || {
                server.talk(stream);
                server.connections.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    let mut unused_since = Instant::now();
    loop {
        thread::sleep((linger / 4).min(Duration::from_secs(5)));
        let running = lock(&server.held).values().any(|held| !held.has_exited(Duration::ZERO));
        // What is left in `held` then ended unseen.
        let stay = if lock(&server.held).is_empty() { linger } else { untold };
        if running || server.connections.load(Ordering::SeqCst) > 0 {
            unused_since = Instant::now();
        } else if unused_since.elapsed() >= stay {
            // An app that comes now finds no socket, and starts another.
            let _ = std::fs::remove_file(socket);
            return Ok(());
        }
    }
}

impl Server {
    fn talk(&self, mut stream: UnixStream) {
        let ask = match wire::receive(&mut stream) {
            Ok((wire::ASK, body)) => serde_json::from_slice::<Ask>(&body),
            _ => return,
        };
        // Fails only when the app is gone.
        let _ = match ask {
            Ok(Ask::Status) => {
                let held: Vec<_> = lock(&self.held).values().cloned().collect();
                let terminals = held.iter().map(|h| h.listed()).collect();
                answer(&mut stream, Ok(Status { build: self.build.clone(), terminals }))
            }
            Ok(Ask::Use) => answer(&mut stream, Ok(())).map(|()| while wire::receive(&mut stream).is_ok() {}),
            Ok(Ask::Start(launch)) => {
                let id = self.next.fetch_add(1, Ordering::Relaxed);
                let asked = Instant::now();
                // Before it starts: should that never end, this line is all there is.
                self.notes.write(format!("terminal {id}: asked for"));
                match Held::start(id, launch, || is_there(&stream)) {
                    Ok(held) => {
                        lock(&self.held).insert(id, held.clone());
                        self.carry(&held, stream, Some(asked));
                        Ok(())
                    }
                    Err(refused) => {
                        self.notes.write(format!("terminal {id}: not started after {} ms", ms_since(asked)));
                        answer(&mut stream, Err::<(), _>(refused))
                    }
                }
            }
            Ok(Ask::Attach { id, take }) => {
                let refuse = |stream: &mut UnixStream, message: &str| {
                    answer(stream, Err::<(), _>(Refusal { not_found: false, message: message.into() }))
                };
                // Not in the `match`, which would keep it locked for as long as the terminal is carried.
                let held = lock(&self.held).get(&id).cloned();
                match held {
                    None => refuse(&mut stream, "no such terminal"),
                    Some(held) => {
                        let before = lock(&held.standing).connected.as_ref().and_then(|c| c.stream.try_clone().ok());
                        match before {
                            Some(_) if !take => refuse(&mut stream, "in use"),
                            before => {
                                // First: whoever writes to it holds the lock until this.
                                before.map(|other| other.shutdown(Shutdown::Both));
                                self.carry(&held, stream, None);
                                Ok(())
                            }
                        }
                    }
                }
            }
            Ok(Ask::End { ids }) => {
                let ending: Vec<_> = {
                    let mut held = lock(&self.held);
                    ids.iter().filter_map(|id| held.remove(id)).collect()
                };
                thread::scope(|scope| {
                    for held in &ending {
                        scope.spawn(|| held.stop());
                    }
                });
                answer(&mut stream, Ok(()))
            }
            Err(err) => answer(&mut stream, Err::<(), _>(Refusal { not_found: false, message: err.to_string() })),
        };
    }

    /// Passes on what the app sends for a terminal until it goes. `asked`: when it was asked for, if it was started for
    /// this connection; it then goes with it unless the app says it has it.
    fn carry(&self, held: &Arc<Held>, mut stream: UnixStream, asked: Option<Instant>) {
        static CONNECTIONS: AtomicU64 = AtomicU64::new(1);
        let connection = CONNECTIONS.fetch_add(1, Ordering::Relaxed);
        let mut taken = asked.is_none();
        let connected = held.connect(connection, &stream).is_ok();
        if let Some(asked) = asked {
            let Took { console, program } = held.took;
            let all = ms_since(asked);
            self.notes
                .write(format!("terminal {}: started in {all} ms (console {console}, program {program})", held.id));
        }
        if connected {
            if asked.is_some() {
                let _ = stream.set_read_timeout(Some(TAKEN_WITHIN));
            }
            while let Ok((kind, body)) = wire::receive(&mut stream) {
                match kind {
                    wire::TAKEN => {
                        taken = true;
                        let _ = stream.set_read_timeout(None);
                    }
                    wire::INPUT => {
                        let _ = held.input.send((Some(connection), body));
                    }
                    wire::RESIZE => {
                        if let Ok(size) = serde_json::from_slice(&body) {
                            held.resize(size);
                        }
                    }
                    wire::NOTE => lock(&held.state).note = serde_json::from_slice(&body).unwrap_or_default(),
                    wire::STOP => {
                        held.stop();
                        lock(&self.held).remove(&held.id);
                        break;
                    }
                    _ => {}
                }
            }
        }
        held.disconnect(connection);
        if !taken {
            self.notes.write(format!("terminal {}: ended, as the app that asked for it was gone", held.id));
            held.stop();
        }
        // The app that was told how it ended has seen the last of it.
        if !taken || lock(&held.standing).exit_told {
            lock(&self.held).remove(&held.id);
            held.close();
        }
    }
}

/// Whether `launch` was started for the app at the other end of `stream`. It is ended again once it `ran`.
#[cfg(test)]
pub(super) fn start_for_test(launch: Launch, stream: &UnixStream, ran: impl FnOnce()) -> bool {
    let started = Held::start(1, launch, || is_there(stream));
    started.map(|held| (ran(), held.stop())).is_ok()
}

#[cfg(test)]
pub(super) fn serve_for_test(root: &Path, build: &str) {
    let socket = super::new_socket(root).unwrap();
    let (bound, build) = (socket.clone(), build.to_string());
    let log = Log::new(root, "hold-starts.log");
    thread::spawn(move || serve(&bound, &build, Some(log), Duration::from_millis(400), Duration::from_secs(3)));
    while UnixStream::connect(&socket).is_err() {
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_cut_between_characters_and_sequences_only() {
        for (bytes, whole) in [
            ("plain", 5),
            ("a\x1b", 1),
            ("a\x1b[38;5;", 1),
            ("a\x1b[38;5;196m", 12),
            ("a\x1b(", 1),
            ("a\x1b(B", 4),
            ("a\x1b]0;title", 1),
            ("a\x1b]0;title\x07b", 12),
            ("a\x1b]0;title\x1b", 1),
            ("a\x1b]0;title\x1b\\", 12),
            ("a\x1bPq\x07", 1),
            ("a\x1b]0;title\x1b[1", 10),
            ("a\x1b[3\x18b", 6),
        ] {
            assert_eq!(whole_until(bytes.as_bytes()), whole, "{bytes:?}");
        }
        let text = "né世🙂".as_bytes();
        let cuts: Vec<usize> = (0..=text.len()).map(|len| whole_until(&text[..len])).collect();
        assert_eq!(cuts, [0, 1, 1, 3, 3, 3, 6, 6, 6, 6, 10]);
        assert_eq!(whole_until(b"a\xff\xfe"), 3, "not a character at all");
    }

    #[test]
    fn what_is_folded_away_in_the_middle_of_a_sequence_shows_as_printed() {
        let size = Size::new(5, 20);
        let mut past = Past { screen: None, tail: Vec::new(), size };
        past.push(b"one \x1b[38;5;");
        past.fold();
        past.push(b"196mtwo \xe4\xb8");
        past.fold();
        past.push(b"\x96");
        let mut shown = new_parser(size, 0);
        shown.process(&past.replay());
        assert_eq!(shown.screen().contents(), "one two 世");
        assert_eq!(shown.screen().cell(0, 4).unwrap().fgcolor(), vt100::Color::Idx(196));
        // One that never ends.
        past.push(b"\x1b]0;");
        (0..3).for_each(|_| past.push(&vec![b'x'; PAST_BYTES - 100]));
        assert!(past.tail.len() <= PAST_BYTES);
    }
}

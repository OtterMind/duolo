//! The app's side (see the module above).

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::place::{self, UnixStream};
use super::wire::{self, Ask, Launch, Listed, Opened, Refusal, Status};
use super::HOLD_ARG;

/// How long a holder has to answer: it only looks at what it has in memory, or starts a program.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// The same while the app starts, with the window waiting.
const LIST_TIMEOUT: Duration = Duration::from_secs(2);
/// Ending agents: each has a moment to save its session.
const END_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a new holder has until it listens.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How many times one is started that ends before it listens, each with a socket of another name: now and then the system
/// refuses one (seen on Windows: "address in use", for a name just made up).
const STARTS: usize = 3;
/// The pause before the next.
const START_AGAIN: Duration = Duration::from_millis(200);
/// How long a terminal waits for a holder that is still being opened ([`Holder::expected`]): that has
/// [`START_TIMEOUT`], and on Windows its program is copied first.
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);

/// The holder this version of Duolo has new terminals held by.
#[derive(Debug)]
pub struct Holder {
    socket: Arc<Socket>,
    /// Keeps it there while this app runs. None while it is only expected.
    in_use: Option<UnixStream>,
    gone: Arc<AtomicBool>,
}

/// Where a holder listens, once that is known.
#[derive(Debug, Default)]
struct Socket {
    /// None while the holder is being opened, `Some(None)` when there won't be one.
    path: Mutex<Option<Option<PathBuf>>>,
    settled: Condvar,
}

impl Socket {
    fn at(path: PathBuf) -> Arc<Self> {
        Arc::new(Self { path: Mutex::new(Some(Some(path))), settled: Condvar::new() })
    }

    fn path(&self) -> MutexGuard<'_, Option<Option<PathBuf>>> {
        self.path.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// What is known already stays.
    fn settle(&self, path: Option<PathBuf>) {
        self.path().get_or_insert(path);
        self.settled.notify_all();
    }

    /// Waits until it is known, [`OPEN_TIMEOUT`] at most: not under a lock.
    fn wait(&self) -> Option<PathBuf> {
        let opening = |path: &mut Option<Option<PathBuf>>| path.is_none();
        let waited = self.settled.wait_timeout_while(self.path(), OPEN_TIMEOUT, opening);
        waited.unwrap_or_else(|p| p.into_inner()).0.clone().flatten()
    }
}

/// A terminal a holder has, of this or an earlier run of Duolo.
#[derive(Debug, Clone)]
pub struct Kept {
    socket: PathBuf,
    terminal: Listed,
}

/// The holders there are, each with what it has, and whether there is one that doesn't answer: a computer busy with
/// something else, most likely. Sockets nobody listens on any more are removed.
fn holders(root: &Path) -> (Vec<(PathBuf, Status)>, bool) {
    let Ok((dir, prefix)) = place::sockets(root) else { return (Vec::new(), false) };
    let mut found = Vec::new();
    let mut silent = false;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if !entry.file_name().to_str().is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".sock")) {
            continue;
        }
        let socket = entry.path();
        match UnixStream::connect(&socket) {
            Ok(mut stream) => match ask(&mut stream, &Ask::Status, LIST_TIMEOUT) {
                Ok(status) => found.push((socket, status)),
                Err(err) => {
                    silent |= err.is::<io::Error>();
                    eprintln!("holder {}: {err:#}", socket.display());
                    duolo_core::errors::failed("holder.ask", &err);
                }
            },
            Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => {
                let _ = std::fs::remove_file(&socket);
            }
            // It ended since the folder was read.
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                silent = true;
                eprintln!("holder {}: {err}", socket.display());
                duolo_core::errors::failed_std("holder.ask", &err);
            }
        }
    }
    (found, silent)
}

fn ask<T: DeserializeOwned>(stream: &mut UnixStream, ask: &Ask, timeout: Duration) -> Result<T> {
    use io::Write;
    stream.set_write_timeout(Some(timeout))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.write_all(&wire::json_frame(wire::ASK, ask)?)?;
    let (kind, body) = wire::receive(stream)?;
    anyhow::ensure!(kind == wire::ANSWER, "unexpected answer");
    let answer: Result<T, Refusal> = serde_json::from_slice(&body)?;
    // Fails on a connection that ended with its answer, as after `Ask::Status`; the next use of it tells.
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(None);
    answer.map_err(|refused| anyhow::Error::new(Refused(refused)))
}

#[derive(Debug)]
struct Refused(Refusal);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.message)
    }
}

impl std::error::Error for Refused {}

impl Holder {
    /// One that is about to be opened: terminals started meanwhile wait for it, each on its own thread, until
    /// [`Holder::arrived`]. Dropped before that, there won't be one, and they start without.
    pub fn expected() -> Self {
        Self { socket: Arc::default(), in_use: None, gone: Arc::default() }
    }

    /// This expected one is `holder`.
    pub fn arrived(&self, holder: &Self) {
        let path = holder.socket.path().clone().flatten();
        self.socket.settle(path);
    }

    /// The holder of this build for data folder `root`, started when there is none: `program` is Duolo, which is one
    /// when its first argument is [`HOLD_ARG`]. What it has to say goes to `log`. Takes a moment.
    pub fn open(root: &Path, program: &Path, build: &str, log: &Path) -> Result<Self> {
        for (socket, status) in holders(root).0 {
            if status.build == build {
                if let Ok(holder) = Self::using(socket) {
                    return Ok(holder);
                }
            }
        }
        if let Some(dir) = log.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let program = place::holder_program(program, build);
        let start = || -> Result<_> {
            let socket = place::new_socket(root)?;
            let log = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
            let mut cmd = duolo_core::process::command(&program);
            cmd.arg(HOLD_ARG).arg(&socket).arg(build).current_dir(duolo_core::process::home_dir());
            cmd.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
            Ok((socket, duolo_core::process::spawn_apart(&mut cmd).context("cannot start the holder")?))
        };
        let (mut socket, mut child) = start()?;
        let mut starts = 1;
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            if let Ok(holder) = Self::using(socket.clone()) {
                // Reaped when it ends before this app does.
                thread::spawn(move || child.wait());
                return Ok(holder);
            }
            if let Some(status) = child.try_wait()? {
                if starts == STARTS || Instant::now() + START_AGAIN >= deadline {
                    anyhow::bail!("the holder ended ({status})");
                }
                eprintln!("the holder ended ({status}); starting another");
                duolo_core::errors::failure("holder.start", "holderEnded", None);
                thread::sleep(START_AGAIN);
                (socket, child) = start()?;
                starts += 1;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("the holder didn't start");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn using(socket: PathBuf) -> Result<Self> {
        let mut in_use = UnixStream::connect(&socket)?;
        ask::<()>(&mut in_use, &Ask::Use, ANSWER_TIMEOUT)?;
        let gone = Arc::new(AtomicBool::new(false));
        let (mut listening, told) = (in_use.try_clone()?, gone.clone());
        // It never says anything on this connection, so this ends with it, or with `in_use`.
        thread::Builder::new().name("duolo-holder".into()).spawn(move || {
            while wire::receive(&mut listening).is_ok() {}
            told.store(true, Ordering::Relaxed);
        })?;
        Ok(Self { socket: Socket::at(socket), in_use: Some(in_use), gone })
    }

    /// It is gone (it crashed, or was killed), and its terminals with it.
    pub fn is_gone(&self) -> bool {
        self.gone.load(Ordering::Relaxed)
    }

    /// One that is said to listen at `socket`, whoever does.
    #[cfg(test)]
    pub(super) fn at(socket: PathBuf) -> Self {
        let in_use = UnixStream::connect(&socket).unwrap();
        Self { socket: Socket::at(socket), in_use: Some(in_use), gone: Arc::default() }
    }

    /// The connection a terminal started there will have ([`Link::start`]).
    pub(crate) fn link(&self) -> Link {
        Link::new(self.socket.clone(), Place::Starting)
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.socket.settle(None);
        if let Some(in_use) = &self.in_use {
            let _ = in_use.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl Kept {
    /// What the holders of data folder `root` have.
    pub fn all(root: &Path) -> Vec<Self> {
        Self::list(root).0
    }

    /// The same, and whether there may be more: a holder didn't answer.
    pub fn list(root: &Path) -> (Vec<Self>, bool) {
        let (holders, silent) = holders(root);
        let terminals = holders.into_iter().flat_map(|(socket, status)| {
            status.terminals.into_iter().map(move |terminal| Self { socket: socket.clone(), terminal })
        });
        (terminals.collect(), silent)
    }

    /// What it was started with (see `Session::spawn_held`).
    pub fn label(&self) -> &Value {
        &self.terminal.label
    }

    pub fn is_running(&self) -> bool {
        self.terminal.running
    }

    /// An app is connected to it.
    pub fn is_attached(&self) -> bool {
        self.terminal.attached
    }

    /// Since when no app was, in Unix milliseconds.
    pub fn away_since(&self) -> Option<u64> {
        self.terminal.away_since
    }

    pub(crate) fn connect(&self) -> Result<(UnixStream, Opened, Link)> {
        let mut stream = UnixStream::connect(&self.socket)?;
        let opened: Opened = ask(&mut stream, &Ask::Attach { id: self.terminal.id, take: true }, LIST_TIMEOUT)?;
        let link = Link::new(Socket::at(self.socket.clone()), Place::At(opened.id));
        Ok((stream, opened, link))
    }

    /// Ends these programs with all they started, and waits until they are gone. False when a holder didn't say so.
    pub fn end(terminals: &[Self]) -> bool {
        let mut all = true;
        let mut sockets: Vec<&Path> = terminals.iter().map(|t| t.socket.as_path()).collect();
        sockets.sort_unstable();
        sockets.dedup();
        for socket in sockets {
            let ids = terminals.iter().filter(|t| t.socket == socket).map(|t| t.terminal.id).collect();
            if let Err(err) = end(socket, ids) {
                eprintln!("holder {}: {err:#}", socket.display());
                duolo_core::errors::failed("holder.ask", &err);
                all = false;
            }
        }
        all
    }
}

fn end(socket: &Path, ids: Vec<u64>) -> Result<()> {
    ask(&mut UnixStream::connect(socket)?, &Ask::End { ids }, END_TIMEOUT)
}

/// Where a session's terminal is with its holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Starting,
    At(u64),
    /// The holder didn't start it: nothing runs.
    NotStarted,
    /// The connection ended before the program did: another app has it now, or the holder is gone.
    Lost,
}

/// A session's connection to its holder. Shared with the threads that start it and read from it.
#[derive(Debug, Clone)]
pub(crate) struct Link {
    socket: Arc<Socket>,
    place: Arc<(Mutex<Place>, Condvar)>,
    /// How it ended, once it did; see `Session`'s reader.
    exit: Arc<Mutex<Option<crate::Exit>>>,
}

impl Link {
    fn new(socket: Arc<Socket>, place: Place) -> Self {
        Self { socket, place: Arc::new((Mutex::new(place), Condvar::new())), exit: Arc::default() }
    }

    fn place(&self) -> MutexGuard<'_, Place> {
        self.place.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn put(&self, place: Place) {
        *self.place() = place;
        self.place.1.notify_all();
    }

    /// Has the holder run `launch`. Waits for it to be there and for its answer: not under a lock. [`Link::give_up`]
    /// follows an error.
    pub fn start(&self, launch: Launch) -> Result<(UnixStream, UnixStream, Opened)> {
        use io::Write;
        let mut stream = UnixStream::connect(self.socket.wait().context("there is no holder")?)?;
        let opened: Opened = ask(&mut stream, &Ask::Start(launch), ANSWER_TIMEOUT)?;
        let reading = stream.try_clone()?;
        // Without this word it ends the program again.
        stream.write_all(&wire::frame(wire::TAKEN, &[]))?;
        self.put(Place::At(opened.id));
        Ok((reading, stream, opened))
    }

    /// It didn't start.
    pub fn give_up(&self) {
        self.put(Place::NotStarted);
    }

    /// The holder didn't start it.
    pub fn not_started(&self) -> bool {
        *self.place() == Place::NotStarted
    }

    /// Waits until the holder has it, or won't.
    pub fn wait_started(&self) {
        self.socket.wait();
        let starting = |place: &mut Place| *place == Place::Starting;
        let within = ANSWER_TIMEOUT + Duration::from_secs(1);
        drop(self.place.1.wait_timeout_while(self.place(), within, starting));
    }

    pub fn exit(&self) -> Option<crate::Exit> {
        *self.exit.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The connection ended: with the program, or (None) without a word of it.
    pub fn ended(&self, exit: Option<crate::Exit>) {
        if exit.is_none() {
            self.put(Place::Lost);
        }
        let exit = exit.unwrap_or(crate::Exit { code: 1, success: false });
        *self.exit.lock().unwrap_or_else(|p| p.into_inner()) = Some(exit);
    }

    pub fn wait_exit(&self, within: Duration) -> Option<crate::Exit> {
        let deadline = Instant::now() + within;
        loop {
            let exit = self.exit();
            if exit.is_some() || Instant::now() >= deadline {
                return exit;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Ends the program and all it started, and waits until they are gone. False when the holder couldn't be asked.
    pub fn end(&self) -> bool {
        self.wait_started();
        let place = *self.place();
        match place {
            Place::At(id) => {
                let Some(socket) = self.socket.wait() else { return false };
                let ended = end(&socket, vec![id]);
                if let Err(err) = &ended {
                    eprintln!("holder {}: {err:#}", socket.display());
                    duolo_core::errors::failed("holder.ask", err);
                }
                ended.is_ok()
            }
            // Nothing runs, or it is another app's.
            Place::NotStarted | Place::Lost => true,
            Place::Starting => false,
        }
    }
}

//! The app's side (see the module above).

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use duolo_core::errors::Fact;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::place::{self, UnixStream};
use super::wire::{self, Ask, Launch, Listed, Opened, Refusal, Status};
use super::HOLD_ARG;

/// How long a holder has to answer what it only looks up in memory.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// Starting a program takes milliseconds, or as long as a virus scanner or a slow disk makes it: a holder that answers
/// otherwise is waited for, since this process would go through the same. One that is silent is given up on.
const PATIENCE: Patience = Patience {
    tick: Duration::from_millis(250),
    ask_after: if cfg!(test) { Duration::from_millis(500) } else { ANSWER_TIMEOUT },
    ask_again: Duration::from_secs(1),
    give_up: Duration::from_secs(30),
};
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
    stream.set_write_timeout(Some(timeout))?;
    stream.set_read_timeout(Some(timeout))?;
    let answer = exchange(stream, ask)?;
    // Fails on a connection that ended with its answer, as after `Ask::Status`; the next use of it tells.
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(None);
    Ok(answer)
}

/// As [`ask`], for as long as it takes.
fn exchange<T: DeserializeOwned>(stream: &mut UnixStream, ask: &Ask) -> Result<T> {
    use io::Write;
    stream.write_all(&wire::json_frame(wire::ASK, ask)?)?;
    let (kind, body) = wire::receive(stream)?;
    anyhow::ensure!(kind == wire::ANSWER, "unexpected answer");
    let answer: Result<T, Refusal> = serde_json::from_slice(&body)?;
    answer.map_err(|refused| anyhow::Error::new(Refused(refused)))
}

/// Whether the holder at `socket` answers anything.
fn answers(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok_and(|mut stream| ask::<Status>(&mut stream, &Ask::Status, LIST_TIMEOUT).is_ok())
}

/// How long a start is waited for ([`Patience::wait`]).
struct Patience {
    /// Time is counted in these, so that it doesn't count while the computer sleeps or this process is held up: the
    /// holder was too, and has its answer yet to give.
    tick: Duration,
    /// Past this, the holder is asked whether it answers at all, and every so often from then on.
    ask_after: Duration,
    /// The same once it was silent: twice in a row, and it is given up on.
    ask_again: Duration,
    /// Past this it is given up on though it answers.
    give_up: Duration,
}

/// How long a start was waited for.
#[derive(Debug, Clone, Copy, Default)]
struct Waited {
    awake: Duration,
    /// The clock went on for this much longer.
    paused: Duration,
    /// How many others were waited for, at most, in that time.
    others: usize,
}

impl Waited {
    fn facts(self) -> Vec<Fact> {
        vec![
            ("waited_ms", self.awake.as_millis().to_string()),
            ("paused_ms", self.paused.as_millis().to_string()),
            ("starting", self.others.to_string()),
        ]
    }
}

/// Why a start is waited for no longer.
#[derive(Debug)]
enum GaveUp {
    /// The holder answers nothing.
    Silent(Waited),
    /// It answers, and hasn't started it yet.
    Slow(Waited),
    /// Nobody wants it any more ([`Link::cancel`]).
    Cancelled,
}

impl std::fmt::Display for GaveUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (what, waited) = match self {
            Self::Silent(waited) => ("the holder answers nothing", waited),
            Self::Slow(waited) => ("the holder is still starting it", waited),
            Self::Cancelled => return f.write_str("no longer wanted"),
        };
        write!(f, "{what} after {:.1} s", waited.awake.as_secs_f32())?;
        match waited.paused.as_secs() {
            0 => Ok(()),
            paused => write!(f, " (and {paused} s in which Duolo didn't run)"),
        }
    }
}

impl std::error::Error for GaveUp {}

impl Patience {
    /// Waits for `answer`, asking now and then whether the holder `answers` and whether it is still `wanted`.
    fn wait<T>(
        &self,
        answer: &mpsc::Receiver<T>,
        answers: impl Fn() -> bool,
        wanted: impl Fn() -> bool,
    ) -> Result<(T, Waited), GaveUp> {
        let asked = Instant::now();
        let mut awake = Duration::ZERO;
        let mut ask_at = self.ask_after;
        let mut silent = false;
        let mut others = 0;
        let waited = |awake: Duration, others| Waited { awake, paused: asked.elapsed().saturating_sub(awake), others };
        loop {
            // Besides this one. Counted here: once given up on, it is no longer among them.
            others = others.max(STARTING.load(Ordering::Relaxed).saturating_sub(1));
            let from = Instant::now();
            match answer.recv_timeout(self.tick) {
                Ok(answer) => return Ok((answer, waited(awake + from.elapsed().min(self.tick), others))),
                // Its thread says something before it ends.
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(GaveUp::Silent(waited(awake, others))),
                Err(mpsc::RecvTimeoutError::Timeout) => awake += self.tick,
            }
            if !wanted() {
                return Err(GaveUp::Cancelled);
            }
            if awake >= self.give_up {
                return Err(GaveUp::Slow(waited(awake, others)));
            }
            if awake >= ask_at {
                let from = Instant::now();
                let was_silent = std::mem::replace(&mut silent, !answers());
                awake += from.elapsed().min(LIST_TIMEOUT);
                if silent && was_silent {
                    // It may have come meanwhile.
                    return answer
                        .try_recv()
                        .map(|answer| (answer, waited(awake, others)))
                        .map_err(|_| GaveUp::Silent(waited(awake, others)));
                }
                ask_at = awake + if silent { self.ask_again } else { self.ask_after };
            }
        }
    }
}

/// How many starts are waited for.
static STARTING: AtomicUsize = AtomicUsize::new(0);

/// Counts in [`STARTING`] while it is there.
struct Starting;

impl Starting {
    fn new() -> Self {
        STARTING.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        STARTING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Records why a holder didn't start a terminal ([`Link::start`]), which then runs without one.
pub(crate) fn record_not_started(err: &anyhow::Error) {
    let (cause, holder, waited) = match err.downcast_ref::<GaveUp>() {
        Some(GaveUp::Silent(waited)) => ("holder_silent", "silent", waited),
        Some(GaveUp::Slow(waited)) => ("start_too_slow", "answers", waited),
        Some(GaveUp::Cancelled) => return,
        None => return duolo_core::errors::failed("agent.hold", err),
    };
    let mut facts = waited.facts();
    facts.push(("holder", holder.into()));
    duolo_core::errors::failure_with("agent.hold", "internal", Some(cause), facts);
}

/// Records a start that worked but took long, and what took it: counted, with no alert.
fn record_slow(opened: &Opened, waited: Waited) {
    let took = opened.took.unwrap_or_default();
    let all = u64::try_from(waited.awake.as_millis()).unwrap_or(u64::MAX);
    let steps = [
        ("console", took.console),
        ("program", took.program),
        ("holder", all.saturating_sub(took.console).saturating_sub(took.program)),
    ];
    let longest = steps.iter().max_by_key(|(_, ms)| *ms).map_or("holder", |(step, _)| *step);
    eprintln!("the holder took {all} ms to start a terminal: {steps:?}");
    let mut facts = waited.facts();
    facts.extend([("console_ms", took.console.to_string()), ("program_ms", took.program.to_string())]);
    duolo_core::errors::failure_with("agent.hold", "slowStart", Some(longest), facts);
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
    /// The connection it is being started over, for [`Link::cancel`]. Empty once it has started or won't.
    asking: Arc<Mutex<Option<UnixStream>>>,
    /// How it ended, once it did; see `Session`'s reader.
    exit: Arc<Mutex<Option<crate::Exit>>>,
}

impl Link {
    fn new(socket: Arc<Socket>, place: Place) -> Self {
        Self {
            socket,
            place: Arc::new((Mutex::new(place), Condvar::new())),
            asking: Arc::default(),
            exit: Arc::default(),
        }
    }

    fn place(&self) -> MutexGuard<'_, Place> {
        self.place.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn put(&self, place: Place) {
        *self.place() = place;
        self.place.1.notify_all();
    }

    /// Has the holder run `launch`. Waits for it to be there and for its answer ([`PATIENCE`]): not under a lock.
    /// [`Link::give_up`] follows an error.
    pub fn start(&self, launch: Launch) -> Result<(UnixStream, UnixStream, Opened)> {
        let socket = self.socket.wait().context("there is no holder")?;
        let stream = UnixStream::connect(&socket)?;
        *self.asking() = Some(stream.try_clone()?);
        // Cancelled before that was there to be shut down.
        let started = match self.is_starting() {
            true => self.start_over(&stream, &socket, launch),
            false => Err(GaveUp::Cancelled.into()),
        };
        *self.asking() = None;
        if started.is_err() {
            // The holder ends what it starts for a connection that is gone; the thread below ends too.
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        let (reading, opened) = started?;
        Ok((reading, stream, opened))
    }

    fn start_over(&self, stream: &UnixStream, socket: &Path, launch: Launch) -> Result<(UnixStream, Opened)> {
        use io::Write;
        let _starting = Starting::new();
        let (told, answer) = mpsc::channel();
        let mut asking = stream.try_clone()?;
        // On a thread of its own, without a timeout: one in the middle of a frame would lose the rest of it.
        thread::Builder::new().name("duolo-holder-start".into()).spawn(move || {
            let _ = told.send(exchange::<Opened>(&mut asking, &Ask::Start(launch)));
        })?;
        let (opened, waited) = PATIENCE.wait(&answer, || answers(socket), || self.is_starting())?;
        let opened = opened?;
        if waited.awake >= PATIENCE.ask_after {
            record_slow(&opened, waited);
        }
        let reading = stream.try_clone()?;
        {
            let mut place = self.place();
            anyhow::ensure!(*place == Place::Starting, GaveUp::Cancelled);
            *place = Place::At(opened.id);
        }
        self.place.1.notify_all();
        // Without this word it ends the program again.
        stream.try_clone()?.write_all(&wire::frame(wire::TAKEN, &[]))?;
        Ok((reading, opened))
    }

    fn asking(&self) -> MutexGuard<'_, Option<UnixStream>> {
        self.asking.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The holder is yet to say that it has it.
    pub fn is_starting(&self) -> bool {
        *self.place() == Place::Starting
    }

    /// Nobody wants it any more, if it is still being started. The holder hears of it at once: it doesn't start the
    /// program, or ends it if that is already under way.
    fn cancel(&self) -> bool {
        {
            let mut place = self.place();
            if *place != Place::Starting {
                return false;
            }
            *place = Place::NotStarted;
        }
        self.place.1.notify_all();
        if let Some(asking) = self.asking().take() {
            let _ = asking.shutdown(std::net::Shutdown::Both);
        }
        true
    }

    /// It didn't start.
    pub fn give_up(&self) {
        self.put(Place::NotStarted);
    }

    /// The holder didn't start it.
    pub fn not_started(&self) -> bool {
        *self.place() == Place::NotStarted
    }

    /// Waits until the holder has it, or won't; no longer than most starts take.
    pub fn wait_started(&self) {
        self.socket.wait();
        let starting = |place: &mut Place| *place == Place::Starting;
        let within = PATIENCE.ask_after + Duration::from_secs(1);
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
        if self.cancel() {
            return true;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    const QUICK: Patience = Patience {
        tick: Duration::from_millis(5),
        ask_after: Duration::from_millis(20),
        ask_again: Duration::from_millis(5),
        give_up: Duration::from_millis(100),
    };

    #[test]
    fn a_start_is_given_up_on_soon_when_the_holder_is_silent_and_later_when_it_is_slow() {
        let (_sender, answer) = mpsc::channel::<()>();
        let silent = QUICK.wait(&answer, || false, || true).unwrap_err();
        assert!(matches!(silent, GaveUp::Silent(waited) if waited.awake < QUICK.give_up), "{silent:?}");
        let slow = QUICK.wait(&answer, || true, || true).unwrap_err();
        assert!(matches!(slow, GaveUp::Slow(waited) if waited.awake >= QUICK.give_up), "{slow:?}");
        // Silent once may be chance.
        let asked = AtomicUsize::new(0);
        let once = QUICK.wait(&answer, || asked.fetch_add(1, Ordering::Relaxed) > 0, || true).unwrap_err();
        assert!(matches!(once, GaveUp::Slow(_)), "{once:?}");
        assert!(matches!(QUICK.wait(&answer, || true, || false), Err(GaveUp::Cancelled)));
    }

    #[test]
    fn a_start_given_up_on_tells_how_many_others_there_were() {
        let (_sender, answer) = mpsc::channel::<()>();
        let all = [Starting::new(), Starting::new(), Starting::new()];
        let gave_up = QUICK.wait(&answer, || false, || true).unwrap_err();
        // As when it is recorded. Other tests may start some too.
        drop(all);
        let GaveUp::Silent(waited) = gave_up else { panic!("{gave_up:?}") };
        let facts = waited.facts();
        let others = facts.iter().find(|(name, _)| *name == "starting").unwrap().1.parse::<usize>().unwrap();
        assert!(others >= 2, "{facts:?}");
    }

    /// As when the computer sleeps: the holder did too.
    #[test]
    fn time_in_which_nothing_ran_is_not_waited_for() {
        let (sender, answer) = mpsc::channel();
        let asleep = AtomicBool::new(true);
        let wanted = || {
            if asleep.swap(false, Ordering::Relaxed) {
                thread::sleep(QUICK.give_up * 3);
                sender.send(7).unwrap();
            }
            true
        };
        let (answer, waited) = QUICK.wait(&answer, || false, wanted).unwrap();
        assert_eq!(answer, 7);
        assert!(waited.awake < QUICK.ask_after && waited.paused >= QUICK.give_up * 2, "{waited:?}");
    }
}

//! `duolo serve --daemon` and `--attach`: a host on a server, reached over SSH (docs/design/ssh-host.md).
//!
//! The daemon holds the engine and its agents, and listens on a socket in `run/` that only this user can open. Every
//! SSH connection runs `--attach`, which starts the daemon when there is none, then passes bytes between the desktop
//! and it. A connection that drops takes only the `--attach` with it: agents go on, and the next one finds them.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::private_dir::{private_dir, short_dir, SOCKET_PATH_MAX};
use duolo_core::{FileLock, Paths, UserError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::rpc::Out;
use crate::serve::{Ended, Server};
use crate::{Error, HostState, Res, DAEMON_READY as READY, DAEMON_REFUSED as REFUSED};

/// A daemon nobody needs any more ends after this long: no desktop, no agent, nothing scheduled.
const IDLE_EXIT: Duration = Duration::from_secs(15 * 60);
const IDLE_CHECK: Duration = Duration::from_secs(60);
/// How long a starting daemon has until it listens: it reads the login shell first, which a slow profile holds up.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// How long one of another build has to stop its agents and exit.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
/// A daemon's log is started over past this size when the next one starts.
const LOG_MAX: u64 = 4 << 20;

/// Where a daemon of this data folder is reached.
#[derive(Debug, Clone)]
struct Place {
    dir: PathBuf,
    socket: PathBuf,
}

impl Place {
    fn of(paths: &Paths) -> io::Result<Self> {
        let dir = paths.root().join("run");
        private_dir(&dir)?;
        let mut socket = dir.join("serve.sock");
        if socket.as_os_str().len() > SOCKET_PATH_MAX {
            socket = short_dir(&dir)?.join(format!("{:x}.sock", crate::hosts::host_index(&dir.to_string_lossy())));
        }
        Ok(Self { dir, socket })
    }

    fn lock_file(&self) -> io::Result<File> {
        OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join("serve.lock"))
    }

    /// The daemon's lock, held as long as it runs; `None` when another holds it.
    fn lock(&self) -> io::Result<Option<FileLock>> {
        let file = self.lock_file()?;
        match file.try_lock() {
            Ok(()) => Ok(Some(FileLock::held(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            // Some network file systems have no locks; the socket still tells of a daemon on this machine.
            Err(TryLockError::Error(err)) if err.kind() == io::ErrorKind::Unsupported => Ok(Some(FileLock::held(file))),
            Err(TryLockError::Error(err)) => Err(err),
        }
    }

    fn info(&self) -> Option<Info> {
        serde_json::from_slice(&std::fs::read(self.dir.join("serve.json")).ok()?).ok()
    }

    /// `ssh-agent` as forwarded by the latest connection: agents started under an earlier one keep using it, by this
    /// link, once its own socket is gone.
    fn agent_link(&self) -> PathBuf {
        self.dir.join("ssh-agent.sock")
    }
}

/// Which machine the daemon runs on: a home folder may be shared between several.
#[derive(Debug, Serialize, Deserialize)]
struct Info {
    machine: String,
    pid: u32,
}

fn machine() -> String {
    let from_kernel = std::fs::read_to_string("/proc/sys/kernel/hostname").ok();
    let name = from_kernel.or_else(|| {
        let mut cmd = duolo_core::process::command("hostname");
        cmd.stdin(Stdio::null());
        let output = duolo_core::process::output_tree_within(&mut cmd, Duration::from_secs(5)).ok()?;
        String::from_utf8(output.stdout).ok()
    });
    name.map(|n| n.trim().to_string()).unwrap_or_default()
}

/// The socket's writing half: closing it ends the reading half too, so a desktop that was replaced is let go.
struct Closing(UnixStream);

impl Write for Closing {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// Why the daemon ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// A desktop asked it to, which stopped the agents.
    Asked,
    /// The user or the system stops it (Ctrl-C, `systemctl stop`, `docker stop`): its agents go on in the next one.
    #[cfg(feature = "web")]
    Terminated,
}

/// Serves desktops on the socket until one asks to shut down, or nobody has needed it for a while. `open` makes the
/// host once this is known to be the only daemon. Returns at once when another already runs.
pub fn run(paths: &Paths, open: impl FnOnce() -> anyhow::Result<Arc<HostState>>) -> anyhow::Result<()> {
    let place = Place::of(paths)?;
    let Some(_lock) = place.lock()? else {
        eprintln!("serve: a daemon already runs here");
        return Ok(());
    };
    host(&place, false, open, |_server, _ends| {
        // Browsers are served where they were before a desktop had this daemon take over.
        #[cfg(feature = "web")]
        {
            let web = crate::web::Web::new(paths);
            _server.set_web(web.clone());
            web.resume(_server);
        }
        Ok(())
    })
}

/// `duolo serve --web`: the daemon in the foreground, for systemd and Docker, serving browsers too. While another
/// daemon runs here, one a desktop started, that one is told to serve them and this waits to take over from it, so no
/// agent is interrupted.
#[cfg(feature = "web")]
pub fn run_web(
    paths: &Paths,
    wanted: crate::web::Wanted,
    started: impl FnOnce(std::net::SocketAddr),
    open: impl FnOnce() -> anyhow::Result<Arc<HostState>>,
) -> anyhow::Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;
    let place = Place::of(paths)?;
    let mut signals = signal_hook::iterator::Signals::new([signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT])?;
    let (waiting, serving) = (Arc::new(AtomicBool::new(false)), Arc::new(OnceLock::<mpsc::Sender<Ends>>::new()));
    {
        let (paths, waiting, serving) = (paths.clone(), waiting.clone(), serving.clone());
        thread::spawn(move || {
            if signals.forever().next().is_none() {
                return;
            }
            if waiting.load(Ordering::SeqCst) {
                // A desktop's daemon serves browsers for this one: whoever stops this wants none served.
                let _ = request(&paths, "web_unwanted", &Value::Null);
                duolo_core::errors::settle();
                std::process::exit(0);
            }
            let _ = serving.wait().send(Ends::Terminated);
        });
    }
    let _lock = match place.lock()? {
        Some(lock) => lock,
        None => {
            waiting.store(true, Ordering::SeqCst);
            hand_over(&place, &wanted)?;
            let lock = place.lock_file()?;
            lock.lock()?;
            let lock = FileLock::held(lock);
            waiting.store(false, Ordering::SeqCst);
            eprintln!("serve: the other daemon ended, taking over");
            lock
        }
    };
    if std::process::id() == 1 {
        eprintln!("serve: this is process 1, which nothing cleans up after: use `docker run --init`");
    }
    let web = crate::web::Web::new(paths);
    // Before the agents that go on are started: a service manager tries again and again, and would start them each time.
    let listener = web.bind(&wanted)?;
    host(&place, true, open, |server, ends| {
        server.set_web(web.clone());
        started(web.start(server, wanted, listener)?);
        let _ = serving.set(ends.clone());
        Ok(())
    })
}

/// Has the daemon that runs here serve browsers, when it is of this build.
#[cfg(feature = "web")]
fn hand_over(place: &Place, wanted: &crate::web::Wanted) -> anyhow::Result<()> {
    let deadline = Instant::now() + START_TIMEOUT;
    let stream = loop {
        match UnixStream::connect(&place.socket) {
            Ok(stream) => break stream,
            // It is starting still.
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(100)),
            Err(err) => return Err(err.into()),
        }
    };
    let theirs = ask(&stream, "status", &Value::Null, STOP_TIMEOUT)?["build"].as_str().unwrap_or_default().to_string();
    if theirs == crate::rpc::build() {
        let address = said(answer(&stream, "web_open", &serde_json::to_value(wanted)?, STOP_TIMEOUT)?)?;
        let address = address.as_str().unwrap_or_default();
        eprintln!("serve: a daemon already runs here and serves browsers now on {address}; waiting to take over");
    } else {
        eprintln!("serve: a daemon of build {theirs} runs here; waiting to take over once it ends");
    }
    Ok(())
}

/// Asks the daemon that runs here; `None` when there is none.
pub fn request(paths: &Paths, method: &str, params: &Value) -> Res<Option<Value>> {
    let place = Place::of(paths)?;
    let Ok(stream) = UnixStream::connect(&place.socket) else { return Ok(None) };
    Ok(Some(said(answer(&stream, method, params, STOP_TIMEOUT)?)?))
}

/// An answer's result, or the daemon's own error, which is worded in the user's language here.
fn said(mut answer: Value) -> Res<Value> {
    match answer.get_mut("error").map(Value::take) {
        Some(error) => Err(serde_json::from_value::<crate::rpc::RpcError>(error).map_err(anyhow::Error::from)?.into()),
        None => Ok(answer["result"].take()),
    }
}

/// Runs the daemon, whose lock is held. `ready` gets it once desktops are served, with a way to end it.
/// `stays`: whoever started it wants it to run, needed or not. A service manager would only start it again.
fn host(
    place: &Place,
    stays: bool,
    open: impl FnOnce() -> anyhow::Result<Arc<HostState>>,
    ready: impl FnOnce(&Arc<Server>, &mpsc::Sender<Ends>) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let info = Info { machine: machine(), pid: std::process::id() };
    std::fs::write(place.dir.join("serve.json"), serde_json::to_vec(&info)?)?;
    // Left by one that was killed.
    let _ = std::fs::remove_file(&place.socket);
    let server = Server::start(open()?, true);
    let listener = UnixListener::bind(&place.socket)?;
    std::fs::set_permissions(&place.socket, std::fs::Permissions::from_mode(0o600))?;
    eprintln!("serve: duolo {} listens on {}", crate::rpc::build(), place.socket.display());

    let (shut_down, asked) = mpsc::channel();
    if let Err(err) = ready(&server, &shut_down) {
        // Those it resumed just now go on in the next one.
        let _ = server.host().engine().prepare_restart();
        server.stop_agents();
        server.stop();
        let _ = std::fs::remove_file(&place.socket);
        return Err(err);
    }
    let accepting = server.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                // Out of file descriptors, perhaps: not a loop that takes a whole processor.
                thread::sleep(Duration::from_millis(200));
                continue;
            };
            let (server, shut_down) = (accepting.clone(), shut_down.clone());
            thread::spawn(move || {
                let Ok(reads) = stream.try_clone() else { return };
                let out = Arc::new(Out::new(Closing(stream)));
                if server.serve_client(BufReader::new(reads), &out) == Ended::ShutDown {
                    let _ = shut_down.send(Ends::Asked);
                }
            });
        }
    });
    let mut idle_since = Instant::now();
    loop {
        match asked.recv_timeout(IDLE_CHECK) {
            Ok(Ends::Asked) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            #[cfg(feature = "web")]
            Ok(Ends::Terminated) => {
                // Browsers aren't served again until the user, or the service manager, says so.
                if let Some(Err(err)) = server.web().map(|web| web.close()) {
                    eprintln!("web: {err}");
                }
                let resuming = server.host().engine().prepare_restart();
                match resuming {
                    Ok(count) => eprintln!("serve: stopped by the system, {count} agents go on next time"),
                    Err(err) => eprintln!("serve: stopped by the system: {err}"),
                }
                let _ = std::fs::remove_file(&place.socket);
                server.stop_agents();
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if stays || !server.idle() {
            idle_since = Instant::now();
        } else if idle_since.elapsed() >= IDLE_EXIT {
            eprintln!("serve: nobody needs this, ending");
            // From here on a new desktop starts another; one that came in just now is asked to try again.
            let _ = std::fs::remove_file(&place.socket);
            server.stop_agents();
            break;
        }
    }
    server.stop();
    let _ = std::fs::remove_file(&place.socket);
    Ok(())
}

/// Connects the desktop on standard input and output to this user's daemon, starting it when there is none and
/// replacing one of an older build: right away when no agent runs in it, or when the user said so (`replace`). Says
/// [`READY`] and passes bytes on until either side ends, or says why not ([`REFUSED`]).
pub fn attach(paths: &Paths, replace: bool) -> io::Result<()> {
    let mut stdout = io::stdout();
    let stream = match reach(paths, replace) {
        Ok(stream) => stream,
        Err(err) => {
            writeln!(stdout, "\n{REFUSED}{}", serde_json::to_string(&err)?)?;
            return stdout.flush();
        }
    };
    writeln!(stdout, "\n{READY}")?;
    stdout.flush()?;
    let mut to_daemon = stream.try_clone()?;
    thread::spawn(move || {
        let _ = copy(&mut io::stdin().lock(), &mut to_daemon);
        // The desktop went away.
        let _ = to_daemon.shutdown(Shutdown::Write);
    });
    let mut from_daemon = stream;
    // Ends with the daemon, or when the desktop no longer reads.
    copy(&mut from_daemon, &mut stdout.lock())
}

/// Copies what comes as it comes, without waiting for a full buffer.
fn copy(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                to.write_all(&buffer[..n])?;
                to.flush()?;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

fn reach(paths: &Paths, replace: bool) -> Res<UnixStream> {
    let place = Place::of(paths)?;
    link_agent(&place);
    for _ in 0..3 {
        let stream = match UnixStream::connect(&place.socket) {
            Ok(stream) => stream,
            Err(_) => start(paths, &place)?,
        };
        let status = match ask(&stream, "status", &Value::Null, STOP_TIMEOUT) {
            Ok(status) => status,
            // It ended just now (idle, or shut down by another desktop): the next look starts one.
            Err(err) if err.kind() != io::ErrorKind::TimedOut => {
                thread::sleep(Duration::from_millis(300));
                continue;
            }
            Err(_) => return Err(Error::internal("the daemon isn't answering".into())),
        };
        let theirs = status["build"].as_str().unwrap_or_default().to_string();
        let ours = crate::rpc::build().to_string();
        if theirs == ours {
            return Ok(stream);
        }
        if newer(&theirs, &ours) {
            return Err(UserError::HostIsNewer { host: String::new(), theirs, ours }.into());
        }
        let live = status["live"].as_u64().unwrap_or(0) as usize;
        // Those between turns lose nothing. A daemon that doesn't tell them apart may have all of them at work.
        let working = status["working"].as_u64().map_or(live, |count| count as usize);
        if working > 0 && !replace {
            return Err(UserError::HostUpdateWaiting { host: String::new(), count: working, theirs, ours }.into());
        }
        if live > 0 {
            // They pick up where they were in the new one.
            ask(&stream, "prepare_restart", &Value::Null, STOP_TIMEOUT)?;
        }
        ask(&stream, "shutdown", &Value::Null, STOP_TIMEOUT)?;
        wait_until_gone(&place)?;
    }
    Err(Error::internal("the daemon keeps ending".into()))
}

/// One request on a connection nothing else uses yet, in the form every version keeps.
fn ask(stream: &UnixStream, method: &str, params: &Value, timeout: Duration) -> io::Result<Value> {
    let answer = answer(stream, method, params, timeout)?;
    match answer.get("error") {
        Some(error) => Err(io::Error::other(error["message"].as_str().unwrap_or("refused").to_string())),
        None => Ok(answer["result"].clone()),
    }
}

/// The whole answer to one request, an error too.
fn answer(stream: &UnixStream, method: &str, params: &Value, timeout: Duration) -> io::Result<Value> {
    let mut line = serde_json::to_vec(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))?;
    line.push(b'\n');
    (&*stream).write_all(&line)?;
    stream.set_read_timeout(Some(timeout))?;
    // Read byte by byte: what follows the answer belongs to the desktop.
    let mut answer = Vec::new();
    let mut byte = [0];
    loop {
        match (&*stream).read(&mut byte) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) if byte[0] == b'\n' => break,
            Ok(_) => answer.push(byte[0]),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Err(io::ErrorKind::TimedOut.into()),
            Err(err) => return Err(err),
        }
    }
    // Fails on a connection that ended right after its answer, as after `shutdown`; the next use of it tells.
    let _ = stream.set_read_timeout(None);
    Ok(serde_json::from_slice(&answer)?)
}

/// Whether build `theirs` is a later release than `ours`; builds that can't be told apart aren't.
fn newer(theirs: &str, ours: &str) -> bool {
    let release = |build: &str| -> Option<Vec<u64>> {
        let numbers = build.split(['-', '+']).next()?;
        numbers.split('.').map(|n| n.parse().ok()).collect()
    };
    matches!((release(theirs), release(ours)), (Some(theirs), Some(ours)) if theirs > ours)
}

fn wait_until_gone(place: &Place) -> Res<()> {
    let deadline = Instant::now() + STOP_TIMEOUT;
    while Instant::now() < deadline {
        if place.lock()?.is_some() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(Error::internal("the older daemon didn't end".into()))
}

/// Starts this program as the daemon, on its own: not ended with the SSH connection that happened to need it first.
fn start(paths: &Paths, place: &Place) -> Res<UnixStream> {
    let log_path = paths.root().join("logs").join("serve.log");
    if let Some(dir) = log_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let full = log_path.metadata().is_ok_and(|m| m.len() > LOG_MAX);
    let log = OpenOptions::new().create(true).write(true).append(!full).truncate(full).open(&log_path)?;
    let mut cmd = duolo_core::process::command(std::env::current_exe()?);
    cmd.args(["serve", "--daemon"]).env("DUOLO_HOME", paths.root());
    // This connection's own, gone with it.
    for name in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY", "SSH_ORIGINAL_COMMAND"] {
        cmd.env_remove(name);
    }
    if std::env::var_os("SSH_AUTH_SOCK").is_some() {
        cmd.env("SSH_AUTH_SOCK", place.agent_link());
    }
    cmd.current_dir(duolo_core::process::home_dir());
    cmd.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if let Ok(stream) = UnixStream::connect(&place.socket) {
            return Ok(stream);
        }
        // One that ends at once found another running, which may be starting still, or on another machine.
        if let Some(status) = child.try_wait()? {
            let elsewhere = place.info().filter(|i| i.machine != machine()).map(|i| i.machine);
            if let (Some(other), true) = (elsewhere, place.lock()?.is_none()) {
                return Err(UserError::HostOnOtherMachine { host: String::new(), other }.into());
            }
            if !status.success() {
                return Err(Error::internal(format!("the daemon ended ({status}): {}", last_line(&log_path))));
            }
            // The other one was just ending.
            if place.lock()?.is_some() {
                child = cmd.spawn()?;
            }
        }
        if Instant::now() >= deadline {
            return Err(Error::internal(format!("the daemon didn't start: {}", last_line(&log_path))));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn last_line(log: &Path) -> String {
    let Ok(file) = File::open(log) else { return String::new() };
    BufReader::new(file).lines().map_while(Result::ok).filter(|l| !l.trim().is_empty()).last().unwrap_or_default()
}

/// Points the link agents use at this connection's forwarded `ssh-agent`.
fn link_agent(place: &Place) {
    let link = place.agent_link();
    let Some(socket) = std::env::var_os("SSH_AUTH_SOCK").filter(|s| !s.is_empty() && Path::new(s) != link) else {
        return;
    };
    let fresh = place.dir.join(format!("ssh-agent.{}", std::process::id()));
    if std::os::unix::fs::symlink(socket, &fresh).is_ok() && std::fs::rename(&fresh, &link).is_err() {
        let _ = std::fs::remove_file(&fresh);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_later_release_counts_as_newer() {
        assert!(newer("1.10.0", "1.9.3") && newer("2.0.0-beta", "1.9.3"));
        assert!(!newer("1.9.3", "1.10.0") && !newer("1.9.3", "1.9.3") && !newer("dev", "1.9.3"));
    }

    /// The socket's folder is this user's alone, and a data folder too deep for a socket address still gets one.
    #[test]
    fn the_socket_is_private_and_short_enough() {
        let dir = tempfile::tempdir().unwrap();
        for root in [dir.path().join("a"), dir.path().join("deep/".repeat(30))] {
            let place = Place::of(&Paths::at(root)).unwrap();
            assert!(place.socket.as_os_str().len() <= SOCKET_PATH_MAX, "{}", place.socket.display());
            let mode = place.socket.parent().unwrap().metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            drop(UnixListener::bind(&place.socket).unwrap());
            std::fs::remove_file(&place.socket).unwrap();
        }
    }

    #[test]
    fn one_daemon_per_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let place = Place::of(&Paths::at(dir.path().join("d"))).unwrap();
        let held = place.lock().unwrap().unwrap();
        assert!(place.lock().unwrap().is_none());
        drop(held);
        assert!(place.lock().unwrap().is_some());
    }
}

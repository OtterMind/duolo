//! `duolo serve --daemon` and `--attach`: a host on a server, reached over SSH (docs/design/ssh-host.md).
//!
//! The daemon holds the engine and its agents, and listens on a socket in `run/` that only this user can open. Every
//! SSH connection runs `--attach`, which starts the daemon when there is none, then passes bytes between the desktop
//! and it. A connection that drops takes only the `--attach` with it: agents go on, and the next one finds them.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::{Paths, UserError};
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
/// Longer paths don't fit a socket address (104 bytes on macOS, 108 on Linux).
const SOCKET_PATH_MAX: usize = 100;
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
            let user = dir.metadata()?.uid();
            let short = std::env::temp_dir().join(format!("duolo-{user}"));
            let short = if short.as_os_str().len() > 60 { PathBuf::from(format!("/tmp/duolo-{user}")) } else { short };
            own_dir(&short, user)?;
            socket = short.join(format!("{:x}.sock", crate::hosts::host_index(&dir.to_string_lossy())));
        }
        Ok(Self { dir, socket })
    }

    fn lock_file(&self) -> io::Result<File> {
        OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join("serve.lock"))
    }

    /// The daemon's lock, held as long as it runs; `None` when another holds it.
    fn lock(&self) -> io::Result<Option<File>> {
        let file = self.lock_file()?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            // Some network file systems have no locks; the socket still tells of a daemon on this machine.
            Err(TryLockError::Error(err)) if err.kind() == io::ErrorKind::Unsupported => Ok(Some(file)),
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

fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// A private folder where others may write too: someone else's of that name would let them stand in for the daemon, and
/// a link of theirs would have the permissions of what it leads to changed.
fn own_dir(dir: &Path, user: u32) -> io::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
        _ => {}
    }
    // Of the link itself, if it is one.
    let found = dir.symlink_metadata()?;
    if !found.is_dir() || found.uid() != user {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} isn't ours", dir.display())));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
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

/// Serves desktops on the socket until one asks to shut down, or nobody has needed it for a while. `open` makes the
/// host once this is known to be the only daemon. Returns at once when another already runs.
pub fn run(paths: &Paths, open: impl FnOnce() -> anyhow::Result<Arc<HostState>>) -> anyhow::Result<()> {
    let place = Place::of(paths)?;
    let Some(_lock) = place.lock()? else {
        eprintln!("serve: a daemon already runs here");
        return Ok(());
    };
    let info = Info { machine: machine(), pid: std::process::id() };
    std::fs::write(place.dir.join("serve.json"), serde_json::to_vec(&info)?)?;
    // Left by one that was killed.
    let _ = std::fs::remove_file(&place.socket);
    let server = Server::start(open()?, true);
    let listener = UnixListener::bind(&place.socket)?;
    std::fs::set_permissions(&place.socket, std::fs::Permissions::from_mode(0o600))?;
    eprintln!("serve: duolo {} listens on {}", crate::rpc::build(), place.socket.display());

    let (shut_down, asked) = mpsc::channel();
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
                    let _ = shut_down.send(());
                }
            });
        }
    });
    let mut idle_since = Instant::now();
    loop {
        match asked.recv_timeout(IDLE_CHECK) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if !server.idle() {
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
        let status = match ask(&stream, "status", STOP_TIMEOUT) {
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
            ask(&stream, "prepare_restart", STOP_TIMEOUT)?;
        }
        ask(&stream, "shutdown", STOP_TIMEOUT)?;
        wait_until_gone(&place)?;
    }
    Err(Error::internal("the daemon keeps ending".into()))
}

/// One request on a connection nothing else uses yet, in the form every version keeps.
fn ask(stream: &UnixStream, method: &str, timeout: Duration) -> io::Result<Value> {
    let mut line = serde_json::to_vec(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": null }))?;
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
    let answer: Value = serde_json::from_slice(&answer)?;
    match answer.get("error") {
        Some(error) => Err(io::Error::other(error["message"].as_str().unwrap_or("refused").to_string())),
        None => Ok(answer["result"].clone()),
    }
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

    /// `/tmp` is everyone's: a link left there under our name mustn't have us change the folder it leads to.
    #[test]
    fn a_link_in_place_of_the_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (theirs, link) = (dir.path().join("theirs"), dir.path().join("duolo-0"));
        std::fs::create_dir(&theirs).unwrap();
        std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&theirs, &link).unwrap();
        let user = dir.path().metadata().unwrap().uid();
        assert!(own_dir(&link, user).is_err());
        assert_eq!(theirs.metadata().unwrap().permissions().mode() & 0o777, 0o755);
        assert!(own_dir(&dir.path().join("ours"), user).is_ok());
        assert!(own_dir(&dir.path().join("ours"), user + 1).is_err());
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

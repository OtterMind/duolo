//! Databases behind an SSH server (jump host): a tunnel made with the system's `ssh`, so the user's keys, agent,
//! `~/.ssh/config` and `known_hosts` (aliases, `ProxyJump` chains, hardware keys) work as in their terminal.
//!
//! A statement opens a connection of its own; the tunnel stays for the next ones and closes after [`IDLE`] without
//! any, or with Duolo. A server seen for the first time is remembered, one whose key changed is refused.
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::process::Child;
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use duolo_core::proctree::ProcessTree;
use duolo_core::{process, t};
use sha2::{Digest, Sha256};

use crate::model::Ssh;
use crate::plugin::PLUGIN_ID;
use crate::timed_out;

/// Signing in to the jump host, each hop of it included.
const OPEN: Duration = Duration::from_secs(20);
const IDLE: Duration = Duration::from_secs(120);
/// Printed once the port listens (`LocalCommand` runs after the forwards are set up). Trying the port instead
/// would open a connection to the database each time, which MySQL counts against the host.
const READY: &str = "duolo-tunnel-ready";
/// Hands `ssh` the secret from its environment: `ssh` reads passwords from a terminal or from this program only. The
/// `ssh` of a hop on the way (`ProxyJump`) asks it too, for another server: what it is asked has to match [`Asks`]. What
/// unlocks a key stays on this computer.
#[cfg(unix)]
const ASKPASS: (&str, &str) = (
    "ssh-askpass",
    r#"#!/bin/sh
case "$1" in
  "Enter passphrase for "* | "Enter PIN for "*) ;;
  "$DUOLO_SSH_FOR's password"* | "($DUOLO_SSH_FOR) "*) ;;
  *) [ "$DUOLO_SSH_FOR" = any ] || exit 1 ;;
esac
printf '%s\n' "$DUOLO_SSH_SECRET"
"#,
);
/// `cmd` can't look at the question safely: a server writes part of it. So with a hop on the way it isn't used.
#[cfg(windows)]
const ASKPASS: (&str, &str) =
    ("ssh-askpass.cmd", "@echo off\r\nsetlocal EnableDelayedExpansion\r\necho(!DUOLO_SSH_SECRET!\r\n");

/// Whose questions the secret answers.
#[derive(Debug, PartialEq)]
enum Asks {
    /// No other server is on the way.
    Any,
    /// The password of `user@host`.
    Password(String),
    /// Only what unlocks a key.
    Key,
}

/// Finds out from what `ssh -G` prints, the settings it would use.
fn asks(settings: &str, key: bool) -> Asks {
    let of = |name: &str| {
        let line = settings.lines().find_map(|l| l.trim().split_once(' ').filter(|(n, _)| *n == name));
        line.map(|(_, value)| value.trim()).filter(|v| !v.is_empty() && *v != "none")
    };
    match (of("user"), of("hostname")) {
        (Some(_), Some(_)) if of("proxyjump").is_none() && of("proxycommand").is_none() => Asks::Any,
        (Some(user), Some(host)) if !key => Asks::Password(format!("{user}@{}", host.to_lowercase())),
        _ => Asks::Key,
    }
}

struct Tunnel {
    address: SocketAddr,
    child: Mutex<Child>,
    tree: ProcessTree,
    used: Mutex<Instant>,
    said: Said,
}

/// The last lines `ssh` wrote on stderr.
type Said = Arc<Mutex<VecDeque<String>>>;

impl Tunnel {
    fn alive(&self) -> bool {
        matches!(lock(&self.child).try_wait(), Ok(None))
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.tree.kill(None, Duration::from_secs(1));
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// A tunnel in use: it isn't closed for being idle while this is held.
pub(super) struct Lease(Arc<Tunnel>);

impl Lease {
    pub fn address(&self) -> SocketAddr {
        self.0.address
    }

    /// Why the jump host couldn't reach the database, asked after a statement failed: the driver only sees its
    /// connection closed.
    pub fn refusal(&self) -> Option<String> {
        // `ssh` writes the line as it closes the connection; it may be a moment behind.
        std::thread::sleep(Duration::from_millis(50));
        let mut said = lock(&self.0.said);
        let line = said.iter().rev().find(|l| l.contains("open failed")).cloned()?;
        said.clear();
        Some(line.split_once("open failed: ").map_or(line.clone(), |(_, why)| why.to_owned()))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        *lock(&self.0.used) = Instant::now();
    }
}

/// One per way through; locked while its tunnel opens, so statements run at once share it.
type Slot = Arc<Mutex<Option<Arc<Tunnel>>>>;
static POOL: Mutex<Option<HashMap<String, Slot>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The local address that leads to `host:port` as the jump host sees it.
pub(super) fn open(ssh: &Ssh, secret: &str, host: &str, port: u16) -> Result<Lease> {
    // The secret is part of the key: a wrong one never gets through a tunnel the right one opened.
    let key = Sha256::digest(serde_json::to_vec(&(ssh, secret, host, port))?);
    let slot = lock(&POOL).get_or_insert_default().entry(format!("{key:x}")).or_default().clone();
    let mut held = lock(&slot);
    if let Some(tunnel) = held.as_ref().filter(|t| t.alive()) {
        return Ok(Lease(tunnel.clone()));
    }
    *held = None;
    let tunnel = Arc::new(start(ssh, secret, host, port).map_err(|e| failed(ssh, format!("{e:#}")))?);
    *held = Some(tunnel.clone());
    let (watched, slot) = (Arc::downgrade(&tunnel), slot.clone());
    std::thread::spawn(move || close_when_idle(&watched, &slot));
    Ok(Lease(tunnel))
}

pub(super) fn failed(ssh: &Ssh, detail: String) -> crate::Refusal {
    crate::Refusal(duolo_core::tf("db.ssh.failed", &[("host", &ssh.host), ("detail", &detail)]))
}

fn close_when_idle(tunnel: &Weak<Tunnel>, slot: &Slot) {
    let mut wait = IDLE;
    loop {
        std::thread::sleep(wait);
        // Under the slot's lock no new lease can appear.
        let mut held = lock(slot);
        let Some(t) = tunnel.upgrade() else { return };
        let idle = lock(&t.used).elapsed();
        // This one and the slot's: nobody else holds it.
        let free = Arc::strong_count(&t) == 2;
        if free && idle >= IDLE {
            *held = None;
            return;
        }
        wait = if free { IDLE - idle } else { IDLE };
    }
}

/// `ssh`'s arguments. `forward` is what `-L` takes.
fn arguments(ssh: &Ssh, secret: bool, forward: &str) -> Result<Vec<String>> {
    let plain =
        |s: &str| !s.is_empty() && !s.starts_with('-') && !s.contains(|c: char| c.is_whitespace() || c.is_control());
    ensure!(plain(&ssh.host) && ssh.user.as_deref().is_none_or(plain), "{}", t("db.invalidAddress"));
    let mut args: Vec<String> = ["-N", "-T", "-L", forward].map(String::from).into();
    let mut option = |o: &str| args.extend(["-o".into(), o.to_owned()]);
    // The user's config may have forwards of its own for this server, on ports already in use; nothing leaves out only
    // those. So `start` looks for the failure of ours itself. Windows' `ssh` stalls after writing about one (below):
    // there it still ends.
    option(if cfg!(windows) { "ExitOnForwardFailure=yes" } else { "ExitOnForwardFailure=no" });
    option("ConnectTimeout=10");
    option("ServerAliveInterval=15");
    option("ServerAliveCountMax=2");
    option("StrictHostKeyChecking=accept-new");
    // INFO tells why the jump host couldn't reach the database (`Lease::refusal`). Windows' `ssh` stalls before
    // `LocalCommand` once it has written to a piped stderr, as INFO does for every server seen for the first time.
    option(if cfg!(windows) { "LogLevel=ERROR" } else { "LogLevel=INFO" });
    // A connection of its own, which ends with this process.
    option("ControlMaster=no");
    option("ControlPath=none");
    option("PermitLocalCommand=yes");
    option(&format!("LocalCommand=echo {READY}"));
    if secret {
        option("NumberOfPasswordPrompts=1");
    } else {
        option("BatchMode=yes");
    }
    if let Some(key) = &ssh.key {
        option("IdentitiesOnly=yes");
        // The secret is the key's passphrase then, never sent to the server as a password.
        option("PasswordAuthentication=no");
        option("KbdInteractiveAuthentication=no");
        args.extend(["-i".into(), key.to_string_lossy().into_owned()]);
    }
    if let Some(port) = ssh.port {
        args.extend(["-p".into(), port.to_string()]);
    }
    if let Some(user) = &ssh.user {
        args.extend(["-l".into(), user.clone()]);
    }
    args.extend(["--".into(), ssh.host.clone()]);
    Ok(args)
}

fn forward(local: u16, host: &str, port: u16) -> Result<String> {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    ensure!(
        !host.is_empty() && !host.contains(|c: char| c.is_whitespace() || c.is_control() || "[]/".contains(c)),
        "{}",
        t("db.invalidAddress")
    );
    Ok(format!("127.0.0.1:{local}:[{host}]:{port}"))
}

fn start(ssh: &Ssh, secret: &str, host: &str, port: u16) -> Result<Tunnel> {
    // A port nobody uses now. Should another program take it first, the tunnel is given up (`taken`).
    let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?;
    let mut cmd = process::tied_command("ssh");
    let forward = forward(local.port(), host, port)?;
    let asks = if secret.is_empty() {
        None
    } else {
        let mut show = process::command("ssh");
        show.arg("-G").args(arguments(ssh, true, &forward)?).stdin(std::process::Stdio::null());
        let shown = process::output_tree_within(&mut show, Duration::from_secs(5)).context("ssh")?;
        let asks = asks(&String::from_utf8_lossy(&shown.stdout), ssh.key.is_some());
        (cfg!(unix) || asks == Asks::Any).then_some(asks)
    };
    cmd.args(arguments(ssh, asks.is_some(), &forward)?);
    if let Some(asks) = asks {
        cmd.env("SSH_ASKPASS", askpass()?).env("SSH_ASKPASS_REQUIRE", "force").env("DUOLO_SSH_SECRET", secret);
        cmd.env(
            "DUOLO_SSH_FOR",
            match asks {
                Asks::Any => "any".into(),
                Asks::Password(who) => who,
                Asks::Key => String::new(),
            },
        );
        // Before OpenSSH 8.4 the program is only asked with a display (and without a terminal).
        if std::env::var_os("DISPLAY").is_none() {
            cmd.env("DISPLAY", ":0");
        }
    }
    // One pipe for both, so what `ssh` says of the forwards comes before `READY`.
    let (output, input) = std::io::pipe()?;
    cmd.stdout(input.try_clone()?).stderr(input);
    let spawned = process::spawn_tied(&mut cmd).context("ssh");
    // It holds the pipe's other end, which would keep it from ending with `ssh`.
    drop(cmd);
    let (child, tree) = spawned?;
    let said = Said::default();
    let heard = said.clone();
    let tunnel =
        Tunnel { address: local, child: Mutex::new(child), tree, used: Mutex::new(Instant::now()), said: said.clone() };
    let (tx, ready) = mpsc::channel();
    // Read to the end, for `ssh` never to block on it.
    let reader = std::thread::spawn(move || {
        let mut tx = Some(tx);
        for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line).trim().to_owned();
            if line == READY {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(());
                }
                continue;
            }
            if line.is_empty() || line.starts_with("Warning: Permanently added") {
                continue;
            }
            if taken(&line, local.port()) {
                // Dropped unsent: not ready.
                tx = None;
            }
            let mut said = lock(&heard);
            said.push_back(line);
            if said.len() > 20 {
                said.pop_front();
            }
        }
    });
    match ready.recv_timeout(OPEN) {
        Ok(()) => Ok(tunnel),
        Err(why) => {
            drop(tunnel);
            let _ = reader.join();
            let said: Vec<String> = lock(&said).drain(..).collect();
            if !said.is_empty() {
                bail!(said.join("\n"));
            }
            match why {
                mpsc::RecvTimeoutError::Timeout => bail!(timed_out(OPEN)),
                mpsc::RecvTimeoutError::Disconnected => bail!(t("db.ssh.ended")),
            }
        }
    }
}

/// Whether `ssh` says it can't listen on `port`.
fn taken(line: &str, port: u16) -> bool {
    line.starts_with(&format!("bind [127.0.0.1]:{port}:")) || line.ends_with(&format!("cannot listen to port: {port}"))
}

fn askpass() -> Result<std::path::PathBuf> {
    let dir = duolo_core::paths::Paths::discover()?.plugin_data().join(PLUGIN_ID);
    std::fs::create_dir_all(&dir)?;
    let (name, text) = ASKPASS;
    let file = dir.join(name);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(text) {
        // Made ready aside: another tunnel may open at the same time, and finds either none or one that runs.
        let aside = dir.join(format!("{}-{name}", uuid::Uuid::new_v4()));
        std::fs::write(&aside, text)?;
        #[cfg(unix)]
        std::fs::set_permissions(&aside, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        duolo_core::store::replace_file(&aside, &file)?;
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jump(host: &str) -> Ssh {
        Ssh { host: host.into(), port: None, user: None, key: None }
    }

    #[test]
    fn arguments_carry_only_what_is_set() {
        let args = arguments(&jump("bastion"), false, "f").unwrap();
        assert_eq!(args[args.len() - 2..], ["--", "bastion"]);
        assert!(args.iter().any(|a| a == "BatchMode=yes"), "nothing to answer a prompt with");
        assert!(!args.iter().any(|a| ["-p", "-l", "-i"].contains(&a.as_str())));
        let full = Ssh { port: Some(2222), user: Some("me".into()), key: Some("/k".into()), ..jump("bastion") };
        let args = arguments(&full, true, "f").unwrap();
        for pair in [["-p", "2222"], ["-l", "me"], ["-i", "/k"], ["-o", "PasswordAuthentication=no"]] {
            assert!(args.windows(2).any(|w| w == pair), "{pair:?}");
        }
        assert!(!args.iter().any(|a| a == "BatchMode=yes"));
    }

    #[test]
    fn the_secret_is_only_for_the_server_it_was_saved_for() {
        let plain = "user me\nhostname Bastion.example\nproxyusefdpass no\n";
        assert_eq!(asks(plain, false), Asks::Any);
        assert_eq!(asks(&format!("{plain}proxycommand none\n"), true), Asks::Any);
        for hop in ["proxyjump hop", "proxycommand nc %h %p"] {
            let settings = format!("{plain}{hop}\n");
            assert_eq!(asks(&settings, false), Asks::Password("me@bastion.example".into()));
            assert_eq!(asks(&settings, true), Asks::Key);
        }
        assert_eq!(asks("", false), Asks::Key, "not known, not told");
    }

    #[cfg(unix)]
    #[test]
    fn a_hop_on_the_way_gets_no_answer() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ask");
        std::fs::write(&file, ASKPASS.1).unwrap();
        let answers = |who: &str, question: &str| {
            let out = std::process::Command::new("sh")
                .arg(&file)
                .arg(question)
                .env("DUOLO_SSH_FOR", who)
                .env("DUOLO_SSH_SECRET", "s3 $x\\n")
                .output()
                .unwrap();
            assert_eq!(out.status.success(), out.stdout == b"s3 $x\\n\n", "{question}");
            out.status.success()
        };
        let mine = ["me@bastion's password: ", "(me@bastion) Password: "];
        let hops =
            ["me@hop's password: ", "(me@hop) (me@bastion) ", "Are you sure you want to continue (yes/no)? ", ""];
        for question in mine {
            assert!(
                answers("me@bastion", question) && answers("any", question) && !answers("", question),
                "{question}"
            );
        }
        for question in hops {
            assert!(!answers("me@bastion", question) && !answers("", question), "{question}");
        }
        for who in ["any", "me@bastion", ""] {
            assert!(answers(who, "Enter passphrase for key '/home/me/.ssh/id': "));
        }
    }

    #[test]
    fn only_its_own_port_matters() {
        for line in ["bind [127.0.0.1]:5432: Address already in use", "x: cannot listen to port: 5432"] {
            assert!(taken(line, 5432) && !taken(line, 543) && !taken(line, 32), "{line}");
        }
    }

    #[test]
    fn no_value_becomes_an_option_or_another_forward() {
        for host in ["-oProxyCommand=x", "", "a b"] {
            assert!(arguments(&jump(host), false, "f").is_err(), "{host}");
        }
        assert_eq!(forward(9, "db.internal", 5432).unwrap(), "127.0.0.1:9:[db.internal]:5432");
        assert_eq!(forward(9, "[::1]", 5432).unwrap(), "127.0.0.1:9:[::1]:5432");
        assert!(forward(9, "db]:1 x", 5432).is_err());
    }
}

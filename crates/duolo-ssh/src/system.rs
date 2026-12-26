//! The user's own `ssh`, with its config, agent, jump hosts and everything else it does.

use std::io::Read;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::proctree::ProcessTree;
use duolo_core::{t, tf, UserError};

use crate::ask::Asked;
use crate::{askpass, config, Connection, Handle, Request, Running, Said, Transport};
use crate::{ALIVE_EVERY, ALIVE_TRIES, CONNECT_TIMEOUT, PATIENCE};

/// The exit code `ssh` keeps for its own errors.
const SSH_FAILED: i32 = 255;

/// A command the config runs at each login, which `ssh` doesn't take together with one it is given.
pub(crate) const NO_COMMAND: &str = "RemoteCommand=none";

struct Ssh {
    name: String,
    /// What to type to forget a host's key.
    listed: String,
    said: Said,
    asked: Asked,
    child: Mutex<Option<(Child, ProcessTree)>>,
    exit: Mutex<Option<std::process::ExitStatus>>,
    /// Ends with the connection: `ssh` asks only while signing in.
    _askpass: askpass::Server,
    out_of_patience: std::sync::atomic::AtomicBool,
}

/// `ssh`'s arguments: what isn't about signing in and getting there is turned off, as this connection carries one
/// command's bytes.
pub(crate) fn args(request: &Request, attended: bool) -> Vec<String> {
    let mut args: Vec<String> = ["-T", "-C"].map(String::from).to_vec();
    let mut option = |option: String| args.extend(["-o".to_string(), option]);
    option(format!("ConnectTimeout={}", CONNECT_TIMEOUT.as_secs()));
    option(format!("ServerAliveInterval={}", ALIVE_EVERY.as_secs()));
    option(format!("ServerAliveCountMax={ALIVE_TRIES}"));
    // Forwards of the user's own terminals: a port taken by one of those would fail this.
    option("ClearAllForwardings=yes".into());
    option("PermitLocalCommand=no".into());
    option("RequestTTY=no".into());
    option(NO_COMMAND.into());
    // Shares a connection the user keeps open, but doesn't become one that stays.
    option("ControlMaster=no".into());
    option("LogLevel=ERROR".into());
    if !attended {
        option("BatchMode=yes".into());
    }
    args.extend(config::host_args(&request.target, request.config.as_deref()));
    args.push(request.command.clone());
    args
}

pub(crate) fn connect(request: &Request) -> Result<Connection, UserError> {
    let failed = |err: std::io::Error| UserError::SshFailed { host: request.name.clone(), detail: err.to_string() };
    let ssh = config::ssh_program().ok_or_else(|| UserError::SshMissing { host: request.name.clone() })?;
    let asked = Asked::new(request.ask.clone());
    let askpass = askpass::Server::start(asked.clone()).map_err(failed)?;
    let attended = asked.attended() && request.askpass.is_some();
    let mut cmd = duolo_core::process::command(ssh);
    cmd.args(args(request, attended));
    if let (true, Some(program)) = (attended, &request.askpass) {
        askpass.set(&mut cmd, program);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, tree) = duolo_core::process::spawn_tree(&mut cmd).map_err(failed)?;
    let (Some(input), Some(output), Some(mut errors)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(failed(std::io::ErrorKind::BrokenPipe.into()));
    };
    let said = Said::default();
    let (kept, mut log) = (said.clone(), crate::open_log(&request.log));
    thread::spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(n @ 1..) = errors.read(&mut buffer) {
            kept.add(log.as_mut(), &buffer[..n]);
        }
    });
    let port = request.target.port.unwrap_or(22);
    let running = Arc::new(Ssh {
        name: request.name.clone(),
        listed: crate::known_hosts::listed_as(&request.target.host, port),
        said,
        asked: asked.clone(),
        child: Mutex::new(Some((child, tree))),
        exit: Mutex::default(),
        _askpass: askpass,
        out_of_patience: false.into(),
    });
    let first = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (watched, spoke, cancel) = (Arc::downgrade(&running), first.clone(), request.cancel.clone());
    thread::spawn(move || {
        // Time the user takes to answer isn't the server's.
        let (mut waited, mut last) = (Duration::ZERO, Instant::now());
        loop {
            thread::sleep(Duration::from_millis(200));
            let Some(running) = watched.upgrade() else { return };
            if spoke.load(std::sync::atomic::Ordering::SeqCst) || running.exited().is_some() {
                return;
            }
            if !running.asked.is_open() {
                waited += last.elapsed();
            }
            last = Instant::now();
            if waited > PATIENCE {
                running.out_of_patience.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            // `ssh` doesn't hear that a notice was closed, and would go on to its next question after another one.
            if waited > PATIENCE || cancel.is_cancelled() || Asked::was(&running.asked.cancelled) {
                return running.end();
            }
        }
    });
    let output = Box::new(Noting { output, first });
    Ok(Connection { input: Box::new(input), output, handle: Handle { transport: Transport::System, running } })
}

/// Notes when the host said its first word: from then on `ssh` is through with signing in.
struct Noting<R> {
    output: R,
    first: Arc<std::sync::atomic::AtomicBool>,
}

impl<R: Read> Read for Noting<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.output.read(buffer)?;
        if n > 0 {
            self.first.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(n)
    }
}

impl Ssh {
    fn exited(&self) -> Option<std::process::ExitStatus> {
        let mut exit = self.exit.lock().unwrap_or_else(|p| p.into_inner());
        if exit.is_none() {
            if let Some((child, _)) = self.child.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                *exit = child.try_wait().ok().flatten();
            }
        }
        *exit
    }

    /// Waits a moment: its output ends just before it does.
    fn exit(&self) -> Option<std::process::ExitStatus> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match self.exited() {
                None if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                exit => return exit,
            }
        }
    }
}

impl Running for Ssh {
    fn end(&self) {
        let ended = self.child.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some((mut child, tree)) = ended {
            tree.kill(None, Duration::from_secs(1));
            let status = child.wait().ok();
            let mut exit = self.exit.lock().unwrap_or_else(|p| p.into_inner());
            *exit = exit.or(status);
        }
    }

    fn failure(&self) -> UserError {
        let exit = self.exit();
        // The rest of what it said is read by another thread.
        thread::sleep(Duration::from_millis(50));
        let host = self.name.clone();
        if Asked::was(&self.asked.cancelled) {
            return UserError::Cancelled;
        }
        if self.out_of_patience.load(std::sync::atomic::Ordering::SeqCst) {
            return UserError::SshUnreachable { host, detail: t("ssh.detailTimedOut") };
        }
        let said = self.said.text();
        match exit.and_then(|e| e.code()) {
            Some(SSH_FAILED) | None => explain(host, &said, &self.listed, self.asked.attended()),
            Some(code) => {
                UserError::SshFailed { host, detail: last_line(&said, &tf("ssh.detailExitCode", &[("code", &code)])) }
            }
        }
    }

    fn said(&self) -> String {
        self.said.text()
    }

    fn exit_code(&self) -> Option<u32> {
        self.exit()?.code().and_then(|code| u32::try_from(code).ok())
    }
}

impl Drop for Ssh {
    fn drop(&mut self) {
        self.end();
    }
}

/// The last line said that isn't blank.
fn last_line(said: &str, otherwise: &str) -> String {
    said.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or(otherwise).to_string()
}

/// The name a changed key is listed under, as `ssh` says it: its config may give the server another address, port or
/// alias than the one typed. Only what a name can hold, as the user is told to run a command with it.
fn listed_name(said: &str) -> Option<&str> {
    let name = said.lines().find_map(|line| line.trim().strip_prefix("Host key for ")?.split_once(" has changed"))?.0;
    let plain = |c: char| c.is_ascii_alphanumeric() || "[]:.-_%".contains(c);
    (!name.is_empty() && !name.starts_with('-') && name.chars().all(plain)).then_some(name)
}

/// What `ssh` failed on, by its messages: they are English on every system.
fn explain(host: String, said: &str, listed: &str, attended: bool) -> UserError {
    let has = |texts: &[&str]| texts.iter().any(|text| said.contains(text));
    let detail = last_line(said, &t("ssh.detailEnded"));
    if has(&["REMOTE HOST IDENTIFICATION HAS CHANGED", "REVOKED HOST KEY"]) {
        let place = said.lines().find(|l| l.contains("Offending") || l.contains("is marked as revoked"));
        let command = format!("ssh-keygen -R \"{}\"", listed_name(said).unwrap_or(listed));
        return UserError::SshHostKeyChanged { host, detail: place.unwrap_or(&detail).trim().to_string(), command };
    }
    if has(&["Permission denied", "Too many authentication failures", "Host key verification failed"]) {
        return match attended {
            true => UserError::SshRefused { host, detail },
            false => UserError::SshSignInNeeded { host },
        };
    }
    let unreachable = [
        "Could not resolve hostname",
        "Connection refused",
        "timed out",
        "No route to host",
        "Network is unreachable",
        "Network is down",
        "Host is down",
        "Connection closed",
        "Connection reset",
        "not responding",
        "Broken pipe",
    ];
    if has(&unreachable) {
        return UserError::SshUnreachable { host, detail };
    }
    UserError::SshFailed { host, detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_what_ssh_says() {
        let code = |said: &str, attended| explain("box".into(), said, "[box]:2222", attended).code();
        assert_eq!(code("me@box: Permission denied (publickey,password).\r\n", true), "sshRefused");
        assert_eq!(code("me@box: Permission denied (publickey,password).\r\n", false), "sshSignInNeeded");
        assert_eq!(code("Host key verification failed.\r\n", false), "sshSignInNeeded");
        for said in [
            "ssh: Could not resolve hostname nope: nodename nor servname provided, or not known",
            "ssh: connect to host box port 22: Connection refused",
            "kex_exchange_identification: read: Connection reset by peer",
            "Timeout, server box not responding.",
        ] {
            assert_eq!(code(said, true), "sshUnreachable", "{said}");
        }
        assert_eq!(code("Unable to negotiate with 10.0.0.5: no matching cipher found", true), "sshFailed");
        let changed = "@@@\n@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\n@@@\nOffending ED25519 key in \
                       /home/me/.ssh/known_hosts:7\nHost key verification failed.\n";
        let UserError::SshHostKeyChanged { detail, command, .. } = explain("box".into(), changed, "[box]:2222", true)
        else {
            panic!("not told");
        };
        assert_eq!(detail, "Offending ED25519 key in /home/me/.ssh/known_hosts:7");
        // The config's address, not the name typed; and nothing that could run something else.
        let told = |name: &str| {
            let said = format!("{changed}Host key for {name} has changed and you have requested strict checking.\r\n");
            match explain("box".into(), &said, "box", true) {
                UserError::SshHostKeyChanged { command, .. } => command,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(told("[10.0.0.5]:2222"), "ssh-keygen -R \"[10.0.0.5]:2222\"");
        assert_eq!(told("x\"; rm -rf ~; \""), "ssh-keygen -R \"box\"");
        assert_eq!(command, "ssh-keygen -R \"[box]:2222\"");
    }
}

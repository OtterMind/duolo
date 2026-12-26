//! SSH servers as remote hosts (docs/design/ssh-host.md): their ids, and starting `duolo serve --attach` on one. All of
//! it goes over one connection, so whoever types a one-time code types it once: a script says what the server is, takes
//! this build's `duolo` on its standard input when it isn't installed, and becomes it.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::UserError;
use duolo_ssh::{Cancel, Handle, Target};

use crate::wsl::{self, Libc};
use crate::{Error, Res};

/// The id a server has as a host.
pub fn host_id(target: &Target) -> String {
    format!("ssh:{target}")
}

/// Whether a host is a server over SSH: its agents go on when the desktop disconnects.
pub fn is_ssh(host: &str) -> bool {
    host.starts_with("ssh:")
}

const NEED: &str = "DUOLO-NEED ";
const FAILED: &str = "DUOLO-FAILED";
/// What a server that says nothing is given up on after, counted from the last sign of life. Starting the daemon takes
/// as long as its login shell does.
const SILENCE: Duration = Duration::from_secs(120);
/// The most a server's login scripts print before the script runs.
const NOISE_MAX: usize = 1 << 20;
const CHUNK: usize = 64 * 1024;

/// What runs on the server: one line without single quotes, which every login shell passes on whole (`csh` ends a
/// quote at a line break). It installs as `wsl::install_script` does; the newest three builds stay, as a daemon of the
/// one before may still run.
fn script(build: &str, replace: bool) -> String {
    let build = wsl::safe_build(build);
    let replace = if replace { " --replace" } else { "" };
    [
        &format!(r#"d="$HOME/.duolo/bin"; b="$d/{build}/duolo";"#),
        r#"if [ ! -x "$b" ]; then"#,
        r#"l=$(getconf GNU_LIBC_VERSION 2>/dev/null) || { l=unknown; ls /lib/ld-musl-* >/dev/null 2>&1 && l=musl; };"#,
        &format!(r#"echo; echo "{NEED}$(uname -s) $(uname -m) $l"; read -r n || exit 1;"#),
        r#"mkdir -p "$d" && t=$(mktemp -d "$d/.install-XXXXXX") && head -c "$n" >"$t/a" &&"#,
        r#"tar -xzf "$t/a" -C "$t" duolo && rm -f "$t/a" && chmod +x "$t/duolo" && "$t/duolo" --version >/dev/null &&"#,
        &format!(r#"rm -rf "$d/{build}" && mv "$t" "$d/{build}" ||"#),
        &format!(r#"{{ [ -n "$t" ] && rm -rf "$t"; echo; echo "{FAILED}"; exit 1; }};"#),
        r#"ls -1t "$d" | tail -n +4 | while read -r o; do"#,
        &format!(r#"[ "$o" = "{build}" ] || rm -rf "$d/$o"; done; fi;"#),
        &format!(r#"touch "$d/{build}"; exec "$b" serve --attach{replace}"#),
    ]
    .join(" ")
}

/// The command for the server's login shell, whichever that is.
pub fn command(build: &str, replace: bool) -> String {
    format!("/bin/sh -c '{}'", script(build, replace))
}

/// What [`duolo_command`] prints first on both outputs: anything before it is the login shell's own (a greeting in `.bashrc`).
const OUTPUT_STARTS: &str = "duolo: output starts";

/// Reads past what the login shell printed, up to where the output of [`duolo_command`] starts. False if it never does.
pub fn skip_greeting(output: &mut impl std::io::Read) -> std::io::Result<bool> {
    let marker = format!("{OUTPUT_STARTS}\n");
    let mut last = std::collections::VecDeque::with_capacity(marker.len());
    // A byte at a time, so nothing after the marker is taken; greetings are short.
    let mut byte = [0];
    loop {
        match output.read(&mut byte) {
            Ok(0) => return Ok(false),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
        if last.len() == marker.len() {
            last.pop_front();
        }
        last.push_back(byte[0]);
        if last.iter().eq(marker.as_bytes()) {
            return Ok(true);
        }
    }
}

/// What was said on the error output without the login shell's part; all of it when the command never started.
pub fn without_greeting(said: &str) -> &str {
    let after = said.split_once(OUTPUT_STARTS).map_or(said, |(_, after)| after);
    after.trim_start_matches(['\r', '\n'])
}

/// A `duolo` with `args` on the server, for the command line; exits with 127 when this build isn't installed there.
/// Its output comes after [`skip_greeting`].
pub fn duolo_command(build: &str, args: &[String]) -> String {
    let build = wsl::safe_build(build);
    // Quoted for `sh`, and once more as a whole for the login shell, which may be another kind.
    let args: Vec<String> = args.iter().map(|arg| format!("'{}'", arg.replace('\'', r"'\''"))).collect();
    let script = format!(
        r#"echo "{OUTPUT_STARTS}"; echo "{OUTPUT_STARTS}" >&2; b="$HOME/.duolo/bin/{build}/duolo"; [ -x "$b" ] || exit 127; exec "$b" {}"#,
        args.join(" ")
    );
    // Encoded, so no shell on the way reads anything into the text.
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(script);
    format!(r#"/bin/sh -c 'eval "$(echo {encoded} | base64 -d)"'"#)
}

/// Opens the login shell in `folder`, for a terminal window. No double quotes or `;` in it: it also goes through
/// `cmd.exe` and Windows Terminal, which read those as their own.
pub fn shell_command(folder: &str) -> String {
    use base64::Engine as _;
    let folder = base64::engine::general_purpose::STANDARD.encode(folder);
    format!(
        "/bin/sh -c 'set -f && IFS= && d=$(echo {folder}|base64 -d) && cd $d && unset IFS && set +f && exec $SHELL -l'"
    )
}

/// A server through with starting: what follows on both is the protocol.
pub struct Started {
    pub input: Box<dyn Write + Send>,
    pub output: BufReader<Box<dyn Read + Send>>,
}

impl std::fmt::Debug for Started {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Started")
    }
}

/// Ends a connection whose server fell silent, or that was given up.
struct Watch {
    /// The last sign of life; `None` while the server isn't waited for.
    alive: Arc<Mutex<Option<Instant>>>,
    done: Arc<AtomicBool>,
    silent: Arc<AtomicBool>,
}

impl Watch {
    fn start(handle: &Handle, cancel: &Cancel, silence: Duration) -> Self {
        let alive = Arc::new(Mutex::new(Some(Instant::now())));
        let watch = Self { alive, done: Arc::default(), silent: Arc::default() };
        let (alive, done, silent) = (watch.alive.clone(), watch.done.clone(), watch.silent.clone());
        let (handle, cancel) = (handle.clone(), cancel.clone());
        thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let last = *alive.lock().unwrap_or_else(|p| p.into_inner());
                if last.is_some_and(|last| last.elapsed() > silence) {
                    silent.store(true, Ordering::SeqCst);
                    return handle.end();
                }
                if cancel.is_cancelled() {
                    return handle.end();
                }
                thread::sleep(Duration::from_millis(200));
            }
        });
        watch
    }

    fn alive(&self) {
        *self.alive.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    }

    /// Not waiting for the server until it is [`Self::alive`] again.
    fn pause(&self) {
        *self.alive.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
    }
}

/// Sees a connection running [`command`] through to the protocol. `archive` gets the release archive of a file name, or
/// one built locally whatever the machine is (`any_machine`). `installing` is called before that. Cancelled, it ends the
/// connection, and an installation with it.
pub fn start(
    name: &str,
    build: &str,
    connection: duolo_ssh::Connection,
    cancel: &Cancel,
    any_machine: bool,
    installing: impl FnOnce(),
    archive: impl FnOnce(&str) -> Res<Vec<u8>>,
) -> Res<Started> {
    start_within(SILENCE, name, build, connection, cancel, any_machine, installing, archive)
}

#[allow(clippy::too_many_arguments)]
fn start_within(
    silence: Duration,
    name: &str,
    build: &str,
    connection: duolo_ssh::Connection,
    cancel: &Cancel,
    any_machine: bool,
    installing: impl FnOnce(),
    archive: impl FnOnce(&str) -> Res<Vec<u8>>,
) -> Res<Started> {
    let duolo_ssh::Connection { mut input, output, handle } = connection;
    let mut output = BufReader::new(output);
    let watch = Watch::start(&handle, cancel, silence);
    let ended = || -> Error {
        if cancel.is_cancelled() {
            return UserError::Cancelled.into();
        }
        match watch.silent.load(Ordering::SeqCst) {
            true => UserError::HostNotResponding { host: name.to_string() }.into(),
            false => handle.failure().into(),
        }
    };
    let mut once = Some((installing, archive));
    let mut heard = 0;
    loop {
        let mut line = Vec::new();
        let read = (&mut output).take(NOISE_MAX as u64).read_until(b'\n', &mut line);
        if !matches!(read, Ok(1..)) || heard > NOISE_MAX {
            handle.end();
            return Err(ended());
        }
        heard += line.len();
        watch.alive();
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end();
        if line == crate::DAEMON_READY {
            return Ok(Started { input, output });
        }
        if let Some(error) = line.strip_prefix(crate::DAEMON_REFUSED) {
            let error: Error = serde_json::from_str(error).unwrap_or_else(|_| Error::internal(error.to_string()));
            return Err(error.on_host(name));
        }
        let failed = |detail: String| UserError::WslInstallFailed { distro: name.to_string(), detail };
        if line == FAILED {
            let detail = match handle.failure() {
                UserError::SshFailed { detail, .. } => detail,
                other => other.to_string(),
            };
            return Err(failed(detail).into());
        }
        if let Some(machine) = line.strip_prefix(NEED) {
            let Some((installing, archive)) = once.take() else {
                return Err(Error::internal("asked for the archive twice".into()));
            };
            let file = match release_for(name, build, machine) {
                Err(UserError::HostUnsupported { .. }) if any_machine => String::new(),
                file => file?,
            };
            installing();
            // Downloading is this computer's doing: the server has nothing to say meanwhile.
            watch.pause();
            let bytes = archive(&file)?;
            if cancel.is_cancelled() {
                return Err(ended());
            }
            watch.alive();
            // One that gives up says why on its output, so a failed write isn't the reason.
            let _ = send(&mut input, &bytes, &watch);
        }
    }
}

fn send(input: &mut impl Write, bytes: &[u8], watch: &Watch) -> std::io::Result<()> {
    writeln!(input, "{}", bytes.len())?;
    for chunk in bytes.chunks(CHUNK) {
        input.write_all(chunk)?;
        watch.alive();
    }
    input.flush()
}

/// The release file for a server that is `machine`: `<system> <processor> <C library>`.
fn release_for(name: &str, build: &str, machine: &str) -> Result<String, UserError> {
    let mut words = machine.splitn(3, ' ');
    let mut word = || words.next().unwrap_or_default().trim().to_string();
    let (os, arch, libc) = (word(), word(), word());
    let host = name.to_string();
    let file = Some(&os).filter(|os| *os == "Linux").and_then(|_| wsl::release_file(build, &arch));
    let file = file.ok_or(UserError::HostUnsupported { host: host.clone(), os, arch })?;
    match Libc::read(Some(&libc)) {
        Libc::Musl => Err(UserError::WslNoGlibc { distro: host }),
        Libc::Glibc(version) if wsl::older(&version, wsl::MIN_GLIBC) => {
            Err(UserError::WslGlibcTooOld { distro: host, version, needed: wsl::MIN_GLIBC.to_string() })
        }
        _ => Ok(file),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_passes_through_any_login_shell() {
        let command = command("1.2.3", false);
        let script = command.strip_prefix("/bin/sh -c '").and_then(|c| c.strip_suffix('\'')).unwrap();
        assert!(!script.replace("[ ! -x", "").contains(['\'', '\n', '!']));
        assert!(script.ends_with("serve --attach"));
        assert!(!super::script("1\"; reboot; \"", true).contains("; reboot"));
        assert!(super::script("1.2.3", true).ends_with("serve --attach --replace"));
    }

    /// A server that asks for the archive and then says nothing more: the connection, and whether it was ended.
    fn mute_server() -> (duolo_ssh::Connection, std::sync::mpsc::Receiver<()>) {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut far = listener.accept().unwrap().0;
        writeln!(far, "Welcome\n{NEED}Linux x86_64 glibc 2.35").unwrap();
        let (tx, ended) = std::sync::mpsc::channel();
        let end = near.try_clone().unwrap();
        let connection = duolo_ssh::Connection::stand_in(near.try_clone().unwrap(), near, move || {
            let _ = end.shutdown(std::net::Shutdown::Both);
            let _ = tx.send(());
        });
        // Takes everything until the connection ends.
        thread::spawn(move || std::io::copy(&mut far, &mut std::io::sink()));
        (connection, ended)
    }

    /// A server that hangs while unpacking is given up on, however long the download before it took.
    #[test]
    fn a_server_silent_after_the_upload_is_given_up_on() {
        let (connection, ended) = mute_server();
        let silence = Duration::from_millis(300);
        let slow = |_: &str| {
            thread::sleep(Duration::from_millis(900));
            assert!(ended.try_recv().is_err(), "ended while downloading");
            Ok(vec![0; 100])
        };
        let result = start_within(silence, "box", "1.2.3", connection, &Cancel::default(), false, || {}, slow);
        assert_eq!(result.unwrap_err().code(), "hostNotResponding");
    }

    /// Removing a server ends its installation, whether that is downloading or on the server.
    #[test]
    fn giving_up_ends_an_installation() {
        for downloading in [true, false] {
            let (connection, ended) = mute_server();
            let cancel = Cancel::default();
            let given_up = cancel.clone();
            let archive = |_: &str| {
                if downloading {
                    given_up.cancel();
                    ended.recv_timeout(Duration::from_secs(5)).expect("ended at once");
                } else {
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(300));
                        given_up.cancel();
                    });
                }
                Ok(vec![0; 100])
            };
            let result = start("box", "1.2.3", connection, &cancel, false, || {}, archive);
            assert_eq!(result.unwrap_err().code(), "cancelled");
        }
    }

    #[test]
    fn picks_the_file_for_the_server_or_says_why_not() {
        let code = |machine: &str| release_for("box", "1.2.3", machine).map_err(|e| e.code());
        assert_eq!(code("Linux x86_64 glibc 2.35").unwrap(), "duolo-1.2.3-linux-x86_64.tar.gz");
        assert_eq!(code("Linux aarch64 unknown").unwrap(), "duolo-1.2.3-linux-aarch64.tar.gz");
        assert_eq!(code("Linux x86_64 glibc 2.27"), Err("wslGlibcTooOld"));
        assert_eq!(code("Linux x86_64 musl"), Err("wslNoGlibc"));
        assert_eq!(code("Linux riscv64 glibc 2.39"), Err("hostUnsupported"));
        assert_eq!(code("FreeBSD amd64 unknown"), Err("hostUnsupported"));
    }

    #[cfg(unix)]
    #[test]
    fn a_terminal_opens_in_any_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap().join("a  b * $x 世界");
        std::fs::create_dir(&folder).unwrap();
        let command = shell_command(&folder.display().to_string());
        assert!(!command.contains(['"', ';']));
        let shell = dir.path().join("shell");
        std::fs::write(&shell, "#!/bin/sh\npwd\n").unwrap();
        std::fs::set_permissions(&shell, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let output =
            std::process::Command::new("/bin/sh").args(["-c", &command]).env("SHELL", &shell).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), folder.display().to_string());
    }

    /// Arguments arrive as they were given, whatever is in them.
    #[cfg(unix)]
    #[test]
    fn arguments_reach_the_servers_duolo_whole() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join(".duolo/bin/1.2.3");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("duolo"), "#!/bin/sh\nfor a; do printf '<%s>' \"$a\"; done\n").unwrap();
        std::fs::set_permissions(bin.join("duolo"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let args = ["send", "3", "it's $HOME `x` \"q\" \\ !!\nline two 世界"].map(String::from);
        let run = |build: &str| {
            let command = duolo_command(build, &args);
            std::process::Command::new("/bin/sh").args(["-c", &command]).env("HOME", home.path()).output().unwrap()
        };
        let greeted = [b"Welcome! duolo: out".as_slice(), &run("1.2.3").stdout].concat();
        let (mut output, mut printed) = (greeted.as_slice(), String::new());
        assert!(skip_greeting(&mut output).unwrap());
        std::io::Read::read_to_string(&mut output, &mut printed).unwrap();
        assert!(!skip_greeting(&mut b"Welcome!\n".as_slice()).unwrap());
        assert_eq!(printed, args.iter().map(|a| format!("<{a}>")).collect::<String>());
        assert_eq!(run("9.9.9").status.code(), Some(127));
        let said = [b"to dev\n".as_slice(), &run("1.2.3").stderr, b"a warning\n"].concat();
        assert_eq!(without_greeting(&String::from_utf8_lossy(&said)), "a warning\n");
        assert_eq!(without_greeting("Permission denied\n"), "Permission denied\n");
    }
}

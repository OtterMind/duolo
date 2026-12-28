//! The desktop's remote hosts from the command line (docs/design/wsl-host.md, section 10). A task on one is written
//! `wsl:<distro>/<number>` or `ssh:<server>/<number>`, as `duolo status` and `duolo ls` show it: a command for one runs
//! as the same command of the `duolo` the desktop installed there, with the host's own number, so the dispatch bot
//! (which works through these commands on the desktop) sees and drives remote tasks like its own.

use std::ffi::OsString;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use duolo_core::Paths;
use duolo_host::hosts::{HostsFile, Launch};
use serde_json::Value;

/// Commands whose first argument is a task.
const TASK_COMMANDS: [&str; 6] = ["send", "answer", "close", "rename", "diff", "log"];
/// How long `status` and `ls` wait for a host: a stopped distro takes a few seconds to start.
const ASK_TIMEOUT: Duration = Duration::from_secs(30);
/// How long they wait for a server to be connected and its login shell to be through. One that is off doesn't answer at
/// all, and holds up what is shown of this computer's.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// The hosts' ids start with one of these.
const KINDS: [&str; 2] = ["wsl:", "ssh:"];

/// `wsl:<distro>/<number>` or `ssh:<server>/<number>` as the host's id and the number there.
pub fn parse_ref(text: &str) -> Option<(&str, u64)> {
    let (host, id) = text.rsplit_once('/')?;
    KINDS.iter().find(|kind| host.strip_prefix(**kind).is_some_and(|name| !name.is_empty()))?;
    Some((host, id.parse().ok()?))
}

pub fn remote_ref(host: &str, id: u64) -> String {
    format!("{host}/{id}")
}

/// When `args` (program name first) are a command for a task on a remote host: the host and the same arguments with
/// the host's own number, to run there.
pub fn forwarded(args: &[OsString]) -> Option<(String, Vec<OsString>)> {
    let text: Vec<&str> = args.iter().map(|a| a.to_str().unwrap_or("")).collect();
    let command = text.iter().skip(1).position(|a| !a.starts_with('-') && *a != crate::CLI_ARG)? + 1;
    let at = if TASK_COMMANDS.contains(&text[command]) {
        Some(command + 1).filter(|&i| i < text.len() && parse_ref(text[i]).is_some())
    } else {
        None
    }
    // `duolo report … --task wsl:Ubuntu/12`
    .or_else(|| {
        text.iter()
            .position(|a| *a == "--task" || *a == "-t")
            .map(|i| i + 1)
            .filter(|&i| i < text.len() && parse_ref(text[i]).is_some())
    })?;
    let (host, id) = parse_ref(text[at])?;
    let mut out: Vec<OsString> = args[command..].to_vec();
    out[at - command] = id.to_string().into();
    Some((host.to_string(), out))
}

/// The ids of the desktop's hosts (`hosts.json`) that have a `duolo` of their own to ask.
pub fn remote_hosts(paths: &Paths) -> Vec<String> {
    let file = HostsFile::load(paths).unwrap_or_default();
    let asked = |launch: &Launch| matches!(launch, Launch::Wsl { .. } | Launch::Ssh { .. });
    file.hosts.into_iter().filter(|h| asked(&h.launch)).map(|h| h.id).collect()
}

/// Asks every host at once, in their order: one that can't be reached takes a while to tell.
pub fn ask_all(hosts: &[String], args: &[&str]) -> Vec<Result<String, String>> {
    std::thread::scope(|scope| {
        let asking: Vec<_> = hosts.iter().map(|host| scope.spawn(|| output_of(host, args))).collect();
        asking.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("panicked".into()))).collect()
    })
}

/// `duolo` with `args` on a server, over a connection of its own. Nobody is asked anything: a server that wants a
/// password every time can only be used from the desktop.
fn connect(host: &str, args: &[OsString], cancel: duolo_ssh::Cancel) -> anyhow::Result<duolo_ssh::Connection> {
    let entry = Paths::discover().ok().and_then(|paths| HostsFile::load(&paths).ok());
    let entry = entry.and_then(|file| file.hosts.into_iter().find(|h| h.id == host));
    let (target, mode) = match entry.map(|e| e.launch) {
        Some(Launch::Ssh { target, mode }) => (target, mode),
        // Named by the user: only hosts of the desktop's have a `duolo` to run.
        _ => return Err(duolo_core::UserError::HostNotConnected { host: host.to_string() }.into()),
    };
    let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let request = duolo_ssh::Request {
        target: duolo_ssh::Target::parse(&target)?,
        name: host.to_string(),
        mode,
        config: std::env::var_os(duolo_host::hosts::SSH_CONFIG).map(PathBuf::from),
        command: duolo_host::ssh::duolo_command(duolo_host::rpc::build(), &args),
        ask: Arc::new(duolo_ssh::Nobody),
        cancel,
        log: None,
        askpass: None,
    };
    Ok(duolo_ssh::connect(&request)?)
}

/// Runs the command on a server, its output as it comes, and gives its exit code.
fn run_over_ssh(host: &str, args: &[OsString]) -> anyhow::Result<Option<i32>> {
    let duolo_ssh::Connection { mut input, mut output, handle } = connect(host, args, duolo_ssh::Cancel::default())?;
    if std::io::stdin().is_terminal() {
        drop(input);
    } else {
        // What is piped in goes there; the command may end without reading it.
        std::thread::spawn(move || std::io::copy(&mut std::io::stdin().lock(), &mut input));
    }
    let started = duolo_host::ssh::skip_greeting(&mut output)?;
    // One that only reads ends with its reader; one that changes something is heard to its end.
    let only_reads = args.first().is_some_and(|command| command == "diff" || command == "log");
    let copied = std::io::copy(&mut output, &mut crate::output::Stdout { fails: only_reads });
    if only_reads && crate::output::closed() {
        return Ok(Some(0));
    }
    copied?;
    let code = handle.exit_code().and_then(|code| i32::try_from(code).ok());
    if !started && code.is_none_or(|code| code == SSH_FAILED) {
        return Err(handle.failure().into());
    }
    let said = handle.said();
    let said = duolo_host::ssh::without_greeting(&said);
    eprint!("{said}");
    if code == Some(SSH_FAILED) && said.trim().is_empty() {
        // Nor does `ssh` always say that it lost the connection.
        let detail = duolo_core::t("ssh.detailEnded");
        return Err(duolo_core::UserError::SshFailed { host: host.to_string(), detail }.into());
    }
    if code.is_none() {
        // Its output may have stopped halfway.
        return Err(handle.failure().into());
    }
    Ok(code)
}

/// `ssh` exits with this for errors of its own.
const SSH_FAILED: i32 = 255;

/// `wsl.exe` (a stand-in in debug builds' tests, `DUOLO_TEST_WSL_EXE`).
fn wsl_exe() -> anyhow::Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(fake) = std::env::var_os("DUOLO_TEST_WSL_EXE") {
        return Ok(fake.into());
    }
    Ok(duolo_host::hosts::wsl_exe()?)
}

/// `duolo` with `args` in the distro of a WSL host: the one the desktop installed there for this build.
fn command_in(host: &str, args: &[OsString]) -> anyhow::Result<Command> {
    let distro = host.trim_start_matches("wsl:");
    // 127 when it isn't there, whatever the distro's shell says.
    let script =
        format!(r#"p="$HOME/.duolo/bin/{}/duolo"; [ -x "$p" ] || exit 127; exec "$p" "$@""#, duolo_host::rpc::build());
    let mut cmd = duolo_core::process::command(wsl_exe()?);
    cmd.args(["-d", distro, "--exec", "/bin/sh", "-c", &script, "duolo"]).args(args).env("WSL_UTF8", "1");
    Ok(cmd)
}

/// Runs the command on the host, its output as it comes, and exits as it did.
pub fn run_in(host: &str, args: &[OsString]) -> anyhow::Result<ExitCode> {
    let code = match duolo_host::ssh::is_ssh(host) {
        true => run_over_ssh(host, args)?,
        false => command_in(host, args)?.status()?.code(),
    };
    Ok(match code {
        Some(0) => ExitCode::SUCCESS,
        // 127: the host has no `duolo` of this build (the desktop installs it when it connects).
        Some(127) => {
            eprintln!("duolo: {}", duolo_core::tf("cli.hostNotReady", &[("host", &host)]));
            ExitCode::FAILURE
        }
        Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        None => ExitCode::FAILURE,
    })
}

/// What the command printed on the host, or why it couldn't run.
pub fn output_of(host: &str, args: &[&str]) -> Result<String, String> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    if duolo_host::ssh::is_ssh(host) {
        return output_over_ssh(host, &args);
    }
    let mut cmd = command_in(host, &args).map_err(|e| e.to_string())?;
    cmd.stdin(Stdio::null());
    let output = duolo_core::process::output_tree_within(&mut cmd, ASK_TIMEOUT).map_err(|e| e.to_string())?;
    if !output.status.success() {
        let text = duolo_host::wsl::decode(&output.stderr);
        return Err(text.lines().last().unwrap_or("").trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn output_over_ssh(host: &str, args: &[OsString]) -> Result<String, String> {
    let cancel = duolo_ssh::Cancel::default();
    let (spoke, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (spoken, over, giving_up) = (spoke.clone(), done.clone(), cancel.clone());
    let since = Instant::now();
    std::thread::spawn(move || {
        while !over.load(Ordering::SeqCst) {
            let limit = if spoken.load(Ordering::SeqCst) { ASK_TIMEOUT } else { CONNECT_TIMEOUT };
            if since.elapsed() > limit {
                return giving_up.cancel();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let result = ask_over_ssh(host, args, &cancel, &spoke);
    done.store(true, Ordering::SeqCst);
    result.map_err(|err| match cancel.is_cancelled() {
        true => {
            let detail = duolo_core::t("ssh.detailTimedOut");
            let late = duolo_core::UserError::SshUnreachable { host: host.to_string(), detail };
            duolo_core::error::describe(&late.into())
        }
        false => duolo_core::error::describe(&err),
    })
}

/// What the command printed on a server; `spoke` is set once it is connected and the login shell is through.
fn ask_over_ssh(
    host: &str,
    args: &[OsString],
    cancel: &duolo_ssh::Cancel,
    spoke: &AtomicBool,
) -> anyhow::Result<String> {
    let duolo_ssh::Connection { input, mut output, handle } = connect(host, args, cancel.clone())?;
    drop(input);
    // Connected, only this ends it.
    let (ending, cancelled, over) = (handle.clone(), cancel.clone(), Arc::new(AtomicBool::new(false)));
    let watched = over.clone();
    std::thread::spawn(move || {
        while !watched.load(Ordering::SeqCst) {
            if cancelled.is_cancelled() {
                return ending.end();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let mut printed = String::new();
    let read = duolo_host::ssh::skip_greeting(&mut output).and_then(|_| {
        spoke.store(true, Ordering::SeqCst);
        output.read_to_string(&mut printed)
    });
    over.store(true, Ordering::SeqCst);
    read?;
    match handle.exit_code() {
        Some(0) => Ok(printed),
        Some(127) => anyhow::bail!(duolo_core::tf("cli.hostNotReady", &[("host", &host)])),
        _ => Err(handle.failure().into()),
    }
}

/// A host's `duolo status --json` in this computer's terms: its projects and tasks named `<host>/…` and
/// marked with their host, to put next to this computer's.
pub fn remote_projects(host: &str, status: &Value) -> Vec<Value> {
    let mut projects = status["projects"].as_array().cloned().unwrap_or_default();
    for project in &mut projects {
        if let Some(id) = project["id"].as_str().map(|id| format!("{host}/{id}")) {
            project["id"] = id.into();
        }
        project["host"] = host.into();
        for task in project["tasks"].as_array_mut().into_iter().flatten() {
            if let Some(id) = task["id"].as_u64() {
                task["id"] = remote_ref(host, id).into();
            }
        }
    }
    projects
}

/// A host's `duolo status` or `duolo ls` text with its task numbers written `#<host>/<number>`.
pub fn remote_text(host: &str, text: &str) -> String {
    text.lines()
        .map(|line| {
            let indent = line.len() - line.trim_start().len();
            let rest = &line[indent..];
            let digits = rest.strip_prefix('#').map(|r| r.chars().take_while(char::is_ascii_digit).count());
            match digits {
                Some(n) if n > 0 => format!("{}#{host}/{}\n", &line[..indent], &rest[1..]),
                _ => format!("{line}\n"),
            }
        })
        .collect()
}

/// The first item of a plan (`duolo plan propose`) that names a remote host's project or task, if any.
pub fn plan_item_on_host(plan: &str) -> Option<String> {
    let plan: Value = serde_json::from_str(plan).ok()?;
    plan["items"].as_array()?.iter().find_map(|item| {
        ["project", "task"].iter().find_map(|key| {
            item[key].as_str().filter(|v| KINDS.iter().any(|kind| v.starts_with(kind))).map(String::from)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn reads_task_refs() {
        assert_eq!(parse_ref("wsl:Ubuntu/12"), Some(("wsl:Ubuntu", 12)));
        assert_eq!(parse_ref("wsl:Ubuntu-24.04/3"), Some(("wsl:Ubuntu-24.04", 3)));
        assert_eq!(parse_ref("12"), None);
        assert_eq!(parse_ref("wsl:/12"), None);
        assert_eq!(parse_ref("wsl:Ubuntu/x"), None);
        assert_eq!(parse_ref("ssh:me@box:2222/3"), Some(("ssh:me@box:2222", 3)));
        assert_eq!(parse_ref("shop/3"), None);
        assert_eq!(remote_ref("wsl:Ubuntu", 12), "wsl:Ubuntu/12");
    }

    #[test]
    fn forwards_commands_for_remote_tasks_only() {
        let (host, rest) = forwarded(&args(&["duolo", "send", "wsl:Ubuntu/12", "go", "on"])).unwrap();
        assert_eq!(host, "wsl:Ubuntu");
        assert_eq!(rest, args(&["send", "12", "go", "on"]));
        let (_, rest) = forwarded(&args(&["duolo", "report", "done", "all good", "--task", "wsl:Ubuntu/4"])).unwrap();
        assert_eq!(rest, args(&["report", "done", "all good", "--task", "4"]));
        // A message that mentions a remote task isn't one.
        assert_eq!(forwarded(&args(&["duolo", "send", "3", "see wsl:Ubuntu/12"])), None);
        assert_eq!(forwarded(&args(&["duolo", "send", "3", "hi"])), None);
        assert_eq!(forwarded(&args(&["duolo", "status"])), None);
    }

    #[test]
    fn plans_for_a_host_are_told_apart() {
        let plan = r#"{"title":"x","items":[{"title":"a","project":"shop","prompt":"p"},{"title":"b","project":"wsl:Ubuntu/shop","prompt":"p"}]}"#;
        assert_eq!(plan_item_on_host(plan).as_deref(), Some("wsl:Ubuntu/shop"));
        assert_eq!(plan_item_on_host(r#"{"items":[{"task":"wsl:Ubuntu/3"}]}"#).as_deref(), Some("wsl:Ubuntu/3"));
        assert_eq!(plan_item_on_host(r#"{"items":[{"task":3,"project":"shop"}]}"#), None);
    }

    #[test]
    fn names_a_hosts_tasks_its_way() {
        let status = serde_json::json!({ "projects": [{ "id": "shop", "tasks": [{ "id": 3, "title": "Fix" }] }] });
        let projects = remote_projects("wsl:Ubuntu", &status);
        assert_eq!(projects[0]["id"], "wsl:Ubuntu/shop");
        assert_eq!(projects[0]["host"], "wsl:Ubuntu");
        assert_eq!(projects[0]["tasks"][0]["id"], "wsl:Ubuntu/3");
        let text = "shop  /home/me/shop\n  #3    Fix the cart  writing\n  not a #4 task\n";
        assert_eq!(
            remote_text("wsl:Ubuntu", text),
            "shop  /home/me/shop\n  #wsl:Ubuntu/3    Fix the cart  writing\n  not a #4 task\n"
        );
    }
}

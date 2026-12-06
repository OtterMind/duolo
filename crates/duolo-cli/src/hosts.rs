//! The desktop's WSL hosts from the command line (docs/design/wsl-host.md, section 10). A task on one is written
//! `wsl:<distro>/<number>`, as `duolo status` and `duolo ls` show it: a command for one runs as the same command of the
//! `duolo` the desktop installed in that distro, with the distro's own number, so the dispatch bot (which works through
//! these commands on the desktop) sees and drives WSL tasks like its own.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use duolo_core::Paths;
use duolo_host::hosts::{HostsFile, Launch};
use serde_json::Value;

/// Commands whose first argument is a task.
const TASK_COMMANDS: [&str; 6] = ["send", "answer", "close", "rename", "diff", "log"];
/// How long `status` and `ls` wait for a host: a stopped distro takes a few seconds to start.
const ASK_TIMEOUT: Duration = Duration::from_secs(30);

/// `wsl:<distro>/<number>` as the distro and the number there.
pub fn parse_ref(text: &str) -> Option<(&str, u64)> {
    let (distro, id) = text.strip_prefix("wsl:")?.rsplit_once('/')?;
    (!distro.is_empty()).then_some(())?;
    Some((distro, id.parse().ok()?))
}

pub fn remote_ref(distro: &str, id: u64) -> String {
    format!("wsl:{distro}/{id}")
}

/// When `args` (program name first) are a command for a task on a WSL host: the distro and the same arguments with
/// the distro's own number, to run there.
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
    let (distro, id) = parse_ref(text[at])?;
    let mut out: Vec<OsString> = args[command..].to_vec();
    out[at - command] = id.to_string().into();
    Some((distro.to_string(), out))
}

/// The distros the desktop runs as hosts (`hosts.json`); none without WSL hosts, and off Windows.
pub fn wsl_hosts(paths: &Paths) -> Vec<String> {
    let file = HostsFile::load(paths).unwrap_or_default();
    file.hosts
        .into_iter()
        .filter_map(|h| match h.launch {
            Launch::Wsl { distro } => Some(distro),
            _ => None,
        })
        .collect()
}

/// `wsl.exe` (a stand-in in debug builds' tests, `DUOLO_TEST_WSL_EXE`).
fn wsl_exe() -> anyhow::Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(fake) = std::env::var_os("DUOLO_TEST_WSL_EXE") {
        return Ok(fake.into());
    }
    Ok(duolo_host::hosts::wsl_exe()?)
}

/// `duolo` with `args` in `distro`: the one the desktop installed there for this build.
fn command_in(distro: &str, args: &[OsString]) -> anyhow::Result<Command> {
    // 127 when it isn't there, whatever the distro's shell says.
    let script =
        format!(r#"p="$HOME/.duolo/bin/{}/duolo"; [ -x "$p" ] || exit 127; exec "$p" "$@""#, duolo_host::rpc::build());
    let mut cmd = duolo_core::process::command(wsl_exe()?);
    cmd.args(["-d", distro, "--exec", "/bin/sh", "-c", &script, "duolo"]).args(args).env("WSL_UTF8", "1");
    Ok(cmd)
}

/// Runs the command in the distro, its output as it comes, and exits as it did.
pub fn run_in(distro: &str, args: &[OsString]) -> anyhow::Result<ExitCode> {
    let status = command_in(distro, args)?.status()?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        // 127: the distro has no `duolo` of this build (the desktop installs it when it connects).
        Some(127) => {
            eprintln!("duolo: {}", duolo_core::tf("cli.hostNotReady", &[("host", &format!("wsl:{distro}"))]));
            ExitCode::FAILURE
        }
        Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        None => ExitCode::FAILURE,
    })
}

/// What the command printed in the distro, or why it couldn't run.
pub fn output_of(distro: &str, args: &[&str]) -> Result<String, String> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let mut cmd = command_in(distro, &args).map_err(|e| e.to_string())?;
    cmd.stdin(Stdio::null());
    let output = duolo_core::process::output_tree_within(&mut cmd, ASK_TIMEOUT).map_err(|e| e.to_string())?;
    if !output.status.success() {
        let text = duolo_host::wsl::decode(&output.stderr);
        return Err(text.lines().last().unwrap_or("").trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A host's `duolo status --json` in this computer's terms: its projects and tasks named `wsl:<distro>/…` and
/// marked with their host, to put next to this computer's.
pub fn remote_projects(distro: &str, status: &Value) -> Vec<Value> {
    let mut projects = status["projects"].as_array().cloned().unwrap_or_default();
    for project in &mut projects {
        if let Some(id) = project["id"].as_str().map(|id| format!("wsl:{distro}/{id}")) {
            project["id"] = id.into();
        }
        project["host"] = format!("wsl:{distro}").into();
        for task in project["tasks"].as_array_mut().into_iter().flatten() {
            if let Some(id) = task["id"].as_u64() {
                task["id"] = remote_ref(distro, id).into();
            }
        }
    }
    projects
}

/// A host's `duolo status` or `duolo ls` text with its task numbers written `#wsl:<distro>/<number>`.
pub fn remote_text(distro: &str, text: &str) -> String {
    text.lines()
        .map(|line| {
            let indent = line.len() - line.trim_start().len();
            let rest = &line[indent..];
            let digits = rest.strip_prefix('#').map(|r| r.chars().take_while(char::is_ascii_digit).count());
            match digits {
                Some(n) if n > 0 => format!("{}#wsl:{distro}/{}\n", &line[..indent], &rest[1..]),
                _ => format!("{line}\n"),
            }
        })
        .collect()
}

/// The first item of a plan (`duolo plan propose`) that names a WSL host's project or task, if any.
pub fn plan_item_on_host(plan: &str) -> Option<String> {
    let plan: Value = serde_json::from_str(plan).ok()?;
    plan["items"].as_array()?.iter().find_map(|item| {
        ["project", "task"]
            .iter()
            .find_map(|key| item[key].as_str().filter(|v| v.starts_with("wsl:")).map(String::from))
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
        assert_eq!(parse_ref("wsl:Ubuntu/12"), Some(("Ubuntu", 12)));
        assert_eq!(parse_ref("wsl:Ubuntu-24.04/3"), Some(("Ubuntu-24.04", 3)));
        assert_eq!(parse_ref("12"), None);
        assert_eq!(parse_ref("wsl:/12"), None);
        assert_eq!(parse_ref("wsl:Ubuntu/x"), None);
        assert_eq!(remote_ref("Ubuntu", 12), "wsl:Ubuntu/12");
    }

    #[test]
    fn forwards_commands_for_remote_tasks_only() {
        let (distro, rest) = forwarded(&args(&["duolo", "send", "wsl:Ubuntu/12", "go", "on"])).unwrap();
        assert_eq!(distro, "Ubuntu");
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
        let projects = remote_projects("Ubuntu", &status);
        assert_eq!(projects[0]["id"], "wsl:Ubuntu/shop");
        assert_eq!(projects[0]["host"], "wsl:Ubuntu");
        assert_eq!(projects[0]["tasks"][0]["id"], "wsl:Ubuntu/3");
        let text = "shop  /home/me/shop\n  #3    Fix the cart  writing\n  not a #4 task\n";
        assert_eq!(
            remote_text("Ubuntu", text),
            "shop  /home/me/shop\n  #wsl:Ubuntu/3    Fix the cart  writing\n  not a #4 task\n"
        );
    }
}

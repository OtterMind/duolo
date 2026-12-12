//! Feature requests and bug reports from inside Duolo (docs/feedback.md): a built-in plugin. The user writes a
//! sentence; with a signed-in `gh` it becomes an issue on Duolo's GitHub repository from the user's own account,
//! and otherwise its window (`app/src/plugins/feedback/`) opens GitHub's new-issue page in the browser with it
//! filled in. Whoever follows the issue hears from GitHub when a release fixes it (`scripts/ci/fixed-issues.mjs`).
//! The commands below run as jobs, as `gh` waits on GitHub.

pub const PLUGIN_ID: &str = "duolo.feedback";

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use duolo_core::github::Gh;
use duolo_plugin_api::protocol::{CommandRunParams, ErrorCode, InitializeResult};
use duolo_plugin_api::{HostApi, Job, NativeEntry, NativePlugin, PluginError};
use serde_json::{json, Value};

/// Where feedback goes.
const OWNER: &str = "OtterMind";
const NAME: &str = "duolo";
/// Less than the host waits for a call, so a stuck network is the user's error (`ghTimedOut`).
const GH_TIMEOUT: Duration = Duration::from_secs(20);
/// Who `gh` is signed in as: the window waits on it before it can send.
const QUICK: Duration = Duration::from_secs(10);

const COMMANDS: &[&str] = &["status", "submit"];

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry { id: PLUGIN_ID.into(), manifest: None, make: Arc::new(|| Box::new(Feedback)) }
}

struct Feedback;

impl NativePlugin for Feedback {
    fn activate(&mut self, _host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        Ok(InitializeResult {
            commands: COMMANDS.iter().map(|c| c.to_string()).collect(),
            hooks: vec![],
            events: vec![],
        })
    }

    fn command_job(&mut self, params: &CommandRunParams) -> Option<Job> {
        let command = params.command.clone();
        let args = params.args.first().cloned().unwrap_or_else(|| "{}".into());
        Some(Box::new(move || {
            let args: Value =
                serde_json::from_str(&args).map_err(|e| PluginError::new(ErrorCode::InvalidParams, e.to_string()))?;
            run(&command, &args)
        }))
    }
}

fn run(command: &str, args: &Value) -> Result<Value, PluginError> {
    let arg = |name: &str| args.get(name).and_then(Value::as_str).unwrap_or_default().trim().to_string();
    match command {
        "status" => Ok(status()),
        "submit" => submit(&arg("title"), &arg("body")).map_err(user_error),
        other => Err(PluginError::new(ErrorCode::UnknownMethod, other)),
    }
}

/// The reason in the user's language: the window shows it as it is.
fn user_error(err: anyhow::Error) -> PluginError {
    PluginError::new(ErrorCode::CommandFailed, duolo_core::error::describe(&err))
}

fn repo() -> String {
    format!("{OWNER}/{NAME}")
}

fn gh() -> Result<Gh> {
    Ok(Gh::find()?.within(GH_TIMEOUT))
}

/// Where `gh` runs: it is told the repository, so any folder does.
fn workdir() -> PathBuf {
    duolo_core::process::home_dir()
}

/// `{ repo, account, about }`: where feedback goes (`owner/name`), the GitHub login of a signed-in `gh` (null
/// without one: the window opens GitHub in the browser instead), and what every issue carries about this computer.
fn status() -> Value {
    let account = gh()
        .and_then(|gh| gh.within(QUICK).run(&workdir(), &["api", "user", "--jq", ".login"]))
        .ok()
        .filter(|login| !login.is_empty());
    json!({ "repo": repo(), "account": account, "about": about() })
}

/// What every issue carries about this computer: Duolo's version and build, and the system.
fn about() -> String {
    format!("Duolo {} ({}-{}) · {}", version(), std::env::consts::OS, std::env::consts::ARCH, system())
}

/// The release version when the release workflow sets `DUOLO_VERSION`, as `duolo_host::rpc::build` does.
fn version() -> &'static str {
    let version = option_env!("DUOLO_VERSION").filter(|v| !v.is_empty()).unwrap_or(env!("CARGO_PKG_VERSION"));
    version.strip_prefix('v').unwrap_or(version)
}

/// The system's name and version, such as `macOS 15.3`; just the platform when it can't be read.
fn system() -> String {
    let probe = |program: &str, args: &[&str]| -> Option<String> {
        let out = duolo_core::process::command(program).args(args).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !text.is_empty()).then_some(text)
    };
    let found = match std::env::consts::OS {
        "macos" => probe("sw_vers", &["-productVersion"]).map(|v| format!("macOS {v}")),
        "windows" => probe("cmd", &["/C", "ver"]),
        "linux" => std::fs::read_to_string("/etc/os-release").ok().and_then(|text| os_release_name(&text)),
        _ => None,
    };
    found.unwrap_or_else(|| std::env::consts::OS.to_string())
}

fn os_release_name(text: &str) -> Option<String> {
    let line = text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="))?;
    let name = line.trim().trim_matches('"').trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Files the issue, as the window wrote it, from the user's account: `{ number, url }`.
fn submit(title: &str, body: &str) -> Result<Value> {
    anyhow::ensure!(!title.is_empty(), "an issue needs a title");
    let out = gh()?.run(&workdir(), &["issue", "create", "--repo", &repo(), "--title", title, "--body", body])?;
    let url = out.lines().rev().find(|l| l.starts_with("https://")).unwrap_or_default().to_string();
    let number = issue_number(&url).ok_or_else(|| anyhow::anyhow!("gh printed no issue address: {out}"))?;
    Ok(json!({ "number": number, "url": url }))
}

fn issue_number(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_issue_number() {
        assert_eq!(issue_number("https://github.com/OtterMind/duolo/issues/493"), Some(493));
        assert_eq!(issue_number("https://github.com/OtterMind/duolo/issues/493/"), Some(493));
        assert_eq!(issue_number(""), None);
    }

    #[test]
    fn reads_the_linux_name() {
        assert_eq!(
            os_release_name("NAME=Ubuntu\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n").as_deref(),
            Some("Ubuntu 24.04.1 LTS")
        );
        assert_eq!(os_release_name("NAME=x\n"), None);
    }

    struct NoHost;

    impl HostApi for NoHost {
        fn call(&self, method: &str, _params: Value) -> Result<Value, PluginError> {
            panic!("unexpected {method}")
        }
    }

    #[test]
    fn answers_only_its_commands() {
        let mut plugin = Feedback;
        let started = plugin.activate(Arc::new(NoHost)).unwrap();
        assert_eq!(started.commands, COMMANDS);
        let unknown = CommandRunParams { command: "nope".into(), args: vec![], agent: None, task: None };
        let job = plugin.command_job(&unknown).unwrap();
        assert_eq!(job().unwrap_err().code, ErrorCode::UnknownMethod);
    }
}

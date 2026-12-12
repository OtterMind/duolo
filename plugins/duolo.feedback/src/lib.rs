//! Feature requests and bug reports from inside Duolo (docs/feedback.md): a built-in plugin. The user writes a
//! sentence; with a signed-in `gh` it becomes an issue on Duolo's GitHub repository from the user's own account,
//! and otherwise GitHub's new-issue page opens in the browser with it filled in. Whoever follows the issue hears
//! from GitHub when a release fixes it (`scripts/ci/fixed-issues.mjs`). Its window (`app/src/plugins/feedback/`)
//! calls the commands below; each runs as a job, as `gh` waits on GitHub.

pub const PLUGIN_ID: &str = "duolo.feedback";

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use duolo_core::github::Gh;
use duolo_core::text::{percent_encode, truncate_chars};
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
const TITLE_CHARS: usize = 80;
const TEXT_CHARS: usize = 4000;
/// The longest new-issue address GitHub opens.
const LINK_BYTES: usize = 8000;

const COMMANDS: &[&str] = &["status", "submit", "link"];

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
            run(&command, &text_arg(&args))
        }))
    }
}

fn run(command: &str, text: &str) -> Result<Value, PluginError> {
    match command {
        "status" => Ok(status()),
        "submit" => submit(text).map_err(user_error),
        "link" => link(text, &about()).map(|url| json!({ "url": url })).map_err(user_error),
        other => Err(PluginError::new(ErrorCode::UnknownMethod, other)),
    }
}

fn text_arg(args: &Value) -> String {
    args.get("text").and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

/// The reason in the user's language: the window shows it as it is.
fn user_error(err: anyhow::Error) -> PluginError {
    let shown = match err.downcast_ref::<Said>() {
        Some(said) => said.0.clone(),
        None => duolo_core::error::describe(&err),
    };
    PluginError::new(ErrorCode::CommandFailed, shown)
}

/// Already in the user's language.
#[derive(Debug)]
struct Said(String);

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Said {}

fn gh() -> Result<Gh> {
    Ok(Gh::find()?.within(GH_TIMEOUT))
}

/// Where `gh` runs: it is told the repository, so any folder does.
fn workdir() -> PathBuf {
    duolo_core::process::home_dir()
}

/// `{ account, about }`: the GitHub login of a signed-in `gh` (null without one: the window opens GitHub in the
/// browser instead), and what every issue carries about this computer.
fn status() -> Value {
    let account = gh()
        .and_then(|gh| gh.within(QUICK).run(&workdir(), &["api", "user", "--jq", ".login"]))
        .ok()
        .filter(|login| !login.is_empty());
    json!({ "account": account, "about": about() })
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

/// The issue's title: the first line the user wrote.
fn title(text: &str) -> String {
    truncate_chars(text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim(), TITLE_CHARS)
}

/// The user's words first, as they wrote them; then what Duolo adds, in English for the maintainers.
fn issue_body(text: &str, about: &str) -> String {
    format!("{text}\n\n---\n{about}\nSent from Duolo\n")
}

/// The window stops this first; never cut what the user wrote without telling them.
fn within_limit(text: &str) -> Result<()> {
    let count = text.chars().count();
    if count > TEXT_CHARS {
        return Err(Said(duolo_core::tf("feedback.tooLong", &[("max", &TEXT_CHARS), ("count", &count)])).into());
    }
    Ok(())
}

/// Files the issue from the user's account: `{ number, url }`.
fn submit(text: &str) -> Result<Value> {
    within_limit(text)?;
    let repo = format!("{OWNER}/{NAME}");
    let body = issue_body(text, &about());
    let out = gh()?.run(&workdir(), &["issue", "create", "--repo", &repo, "--title", &title(text), "--body", &body])?;
    let url = out.lines().rev().find(|l| l.starts_with("https://")).unwrap_or_default().to_string();
    let number = issue_number(&url).ok_or_else(|| anyhow::anyhow!("gh printed no issue address: {out}"))?;
    Ok(json!({ "number": number, "url": url }))
}

fn issue_number(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

/// GitHub's new-issue page with the title and body filled in, for the user to send from the browser.
fn link(text: &str, about: &str) -> Result<String> {
    within_limit(text)?;
    let url = format!(
        "https://github.com/{OWNER}/{NAME}/issues/new?title={}&body={}",
        percent_encode(&title(text)),
        percent_encode(&issue_body(text, about))
    );
    if url.len() > LINK_BYTES {
        return Err(Said(duolo_core::t("feedback.tooLongForBrowser")).into());
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_is_the_first_line() {
        assert_eq!(title("\n  中文输入会丢字  \nmore"), "中文输入会丢字");
        assert_eq!(title(&"字".repeat(200)).chars().count(), TITLE_CHARS);
    }

    #[test]
    fn the_body_starts_with_the_users_words() {
        let body = issue_body("Typing drops characters", "Duolo 0.9.2 (macos-aarch64) · macOS 15.3");
        assert_eq!(body, "Typing drops characters\n\n---\nDuolo 0.9.2 (macos-aarch64) · macOS 15.3\nSent from Duolo\n");
    }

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

    #[test]
    fn links_to_a_filled_in_issue() {
        let url = link("Export fails\nwith & in the name", "Duolo 1.0.0").unwrap();
        assert_eq!(
            url,
            "https://github.com/OtterMind/duolo/issues/new?title=Export%20fails\
             &body=Export%20fails%0Awith%20%26%20in%20the%20name%0A%0A---%0ADuolo%201.0.0%0ASent%20from%20Duolo%0A"
        );
    }

    #[test]
    fn says_when_the_words_are_too_long() {
        let shown = |err: anyhow::Error| user_error(err).message;
        assert!(shown(within_limit(&"x".repeat(TEXT_CHARS + 1)).unwrap_err()).contains(&(TEXT_CHARS + 1).to_string()));
        assert!(within_limit(&"字".repeat(TEXT_CHARS)).is_ok());
        // Fine for `gh`, too long for a browser address once encoded (9 bytes a character).
        assert!(link(&"字".repeat(TEXT_CHARS), "about").is_err());
        assert!(link(&"x".repeat(3000), "about").is_ok());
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

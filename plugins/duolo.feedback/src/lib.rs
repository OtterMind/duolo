//! Feature requests and bug reports from inside Duolo (docs/feedback.md): a built-in plugin. The user writes a
//! sentence; with a signed-in `gh` it becomes an issue on Duolo's GitHub repository from the user's own account,
//! and otherwise its window (`app/src/plugins/feedback/`) opens GitHub's new-issue page in the browser with it
//! filled in. Whoever follows the issue hears from GitHub when a release fixes it (`scripts/ci/fixed-issues.mjs`).
//! The commands below run as jobs, as `gh` waits on GitHub.

pub const PLUGIN_ID: &str = "duolo.feedback";

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::Result;
use duolo_core::github::Gh;
use duolo_plugin_api::protocol::{CommandRunParams, ErrorCode, InitializeResult};
use duolo_plugin_api::{HostApi, Job, NativeEntry, NativePlugin, PluginError};
use serde_json::{json, Value};

/// Where feedback goes.
const OWNER: &str = "OtterMind";
const NAME: &str = "duolo";
/// Filing an issue. With a look for it before and after ([`LOOKUP`]) and starting `gh` three times, a retry stays
/// well under the host's 30 seconds for a call (5 + 15 + 5), so a stuck network is the user's error (`ghTimedOut`).
const GH_TIMEOUT: Duration = Duration::from_secs(15);
/// Who `gh` is signed in as: the window waits on it before it can send.
const QUICK: Duration = Duration::from_secs(10);
/// Looking for an issue this submission filed already.
const LOOKUP: Duration = Duration::from_secs(5);
// Five seconds or more left for starting `gh` and the rest.
const _: () = assert!(LOOKUP.as_secs() * 2 + GH_TIMEOUT.as_secs() <= 25);

const COMMANDS: &[&str] = &["status", "submit"];

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry { id: PLUGIN_ID.into(), manifest: None, make: Arc::new(|| Box::new(Feedback)), own_process: false }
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
    let again = args.get("again").and_then(Value::as_bool).unwrap_or(false);
    match command {
        "status" => Ok(status()),
        // The window always writes a title; without one the call is wrong, not the user.
        "submit" if arg("title").is_empty() => Err(PluginError::new(ErrorCode::InvalidParams, "no title")),
        "submit" => {
            let submission = Submission { account: arg("account"), key: arg("key"), again };
            submit(&arg("title"), &arg("body"), &submission).map_err(user_error)
        }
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

/// What every issue carries about this computer: Duolo's version and build, and the system. Read once: it doesn't
/// change while Duolo runs.
fn about() -> String {
    static ABOUT: OnceLock<String> = OnceLock::new();
    ABOUT
        .get_or_init(|| {
            let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
            format!("Duolo {} ({os}-{arch}) · {}", duolo_core::build(), system())
        })
        .clone()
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
        // `ver` speaks the system's language in its code page; the registry's values read the same everywhere.
        "windows" => probe("reg", &["query", r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion"])
            .and_then(|text| windows_name(&text)),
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

/// `Windows 11 23H2 (build 22631)` from `reg query` of `…\Windows NT\CurrentVersion`. Windows 11 still calls itself
/// Windows 10 there; its builds start at 22000.
fn windows_name(text: &str) -> Option<String> {
    let value = |name: &str| {
        text.lines().find_map(|line| {
            let mut parts = line.split_whitespace();
            (parts.next() == Some(name) && parts.next() == Some("REG_SZ")).then(|| parts.collect::<Vec<_>>().join(" "))
        })
    };
    let build: u32 = value("CurrentBuildNumber")?.parse().ok()?;
    let name = if build >= 22000 { "Windows 11" } else { "Windows 10" };
    Some(match value("DisplayVersion").filter(|v| !v.is_empty()) {
        Some(release) => format!("{name} {release} (build {build})"),
        None => format!("{name} (build {build})"),
    })
}

/// One submission from the window, which may be sent more than once (after a timeout, or from the window opened
/// again): `key` is the same each time, and `again` says it was sent before.
struct Submission {
    account: String,
    key: String,
    again: bool,
}

/// Files the issue, as the window wrote it, from the user's account: `{ number, url, changed }`. Filed once per
/// submission: its key goes in the body, and before sending it again, or when `gh` gave up waiting on GitHub (which
/// may have filed it all the same), the user's latest issues are searched for it; `changed` says the issue found
/// has other words than these, filed by an earlier try. When that search fails before sending it again, it isn't
/// sent: it may be filed already, and the window keeps the submission to try later.
fn submit(title: &str, body: &str, submission: &Submission) -> Result<Value> {
    if submission.again {
        if let Some(filed) = filed(submission, body)? {
            return Ok(filed);
        }
    }
    // The body goes in a file: a long report would not fit on a command line (about 32,000 characters on Windows).
    // A private one, gone when this returns: it holds the user's words.
    let mut file = tempfile::Builder::new().prefix("duolo-feedback-").suffix(".md").tempfile()?;
    file.write_all(format!("{body}\n{}\n", marker(&submission.key)).as_bytes())?;
    let path = file.path().to_string_lossy().into_owned();
    let args = ["issue", "create", "--repo", &repo(), "--title", title, "--body-file", &path];
    let out = match gh().and_then(|gh| gh.run(&workdir(), &args)) {
        Ok(out) => out,
        // Only a `gh` that gave up waiting may have filed it; other failures come before anything is sent.
        Err(err) if timed_out(&err) => return filed(submission, body).ok().flatten().ok_or(err),
        Err(err) => return Err(err),
    };
    let url = out.lines().rev().find(|l| l.starts_with("https://")).unwrap_or_default().to_string();
    let Some(number) = issue_number(&url) else {
        let detail = out.lines().next().unwrap_or_default().to_string();
        return Err(duolo_core::UserError::GhFailed { detail }.into());
    };
    Ok(json!({ "number": number, "url": url, "changed": false }))
}

fn timed_out(err: &anyhow::Error) -> bool {
    matches!(err.downcast_ref::<duolo_core::UserError>(), Some(duolo_core::UserError::GhTimedOut { .. }))
}

/// Where the body says which submission it is; GitHub doesn't show it.
fn marker(key: &str) -> String {
    format!("<!-- duolo-feedback {key} -->")
}

/// The issue this submission filed, among the user's latest; None when there's none, and an error when GitHub
/// couldn't be asked.
fn filed(submission: &Submission, body: &str) -> Result<Option<Value>> {
    if submission.key.is_empty() || submission.account.is_empty() {
        return Ok(None);
    }
    let path = format!(
        "repos/{}/issues?creator={}&state=all&sort=created&direction=desc&per_page=10",
        repo(),
        submission.account
    );
    let out = gh()?.within(LOOKUP).run(&workdir(), &["api", &path])?;
    find_filed(&out, &marker(&submission.key), body)
}

/// Of the issues in `json`, the one whose body has `marker`, and whether its words differ from `body`.
fn find_filed(json: &str, marker: &str, body: &str) -> Result<Option<Value>> {
    let unreadable = || duolo_core::UserError::GhFailed { detail: json.lines().next().unwrap_or_default().to_string() };
    let issues: Vec<Value> = serde_json::from_str(json).map_err(|_| unreadable())?;
    let Some((issue, filed)) =
        issues.iter().find_map(|i| Some((i, i["body"].as_str().filter(|b| b.contains(marker))?)))
    else {
        return Ok(None);
    };
    // The whole body, less the marker: words taken out are a change too.
    let changed = filed.replace(marker, "").replace("\r\n", "\n").trim() != body.trim();
    match (issue["number"].as_u64(), issue["html_url"].as_str()) {
        (Some(number), Some(url)) => Ok(Some(json!({ "number": number, "url": url, "changed": changed }))),
        _ => Err(unreadable().into()),
    }
}

fn issue_number(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_submission_needs_a_title() {
        let err = run("submit", &json!({ "title": " ", "body": "x" })).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidParams);
    }

    #[test]
    fn reads_the_issue_number() {
        assert_eq!(issue_number("https://github.com/OtterMind/duolo/issues/493"), Some(493));
        assert_eq!(issue_number("https://github.com/OtterMind/duolo/issues/493/"), Some(493));
        assert_eq!(issue_number(""), None);
    }

    #[test]
    fn reads_the_windows_name() {
        let reg = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\r\n    \
                   CurrentBuildNumber    REG_SZ    22631\r\n    DisplayVersion    REG_SZ    23H2\r\n    \
                   ProductName    REG_SZ    Windows 10 Pro\r\n";
        assert_eq!(windows_name(reg).as_deref(), Some("Windows 11 23H2 (build 22631)"));
        let old = "    CurrentBuildNumber    REG_SZ    17763\r\n";
        assert_eq!(windows_name(old).as_deref(), Some("Windows 10 (build 17763)"));
        assert_eq!(windows_name("nothing"), None);
    }

    #[test]
    fn finds_what_a_submission_filed() {
        let issues = r#"[
            {"number": 41, "html_url": "https://github.com/OtterMind/duolo/issues/41", "body": "Other"},
            {"number": 40, "html_url": "https://github.com/OtterMind/duolo/issues/40", "body": null},
            {"number": 39, "html_url": "https://github.com/OtterMind/duolo/issues/39",
             "body": "Crash\n\n---\nDuolo 1.0.0\nSent from Duolo\n\n<!-- duolo-feedback k1 -->\n"}
        ]"#;
        let body = "Crash\n\n---\nDuolo 1.0.0\nSent from Duolo";
        let url = "https://github.com/OtterMind/duolo/issues/39";
        assert_eq!(
            find_filed(issues, &marker("k1"), body).unwrap(),
            Some(json!({ "number": 39, "url": url, "changed": false }))
        );
        // Words changed after a try that filed it: the issue has the earlier ones.
        let more = "Crash when I open a project\n\n---\nDuolo 1.0.0\nSent from Duolo";
        assert_eq!(
            find_filed(issues, &marker("k1"), more).unwrap(),
            Some(json!({ "number": 39, "url": url, "changed": true }))
        );
        let less = "Sent from Duolo";
        assert_eq!(find_filed(issues, &marker("k1"), less).unwrap().unwrap()["changed"], json!(true));
        assert_eq!(find_filed(issues, &marker("k2"), body).unwrap(), None);
        // Not knowing isn't knowing it's not there: the submission isn't sent again.
        assert!(find_filed("not json", &marker("k1"), body).is_err());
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

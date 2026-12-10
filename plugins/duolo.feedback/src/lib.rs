//! Feature requests and bug reports from inside Duolo (docs/feedback.md): a built-in plugin. The user writes a
//! sentence; it becomes an issue on Duolo's GitHub repository, sent with the user's own signed-in `gh`, or, without
//! one, by Duolo's feedback service (`server/src/feedback.ts`) as its bot. Its window (`app/src/plugins/feedback/`)
//! calls the commands below with the way `status` found (`via`); each runs as a job, as they wait on GitHub, the
//! service or the agent.

pub const PLUGIN_ID: &str = "duolo.feedback";

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use duolo_core::github::Gh;
use duolo_core::text::truncate_chars;
use duolo_plugin_api::protocol::{
    method, AgentAskParams, AgentAskResult, CommandRunParams, ErrorCode, InitializeResult, NotifyParams,
    ScheduleFireParams, StorageKey, StorageSetParams, StorageValue,
};
use duolo_plugin_api::{HostApi, HostApiExt, Job, NativeEntry, NativePlugin, PluginError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Where feedback goes.
const OWNER: &str = "OtterMind";
const NAME: &str = "duolo";
/// Less than the host waits for a call, so a stuck network is the user's error (`ghTimedOut`).
const GH_TIMEOUT: Duration = Duration::from_secs(20);
/// For lookups (who `gh` is signed in as, issue states, the fixed list), which run side by side or one after
/// another within one call: short enough that a call stays well inside the host's 30 seconds.
const QUICK: Duration = Duration::from_secs(10);
/// The service's requests.
const SERVICE_TIMEOUT: Duration = QUICK;
/// Filing through the service: longer than the service waits on GitHub (15 seconds), within the host's 30.
const FILE_TIMEOUT: Duration = Duration::from_secs(25);
/// How long "My feedback" may take in all.
const MINE_BUDGET: Duration = Duration::from_secs(25);
/// The storage key of the issues sent or joined from this computer.
const REPORTS: &str = "reports";
/// The storage key of this installation's random id, which the service counts "me too"s and limits by.
const INSTALL: &str = "install";
/// The storage key of what the user was last told about each issue (`fixed:0.9.3`, `declined`, `duplicate`).
const TOLD: &str = "told";
/// Which issues each release fixed, kept with the latest release (`scripts/ci/fixed-issues.mjs`).
const FIXED_URL: &str = "https://github.com/OtterMind/duolo/releases/latest/download/fixed-issues.json";
/// How many similar issues the window offers.
const SIMILAR: usize = 3;
/// How many issues "My feedback" shows, newest first.
const MINE: usize = 50;
const TITLE_CHARS: usize = 80;
/// What personal details are replaced with.
const REMOVED: &str = "[removed]";
const TEXT_CHARS: usize = 4000;

const TITLE_PROMPT: &str = "A user of Duolo, a desktop app for running AI coding agents, wrote the feedback below. \
Reply with exactly two lines and nothing else. Line 1: `bug` if it reports something broken, otherwise `feature`. \
Line 2: a short English title for a GitHub issue, at most 70 characters, no quotes.\n\nFeedback:\n";

const COMMANDS: &[&str] = &["status", "search", "draft", "submit", "join", "mine"];

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry { id: PLUGIN_ID.into(), manifest: None, make: Arc::new(|| Box::new(Feedback::default())) }
}

#[derive(Default)]
struct Feedback {
    host: Option<Arc<dyn HostApi>>,
    /// A check for fixed issues is running; the next one waits for its turn.
    checking: Arc<AtomicBool>,
}

impl NativePlugin for Feedback {
    fn activate(&mut self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        self.host = Some(host);
        Ok(InitializeResult {
            commands: COMMANDS.iter().map(|c| c.to_string()).collect(),
            hooks: vec![],
            events: vec![],
        })
    }

    fn command_job(&mut self, params: &CommandRunParams) -> Option<Job> {
        let host = self.host.clone();
        let command = params.command.clone();
        let args = params.args.first().cloned().unwrap_or_else(|| "{}".into());
        Some(Box::new(move || {
            let host = host.ok_or_else(|| PluginError::new(ErrorCode::CommandFailed, "not started"))?;
            let args: Value =
                serde_json::from_str(&args).map_err(|e| PluginError::new(ErrorCode::InvalidParams, e.to_string()))?;
            run(host.as_ref(), &command, args)
        }))
    }

    /// Every few hours: tell the user about issues of theirs a release fixed or that were closed. It waits on GitHub,
    /// so it runs on a thread of its own and the plugin answers its calls meanwhile.
    fn schedule(&mut self, _params: ScheduleFireParams) -> Result<(), PluginError> {
        let Some(host) = self.host.clone() else { return Ok(()) };
        if self.checking.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let checking = self.checking.clone();
        std::thread::spawn(move || {
            tell(host.as_ref(), &fixed_versions(), &any_states(&reports(host.as_ref())));
            checking.store(false, Ordering::SeqCst);
        });
        Ok(())
    }
}

/// How feedback goes to GitHub: the user's `gh`, or Duolo's feedback service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Via {
    Gh,
    Duolo,
}

fn run(host: &dyn HostApi, command: &str, args: Value) -> Result<Value, PluginError> {
    let via = args.get("via").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or(Via::Gh);
    match command {
        "status" => Ok(status()),
        "search" => Ok(json!(search(&text_arg(&args), via))),
        "draft" => Ok(json!(draft(host, &text_arg(&args)))),
        "submit" => {
            parse::<Submit>(args).and_then(|s| submit(host, s, via).map(|issue| json!(issue)).map_err(user_error))
        }
        "join" => parse::<Report>(args).and_then(|r| join(host, r, via).map(|_| json!({})).map_err(user_error)),
        "mine" => Ok(mine(host, via)),
        other => Err(PluginError::new(ErrorCode::UnknownMethod, other)),
    }
}

fn parse<T: for<'de> Deserialize<'de>>(value: Value) -> Result<T, PluginError> {
    serde_json::from_value(value).map_err(|e| PluginError::new(ErrorCode::InvalidParams, e.to_string()))
}

fn text_arg(args: &Value) -> String {
    args.get("text").and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

/// The reason in the user's language: the window shows it as it is.
fn user_error(err: anyhow::Error) -> PluginError {
    let shown = match (err.downcast_ref::<Refused>(), err.downcast_ref::<Said>()) {
        (Some(refused), _) => refused.shown(),
        (_, Some(said)) => said.0.clone(),
        _ => duolo_core::error::describe(&err),
    };
    PluginError::new(ErrorCode::CommandFailed, shown)
}

fn gh() -> Result<Gh> {
    Ok(Gh::find()?.within(GH_TIMEOUT))
}

/// Where `gh` runs: it is told the repository, so any folder does.
fn workdir() -> PathBuf {
    duolo_core::process::home_dir()
}

fn spec() -> String {
    format!("{OWNER}/{NAME}")
}

// ---- status ----

/// How feedback can be sent now and what it carries: `{ via, account, problem, about }`. With a signed-in `gh`,
/// `via` is `gh` and `account` its GitHub login; otherwise `via` is `duolo` when the feedback service answers.
/// `problem` says, in the user's language, why `gh` can't be used (missing, signed out, timed out…). `gh` and the
/// service are asked side by side, each for at most [`QUICK`].
fn status() -> Value {
    let service = std::thread::spawn(|| service_get("/v1/feedback/search", &[]).is_ok());
    let account = gh().and_then(|gh| gh.within(QUICK).run(&workdir(), &["api", "user", "--jq", ".login"]));
    let (account, problem) = match account {
        Ok(login) if !login.is_empty() => (Some(login), None),
        Ok(_) => (None, Some(duolo_core::error::describe(&duolo_core::UserError::GhSignedOut.into()))),
        Err(err) => (None, Some(duolo_core::error::describe(&err))),
    };
    let service = service.join().unwrap_or(false);
    let via = match account {
        Some(_) => Some(Via::Gh),
        None => service.then_some(Via::Duolo),
    };
    json!({ "via": via, "account": account, "problem": problem, "about": about() })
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

// ---- search ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Similar {
    number: u64,
    title: String,
    url: String,
    /// `open` or `closed`.
    state: String,
}

/// Issues that may be the same, open ones first; none when searching fails (the window just doesn't offer any).
/// Only the scrubbed first line leaves this computer, before anything is sent.
fn search(text: &str, via: Via) -> Vec<Similar> {
    let first = scrub(text.lines().next().unwrap_or_default(), &workdir()).replace(REMOVED, " ");
    let query = truncate_chars(first.trim(), 120);
    if query.trim().chars().count() < 4 {
        return Vec::new();
    }
    if via == Via::Duolo {
        let found = service_get("/v1/feedback/search", &[("q", &query)]).ok();
        return found.map(|answer| parse_similar(&answer["issues"].to_string())).unwrap_or_default();
    }
    let repo = spec();
    let limit = (SIMILAR * 2).to_string();
    let args =
        ["search", "issues", "--repo", &repo, "--limit", &limit, "--json", "number,title,url,state", "--", &query];
    let found = gh().and_then(|gh| gh.run(&workdir(), &args)).ok();
    found.map(|json| parse_similar(&json)).unwrap_or_default()
}

fn parse_similar(json: &str) -> Vec<Similar> {
    let mut found: Vec<Similar> = serde_json::from_str(json).unwrap_or_default();
    for item in &mut found {
        item.state = item.state.to_lowercase();
    }
    found.sort_by_key(|item| item.state != "open");
    found.truncate(SIMILAR);
    found
}

// ---- draft and submit ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Bug,
    Feature,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Draft {
    title: String,
    kind: Option<Kind>,
}

/// A title and kind for the user's words: the agent's, or the first line of the words when it can't. The agent
/// sees them scrubbed, as the issue will.
fn draft(host: &dyn HostApi, text: &str) -> Draft {
    let text = &scrub(text, &workdir());
    let asked = host.call_as::<AgentAskResult>(
        method::AGENT_ASK,
        AgentAskParams { prompt: format!("{TITLE_PROMPT}{}", truncate_chars(text, TEXT_CHARS)) },
    );
    asked
        .ok()
        .and_then(|answer| parse_draft(&answer.text))
        .unwrap_or_else(|| Draft { title: plain_title(text), kind: None })
}

fn parse_draft(answer: &str) -> Option<Draft> {
    let mut lines = answer.lines().map(|l| l.trim().trim_matches('`').trim()).filter(|l| !l.is_empty());
    let kind = match lines.next()?.to_lowercase().as_str() {
        "bug" => Kind::Bug,
        "feature" => Kind::Feature,
        _ => return None,
    };
    let title = lines.next()?.trim_matches(|c| c == '"' || c == '\'').trim();
    (!title.is_empty()).then(|| Draft { title: truncate_chars(title, TITLE_CHARS).to_string(), kind: Some(kind) })
}

fn plain_title(text: &str) -> String {
    truncate_chars(text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim(), TITLE_CHARS).to_string()
}

#[derive(Debug, Deserialize)]
struct Submit {
    text: String,
    title: String,
    /// The same for every try of one submission, so the service files it once.
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    kind: Option<Kind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Report {
    number: u64,
    title: String,
    url: String,
    /// Sent from here; otherwise joined ("me too").
    #[serde(default)]
    mine: bool,
    /// Unix seconds.
    #[serde(default)]
    at: u64,
    /// The Duolo version that sent or joined it (empty in entries kept before this was).
    #[serde(default)]
    version: String,
}

fn submit(host: &dyn HostApi, submit: Submit, via: Via) -> Result<Report> {
    let text = submit.text.trim().to_string();
    let count = text.chars().count();
    if count > TEXT_CHARS {
        // The window stops this first; never cut what the user wrote without telling them.
        let shown = duolo_core::tf("feedback.tooLong", &[("max", &TEXT_CHARS), ("count", &count)]);
        return Err(Said(shown).into());
    }
    let title = if submit.title.trim().is_empty() { plain_title(&text) } else { submit.title.trim().to_string() };
    let title = scrub(&title, &workdir());
    let body = issue_body(&scrub(&text, &workdir()), submit.kind, &about());
    let (number, url) = match via {
        Via::Gh => {
            let repo = spec();
            let out =
                gh()?.run(&workdir(), &["issue", "create", "--repo", &repo, "--title", &title, "--body", &body])?;
            let url = out.lines().rev().find(|l| l.starts_with("https://")).unwrap_or_default().to_string();
            (issue_number(&url).ok_or_else(|| anyhow::anyhow!("gh printed no issue address: {out}"))?, url)
        }
        Via::Duolo => {
            let filed = service_post_within(
                "/v1/feedback",
                json!({ "title": title, "body": body, "kind": submit.kind, "install": install(host), "key": submit.key }),
                FILE_TIMEOUT,
            )?;
            let number = filed["number"].as_u64().ok_or_else(|| anyhow::anyhow!("no issue number: {filed}"))?;
            (number, filed["url"].as_str().unwrap_or_default().to_string())
        }
    };
    let report = Report { number, title, url, mine: true, at: now(), version: version().into() };
    remember(host, report.clone());
    Ok(report)
}

/// The user's words first, as they wrote them; then what Duolo adds, in English for the maintainers.
fn issue_body(text: &str, kind: Option<Kind>, about: &str) -> String {
    let kind = match kind {
        Some(Kind::Bug) => "Kind: bug\n",
        Some(Kind::Feature) => "Kind: feature request\n",
        None => "",
    };
    format!("{text}\n\n---\n{kind}{about}\nSent from Duolo\n")
}

fn issue_number(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

/// "Me too": a 👍 on the issue from the user's account (or a count the service keeps), and the issue joins
/// "My feedback".
fn join(host: &dyn HostApi, report: Report, via: Via) -> Result<()> {
    match via {
        Via::Gh => {
            let path = format!("repos/{}/issues/{}/reactions", spec(), report.number);
            gh()?.run(&workdir(), &["api", "--method", "POST", &path, "-f", "content=+1", "--silent"])?;
        }
        Via::Duolo => {
            service_post(&format!("/v1/feedback/{}/plus-one", report.number), json!({ "install": install(host) }))?;
        }
    }
    remember(host, Report { mine: false, at: now(), version: version().into(), ..report });
    Ok(())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

/// Personal details that don't belong in a public issue: the home folder becomes `~`, addresses and things that
/// look like keys or tokens become `[removed]`.
fn scrub(text: &str, home: &std::path::Path) -> String {
    let home = home.to_string_lossy();
    let text = if home.len() > 1 { text.replace(home.as_ref(), "~") } else { text.to_string() };
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        // Punctuation that ends the sentence stays.
        let core = word.trim_end_matches(['.', ':', '!', '?']);
        if secret_like(core) {
            out.push_str(REMOVED);
            out.push_str(&word[core.len()..]);
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in text.chars() {
        // Addresses and keys are ASCII: anything else (CJK text, full-width punctuation) ends a word.
        if c.is_whitespace() || !c.is_ascii() || "\"'`()[]{}<>,;=".contains(c) {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

fn secret_like(word: &str) -> bool {
    email_like(word) || {
        const PREFIXES: &[&str] =
            &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "sk-", "xoxb-", "xoxp-", "AKIA"];
        let prefixed = PREFIXES.iter().any(|p| word.starts_with(p) && word.len() >= p.len() + 12);
        let long = word.len() >= 32
            && word.chars().all(|c| c.is_ascii_alphanumeric() || "_-+/=".contains(c))
            && word.chars().any(|c| c.is_ascii_digit())
            && word.chars().any(|c| c.is_ascii_alphabetic());
        prefixed || long
    }
}

/// `name@host.tld` with a real domain: not `codex@0.175.0` or `git@github.com:me/repo.git`, which developers write
/// in bug reports and maintainers need.
fn email_like(word: &str) -> bool {
    let Some((user, domain)) = word.split_once('@') else { return false };
    let user_ok = !user.is_empty() && user.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c));
    let labels: Vec<&str> = domain.split('.').collect();
    let labels_ok = labels.len() >= 2
        && labels.iter().all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    let tld = labels.last().copied().unwrap_or_default();
    user_ok && labels_ok && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

// ---- my feedback ----

/// Commands run as jobs on threads of their own: changes to storage (read, change, write) take turns.
static STORAGE: Mutex<()> = Mutex::new(());

fn storage_turn() -> std::sync::MutexGuard<'static, ()> {
    STORAGE.lock().unwrap_or_else(|p| p.into_inner())
}

fn reports(host: &dyn HostApi) -> Vec<Report> {
    let value = host.call_as::<StorageValue>(method::STORAGE_GET, StorageKey { key: REPORTS.into() });
    value.ok().and_then(|v| serde_json::from_value(v.value).ok()).unwrap_or_default()
}

/// Keeps `report`, newest first; sending or joining an issue again keeps one entry (sent wins over joined).
fn remember(host: &dyn HostApi, report: Report) {
    let _turn = storage_turn();
    let mut all = reports(host);
    let mine = report.mine || all.iter().any(|r| r.number == report.number && r.mine);
    all.retain(|r| r.number != report.number);
    all.insert(0, Report { mine, ..report });
    all.truncate(MINE);
    let value = serde_json::to_value(all).unwrap_or_default();
    let _ = host.call(method::STORAGE_SET, json!(StorageSetParams { key: REPORTS.into(), value }));
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Mine {
    #[serde(flatten)]
    report: Report,
    /// `open`, `done`, `declined` or `duplicate`; none when GitHub can't be asked.
    state: Option<&'static str>,
    /// The release that fixed it, when one has.
    fixed_in: Option<String>,
}

/// The issues sent or joined from here with where each stands on GitHub, within [`MINE_BUDGET`]: the fixed list
/// is fetched alongside the states.
fn mine(host: &dyn HostApi, via: Via) -> Value {
    let deadline = std::time::Instant::now() + MINE_BUDGET;
    let all = reports(host);
    let fixed = std::thread::spawn(fixed_versions);
    let states = match via {
        _ if all.is_empty() => BTreeMap::new(),
        Via::Gh => issue_states(&all, deadline).unwrap_or_default(),
        Via::Duolo => service_states(&all).unwrap_or_default(),
    };
    let fixed = fixed.join().unwrap_or_default();
    let list: Vec<Mine> = all
        .into_iter()
        .map(|report| Mine {
            state: states.get(&report.number).copied(),
            fixed_in: fixed.get(&report.number).cloned(),
            report,
        })
        .collect();
    json!(list)
}

// ---- telling the user ----

/// Which release fixed each issue, from the latest release (or `DUOLO_FEEDBACK_FIXED_URL`); none when it can't be had.
fn fixed_versions() -> BTreeMap<u64, String> {
    let url = std::env::var("DUOLO_FEEDBACK_FIXED_URL").ok().filter(|u| !u.is_empty());
    let response = agent().get(url.as_deref().unwrap_or(FIXED_URL)).call();
    let body = response.ok().filter(|r| r.status().is_success()).and_then(|mut r| r.body_mut().read_to_string().ok());
    body.map(|text| parse_fixed(&text)).unwrap_or_default()
}

fn parse_fixed(text: &str) -> BTreeMap<u64, String> {
    let value: Value = serde_json::from_str(text).unwrap_or_default();
    let fixed = value["fixed"].as_object().cloned().unwrap_or_default();
    fixed.into_iter().filter_map(|(n, v)| Some((n.parse().ok()?, v.as_str()?.to_string()))).collect()
}

/// Where the issues stand, asked with `gh` when it works, else of the service.
fn any_states(all: &[Report]) -> BTreeMap<u64, &'static str> {
    if all.is_empty() {
        return BTreeMap::new();
    }
    let deadline = std::time::Instant::now() + MINE_BUDGET;
    let with_gh = issue_states(all, deadline).ok().filter(|s| !s.is_empty());
    with_gh.or_else(|| service_states(all).ok()).unwrap_or_default()
}

/// What to tell about an issue now: fixed in a release, or closed without a fix; nothing while it is open or only
/// closed as done (the fix may not be released yet).
fn outcome(number: u64, fixed: &BTreeMap<u64, String>, states: &BTreeMap<u64, &'static str>) -> Option<String> {
    if let Some(version) = fixed.get(&number) {
        return Some(format!("fixed:{version}"));
    }
    states.get(&number).filter(|s| matches!(**s, "declined" | "duplicate")).map(|s| s.to_string())
}

/// `a` is an earlier version than `b`, with SemVer's prereleases: `1.2.0-rc.1` comes before `1.2.0`. Versions that
/// can't be read are not older.
fn older(a: &str, b: &str) -> bool {
    use std::cmp::Ordering::*;
    let pre = |v: &str| v.trim().split_once('-').map(|(_, p)| p.split('+').next().unwrap_or_default().to_string());
    let (Some(x), Some(y)) = (duolo_core::text::parse_version(a), duolo_core::text::parse_version(b)) else {
        return false;
    };
    match x.cmp(&y) {
        Less => true,
        Greater => false,
        Equal => match (pre(a), pre(b)) {
            (Some(p), Some(q)) => prerelease_older(&p, &q),
            (Some(_), None) => true,
            _ => false,
        },
    }
}

/// SemVer's order of prerelease labels: dot-separated, numbers numerically and before words.
fn prerelease_older(a: &str, b: &str) -> bool {
    use std::cmp::Ordering::*;
    for (x, y) in a.split('.').zip(b.split('.')) {
        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(m), Ok(n)) => m.cmp(&n),
            (Ok(_), Err(_)) => Less,
            (Err(_), Ok(_)) => Greater,
            _ => x.cmp(y),
        };
        if order != Equal {
            return order == Less;
        }
    }
    a.split('.').count() < b.split('.').count()
}

/// The notice for `outcome` of the issue titled `title`, in the user's language: get the version, or you have it.
fn notice(title: &str, outcome: &str) -> String {
    let title: &dyn std::fmt::Display = &title;
    match outcome.strip_prefix("fixed:") {
        Some(fixed) if older(version(), fixed) => {
            duolo_core::tf("feedback.notify.fixed", &[("title", title), ("version", &fixed)])
        }
        Some(fixed) => duolo_core::tf("feedback.notify.fixedHere", &[("title", title), ("version", &fixed)]),
        None if outcome == "declined" => duolo_core::tf("feedback.notify.declined", &[("title", title)]),
        None => duolo_core::tf("feedback.notify.duplicate", &[("title", title)]),
    }
}

/// Tells the user once about each issue whose outcome changed since they were last told.
fn tell(host: &dyn HostApi, fixed: &BTreeMap<u64, String>, states: &BTreeMap<u64, &'static str>) {
    let _turn = storage_turn();
    let saved = host.call_as::<StorageValue>(method::STORAGE_GET, StorageKey { key: TOLD.into() });
    let mut told: BTreeMap<u64, String> =
        saved.ok().and_then(|v| serde_json::from_value(v.value).ok()).unwrap_or_default();
    let mut changed = false;
    for report in reports(host) {
        let Some(now) = outcome(report.number, fixed, states) else { continue };
        if told.get(&report.number) == Some(&now) {
            continue;
        }
        // Sent or joined on a version that already had the fix: the user still runs into it, so "fixed" is no news.
        let known =
            now.strip_prefix("fixed:").is_some_and(|v| !report.version.is_empty() && !older(&report.version, v));
        if !known {
            let body = notice(&report.title, &now);
            let _ = host.notify(NotifyParams { title: duolo_core::t("feedback.notify.title"), body, task: None });
        }
        told.insert(report.number, now);
        changed = true;
    }
    if changed {
        let set = StorageSetParams { key: TOLD.into(), value: json!(told) };
        let _ = host.call(method::STORAGE_SET, json!(set));
    }
}

fn service_states(all: &[Report]) -> Result<BTreeMap<u64, &'static str>> {
    let numbers: Vec<String> = all.iter().map(|r| r.number.to_string()).collect();
    let answer = service_get("/v1/feedback/states", &[("numbers", &numbers.join(","))])?;
    let known = ["open", "done", "declined", "duplicate"];
    let states = answer["states"].as_object().cloned().unwrap_or_default();
    Ok(states
        .into_iter()
        .filter_map(|(number, state)| {
            let state = known.into_iter().find(|k| state.as_str() == Some(k))?;
            Some((number.parse().ok()?, state))
        })
        .collect())
}

/// This installation's random id, made the first time it is needed.
fn install(host: &dyn HostApi) -> String {
    let _turn = storage_turn();
    let saved = host.call_as::<StorageValue>(method::STORAGE_GET, StorageKey { key: INSTALL.into() });
    if let Some(id) = saved.ok().and_then(|v| v.value.as_str().map(str::to_string)).filter(|id| id.len() >= 8) {
        return id;
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let set = StorageSetParams { key: INSTALL.into(), value: json!(id) };
    let _ = host.call(method::STORAGE_SET, json!(set));
    id
}

/// A reason already in the user's language.
#[derive(Debug)]
struct Said(String);

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Said {}

// ---- Duolo's feedback service ----

/// The feedback service said no: its error code (`server/src/feedback.ts`), or `offline` when it can't be reached.
#[derive(Debug)]
struct Refused(String);

impl Refused {
    fn shown(&self) -> String {
        duolo_core::t(match self.0.as_str() {
            "rateLimited" => "feedback.error.rateLimited",
            "notFound" => "feedback.error.notFound",
            "feedbackUnavailable" => "feedback.error.unavailable",
            "feedbackPending" => "feedback.error.pending",
            "offline" => "feedback.error.offline",
            _ => "feedback.error.failed",
        })
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the feedback service refused: {}", self.0)
    }
}

impl std::error::Error for Refused {}

/// The service's address: Duolo's server, or `DUOLO_FEEDBACK_SERVER` when set (for trying a local one).
fn service_url(path: &str) -> String {
    let base = std::env::var("DUOLO_FEEDBACK_SERVER").ok().filter(|s| !s.is_empty());
    format!("{}{path}", base.as_deref().unwrap_or(duolo_core::config::DEFAULT_SERVER).trim_end_matches('/'))
}

fn agent() -> ureq::Agent {
    agent_within(SERVICE_TIMEOUT)
}

fn agent_within(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(timeout)).http_status_as_error(false).build().into()
}

fn answer(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value> {
    let mut response = response.map_err(|_| Refused("offline".into()))?;
    let ok = response.status().is_success();
    let body: Value = response.body_mut().read_json().unwrap_or_default();
    if ok {
        return Ok(body);
    }
    Err(Refused(body["error"].as_str().unwrap_or("feedbackFailed").to_string()).into())
}

fn service_get(path: &str, query: &[(&str, &str)]) -> Result<Value> {
    let mut request = agent().get(&service_url(path));
    for (key, value) in query {
        request = request.query(*key, *value);
    }
    answer(request.call())
}

fn service_post(path: &str, body: Value) -> Result<Value> {
    service_post_within(path, body, SERVICE_TIMEOUT)
}

fn service_post_within(path: &str, body: Value, timeout: Duration) -> Result<Value> {
    answer(agent_within(timeout).post(&service_url(path)).send_json(body))
}

/// Each issue's state, in one query. One issue that can't be had (deleted, moved) fails the whole query, so then
/// each is asked alone, skipping those, while another question still ends before `deadline`. Not when the query
/// timed out: GitHub is out of reach, and asking again only waits more.
fn issue_states(all: &[Report], deadline: std::time::Instant) -> Result<BTreeMap<u64, &'static str>> {
    let gh = gh()?.within(QUICK);
    let ask = |reports: &[Report]| -> Result<_> {
        let fields: String = reports
            .iter()
            .map(|r| format!("i{0}: issue(number: {0}) {{ number state stateReason }} ", r.number))
            .collect();
        let query = format!("query {{ repository(owner: \"{OWNER}\", name: \"{NAME}\") {{ {fields}}} }}");
        Ok(parse_states(&gh.run(&workdir(), &["api", "graphql", "-f", &format!("query={query}")])?))
    };
    let failed = match ask(all) {
        Ok(states) => return Ok(states),
        Err(err) => err,
    };
    let timed_out = failed.downcast_ref::<duolo_core::UserError>().is_some_and(|e| e.code() == "ghTimedOut");
    let mut states = BTreeMap::new();
    for report in all {
        if timed_out || std::time::Instant::now() + QUICK > deadline {
            break;
        }
        if let Ok(found) = ask(std::slice::from_ref(report)) {
            states.extend(found);
        }
    }
    Ok(states)
}

fn parse_states(json: &str) -> BTreeMap<u64, &'static str> {
    let value: Value = serde_json::from_str(json).unwrap_or_default();
    let Some(issues) = value.pointer("/data/repository").and_then(Value::as_object) else { return Default::default() };
    issues
        .values()
        .filter_map(|issue| {
            let number = issue.get("number")?.as_u64()?;
            let state = match (issue.get("state")?.as_str()?, issue.get("stateReason").and_then(Value::as_str)) {
                ("OPEN", _) => "open",
                (_, Some("NOT_PLANNED")) => "declined",
                (_, Some("DUPLICATE")) => "duplicate",
                _ => "done",
            };
            Some((number, state))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    #[test]
    fn reads_the_agents_title() {
        let draft = parse_draft("bug\nInput method drops characters in the terminal\n").unwrap();
        assert_eq!(
            draft,
            Draft { title: "Input method drops characters in the terminal".into(), kind: Some(Kind::Bug) }
        );
        let quoted = parse_draft("`feature`\n\"Filter tasks by project\"").unwrap();
        assert_eq!(quoted.title, "Filter tasks by project");
        assert_eq!(quoted.kind, Some(Kind::Feature));
        assert_eq!(parse_draft("Sure! Here is a title"), None);
        assert_eq!(parse_draft("bug"), None);
    }

    #[test]
    fn falls_back_to_the_first_line() {
        assert_eq!(plain_title("\n  中文输入会丢字  \nmore"), "中文输入会丢字");
        assert_eq!(plain_title(&"字".repeat(200)).chars().count(), TITLE_CHARS);
    }

    #[test]
    fn the_body_starts_with_the_users_words() {
        let body = issue_body("Typing drops characters", Some(Kind::Bug), "Duolo 0.9.2 (macos-aarch64) · macOS 15.3");
        assert_eq!(
            body,
            "Typing drops characters\n\n---\nKind: bug\nDuolo 0.9.2 (macos-aarch64) · macOS 15.3\nSent from Duolo\n"
        );
        assert!(!issue_body("x", None, "about").contains("Kind:"));
    }

    #[test]
    fn removes_personal_details() {
        let home = Path::new("/Users/alice");
        let text = "Crash in /Users/alice/code/app, mail me at alice@example.com, token ghp_abcdefghijklmnop123456.";
        assert_eq!(scrub(text, home), "Crash in ~/code/app, mail me at [removed], token [removed].");
        let key = "key=sk-proj-0123456789abcdef and 3f9a0c1e7b2d4a6f8e0c2b4d6a8f0e1c2b3d4e5f";
        assert_eq!(scrub(key, home), "key=[removed] and [removed]");
        assert_eq!(scrub("sk-proj-0123456789abcdef", home), "[removed]");
        assert_eq!(scrub("Version 0.9.2 @ 3pm, see #482", home), "Version 0.9.2 @ 3pm, see #482");
        // Versions and remotes developers paste are what maintainers need.
        let kept = "fails with codex@0.175.0 and react@18.3.1 from git@github.com:me/repo.git";
        assert_eq!(scrub(kept, home), kept);
        assert_eq!(scrub("write to dev.team+duolo@mail.example.co.uk.", home), "write to [removed].");
        // Chinese punctuation ends a word, so the address in it goes.
        assert_eq!(
            scrub("邮箱：dev@example.com。令牌 ghp_abcdefghijklmnop123456，谢谢", home),
            "邮箱：[removed]。令牌 [removed]，谢谢"
        );
    }

    #[test]
    fn reads_the_issue_number() {
        assert_eq!(issue_number("https://github.com/OtterMind/duolo/issues/493"), Some(493));
        assert_eq!(issue_number("https://github.com/OtterMind/duolo/issues/493/"), Some(493));
        assert_eq!(issue_number(""), None);
    }

    #[test]
    fn similar_issues_open_first() {
        let json = r#"[
            {"number":1,"title":"Old","url":"u1","state":"CLOSED"},
            {"number":2,"title":"Open one","url":"u2","state":"OPEN"},
            {"number":3,"title":"Another","url":"u3","state":"OPEN"},
            {"number":4,"title":"More","url":"u4","state":"OPEN"}
        ]"#;
        let found = parse_similar(json);
        assert_eq!(found.iter().map(|s| s.number).collect::<Vec<_>>(), [2, 3, 4]);
        assert_eq!(found[0].state, "open");
        assert!(parse_similar("not json").is_empty());
    }

    #[test]
    fn reads_issue_states() {
        let json = r#"{"data":{"repository":{
            "i1":{"number":1,"state":"OPEN","stateReason":null},
            "i2":{"number":2,"state":"CLOSED","stateReason":"COMPLETED"},
            "i3":{"number":3,"state":"CLOSED","stateReason":"NOT_PLANNED"},
            "i4":{"number":4,"state":"CLOSED","stateReason":"DUPLICATE"},
            "i5":null
        }}}"#;
        let states = parse_states(json);
        assert_eq!(
            states.into_iter().collect::<Vec<_>>(),
            [(1, "open"), (2, "done"), (3, "declined"), (4, "duplicate")]
        );
    }

    #[test]
    fn reads_the_linux_name() {
        assert_eq!(
            os_release_name("NAME=Ubuntu\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n").as_deref(),
            Some("Ubuntu 24.04.1 LTS")
        );
        assert_eq!(os_release_name("NAME=x\n"), None);
    }

    /// Keeps storage in memory and answers `agent/ask` with a fixed text.
    #[derive(Default)]
    struct Fake {
        stored: Mutex<BTreeMap<String, Value>>,
        answer: Option<&'static str>,
    }

    impl HostApi for Fake {
        fn call(&self, method: &str, params: Value) -> Result<Value, PluginError> {
            match method {
                method::STORAGE_GET => {
                    let key = params["key"].as_str().unwrap();
                    Ok(json!({ "value": self.stored.lock().unwrap().get(key).cloned().unwrap_or(Value::Null) }))
                }
                method::STORAGE_SET => {
                    let key = params["key"].as_str().unwrap().to_string();
                    self.stored.lock().unwrap().insert(key, params["value"].clone());
                    Ok(Value::Null)
                }
                method::AGENT_ASK => match self.answer {
                    Some(text) => Ok(json!({ "text": text })),
                    None => Err(PluginError::new(ErrorCode::CommandFailed, "no agent")),
                },
                other => panic!("unexpected {other}"),
            }
        }
    }

    #[test]
    fn drafts_with_the_agent_or_without() {
        let with = Fake { answer: Some("feature\nFilter tasks by project"), ..Default::default() };
        assert_eq!(draft(&with, "能按项目筛选任务吗").kind, Some(Kind::Feature));
        let without = Fake::default();
        assert_eq!(draft(&without, "能按项目筛选任务吗"), Draft { title: "能按项目筛选任务吗".into(), kind: None });
        assert_eq!(draft(&without, "mail dev@example.com").title, "mail [removed]", "the fallback is scrubbed too");
    }

    /// The agent and the search see the words scrubbed, before the user sends anything.
    #[test]
    fn nothing_personal_leaves_before_sending() {
        /// Remembers the prompt the agent was asked.
        #[derive(Default)]
        struct Asked(Mutex<String>);
        impl HostApi for Asked {
            fn call(&self, _: &str, params: Value) -> Result<Value, PluginError> {
                *self.0.lock().unwrap() = params["prompt"].as_str().unwrap_or_default().to_string();
                Ok(json!({ "text": "bug\nCrash" }))
            }
        }
        let host = Asked::default();
        draft(&host, "Crash, mail me at dev@example.com");
        let prompt = host.0.lock().unwrap().clone();
        assert!(prompt.contains("mail me at [removed]") && !prompt.contains("example.com"), "{prompt}");

        let service = service();
        search("邮箱：dev@example.com。打字会丢字", Via::Duolo);
        let received = service.received.lock().unwrap().clone();
        let (target, _) = received.iter().find(|(target, _)| target.starts_with("/v1/feedback/search?")).unwrap();
        assert!(!target.contains("example.com") && !target.contains("dev%40"), "{target}");
    }

    #[test]
    fn says_when_the_words_are_too_long() {
        duolo_core::i18n::set_locale("en");
        let text = format!("{}END-MARK", "x".repeat(TEXT_CHARS));
        let count = text.chars().count();
        let sent = Submit { text, title: "Long".into(), kind: None, key: None };
        let err = user_error(submit(&Fake::default(), sent, Via::Duolo).unwrap_err());
        assert_eq!(err.message, duolo_core::tf("feedback.tooLong", &[("max", &TEXT_CHARS), ("count", &count)]));
    }

    #[test]
    fn prereleases_come_before_their_release() {
        assert!(older("1.2.0-rc.1", "1.2.0"));
        assert!(older("1.2.0-rc.1", "1.2.0-rc.2"));
        assert!(older("1.2.0-rc.2", "1.2.0-rc.10"));
        assert!(older("1.2.0-alpha", "1.2.0-alpha.1"));
        assert!(older("1.1.9", "1.2.0-rc.1"));
        assert!(!older("1.2.0", "1.2.0-rc.1"));
        assert!(!older("1.2.0", "1.2.0"));
        assert!(!older("unknown", "1.2.0"));
    }

    #[test]
    fn remembers_each_issue_once_newest_first() {
        let host = Fake::default();
        let report = |number, mine| Report {
            number,
            title: format!("#{number}"),
            url: String::new(),
            mine,
            at: 0,
            version: String::new(),
        };
        remember(&host, report(1, true));
        remember(&host, report(2, false));
        remember(&host, report(1, false));
        let all = reports(&host);
        assert_eq!(all.iter().map(|r| (r.number, r.mine)).collect::<Vec<_>>(), [(1, true), (2, false)]);
        for n in 10..(10 + MINE as u64) {
            remember(&host, report(n, true));
        }
        assert_eq!(reports(&host).len(), MINE);
    }

    /// A stand-in for Duolo's feedback service on a local port, answering by path; what it was sent, in order.
    struct FakeService {
        received: Arc<Mutex<Vec<(String, Value)>>>,
    }

    fn service() -> &'static FakeService {
        static SERVICE: std::sync::OnceLock<FakeService> = std::sync::OnceLock::new();
        SERVICE.get_or_init(|| {
            use std::io::{BufRead, BufReader, Read, Write};
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            std::env::set_var("DUOLO_FEEDBACK_SERVER", format!("http://{address}"));
            std::env::set_var("DUOLO_FEEDBACK_FIXED_URL", format!("http://{address}/fixed-issues.json"));
            let received = Arc::new(Mutex::new(Vec::new()));
            let log = received.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut reader = BufReader::new(stream);
                    let mut first = String::new();
                    reader.read_line(&mut first).unwrap();
                    let target = first.split(' ').nth(1).unwrap_or_default().to_string();
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                            length = n.trim().parse().unwrap();
                        }
                    }
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
                    log.lock().unwrap().push((target.clone(), body));
                    let (status, answer) = match target.split('?').next().unwrap() {
                        "/v1/feedback" => ("200 OK", json!({ "number": 120, "url": "https://github.com/OtterMind/duolo/issues/120" })),
                        "/v1/feedback/7/plus-one" => ("200 OK", json!({ "count": 3 })),
                        "/v1/feedback/8/plus-one" => ("429 Too Many Requests", json!({ "error": "rateLimited" })),
                        "/v1/feedback/states" => ("200 OK", json!({ "states": { "7": "done", "120": "open", "9": "odd" } })),
                        "/fixed-issues.json" => ("200 OK", json!({ "version": 1, "fixed": { "7": "0.9.3" } })),
                        _ => ("503 Service Unavailable", json!({ "error": "feedbackUnavailable" })),
                    };
                    let text = answer.to_string();
                    let mut stream = reader.into_inner();
                    let reply = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}", text.len());
                    let _ = stream.write_all(reply.as_bytes());
                }
            });
            FakeService { received }
        })
    }

    #[test]
    fn without_gh_the_service_files_counts_and_tells_states() {
        let service = service();
        let host = Fake::default();
        let sent = Submit {
            text: "Typing drops characters".into(),
            title: "Input drops characters".into(),
            kind: Some(Kind::Bug),
            key: Some("submission-1".into()),
        };
        let report = submit(&host, sent, Via::Duolo).unwrap();
        assert_eq!((report.number, report.mine), (120, true));
        let joined =
            Report { number: 7, title: "Same".into(), url: "u".into(), mine: false, at: 0, version: String::new() };
        join(&host, joined, Via::Duolo).unwrap();

        let received = service.received.lock().unwrap().clone();
        let (_, filed) = received.iter().find(|(target, _)| target == "/v1/feedback").unwrap();
        assert_eq!(filed["title"], "Input drops characters");
        assert_eq!(filed["kind"], "bug");
        assert_eq!(filed["key"], "submission-1", "one key for every try of a submission");
        assert!(filed["body"].as_str().unwrap().starts_with("Typing drops characters\n\n---\nKind: bug\n"));
        let install = filed["install"].as_str().unwrap().to_string();
        assert!(install.len() >= 8);
        let (_, plus_one) = received.iter().find(|(target, _)| target == "/v1/feedback/7/plus-one").unwrap();
        assert_eq!(plus_one["install"], install, "one id for this installation");

        let list = mine(&host, Via::Duolo);
        let states: Vec<(u64, Value)> =
            list.as_array().unwrap().iter().map(|m| (m["number"].as_u64().unwrap(), m["state"].clone())).collect();
        assert_eq!(states, [(7, json!("done")), (120, json!("open"))]);
        let fixed_in: Vec<Value> = list.as_array().unwrap().iter().map(|m| m["fixedIn"].clone()).collect();
        assert_eq!(fixed_in, [json!("0.9.3"), Value::Null]);
    }

    #[test]
    fn the_services_refusals_are_in_the_users_words() {
        service();
        duolo_core::i18n::set_locale("en");
        let host = Fake::default();
        let joined =
            Report { number: 8, title: "Busy".into(), url: "u".into(), mine: false, at: 0, version: String::new() };
        let err = user_error(join(&host, joined, Via::Duolo).unwrap_err());
        assert_eq!(err.message, duolo_core::t("feedback.error.rateLimited"));
        let unknown = service_get("/v1/elsewhere", &[]).unwrap_err();
        assert_eq!(user_error(unknown).message, duolo_core::t("feedback.error.unavailable"));
        assert_eq!(Refused("offline".into()).shown(), duolo_core::t("feedback.error.offline"));
        assert_eq!(Refused("feedbackFailed".into()).shown(), duolo_core::t("feedback.error.failed"));
    }

    #[test]
    fn reads_which_release_fixed_what() {
        let fixed = parse_fixed(r#"{"version":1,"fixed":{"12":"0.9.3","x":"1.0.0","13":7}}"#);
        assert_eq!(fixed.into_iter().collect::<Vec<_>>(), [(12, "0.9.3".to_string())]);
        assert!(parse_fixed("<html>Not Found</html>").is_empty());
    }

    #[test]
    fn tells_each_outcome_once() {
        duolo_core::i18n::set_locale("en");
        /// Also records notices.
        #[derive(Default)]
        struct Telling {
            store: Fake,
            notices: Mutex<Vec<String>>,
        }
        impl HostApi for Telling {
            fn call(&self, method: &str, params: Value) -> Result<Value, PluginError> {
                if method == method::NOTIFY {
                    self.notices.lock().unwrap().push(params["body"].as_str().unwrap().to_string());
                    return Ok(Value::Null);
                }
                self.store.call(method, params)
            }
        }
        let host = Telling::default();
        let report = |number, title: &str| Report {
            number,
            title: title.into(),
            url: String::new(),
            mine: true,
            at: 0,
            version: String::new(),
        };
        remember(&host, report(1, "Input drops characters"));
        remember(&host, report(2, "Split terminals"));
        remember(&host, report(3, "Filter by project"));
        let states: BTreeMap<u64, &str> = [(1, "done"), (2, "declined"), (3, "done")].into();
        let fixed: BTreeMap<u64, String> = [(1, "999.0.0".to_string())].into();

        tell(&host, &fixed, &states);
        let notices = host.notices.lock().unwrap().clone();
        assert_eq!(notices.len(), 2, "issue 3 is done but in no release yet: {notices:?}");
        assert!(notices.iter().any(|n| n.contains("Input drops characters") && n.contains("999.0.0")));
        assert!(notices.iter().any(|n| n.contains("Split terminals")));

        tell(&host, &fixed, &states);
        assert_eq!(host.notices.lock().unwrap().len(), 2, "nothing new, nothing told");

        let fixed: BTreeMap<u64, String> = [(1, "999.0.0".to_string()), (3, "0.0.1".to_string())].into();
        tell(&host, &fixed, &states);
        let notices = host.notices.lock().unwrap().clone();
        assert_eq!(notices.len(), 3);
        assert_eq!(notices[2], notice("Filter by project", "fixed:0.0.1"));
        assert_ne!(notice("x", "fixed:0.0.1"), notice("x", "fixed:999.0.0"), "already have it, or update to get it");

        // Reported on a prerelease, fixed in its release: that is news.
        remember(&host, Report { version: "998.0.0-rc.1".into(), ..report(5, "Fixed in the release") });
        tell(&host, &[(5, "998.0.0".to_string())].into(), &states);
        assert_eq!(host.notices.lock().unwrap().len(), 4);

        // Joined on a version that already had the fix (the user still runs into it): "fixed" is no news.
        let joined = Report { version: "1.2.0".into(), ..report(4, "Still broken") };
        remember(&host, joined);
        let fixed: BTreeMap<u64, String> = [(4, "1.0.0".to_string())].into();
        tell(&host, &fixed, &states);
        assert_eq!(host.notices.lock().unwrap().len(), 4);
    }

    /// Storage changes from commands running at once take turns: none is lost.
    #[test]
    fn concurrent_changes_keep_every_issue() {
        /// Storage that is slow to answer, so unguarded read-change-write cycles would overlap.
        #[derive(Default)]
        struct Slow(Fake);
        impl HostApi for Slow {
            fn call(&self, method: &str, params: Value) -> Result<Value, PluginError> {
                if method == method::STORAGE_GET {
                    std::thread::sleep(Duration::from_millis(5));
                }
                self.0.call(method, params)
            }
        }
        let host = Arc::new(Slow::default());
        let threads: Vec<_> = (1..=8u64)
            .map(|n| {
                let host = host.clone();
                std::thread::spawn(move || {
                    let report = Report {
                        number: n,
                        title: String::new(),
                        url: String::new(),
                        mine: true,
                        at: 0,
                        version: String::new(),
                    };
                    remember(host.as_ref(), report);
                    install(host.as_ref())
                })
            })
            .collect();
        let ids: BTreeSet<String> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(ids.len(), 1, "one id for this installation");
        assert_eq!(reports(host.as_ref()).len(), 8);
    }

    #[test]
    fn answers_only_its_commands() {
        let mut plugin = Feedback::default();
        let started = plugin.activate(Arc::new(Fake::default())).unwrap();
        assert_eq!(started.commands, COMMANDS);
        let unknown = CommandRunParams { command: "nope".into(), args: vec![], agent: None, task: None };
        let job = plugin.command_job(&unknown).unwrap();
        assert_eq!(job().unwrap_err().code, ErrorCode::UnknownMethod);
    }
}

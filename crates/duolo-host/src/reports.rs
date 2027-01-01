//! Sends the error records in `duolo_core::reports` to Duolo's developers, and the logs a user chose to send
//! (docs/error-reporting.md). Only the desktop app does; it collects those of its remote hosts first.

use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use duolo_core::reports::{is_official, state, Report, Reports, State};
use duolo_core::store::{load_json, save_private_json};
use duolo_core::{redact, Paths, Settings, UserError};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{HostState, Runtime};

/// After startup, which has better things to do.
const FIRST: Duration = Duration::from_secs(45);
const EVERY: Duration = Duration::from_secs(15 * 60);
/// While the server can't be reached or asks to wait, each wait is twice the last, up to this.
const LONGEST: Duration = Duration::from_secs(6 * 3600);
const TIMEOUT: Duration = Duration::from_secs(20);
const HOST_TIMEOUT: Duration = Duration::from_secs(10);
/// The one release that asked first: what it recorded was to be sent only once the user had answered its notice.
const ASKED_FIRST: &str = "0.2.53";

pub(crate) fn start(host: Arc<Runtime>) {
    let spawned = thread::Builder::new().name("reports".into()).spawn(move || {
        let mut wait = FIRST;
        loop {
            thread::sleep(wait);
            wait = match round(&host) {
                Ok(()) => EVERY,
                Err(_) => (wait.max(EVERY) * 2).min(LONGEST),
            };
        }
    });
    if let Err(err) = spawned {
        eprintln!("reports: {err}");
    }
}

/// Where this Duolo's files are and the server it uses, read without keeping the engine.
fn place(host: &HostState) -> (&Paths, String) {
    (host.paths(), host.engine().config().server.clone())
}

pub fn current_state(host: &HostState) -> State {
    let (paths, server) = place(host);
    state(&Settings::load(&paths.settings_file()).unwrap_or_else(|_| Settings::lost()), &server)
}

fn round(host: &HostState) -> Result<()> {
    let (paths, server) = place(host);
    let reports = Reports::new(paths);
    // Can't be read now: whether it was turned off isn't known, so neither sent nor forgotten.
    let settings = Settings::load(&paths.settings_file())?;
    match state(&settings, &server) {
        State::On => {}
        // The release app may share this folder with a development build: what waits is its to send.
        State::Development => return Ok(()),
        State::Off | State::Environment | State::OtherServer => {
            duolo_core::errors::forget(&reports);
            discard_on_hosts(host);
            return Ok(());
        }
    }
    duolo_core::errors::settle();
    collect_from_hosts(host, &reports);
    // The setting can change while we wait for a slow remote.
    let settings = Settings::load(&paths.settings_file())?;
    if state(&settings, &server) != State::On {
        duolo_core::errors::forget(&reports);
        return Ok(());
    }
    reports.retain(|report| may_send(&settings, report));
    send(&reports, |due| post(&server, due))
}

fn may_send(settings: &Settings, report: &Report) -> bool {
    settings.error_reports_told == Some(true) || report.record.version != ASKED_FIRST
}

fn discard_on_hosts(host: &HostState) {
    let Some(hosts) = host.hosts.get() else { return };
    for entry in hosts.connected() {
        let _ = hosts.call_within(&entry.id, "take_error_reports", json!({}), HOST_TIMEOUT);
    }
}

/// A timeout at either step is safe to retry. Do not fall back to the destructive legacy call.
fn collect_from_hosts(host: &HostState, reports: &Reports) {
    let Some(hosts) = host.hosts.get() else { return };
    for entry in hosts.connected() {
        let Ok(batch) = hosts.call_within(&entry.id, "offer_error_reports", json!({}), HOST_TIMEOUT) else { continue };
        let Ok((token, mut records)) = serde_json::from_value::<(String, Vec<Report>)>(batch) else { continue };
        let kind = if crate::ssh::is_ssh(&entry.id) {
            "ssh"
        } else if entry.id.starts_with("wsl:") {
            "wsl"
        } else {
            "remote"
        };
        for report in &mut records {
            if report.record.facts.len() < duolo_core::errors::MAX_FACTS {
                report.record.facts.entry("host".into()).or_insert_with(|| kind.into());
            }
        }
        if reports.receive(&token, records) {
            let _ = hosts.call_within(&entry.id, "acknowledge_error_reports", json!({ "token": token }), HOST_TIMEOUT);
        }
    }
}

pub(crate) fn offer(paths: &Paths) -> Option<(String, Vec<Report>)> {
    let reports = Reports::new(paths);
    if state(&Settings::default(), duolo_core::config::DEFAULT_SERVER) == State::Environment {
        duolo_core::errors::forget(&reports);
        return None;
    }
    duolo_core::errors::settle();
    reports.offer(&uuid::Uuid::new_v4().simple().to_string())
}

/// What the server said to some reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Taken,
    /// Never will be: something in them isn't as the server knows it.
    Refused,
}

/// `Err`: try again later.
fn send(reports: &Reports, post: impl Fn(&[Report]) -> Result<Answer>) -> Result<()> {
    let due = reports.due();
    if due.is_empty() {
        return Ok(());
    }
    if post(&due)? == Answer::Taken {
        due.iter().for_each(|report| reports.sent(report));
        return Ok(());
    }
    // One of them spoils the rest.
    for report in &due {
        let mut told = report.clone();
        let mut answer = post(std::slice::from_ref(&told))?;
        if answer == Answer::Refused && !told.record.facts.is_empty() {
            // A server from before facts refuses what has them.
            told.record.facts.clear();
            answer = post(std::slice::from_ref(&told))?;
        }
        match answer {
            // As it was sent: the user can look at it.
            Answer::Taken => reports.sent_as(report, &told),
            Answer::Refused => reports.dropped(report),
        }
    }
    Ok(())
}

fn agent() -> ureq::Agent {
    // The computer's address and Duolo's version are all a request says; no `User-Agent` of the system.
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .user_agent("Duolo")
        .build()
        .into()
}

fn post(server: &str, reports: &[Report]) -> Result<Answer> {
    let url = format!("{}/v1/reports", server.trim_end_matches('/'));
    let status = agent().post(url).send_json(json!({ "reports": reports }))?.status().as_u16();
    match status {
        200..=299 => Ok(Answer::Taken),
        400 | 413 | 422 => Ok(Answer::Refused),
        // 404: a server from before error reports.
        _ => anyhow::bail!("the server answered {status}"),
    }
}

/// This host's records, for the desktop to send; none where its environment says not to.
pub(crate) fn take(paths: &Paths) -> Vec<Report> {
    duolo_core::errors::settle();
    let taken = Reports::new(paths).take();
    // Only this computer's environment matters: the server and the setting are the desktop's to check.
    let settings = Settings::default();
    if state(&settings, duolo_core::config::DEFAULT_SERVER) == State::Environment {
        return Vec::new();
    }
    taken
}

/// Turns sending on or off. Either way what waited is forgotten: what happened while it was off is not sent once it is
/// on again.
///
/// Asks the remote hosts, so it may take seconds.
pub fn set_enabled(host: &HostState, on: bool) -> Result<()> {
    let paths = host.paths();
    let reports = Reports::new(paths);
    if on {
        // Before the sender may collect or send them.
        discard_on_hosts(host);
        duolo_core::errors::forget(&reports);
    }
    Settings::update(&paths.settings_file(), |s| {
        s.error_reports = Some(on);
        s.error_reports_told = Some(true);
    })?;
    if !on {
        duolo_core::errors::forget(&reports);
    }
    Ok(())
}

pub fn history(host: &HostState) -> Vec<duolo_core::reports::Sent> {
    Reports::new(host.paths()).history()
}

/// Logs in a bundle: name, and how much of its end.
const LOGS: &[(&str, usize)] = &[
    ("errors.log", 200 * 1024),
    ("duolo.log", 400 * 1024),
    ("link.log", 100 * 1024),
    ("hold.log", HOST_LOG),
    ("hold-starts.log", HOST_LOG),
    ("serve.log", HOST_LOG),
];
const HOST_LOG: usize = 60 * 1024;
/// The server takes 1.5 MB.
const MAX_BUNDLE: usize = 1024 * 1024;
/// How long the server keeps a bundle (server/src/reports.ts).
const KEEP: Duration = Duration::from_secs(14 * 24 * 3600);

/// The logs to send, as the user sees them first and may change them.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bundle {
    pub text: String,
    /// Whether this Duolo uses the developers' server; with another one the user can only copy the text.
    pub can_send: bool,
}

/// A bundle sent before, which can still be deleted.
#[derive(Debug, Clone, Serialize)]
pub struct SentBundle {
    pub id: String,
    /// Unix seconds.
    pub at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Receipt {
    id: String,
    /// Deletes it on the server.
    key: String,
    at: u64,
}

pub fn bundle(host: &HostState) -> Bundle {
    let (paths, server) = place(host);
    let names = names(host);
    let mut text = format!(
        "Duolo {} ({} {}, {})\n{}\n",
        duolo_core::build(),
        std::env::consts::OS,
        duolo_core::system::version().unwrap_or("?"),
        std::env::consts::ARCH,
        duolo_core::log::utc(SystemTime::now()),
    );
    let logs = paths.logs();
    let mut remote: Vec<_> = std::fs::read_dir(&logs)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("host-") && name.ends_with(".log"))
        .collect();
    remote.sort();
    let mut add = |title: &str, raw: &str| {
        let tail = redact::private(raw, &names);
        let section = format!("\n===== {title} =====\n{}\n", tail.trim_end());
        if !tail.trim().is_empty() && text.len() + section.len() <= MAX_BUNDLE {
            text.push_str(&section);
        }
    };
    LOGS.iter().for_each(|(name, most)| add(name, &tail(&logs.join(name), *most)));
    if let Some(hosts) = host.hosts.get() {
        let until = Instant::now() + Duration::from_secs(3);
        for (n, entry) in hosts.connected().iter().filter(|h| crate::ssh::is_ssh(&h.id)).enumerate() {
            let Some(wait) = until.checked_duration_since(Instant::now()) else { break };
            if let Ok(serde_json::Value::String(raw)) = hosts.call_within(&entry.id, "diagnostic_tail", json!({}), wait)
            {
                if raw.len() <= HOST_LOG * 2 {
                    add(&format!("ssh {} serve.log", n + 1), &raw);
                }
            }
        }
    }
    // Not under their names, which are the hosts'.
    remote.iter().enumerate().for_each(|(n, name)| add(&format!("host {}", n + 1), &tail(&logs.join(name), HOST_LOG)));
    Bundle { text, can_send: is_official(&server) || server.starts_with("http://localhost:") }
}

pub(crate) fn diagnostic_tail(host: &HostState) -> String {
    redact::private(&tail(&host.paths().logs().join("serve.log"), HOST_LOG), &names(host))
}

/// What this computer calls things, to take out of the logs.
fn names(host: &HostState) -> Vec<(String, &'static str)> {
    let mut names = Vec::new();
    let home = duolo_core::process::home_dir();
    names.extend(home.file_name().map(|user| (user.to_string_lossy().into_owned(), "[user]")));
    // Also those that can't be reached, which the logs may be about.
    for (entry, _) in host.hosts.get().map(|hosts| hosts.list()).unwrap_or_default() {
        names.push((entry.name, "[host]"));
    }
    let engine = host.engine();
    let state = engine.state();
    names.extend(state.projects.iter().map(|project| (project.name.clone(), "[project]")));
    for task in &state.tasks {
        names.push((task.title.clone(), "[task]"));
        // A branch as short as `main` says nothing.
        if !matches!(task.branch.as_str(), "main" | "master") {
            names.push((task.branch.clone(), "[branch]"));
        }
    }
    names
}

/// The last `most` bytes of a log from the start of a line, with the end of the one before it (`<name>.1`) when it is
/// shorter.
fn tail(path: &Path, most: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let read = |path: &Path, limit: usize| -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        // One extra byte distinguishes a complete log from a cut first line.
        let offset = size.saturating_sub(limit as u64 + 1);
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let mut bytes = read(path, most).unwrap_or_default();
    if bytes.len() < most {
        let mut before = path.as_os_str().to_owned();
        before.push(".1");
        if let Ok(mut older) = read(Path::new(&before), most - bytes.len()) {
            older.append(&mut bytes);
            bytes = older;
        }
    }
    let cut = bytes.len().saturating_sub(most);
    let start = if cut == 0 { 0 } else { bytes[cut..].iter().position(|b| *b == b'\n').map_or(cut, |at| cut + at + 1) };
    String::from_utf8_lossy(&bytes[start..]).replace('\0', "")
}

/// Sends `text`, as the user left it, and keeps the receipt. Returns the number to quote.
pub fn send_bundle(host: &HostState, text: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Answer {
        id: String,
        key: String,
    }
    let (paths, server) = place(host);
    let url = format!("{}/v1/diagnostics", server.trim_end_matches('/'));
    let mut res = agent().post(url).send_json(json!({ "body": text })).map_err(|_| UserError::ServerUnreachable)?;
    match res.status().as_u16() {
        200..=299 => {}
        429 => return Err(UserError::TooManyBundles.into()),
        status => anyhow::bail!("the server answered {status}"),
    }
    let Answer { id, key } = res.body_mut().read_json().context("unexpected response")?;
    let mut receipts = receipts_in(paths);
    receipts.insert(0, Receipt { id: id.clone(), key, at: now() });
    save_private_json(&receipts_file(paths), &receipts)?;
    Ok(id)
}

/// The bundles sent that the server still has, latest first.
pub fn bundles_sent(host: &HostState) -> Vec<SentBundle> {
    receipts_in(host.paths()).into_iter().map(|Receipt { id, at, .. }| SentBundle { id, at }).collect()
}

pub fn delete_bundle(host: &HostState, id: &str) -> Result<()> {
    let (paths, server) = place(host);
    let mut receipts = receipts_in(paths);
    let Some(receipt) = receipts.iter().find(|receipt| receipt.id == id) else { return Ok(()) };
    let url = format!("{}/v1/diagnostics/{id}", server.trim_end_matches('/'));
    let res = agent().delete(url).header("duolo-key", &receipt.key).call().map_err(|_| UserError::ServerUnreachable)?;
    anyhow::ensure!(res.status().is_success(), "the server answered {}", res.status());
    receipts.retain(|receipt| receipt.id != id);
    save_private_json(&receipts_file(paths), &receipts)
}

fn receipts_file(paths: &Paths) -> std::path::PathBuf {
    paths.reports().join("diagnostics.json")
}

fn receipts_in(paths: &Paths) -> Vec<Receipt> {
    let mut receipts: Vec<Receipt> = load_json(&receipts_file(paths)).unwrap_or_default();
    let now = now();
    receipts.retain(|receipt| now.saturating_sub(receipt.at) < KEEP.as_secs());
    receipts
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use duolo_core::errors::{Error, Program, Record};

    use super::*;

    fn with_reports(codes: &[&str]) -> (tempfile::TempDir, Reports) {
        let dir = tempfile::tempdir().unwrap();
        let reports = Reports::new(&Paths::at(dir.path()));
        for code in codes {
            let error = Error::Failure { name: "command.x".into(), code: (*code).into(), cause: None };
            reports.add(&Record::new(Program::App, error), 1);
        }
        (dir, reports)
    }

    fn is_bad(report: &Report) -> bool {
        matches!(&report.record.error, Error::Failure { code, .. } if code == "bad")
    }

    #[test]
    fn one_refused_report_does_not_hold_up_the_others() {
        let (_dir, reports) = with_reports(&["a", "bad", "c"]);
        let post = |due: &[Report]| Ok(if due.iter().any(is_bad) { Answer::Refused } else { Answer::Taken });
        send(&reports, post).unwrap();
        assert_eq!(reports.history().len(), 2);
        assert!(reports.take().is_empty());
    }

    #[test]
    fn retry_without_diagnostic_facts_subtracts_the_original() {
        let (_dir, reports) = with_reports(&[]);
        let error = Error::Failure { name: "command.view_document".into(), code: "internal".into(), cause: None };
        let mut record = Record::new(Program::App, error);
        record.facts.insert("host".into(), "ssh".into());
        reports.add(&record, 4);
        send(&reports, |due| {
            if !due[0].record.facts.is_empty() {
                return Ok(Answer::Refused);
            }
            reports.add(&record, 2);
            Ok(Answer::Taken)
        })
        .unwrap();
        let sent = &reports.history()[0].report;
        assert!(sent.record.facts.is_empty());
        assert_eq!(sent.count, 4);
        assert_eq!(reports.take()[0].count, 2);
    }

    #[test]
    fn what_could_not_be_sent_waits() {
        let (_dir, reports) = with_reports(&["a"]);
        assert!(send(&reports, |_| anyhow::bail!("offline")).is_err());
        assert_eq!(reports.due().len(), 1);
        assert!(reports.history().is_empty());
    }

    #[test]
    fn what_waited_for_an_answer_that_never_came_is_forgotten() {
        let (_dir, reports) = with_reports(&["new"]);
        let error = Error::Failure { name: "command.x".into(), code: "old".into(), cause: None };
        reports.add(&Record { version: ASKED_FIRST.into(), ..Record::new(Program::App, error) }, 1);
        let answered = Settings { error_reports_told: Some(true), ..Settings::default() };
        reports.retain(|report| may_send(&answered, report));
        assert_eq!(reports.due().len(), 2);
        reports.retain(|report| may_send(&Settings::default(), report));
        assert!(reports.take().iter().all(|report| report.record.version != ASKED_FIRST));
    }

    #[test]
    fn nothing_is_sent_or_forgotten_while_the_settings_cannot_be_read() {
        let (dir, reports) = with_reports(&["a"]);
        let paths = Paths::at(dir.path());
        let host = HostState::new(duolo_engine::Engine::open(paths.clone()).unwrap());
        let _ = std::fs::remove_file(paths.settings_file());
        std::fs::create_dir(paths.settings_file()).unwrap();
        assert!(round(&host).is_err());
        assert_eq!(reports.due().len(), 1);
        assert_ne!(current_state(&host), State::On);
    }

    #[test]
    fn an_empty_queue_makes_no_request() {
        let (_dir, reports) = with_reports(&[]);
        let calls = RefCell::new(0);
        send(&reports, |_| {
            *calls.borrow_mut() += 1;
            Ok(Answer::Taken)
        })
        .unwrap();
        assert_eq!(*calls.borrow(), 0);
    }

    /// Logs are often sent about a host that can't be reached.
    #[test]
    fn a_bundle_leaves_out_the_name_of_a_host_that_is_not_connected() {
        use crate::hosts::{HostEntry, Hosts, Launch};
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        std::fs::create_dir_all(paths.logs()).unwrap();
        std::fs::write(paths.logs().join("duolo.log"), "cannot reach Acmebuild\n").unwrap();
        std::fs::write(paths.logs().join("hold.log"), "holder failed\n").unwrap();
        std::fs::write(paths.logs().join("hold-starts.log"), "terminal 1: asked for\n").unwrap();
        std::fs::write(paths.logs().join("serve.log"), "user@example.org: server failed\n").unwrap();
        let host = HostState::new(duolo_engine::Engine::open(paths.clone()).unwrap());
        let hosts = Hosts::new(paths, |_| {});
        let program = dir.path().join("missing").to_string_lossy().into_owned();
        let launch = Launch::Command { program, args: vec![], env: Default::default() };
        hosts.connect(HostEntry { id: "acme".into(), name: "Acmebuild".into(), launch });
        assert!(host.hosts.set(hosts).is_ok());
        let text = bundle(&host).text;
        assert!(text.contains("cannot reach [host]"), "{text}");
        assert!(text.contains("terminal 1: asked for"), "{text}");
        assert!(text.contains("holder failed") && text.contains("server failed"), "{text}");
        assert!(!text.contains("user@example.org") && !diagnostic_tail(&host).contains("user@example.org"));
    }

    #[test]
    fn a_tail_starts_at_a_line_and_goes_on_from_the_older_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("duolo.log");
        std::fs::write(&path, "third\nfourth\n").unwrap();
        std::fs::write(dir.path().join("duolo.log.1"), "first\nsecond\n").unwrap();
        assert_eq!(tail(&path, 1000), "first\nsecond\nthird\nfourth\n");
        assert_eq!(tail(&path, 16), "third\nfourth\n");
        assert_eq!(tail(&path, 9), "fourth\n");
        assert_eq!(tail(&dir.path().join("none.log"), 9), "");
    }
}

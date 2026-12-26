//! Error records waiting to be sent to Duolo's developers, and those sent (docs/error-reporting.md). Every Duolo
//! process adds to `~/.duolo/reports/pending/`, a file per error; only the desktop app sends them (`duolo_host::reports`).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::errors::{Error, Record};
use crate::store::{load_json, save_json};
use crate::{Paths, Settings};

/// Different errors that wait at most; more are only in the log.
const MAX_PENDING: usize = 50;
/// Errors sent on one day at most.
pub const MAX_PER_DAY: usize = 20;
/// Sent ones kept for the user to look at.
const KEEP_SENT: usize = 100;
/// One nobody sent in this long says nothing about today's Duolo.
const KEEP_PENDING: Duration = Duration::from_secs(30 * 24 * 3600);

/// An error as it is sent: how often it happened since `day` (UTC).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub day: String,
    pub count: u32,
    pub record: Record,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    /// When, in UTC.
    pub at: String,
    pub report: Report,
}

/// Whether errors are sent, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    On,
    /// The user hasn't been told about it yet: errors wait.
    Untold,
    /// Turned off by the user.
    Off,
    /// `DO_NOT_TRACK` is set, or this is a CI job.
    Environment,
    /// Duolo uses a server of the user's own, or none: nothing goes to the official one.
    OtherServer,
    /// A development build.
    Development,
}

/// Servers run by Duolo's developers.
const OFFICIAL_SERVERS: &[&str] =
    &[crate::config::DEFAULT_SERVER, "https://duolo.ottermind.cn", "https://duo.ottermind.cn", "https://duolo.io"];
const CI: &[&str] = &["CI", "GITHUB_ACTIONS", "GITLAB_CI", "BUILDKITE", "JENKINS_URL", "TEAMCITY_VERSION"];

pub fn is_official(server: &str) -> bool {
    OFFICIAL_SERVERS.contains(&server.trim_end_matches('/'))
}

pub fn state(settings: &Settings, server: &str) -> State {
    state_in(settings, server, cfg!(debug_assertions), |name| std::env::var(name).ok())
}

fn state_in(settings: &Settings, server: &str, development: bool, env: impl Fn(&str) -> Option<String>) -> State {
    // https://consoledonottrack.com: any value but empty and 0.
    let do_not_track = env("DO_NOT_TRACK").is_some_and(|v| !matches!(v.trim(), "" | "0" | "false"));
    if do_not_track || CI.iter().any(|name| env(name).is_some_and(|v| !matches!(v.trim(), "" | "0" | "false"))) {
        return State::Environment;
    }
    // A server on this computer is one being developed: it is what a development build may send to.
    let local = ["http://localhost:", "http://127.0.0.1:"].iter().any(|start| server.starts_with(start));
    if !local && !is_official(server) {
        return State::OtherServer;
    }
    if development && !local {
        return State::Development;
    }
    match (settings.error_reports, settings.error_reports_told) {
        (Some(false), _) => State::Off,
        (_, Some(true)) => State::On,
        _ => State::Untold,
    }
}

#[derive(Debug, Clone)]
pub struct Reports {
    dir: PathBuf,
}

impl Reports {
    pub fn new(paths: &Paths) -> Self {
        Self { dir: paths.reports() }
    }

    fn pending_dir(&self) -> PathBuf {
        self.dir.join("pending")
    }

    fn sent_dir(&self) -> PathBuf {
        self.dir.join("sent")
    }

    /// Adds an error that happened `count` more times. Nothing here fails: an error report must not cause errors.
    pub fn add(&self, record: &Record, count: u32) {
        self.put(Report { day: today(), count, record: record.clone() });
    }

    /// Adds one from another computer (a remote host), or puts one back.
    pub fn put(&self, mut report: Report) {
        let path = self.pending_dir().join(format!("{}.json", key(&report.record)));
        match load_json::<Option<Report>>(&path) {
            Ok(Some(before)) => {
                report.count = report.count.saturating_add(before.count);
                report.day = report.day.min(before.day);
            }
            _ if files(&self.pending_dir()).len() >= MAX_PENDING => return,
            _ => {}
        }
        let _ = save_json(&path, &report);
    }

    /// The errors to send now: not the ones already sent today, and at most [`MAX_PER_DAY`] a day. Crashes come
    /// before failed commands, most of which the user was told how to deal with.
    pub fn due(&self) -> Vec<Report> {
        let sent_today: Vec<String> =
            files(&self.sent_dir()).into_iter().filter(|name| name.starts_with(&today())).collect();
        let mut due = self.pending();
        due.retain(|report| !sent_today.iter().any(|name| name.contains(&key(&report.record))));
        due.sort_by_key(|report| matches!(report.record.error, Error::Failure { .. }));
        due.truncate(MAX_PER_DAY.saturating_sub(sent_today.len()));
        due
    }

    fn pending(&self) -> Vec<Report> {
        let dir = self.pending_dir();
        let mut reports = Vec::new();
        for name in files(&dir) {
            let path = dir.join(name);
            let old = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > KEEP_PENDING));
            match load_json::<Option<Report>>(&path) {
                Ok(Some(report)) if !old => reports.push(report),
                _ => drop(std::fs::remove_file(&path)),
            }
        }
        reports
    }

    /// Takes all that wait, for a desktop that sends them (`take_error_reports`).
    pub fn take(&self) -> Vec<Report> {
        let reports = self.pending();
        self.clear();
        reports
    }

    /// `report` was sent. What happened since it was read goes on waiting.
    pub fn sent(&self, report: &Report) {
        self.dropped(report);
        let sent = Sent { at: crate::log::utc(SystemTime::now()), report: report.clone() };
        let _ = save_json(&self.sent_dir().join(format!("{}-{}.json", today(), key(&report.record))), &sent);
        let mut names = files(&self.sent_dir());
        names.sort();
        for name in names.iter().rev().skip(KEEP_SENT) {
            let _ = std::fs::remove_file(self.sent_dir().join(name));
        }
    }

    /// `report` won't be sent.
    pub fn dropped(&self, report: &Report) {
        let path = self.pending_dir().join(format!("{}.json", key(&report.record)));
        let now = load_json::<Option<Report>>(&path).ok().flatten();
        let _ = std::fs::remove_file(&path);
        if let Some(now) = now.filter(|now| now.count > report.count) {
            self.put(Report { day: today(), count: now.count - report.count, ..now });
        }
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(self.pending_dir());
    }

    /// What was sent, latest first.
    pub fn history(&self) -> Vec<Sent> {
        let dir = self.sent_dir();
        let mut sent: Vec<Sent> =
            files(&dir).iter().filter_map(|name| load_json::<Option<Sent>>(&dir.join(name)).ok().flatten()).collect();
        sent.sort_by(|a, b| b.at.cmp(&a.at));
        sent
    }
}

/// The same for the same error in the same build, whatever led up to it.
fn key(record: &Record) -> String {
    let mut hasher = DefaultHasher::new();
    (&record.version, &record.os, &record.arch, &record.program, &record.error).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn today() -> String {
    crate::log::utc(SystemTime::now())[..10].into()
}

/// The names of the finished files in `dir` (one being written has another ending).
fn files(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|name| name.ends_with(".json")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::Program;

    fn record(code: &str) -> Record {
        let error = Error::Failure { name: "command.create_task".into(), code: code.into(), cause: None };
        Record { actions: vec![code.into()], ..Record::new(Program::App, error) }
    }

    fn reports() -> (tempfile::TempDir, Reports) {
        let dir = tempfile::tempdir().unwrap();
        let reports = Reports { dir: dir.path().join("reports") };
        (dir, reports)
    }

    /// The server's tests read the same file: what a client writes is what it takes.
    #[test]
    fn matches_the_contract() {
        let text = include_str!("../../../mobile/contract/reports.json");
        let contract: serde_json::Value = serde_json::from_str(text).unwrap();
        for json in contract["accepted"].as_array().unwrap() {
            if json["record"]["program"] == "phone" {
                continue;
            }
            let report: Report = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(&serde_json::to_value(&report).unwrap(), json);
        }
    }

    #[test]
    fn the_same_error_is_counted_and_sent_once_a_day() {
        let (_dir, reports) = reports();
        reports.add(&record("a"), 1);
        reports.add(&Record { actions: vec![], ..record("a") }, 2);
        let due = reports.due();
        assert_eq!(due.iter().map(|r| r.count).collect::<Vec<_>>(), [3]);

        // It happened twice more while it was being sent.
        reports.add(&record("a"), 2);
        reports.sent(&due[0]);
        assert_eq!(reports.due(), []);
        assert_eq!(reports.take().iter().map(|r| r.count).collect::<Vec<_>>(), [2], "the rest waits for tomorrow");
        assert_eq!(reports.history().iter().map(|s| &s.report).collect::<Vec<_>>(), [&due[0]]);
    }

    #[test]
    fn few_wait_and_fewer_are_sent_a_day_crashes_first() {
        let (_dir, reports) = reports();
        for n in 0..MAX_PENDING + 10 {
            reports.add(&record(&format!("code{n}")), 1);
        }
        assert_eq!(reports.pending().len(), MAX_PENDING);
        reports.dropped(&reports.pending()[0]);
        reports.add(&Record::new(Program::App, Error::UncleanExit), 1);
        let due = reports.due();
        assert_eq!(due.len(), MAX_PER_DAY);
        assert_eq!(due[0].record.error, Error::UncleanExit);
        due.iter().for_each(|report| reports.sent(report));
        assert_eq!(reports.due(), []);
    }

    #[test]
    fn nothing_is_sent_before_the_user_was_told_or_against_their_word() {
        let official = crate::config::DEFAULT_SERVER;
        let none = |_: &str| None;
        let settings = |on, told| Settings { error_reports: on, error_reports_told: told, ..Settings::default() };
        assert_eq!(state_in(&settings(None, None), official, false, none), State::Untold);
        assert_eq!(state_in(&settings(None, Some(true)), official, false, none), State::On);
        assert_eq!(state_in(&settings(Some(false), Some(true)), official, false, none), State::Off);
        let told = settings(Some(true), Some(true));
        assert_eq!(state_in(&told, "https://duolo.example.com", false, none), State::OtherServer);
        assert_eq!(state_in(&told, "", false, none), State::OtherServer);
        assert_eq!(state_in(&told, official, true, none), State::Development);
        assert_eq!(state_in(&told, "http://localhost:8787", true, none), State::On);
        for name in ["DO_NOT_TRACK", "CI"] {
            let env = |value: &'static str| move |n: &str| (n == name).then(|| value.to_string());
            assert_eq!(state_in(&told, official, false, env("1")), State::Environment);
            assert_eq!(state_in(&told, official, false, env("0")), State::On);
        }
    }
}

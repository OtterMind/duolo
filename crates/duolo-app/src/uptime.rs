//! Why this computer was offline for phones lately (docs/design/background-service.md): asleep, restarted to update,
//! quit, or gone without quitting (a crash, a forced quit). Kept on this computer only, for the last 30 days, in
//! `~/.duolo/uptime.jsonl`; Settings → Phone sums it up and suggests keeping the computer awake when sleep is what
//! keeps happening.
//!
//! - A heartbeat every minute writes the time into `uptime.alive`. A heartbeat that finds the last one long ago
//!   means the computer slept in between (the wall clock moves on during sleep; the process does not).
//! - `uptime.alive` still there when Duolo starts means the last run ended without quitting.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const HEARTBEAT: Duration = Duration::from_secs(60);
/// A gap this long between heartbeats was sleep (a busy minute or two is not).
const SLEPT_AFTER_SECS: u64 = 150;
const KEEP_SECS: u64 = 30 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Sleep,
    Update,
    Quit,
    /// Gone without quitting: a crash, a forced quit, the computer losing power.
    Crash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    /// When it went offline (Unix seconds).
    at: u64,
    kind: Kind,
    /// How long, when known (sleep).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secs: Option<u64>,
}

/// How often each happened in the last 30 days.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineSummary {
    pub sleep: usize,
    pub update: usize,
    pub quit: usize,
    pub crash: usize,
}

fn log_file(root: &Path) -> PathBuf {
    root.join("uptime.jsonl")
}

fn alive_file(root: &Path) -> PathBuf {
    root.join("uptime.alive")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// When Duolo starts: notes a last run that ended without quitting, drops old entries and starts the heartbeat.
/// Returns whether it ended so.
pub fn start(root: PathBuf) -> bool {
    let now = now();
    let mut unclean = false;
    if let Ok(last) = std::fs::read_to_string(alive_file(&root)) {
        let at = last.trim().parse().unwrap_or(now);
        record(&root, Entry { at, kind: Kind::Crash, secs: Some(now.saturating_sub(at)) });
        unclean = true;
    }
    prune(&root, now);
    beat(&root, now);
    thread::Builder::new()
        .name("uptime".into())
        .spawn(move || {
            let mut last = now;
            loop {
                thread::sleep(HEARTBEAT);
                let now = self::now();
                if let Some(entry) = slept(last, now) {
                    record(&root, entry);
                }
                beat(&root, now);
                last = now;
            }
        })
        .map(drop)
        .unwrap_or_else(|err| eprintln!("uptime: {err}"));
    unclean
}

/// When Duolo quits or restarts to update. Only the first call counts (restarting also ends in a quit).
pub fn stopped(root: &Path, kind: Kind) {
    if std::fs::remove_file(alive_file(root)).is_ok() {
        record(root, Entry { at: now(), kind, secs: None });
    }
}

/// The last 30 days, counted by kind.
pub fn summary(root: &Path) -> OfflineSummary {
    summarize(&read(root), now())
}

fn slept(last: u64, now: u64) -> Option<Entry> {
    (now.saturating_sub(last) >= SLEPT_AFTER_SECS).then(|| Entry {
        at: last,
        kind: Kind::Sleep,
        secs: Some(now - last),
    })
}

fn summarize(entries: &[Entry], now: u64) -> OfflineSummary {
    let mut summary = OfflineSummary::default();
    for entry in entries.iter().filter(|e| e.at + KEEP_SECS >= now) {
        match entry.kind {
            Kind::Sleep => summary.sleep += 1,
            Kind::Update => summary.update += 1,
            Kind::Quit => summary.quit += 1,
            Kind::Crash => summary.crash += 1,
        }
    }
    summary
}

fn beat(root: &Path, now: u64) {
    let _ = std::fs::write(alive_file(root), now.to_string());
}

fn record(root: &Path, entry: Entry) {
    let Ok(line) = serde_json::to_string(&entry) else { return };
    let file = std::fs::OpenOptions::new().create(true).append(true).open(log_file(root));
    if let Err(err) = file.and_then(|mut f| writeln!(f, "{line}")) {
        eprintln!("uptime: {err}");
        duolo_core::errors::failed_std("uptime.write", &err);
    }
}

/// Entries that do not read (a line cut short) are skipped.
fn read(root: &Path) -> Vec<Entry> {
    let text = std::fs::read_to_string(log_file(root)).unwrap_or_default();
    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

fn prune(root: &Path, now: u64) {
    let entries = read(root);
    let kept: Vec<&Entry> = entries.iter().filter(|e| e.at + KEEP_SECS >= now).collect();
    if kept.len() == entries.len() {
        return;
    }
    let text: String = kept.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
    let _ = std::fs::write(log_file(root), text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_gap_between_heartbeats_was_sleep() {
        assert_eq!(slept(1000, 1060), None);
        assert_eq!(slept(1000, 1100), None, "a busy minute is not sleep");
        assert_eq!(slept(1000, 4600), Some(Entry { at: 1000, kind: Kind::Sleep, secs: Some(3600) }));
    }

    #[test]
    fn a_run_that_did_not_quit_is_noted_on_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let last = now() - 600;
        std::fs::write(alive_file(&root), last.to_string()).unwrap();
        start(root.clone());
        let entries = read(&root);
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].at, entries[0].kind), (last, Kind::Crash));
        assert!(alive_file(&root).exists(), "this run is alive now");
    }

    #[test]
    fn only_the_first_stop_counts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        beat(root, 1000);
        stopped(root, Kind::Update);
        stopped(root, Kind::Quit);
        let kinds: Vec<Kind> = read(root).iter().map(|e| e.kind).collect();
        assert_eq!(kinds, [Kind::Update]);
    }

    #[test]
    fn counts_the_last_thirty_days() {
        let now = 100 * 24 * 3600;
        let entry = |days_ago: u64, kind| Entry { at: now - days_ago * 24 * 3600, kind, secs: None };
        let entries = [
            entry(1, Kind::Sleep),
            entry(2, Kind::Sleep),
            entry(3, Kind::Crash),
            entry(40, Kind::Sleep),
            entry(5, Kind::Update),
        ];
        assert_eq!(summarize(&entries, now), OfflineSummary { sleep: 2, update: 1, quit: 0, crash: 1 });
    }
}

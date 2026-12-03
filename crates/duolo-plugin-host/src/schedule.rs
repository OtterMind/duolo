//! Schedules (`[[contributes.schedules]]`): cron expressions in the computer's time zone, the same rules as
//! automations. Only the desktop app fires them. When a schedule came due while Duolo was closed, only the
//! latest missed time is made up, and only within [`GRACE_SECS`]; older ones are skipped.
//!
//! The last time each schedule fired is kept in the plugin's data folder (`schedules.json`), written before
//! the plugin is woken, so a plugin that crashes on a wake-up is not woken for the same time again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::{DateTime, TimeZone, Utc};
use croner::Cron;
use serde::{Deserialize, Serialize};

/// How late a missed time may still be made up: 12 hours, like automations.
pub const GRACE_SECS: u64 = 12 * 60 * 60;

/// What to do with one schedule now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// Never seen: start counting from now, without firing for times before the plugin was there.
    Start,
    /// Nothing new since the last time.
    Wait,
    /// Fire for this time.
    Fire(u64),
    /// This time was missed by more than the grace period: note it without firing.
    Missed(u64),
}

/// The schedule's latest time at or before `now`, compared with the last one handled.
pub fn due<Tz: TimeZone>(cron: &Cron, last: Option<u64>, now: u64, tz: &Tz) -> Due {
    let Some(last) = last else { return Due::Start };
    let Some(latest) = latest_at_or_before(cron, now, tz) else { return Due::Wait };
    if latest <= last {
        Due::Wait
    } else if now - latest <= GRACE_SECS {
        Due::Fire(latest)
    } else {
        Due::Missed(latest)
    }
}

fn latest_at_or_before<Tz: TimeZone>(cron: &Cron, now: u64, tz: &Tz) -> Option<u64> {
    let at = DateTime::<Utc>::from_timestamp(i64::try_from(now).ok()?, 0)?.with_timezone(tz);
    let latest = cron.find_previous_occurrence(&at, true).ok()?;
    u64::try_from(latest.timestamp()).ok()
}

/// Five fields or `@daily`-style, as the manifest check allows.
pub fn parse(expr: &str) -> Option<Cron> {
    Cron::from_str(expr.trim()).ok()
}

/// One schedule's record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// Seconds since 1970 of the last time handled (fired, missed, or first seen).
    pub last: u64,
    /// Wake-ups sent so far; the next `schedule/fire` carries `run + 1`.
    pub run: u64,
}

/// `schedules.json` of one plugin: schedule id → record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Book {
    path: PathBuf,
    pub records: BTreeMap<String, Record>,
}

impl Book {
    pub fn file(data_dir: &Path) -> PathBuf {
        data_dir.join("schedules.json")
    }

    pub fn load(data_dir: &Path) -> Self {
        let path = Self::file(data_dir);
        let records = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { path, records }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        duolo_core::store::save_json(&self.path, &self.records)
    }
}

/// A wake-up to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wake {
    pub schedule: String,
    pub run: u64,
}

/// Goes through a plugin's schedules at `now`: updates `book` and returns the wake-ups to send. The caller saves
/// the book (when it changed) before sending them.
pub fn check<Tz: TimeZone>(book: &mut Book, schedules: &[(String, String)], now: u64, tz: &Tz) -> (Vec<Wake>, bool) {
    let mut wakes = Vec::new();
    let mut changed = false;
    for (id, expr) in schedules {
        let Some(cron) = parse(expr) else { continue };
        let record = book.records.entry(id.clone()).or_default();
        let last = (record.last > 0).then_some(record.last);
        match due(&cron, last, now, tz) {
            Due::Wait => {}
            Due::Start => {
                record.last = now;
                changed = true;
            }
            Due::Missed(at) => {
                record.last = at;
                changed = true;
            }
            Due::Fire(at) => {
                record.last = at;
                record.run += 1;
                changed = true;
                wakes.push(Wake { schedule: id.clone(), run: record.run });
            }
        }
    }
    (wakes, changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn tz() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    /// Seconds for a local time in `tz()`.
    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> u64 {
        tz().with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp() as u64
    }

    #[test]
    fn fires_once_per_time_in_local_time() {
        let cron = parse("0 18 * * 1-5").unwrap();
        // Thursday 3 December 2026, 18:00 local.
        let six = at(2026, 12, 3, 18, 0);
        assert_eq!(due(&cron, None, six, &tz()), Due::Start);
        assert_eq!(due(&cron, Some(at(2026, 12, 3, 17, 0)), six, &tz()), Due::Fire(six));
        assert_eq!(due(&cron, Some(six), six + 30, &tz()), Due::Wait, "already fired");
        assert_eq!(due(&cron, Some(six), at(2026, 12, 4, 17, 59), &tz()), Due::Wait);
    }

    #[test]
    fn makes_up_only_the_latest_missed_time_within_grace() {
        let cron = parse("0 9 * * *").unwrap();
        // Closed for three days, opened at noon: only today's 9:00.
        let last = at(2026, 11, 30, 9, 0);
        assert_eq!(due(&cron, Some(last), at(2026, 12, 3, 12, 0), &tz()), Due::Fire(at(2026, 12, 3, 9, 0)));
        // Opened at 23:00: today's 9:00 is more than 12 hours ago.
        assert_eq!(due(&cron, Some(last), at(2026, 12, 3, 23, 0), &tz()), Due::Missed(at(2026, 12, 3, 9, 0)));
    }

    #[test]
    fn check_counts_runs_and_records_times() {
        let dir = tempfile::tempdir().unwrap();
        let mut book = Book::load(dir.path());
        let schedules = vec![("daily".to_string(), "0 9 * * *".to_string()), ("bad".into(), "nope".into())];
        let (wakes, changed) = check(&mut book, &schedules, at(2026, 12, 3, 8, 0), &tz());
        assert!(wakes.is_empty() && changed, "the first look only starts counting");
        let (wakes, _) = check(&mut book, &schedules, at(2026, 12, 3, 9, 0), &tz());
        assert_eq!(wakes, [Wake { schedule: "daily".into(), run: 1 }]);
        let (wakes, changed) = check(&mut book, &schedules, at(2026, 12, 3, 9, 1), &tz());
        assert!(wakes.is_empty() && !changed);
        let (wakes, _) = check(&mut book, &schedules, at(2026, 12, 4, 9, 0), &tz());
        assert_eq!(wakes[0].run, 2);
        book.save().unwrap();
        assert_eq!(Book::load(dir.path()).records["daily"], Record { last: at(2026, 12, 4, 9, 0), run: 2 });
        assert!(!Book::load(dir.path()).records.contains_key("bad"));
    }
}

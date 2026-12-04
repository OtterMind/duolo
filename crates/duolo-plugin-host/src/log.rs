//! A plugin's log: `plugin-data/<id>/logs/<yyyy-mm-dd>.log`, one file per local day, kept for [`KEEP_DAYS`].
//! It holds what the plugin logs, its stderr, and what the host notes about it (starts, crashes, refused
//! calls). Logs are for developers and are not translated.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{Local, NaiveDate};

pub const KEEP_DAYS: i64 = 7;
/// A single line longer than this is cut, so a runaway plugin cannot fill the disk with one message.
const MAX_LINE_BYTES: usize = 8 * 1024;

#[derive(Debug)]
pub struct PluginLog {
    dir: PathBuf,
    /// Serializes writes from the reader, stderr and host threads.
    write: Mutex<()>,
}

impl PluginLog {
    /// The log of the plugin whose data folder is `data`.
    pub fn new(data: &Path) -> Self {
        Self { dir: data.join("logs"), write: Mutex::new(()) }
    }

    /// Resolve a log requested by id, including logs left by a removed plugin.
    pub fn for_id(data_root: &Path, id: &str) -> Option<Self> {
        duolo_plugin_api::manifest::valid_plugin_id(id).then(|| Self::new(&data_root.join(id)))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Appends a line: `12:03:45 warn message`. Failing to write a log never stops the plugin.
    pub fn write(&self, level: &str, message: &str) {
        self.write_at(Local::now().naive_local(), level, message);
    }

    fn write_at(&self, now: chrono::NaiveDateTime, level: &str, message: &str) {
        let _guard = self.write.lock();
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let file = self.dir.join(format!("{}.log", now.date()));
        let mut message = message.replace(['\r', '\n'], " ");
        if message.len() > MAX_LINE_BYTES {
            let mut cut = MAX_LINE_BYTES;
            while !message.is_char_boundary(cut) {
                cut -= 1;
            }
            message.truncate(cut);
            message.push('…');
        }
        if let Ok(mut out) = OpenOptions::new().create(true).append(true).open(&file) {
            let _ = writeln!(out, "{} {level} {message}", now.format("%H:%M:%S"));
        }
        prune(&self.dir, now.date());
    }

    /// The last `n` lines, oldest first, across days.
    pub fn tail(&self, n: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for file in days(&self.dir).into_iter().rev() {
            let text = fs::read_to_string(&file).unwrap_or_default();
            let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
            lines.append(&mut out);
            out = lines;
            if out.len() >= n {
                break;
            }
        }
        let skip = out.len().saturating_sub(n);
        out.split_off(skip)
    }
}

/// Log files, oldest first.
fn days(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> =
        fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| date_of(p).is_some()).collect();
    files.sort();
    files
}

fn date_of(path: &Path) -> Option<NaiveDate> {
    let stem = path.file_stem()?.to_str()?;
    path.extension().filter(|e| *e == "log")?;
    NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok()
}

/// Removes files older than [`KEEP_DAYS`].
fn prune(dir: &Path, today: NaiveDate) {
    for file in days(dir) {
        if date_of(&file).is_some_and(|d| (today - d).num_days() >= KEEP_DAYS) {
            let _ = fs::remove_file(file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: &str, time: &str) -> chrono::NaiveDateTime {
        chrono::NaiveDateTime::parse_from_str(&format!("{day} {time}"), "%Y-%m-%d %H:%M:%S").unwrap()
    }

    #[test]
    fn lines_go_into_daily_files_and_tail_reads_across_them() {
        let dir = tempfile::tempdir().unwrap();
        let log = PluginLog::new(dir.path());
        log.write_at(at("2026-12-01", "10:00:00"), "info", "one");
        log.write_at(at("2026-12-02", "09:30:00"), "warn", "two\nlines");
        log.write_at(at("2026-12-02", "09:31:00"), "error", "three");
        assert_eq!(days(log.dir()).len(), 2);
        assert_eq!(log.tail(2), ["09:30:00 warn two lines", "09:31:00 error three"]);
        assert_eq!(log.tail(10).len(), 3);
        assert_eq!(log.tail(10)[0], "10:00:00 info one");
    }

    #[test]
    fn log_lookup_accepts_only_a_plugin_id_and_needs_no_manifest() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(PluginLog::for_id(dir.path(), "acme.removed").unwrap().dir(), dir.path().join("acme.removed/logs"));
        for id in ["", "not a plugin", "vendor/plugin", "a.b/c"] {
            assert!(PluginLog::for_id(dir.path(), id).is_none());
        }
    }

    #[test]
    fn old_days_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let log = PluginLog::new(dir.path());
        log.write_at(at("2026-11-20", "10:00:00"), "info", "old");
        log.write_at(at("2026-11-27", "10:00:00"), "info", "six days");
        log.write_at(at("2026-12-03", "10:00:00"), "info", "today");
        let kept: Vec<String> =
            days(log.dir()).iter().map(|p| p.file_name().unwrap().to_string_lossy().into()).collect();
        assert_eq!(kept, ["2026-11-27.log", "2026-12-03.log"]);
    }

    #[test]
    fn long_lines_are_cut() {
        let dir = tempfile::tempdir().unwrap();
        let log = PluginLog::new(dir.path());
        log.write_at(at("2026-12-03", "10:00:00"), "info", &"字".repeat(MAX_LINE_BYTES));
        let line = &log.tail(1)[0];
        assert!(line.len() < MAX_LINE_BYTES + 64, "{}", line.len());
        assert!(line.ends_with('…'));
    }
}

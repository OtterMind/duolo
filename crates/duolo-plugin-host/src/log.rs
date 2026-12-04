//! A plugin's log: `plugin-data/<id>/logs/<yyyy-mm-dd>.log`, one file per local day, kept for [`KEEP_DAYS`].
//! It holds what the plugin logs, its stderr, and what the host notes about it (starts, crashes, refused
//! calls). Logs are for developers and are not translated.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{Local, NaiveDate};

pub const KEEP_DAYS: i64 = 7;
/// A single line longer than this is cut, so a runaway plugin cannot fill the disk with one message.
const MAX_LINE_BYTES: usize = 8 * 1024;
/// A day's file stops growing at this size: one note says so and the rest of the day's lines are dropped,
/// so a plugin stuck in an error loop cannot fill the disk.
pub const MAX_DAY_BYTES: u64 = 10 * 1024 * 1024;
/// Room kept below [`MAX_DAY_BYTES`] for that note.
const NOTE_ROOM: u64 = 256;
/// [`PluginLog::tail`] reads at most this much from the end of each file.
const MAX_TAIL_BYTES: u64 = 1024 * 1024;

#[derive(Debug)]
pub struct PluginLog {
    dir: PathBuf,
    /// Serializes writes from the reader, stderr and host threads; remembers the day old files were last
    /// pruned, so that happens once a day rather than on every line.
    write: Mutex<Option<NaiveDate>>,
    cap: u64,
}

impl PluginLog {
    /// The log of the plugin whose data folder is `data`.
    pub fn new(data: &Path) -> Self {
        Self { dir: data.join("logs"), write: Mutex::new(None), cap: MAX_DAY_BYTES }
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
        let mut pruned = self.write.lock().unwrap_or_else(|p| p.into_inner());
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
        let line = format!("{} {level} {message}\n", now.format("%H:%M:%S"));
        let size = fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        let limit = self.cap.saturating_sub(NOTE_ROOM);
        let line = if size + line.len() as u64 <= limit {
            line
        } else if size <= limit {
            // Written once: afterwards the file is past `limit` and nothing else fits.
            format!("{} warn log limit reached; the rest of today's lines are dropped\n", now.format("%H:%M:%S"))
        } else {
            return;
        };
        if let Ok(mut out) = OpenOptions::new().create(true).append(true).open(&file) {
            let _ = out.write_all(line.as_bytes());
        }
        if *pruned != Some(now.date()) {
            *pruned = Some(now.date());
            prune(&self.dir, now.date());
        }
    }

    /// The last `n` lines, oldest first, across days. Reads files from the end, never more than
    /// [`MAX_TAIL_BYTES`] of each.
    pub fn tail(&self, n: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for file in days(&self.dir).into_iter().rev() {
            let mut lines = last_lines(&file, n - out.len().min(n));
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

/// The last `n` lines of a file, reading backwards in blocks.
fn last_lines(path: &Path, n: usize) -> Vec<String> {
    const BLOCK: u64 = 64 * 1024;
    let Ok(mut file) = File::open(path) else { return Vec::new() };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return Vec::new() };
    let floor = len.saturating_sub(MAX_TAIL_BYTES);
    let mut start = len;
    let mut bytes: Vec<u8> = Vec::new();
    while start > floor && bytes.iter().filter(|b| **b == b'\n').count() <= n {
        let from = start.saturating_sub(BLOCK).max(floor);
        let mut block = vec![0; (start - from) as usize];
        if file.seek(SeekFrom::Start(from)).is_err() || file.read_exact(&mut block).is_err() {
            return Vec::new();
        }
        block.extend_from_slice(&bytes);
        bytes = block;
        start = from;
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    // A line cut by where reading started is not shown.
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let skip = lines.len().saturating_sub(n);
    lines[skip..].iter().map(|l| l.to_string()).collect()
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
    fn a_day_stops_growing_at_the_cap_with_one_note() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = PluginLog::new(dir.path());
        log.cap = 2000;
        for i in 0..200 {
            log.write_at(at("2026-12-03", "10:00:00"), "info", &format!("line {i}"));
        }
        let file = log.dir().join("2026-12-03.log");
        assert!(fs::metadata(&file).unwrap().len() <= 2000);
        let tail = log.tail(1000);
        assert_eq!(tail.iter().filter(|l| l.contains("log limit reached")).count(), 1);
        assert!(tail.last().unwrap().contains("log limit reached"));
        // A new day starts a new file.
        log.write_at(at("2026-12-04", "00:00:01"), "info", "next day");
        assert_eq!(log.tail(1), ["00:00:01 info next day"]);
    }

    #[test]
    fn tail_reads_from_the_end_of_large_files() {
        let dir = tempfile::tempdir().unwrap();
        let log = PluginLog::new(dir.path());
        fs::create_dir_all(log.dir()).unwrap();
        let text: String = (0..50_000).map(|i| format!("10:00:00 info line {i}\n")).collect();
        fs::write(log.dir().join("2026-12-03.log"), text).unwrap();
        assert_eq!(log.tail(3), ["10:00:00 info line 49997", "10:00:00 info line 49998", "10:00:00 info line 49999"]);
        assert_eq!(log.tail(0), Vec::<String>::new());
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

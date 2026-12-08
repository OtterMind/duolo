//! The link's own log, `~/.duolo/logs/link.log`: connecting and dropping (and why), commands from phones by name with
//! their results and how long they took, and anything slow on the receiving thread. Never what was said. The app's
//! stderr goes nowhere when it's opened from the desktop, so without this a phone's "nothing happened" can't be traced.
//! Kept small: past 1 MB it moves to `link.log.1`, replacing the one before.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_BYTES: u64 = 1 << 20;

pub(crate) struct Log {
    path: PathBuf,
    lock: Mutex<()>,
}

impl Log {
    pub(crate) fn new(dir: &Path) -> Self {
        Self { path: dir.join("link.log"), lock: Mutex::new(()) }
    }

    /// Adds a line; a log that can't be written is skipped rather than getting in the way.
    pub(crate) fn write(&self, line: &str) {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if fs::metadata(&self.path).is_ok_and(|m| m.len() > MAX_BYTES) {
            let _ = fs::rename(&self.path, self.path.with_extension("log.1"));
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = writeln!(file, "{} {line}", utc(SystemTime::now()));
        }
    }
}

/// `2026-12-08T01:50:26.123Z`.
fn utc(at: SystemTime) -> String {
    let ms = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis()) as i64;
    let (days, ms_of_day) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    // Days since 1970-01-01 to a calendar date (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (h, m, s, milli) = (ms_of_day / 3_600_000, ms_of_day / 60_000 % 60, ms_of_day / 1000 % 60, ms_of_day % 1000);
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{milli:03}Z")
}

/// A command's name on the wire (`answer`, `send_message`…): what it was without what it said.
pub(crate) fn command_name(command: &duolo_core::Command) -> String {
    serde_json::to_value(command)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
        .unwrap_or_else(|| "?".into())
}

/// The start of an id, enough to match a phone's log against this one.
pub(crate) fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn writes_utc_times() {
        assert_eq!(utc(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc(UNIX_EPOCH + Duration::from_millis(1_796_694_626_123)), "2026-12-08T01:50:26.123Z");
        assert_eq!(utc(UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn moves_a_full_log_aside() {
        let dir = tempfile::tempdir().unwrap();
        let log = Log::new(dir.path());
        fs::write(dir.path().join("link.log"), vec![b'x'; MAX_BYTES as usize + 1]).unwrap();
        log.write("connected");
        assert!(fs::read_to_string(dir.path().join("link.log")).unwrap().ends_with(" connected\n"));
        assert_eq!(fs::metadata(dir.path().join("link.log.1")).unwrap().len(), MAX_BYTES + 1);
    }

    #[test]
    fn names_a_command_by_its_type() {
        let answer = duolo_core::Command::Answer { task: duolo_core::TaskId(1), option: 0, prompt: Some(4) };
        assert_eq!(command_name(&answer), "answer");
    }
}

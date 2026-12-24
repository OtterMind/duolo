//! The live status file shared by the desktop and CLI.
use crate::events::now_millis;
use anyhow::Result;
use duolo_core::{wire::TaskState, Paths, TaskId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::time::{Duration, Instant};

/// The live file this old means the desktop isn't open: only where the desktop can't hold [`Paths::live_lock`] (a file
/// system without locks), and for desktops from before it, which wrote it every [`LIVE_EVERY_MS`].
const LIVE_STALE_MS: u64 = 10_000;
/// How often the file is written again although nothing changed, where the desktop can't hold the lock.
pub const LIVE_EVERY_MS: u64 = 2_000;

/// 桌面应用写下的一个任务的实时状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveTask {
    pub state: TaskState,
    /// 正在审阅。
    #[serde(default)]
    pub reviewing: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LiveFile {
    /// Unix 毫秒。
    at: u64,
    tasks: BTreeMap<u64, LiveTask>,
}

/// Writes each task's live state.
pub fn write_live(paths: &Paths, tasks: impl IntoIterator<Item = (TaskId, LiveTask)>) -> Result<()> {
    write_file(paths, tasks.into_iter().map(|(id, live)| (id.0, live)).collect())
}

fn write_file(paths: &Paths, tasks: BTreeMap<u64, LiveTask>) -> Result<()> {
    let file = LiveFile { at: now_millis(), tasks };
    let path = paths.live_file();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&file)?)?;
    duolo_core::store::replace_file(&tmp, &path)?;
    Ok(())
}

/// What the desktop app (or `duolo serve`) keeps while it runs: [`Paths::live_lock`], which tells the command line
/// it is open, and the states it last wrote, so the file is written only when they change rather than every couple of
/// seconds as a heartbeat. Only the lock's holder writes: another process (a restarted desktop while the one it
/// replaces exits, `duolo serve` beside the desktop) waits to take it.
#[derive(Debug)]
pub struct LiveWriter {
    /// None while another process holds it, or where it can't be taken (no locks on this file system).
    lock: Option<File>,
    /// Without the lock: another process held it at the last try, so this one doesn't write.
    held: bool,
    last: Option<BTreeMap<u64, LiveTask>>,
    /// When the file was last written, or the lock last tried.
    at: Option<Instant>,
}

impl LiveWriter {
    pub fn open(paths: &Paths) -> Self {
        let (lock, held) = match take_lock(paths) {
            Ok(lock) => (Some(lock), false),
            Err(held) => (None, held),
        };
        Self { lock, held, last: None, at: None }
    }

    /// Writes the states when they changed since the last write (or the heartbeat is due, see [`LiveWriter::due_in`]).
    /// Without the lock it tries to take it again when due: right after a restart (an update) the old process holds
    /// it for a moment still, and its states stand until then; where it can't be taken, the file is the heartbeat.
    pub fn write(&mut self, paths: &Paths, tasks: impl IntoIterator<Item = (TaskId, LiveTask)>) -> Result<()> {
        if self.due_in().is_some_and(|due| due.is_zero()) {
            match take_lock(paths) {
                Ok(lock) => {
                    self.lock = Some(lock);
                    self.last = None;
                }
                Err(held) => {
                    self.held = held;
                    self.at = Some(Instant::now());
                    // Due again: the heartbeat goes now.
                    if !held {
                        self.last = None;
                    }
                }
            }
        }
        if self.lock.is_none() && self.held {
            return Ok(());
        }
        let tasks: BTreeMap<u64, LiveTask> = tasks.into_iter().map(|(id, live)| (id.0, live)).collect();
        if self.last.as_ref() == Some(&tasks) {
            return Ok(());
        }
        write_file(paths, tasks.clone())?;
        self.last = Some(tasks);
        self.at = Some(Instant::now());
        Ok(())
    }

    /// Whether this process is the one that runs the agents here: it has the lock, or there are no locks and no other
    /// process seems to be open.
    pub fn is_owner(&self) -> bool {
        self.lock.is_some() || !self.held
    }

    /// How soon [`LiveWriter::write`] must be called again though nothing changed: without the lock, to try to take
    /// it again, and where it can't be taken to write the heartbeat (the file's time is how the command line tells
    /// the desktop is open then).
    pub fn due_in(&self) -> Option<Duration> {
        if self.lock.is_some() {
            return None;
        }
        let every = Duration::from_millis(LIVE_EVERY_MS);
        Some(self.at.map_or(Duration::ZERO, |at| every.saturating_sub(at.elapsed())))
    }
}

/// The lock, or whether another process holds it. Where it can't be taken (no locks on this file system, the file
/// can't be opened for writing), asked as the command line asks ([`desktop_open`]).
fn take_lock(paths: &Paths) -> std::result::Result<File, bool> {
    let opened = OpenOptions::new().create(true).truncate(false).write(true).open(paths.live_lock());
    let Ok(file) = opened else { return Err(desktop_open(paths)) };
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(true),
        Err(TryLockError::Error(_)) => Err(desktop_open(paths)),
    }
}

/// The live states the desktop wrote; None when it isn't open (nobody holds the lock and the file is old, or there is
/// no file).
pub fn read_live(paths: &Paths) -> Option<BTreeMap<TaskId, LiveTask>> {
    let file: LiveFile = serde_json::from_slice(&std::fs::read(paths.live_file()).ok()?).ok()?;
    if now_millis().saturating_sub(file.at) > LIVE_STALE_MS && !desktop_open(paths) {
        return None;
    }
    Some(file.tasks.into_iter().map(|(id, live)| (TaskId(id), live)).collect())
}

/// Someone holds [`Paths::live_lock`]. The system lets go of it when the holder exits, however it exits.
fn desktop_open(paths: &Paths) -> bool {
    let Ok(file) = File::open(paths.live_lock()) else { return false };
    matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_states_are_read_only_while_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        assert!(read_live(&paths).is_none());
        let live = LiveTask { state: TaskState::Writing, reviewing: false };
        write_live(&paths, [(TaskId(3), live)]).unwrap();
        assert_eq!(read_live(&paths).unwrap()[&TaskId(3)], live);
        let old = serde_json::json!({"at": 1, "tasks": {}});
        std::fs::write(paths.live_file(), old.to_string()).unwrap();
        assert!(read_live(&paths).is_none(), "stale desktop heartbeat");
    }

    #[test]
    fn a_running_desktop_writes_only_changes_and_is_open_while_it_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let mut writer = LiveWriter::open(&paths);
        assert_eq!(writer.due_in(), None, "this file system has locks");
        let writing = LiveTask { state: TaskState::Writing, reviewing: false };
        writer.write(&paths, [(TaskId(3), writing)]).unwrap();
        // Written long ago: still open, since the lock is held.
        let old = serde_json::json!({"at": 1, "tasks": {"3": {"state": "writing"}}});
        std::fs::write(paths.live_file(), old.to_string()).unwrap();
        assert_eq!(read_live(&paths).unwrap()[&TaskId(3)], writing);
        writer.write(&paths, [(TaskId(3), writing)]).unwrap();
        assert!(std::fs::read_to_string(paths.live_file()).unwrap().contains(r#""at":1,"#), "the same states again");
        let written = LiveTask { state: TaskState::Written, reviewing: false };
        writer.write(&paths, [(TaskId(3), written)]).unwrap();
        assert_eq!(read_live(&paths).unwrap()[&TaskId(3)], written);
        std::fs::write(paths.live_file(), old.to_string()).unwrap();
        drop(writer);
        let_go(&paths);
        assert!(read_live(&paths).is_none(), "closed: the lock is gone and the file is old");
    }

    #[test]
    fn only_the_lock_holder_writes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let mut holder = LiveWriter::open(&paths);
        let mut other = LiveWriter::open(&paths);
        let (writing, written) = (
            LiveTask { state: TaskState::Writing, reviewing: false },
            LiveTask { state: TaskState::Written, reviewing: false },
        );
        holder.write(&paths, [(TaskId(1), written)]).unwrap();
        other.write(&paths, [(TaskId(1), writing)]).unwrap();
        drop(other);
        holder.write(&paths, [(TaskId(1), written)]).unwrap();
        assert_eq!(read_live(&paths).unwrap()[&TaskId(1)], written, "the other process wrote nothing");
    }

    /// Waits until nobody holds the lock: a process another test starts may hold a copy of a dropped writer's
    /// lock for a moment, until it runs its program (which closes it).
    fn let_go(paths: &Paths) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while desktop_open(paths) {
            assert!(Instant::now() < deadline, "the lock is still held");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Writes with the try for the lock due, until it is taken. One try isn't sure to: [`let_go`] takes the lock to
    /// look, and a process another test starts just then holds a copy of that too.
    fn write_once_taken(writer: &mut LiveWriter, paths: &Paths, live: LiveTask) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            writer.at = None; // the next try is due
            writer.write(paths, [(TaskId(1), live)]).unwrap();
            if writer.due_in().is_none() {
                return;
            }
            assert!(Instant::now() < deadline, "the lock is never taken");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_restarted_desktop_takes_the_lock_once_the_old_one_lets_go() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let old = LiveWriter::open(&paths);
        let mut new = LiveWriter::open(&paths);
        assert!(new.due_in().is_some(), "still held by the process being replaced: tried again meanwhile");
        drop(old);
        let_go(&paths);
        let idle = LiveTask { state: TaskState::Written, reviewing: false };
        write_once_taken(&mut new, &paths, idle);
    }

    #[test]
    fn the_states_are_written_again_once_the_lock_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let mut old = LiveWriter::open(&paths);
        let mut new = LiveWriter::open(&paths);
        let (writing, written) = (
            LiveTask { state: TaskState::Writing, reviewing: false },
            LiveTask { state: TaskState::Written, reviewing: false },
        );
        new.write(&paths, [(TaskId(1), written)]).unwrap();
        // The process being replaced writes after the new one, then exits.
        old.write(&paths, [(TaskId(1), writing)]).unwrap();
        drop(old);
        let_go(&paths);
        write_once_taken(&mut new, &paths, written);
        assert_eq!(read_live(&paths).unwrap()[&TaskId(1)], written, "the old process's states are not left behind");
    }

    #[test]
    fn the_lock_is_tried_again_only_every_couple_of_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let old = LiveWriter::open(&paths);
        let mut new = LiveWriter::open(&paths);
        let idle = LiveTask { state: TaskState::Written, reviewing: false };
        new.write(&paths, [(TaskId(1), idle)]).unwrap();
        drop(old);
        let_go(&paths);
        new.write(&paths, [(TaskId(1), idle)]).unwrap();
        assert!(new.due_in().is_some_and(|due| due > Duration::from_secs(1)), "not tried again yet");
        new.at = Some(Instant::now() - Duration::from_millis(LIVE_EVERY_MS));
        assert_eq!(new.due_in(), Some(Duration::ZERO), "due");
        write_once_taken(&mut new, &paths, idle);
    }

    /// A lock file this process can't open for writing: another process holds it all the same, so it writes nothing.
    #[cfg(unix)]
    #[test]
    fn a_lock_that_cant_be_opened_is_still_held_by_another() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let mut holder = LiveWriter::open(&paths);
        let (writing, written) = (
            LiveTask { state: TaskState::Writing, reviewing: false },
            LiveTask { state: TaskState::Written, reviewing: false },
        );
        holder.write(&paths, [(TaskId(1), written)]).unwrap();
        std::fs::set_permissions(paths.live_lock(), std::fs::Permissions::from_mode(0o444)).unwrap();
        let mut other = LiveWriter::open(&paths);
        other.write(&paths, [(TaskId(1), writing)]).unwrap();
        assert_eq!(read_live(&paths).unwrap()[&TaskId(1)], written, "the other process wrote nothing");
        // Nobody holds it any more: the file is the heartbeat.
        drop(holder);
        let_go(&paths);
        other.at = None;
        other.write(&paths, [(TaskId(1), writing)]).unwrap();
        assert_eq!(read_live(&paths).unwrap()[&TaskId(1)], writing);
        assert!(other.due_in().is_some());
    }
}

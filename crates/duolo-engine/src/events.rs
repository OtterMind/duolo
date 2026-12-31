//! 任务事件的记录：每个任务一个只追加的文件 `~/.duolo/events/<任务编号>.jsonl`，一行一个事件。
//! 应用重启后接着原来的编号往下记；客户端用 [`EventLog::since`] 补齐断线期间的事件。
//! 别的进程（命令行、调度 bot 叫的审阅）也往同一个文件里记：记之前先读进它们记的，编号接着往下排，
//! 读到的交给界面（[`EventLog::foreign`]）。

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use duolo_core::{AgentKey, EventKind, Speaker, Store, TaskEvent, TaskId};

/// A marker touched less than this long ago may be touched again without its time changing (FAT keeps two seconds).
const MARKER_SETTLES: Duration = Duration::from_secs(2);
/// Every file is looked at this often though the marker stands still: a writer may end before it touches it.
const LOOK_ANYWAY: Duration = Duration::from_secs(5);

fn written_marker(dir: &Path) -> PathBuf {
    dir.join(".written")
}

#[derive(Debug)]
pub struct EventLog {
    dir: PathBuf,
    /// 每个任务读到了哪里（读过文件之后才有）。
    known: HashMap<TaskId, Known>,
    /// 别的进程记的、还没交出去的事件。
    foreign: Vec<TaskEvent>,
    /// Writers in other processes may have the lock. Keep each task in order without stalling other tasks.
    deferred: HashMap<TaskId, Vec<TaskEvent>>,
    /// The marker's time when every task's file was last looked at, and when that was.
    looked: Option<(Option<SystemTime>, Instant)>,
}

#[derive(Debug, Clone, Copy)]
struct Known {
    /// 下一条事件的编号。
    next: u64,
    /// 文件读到第几个字节。
    len: u64,
}

impl EventLog {
    /// Touched whenever any process records an event, for a quick look at whether there are new ones
    /// (`Engine::outside_stamp`).
    pub fn written_marker(&self) -> PathBuf {
        written_marker(&self.dir)
    }

    pub fn new(dir: PathBuf) -> Self {
        Self { dir, known: HashMap::new(), foreign: Vec::new(), deferred: HashMap::new(), looked: None }
    }

    fn file(&self, task: TaskId) -> PathBuf {
        file(&self.dir, task)
    }

    /// During an engine call, never wait for another process. A queued event gets its real sequence on flush.
    pub fn record(&mut self, task: TaskId, kind: EventKind) -> Result<Option<TaskEvent>> {
        let mut event = TaskEvent { task, seq: 0, at: now_millis(), kind };
        if let Some(queue) = self.deferred.get_mut(&task) {
            queue.push(event);
            return Ok(None);
        }
        let Some(lock) = Store::new(self.file(task)).try_lock()? else {
            self.deferred.insert(task, vec![event]);
            return Ok(None);
        };
        self.append_locked(task, std::slice::from_mut(&mut event), lock)?;
        Ok(Some(event))
    }

    pub fn has_deferred(&self) -> bool {
        !self.deferred.is_empty()
    }

    /// One attempt per waiting task and poll. Only the shutdown path can wait, outside the engine lock.
    pub fn flush(&mut self, wait: bool) -> Vec<TaskEvent> {
        let mut written = Vec::new();
        for (task, mut queue) in std::mem::take(&mut self.deferred) {
            let store = Store::new(self.file(task));
            let lock = if wait { store.lock().map(Some) } else { store.try_lock() };
            let result = match lock {
                Ok(None) => {
                    self.deferred.insert(task, queue);
                    continue;
                }
                Ok(Some(lock)) => self.append_locked(task, &mut queue, lock),
                Err(err) => Err(err),
            };
            match result {
                Ok(()) => written.append(&mut queue),
                Err(err) => {
                    eprintln!("cannot write {} events for task {}: {err:#}", queue.len(), task.0);
                    duolo_core::errors::failed("events.write", &err);
                }
            }
        }
        written
    }

    pub fn take_flush(&mut self) -> impl FnOnce() + Send + 'static + use<> {
        let mut log = Self::new(self.dir.clone());
        log.deferred = std::mem::take(&mut self.deferred);
        move || {
            log.flush(true);
        }
    }

    fn append_locked(
        &mut self,
        task: TaskId,
        events: &mut [TaskEvent],
        lock: duolo_core::store::StoreLock,
    ) -> Result<()> {
        let known = self.catch_up(task)?;
        let mut bytes = Vec::new();
        // A crashed writer can leave a partial JSON line. Preserve it without joining our first event to it.
        if self.file(task).metadata().is_ok_and(|meta| meta.len() != known.len) {
            bytes.push(b'\n');
        }
        let mut next = known.next;
        for event in events {
            event.seq = next;
            next += 1;
            serde_json::to_writer(&mut bytes, event)?;
            bytes.push(b'\n');
        }
        let mut file = OpenOptions::new().create(true).append(true).open(self.file(task))?;
        file.write_all(&bytes)?;
        let len = file.metadata().map(|m| m.len()).unwrap_or(known.len + bytes.len() as u64);
        self.known.insert(task, Known { next, len });
        drop(lock);
        // The directory timestamp does not change on append. Touch a marker for readers in other processes.
        let _ = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(written_marker(&self.dir))
            .and_then(|f| f.set_modified(SystemTime::now()));
        Ok(())
    }

    /// 最后一条事件的编号，还没有事件时为 0。
    pub fn last_seq(&mut self, task: TaskId) -> u64 {
        self.catch_up(task).map_or(0, |known| known.next - 1)
    }

    /// What other processes recorded for these tasks since the last look (of a task seen for the first time, only how
    /// far its file goes). Asked several times a second with every task there is: while the marker says that nobody
    /// recorded anything, their files are left alone.
    pub fn foreign(&mut self, tasks: &[TaskId]) -> Vec<TaskEvent> {
        if !tasks.is_empty() && self.may_have_news(tasks) {
            // Before the files: what is recorded while they are read shows in the marker next time.
            let marker = self.marker_time();
            for task in tasks {
                let _ = self.catch_up(*task);
            }
            self.looked = Some((marker, Instant::now()));
        }
        std::mem::take(&mut self.foreign)
    }

    fn marker_time(&self) -> Option<SystemTime> {
        fs::metadata(self.written_marker()).and_then(|m| m.modified()).ok()
    }

    fn may_have_news(&self, tasks: &[TaskId]) -> bool {
        let Some((then, at)) = self.looked else { return true };
        let marker = self.marker_time();
        // One in the future (the clock was set back) never counts as settled.
        let settled = marker.is_none_or(|time| time.elapsed().is_ok_and(|age| age >= MARKER_SETTLES));
        !settled || marker != then || at.elapsed() >= LOOK_ANYWAY || tasks.iter().any(|t| !self.known.contains_key(t))
    }

    /// Consume complete records up to one snapshot of the file length. Never assign a sequence after a failed read.
    fn catch_up(&mut self, task: TaskId) -> Result<Known> {
        let path = self.file(task);
        let len = match fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => 0,
            Err(err) => return Err(err.into()),
        };
        let previous = self.known.get(&task).filter(|k| k.len <= len);
        let mut known = previous.copied().unwrap_or(Known { next: 1, len: 0 });
        if known.len < len {
            let mut file = fs::File::open(path)?;
            file.seek(SeekFrom::Start(known.len))?;
            let mut reader = BufReader::new(file.take(len - known.len));
            let mut line = Vec::new();
            let mut foreign = Vec::new();
            while reader.read_until(b'\n', &mut line)? != 0 {
                if line.last() != Some(&b'\n') {
                    break;
                }
                if let Ok(event) = serde_json::from_slice::<TaskEvent>(&line) {
                    known.next = known.next.max(event.seq + 1);
                    if previous.is_some() {
                        foreign.push(event);
                    }
                }
                known.len += line.len() as u64;
                line.clear();
            }
            self.foreign.extend(foreign);
        }
        self.known.insert(task, known);
        Ok(known)
    }

    /// 第 `after` 条之后的事件（`after` 为 0 时是全部）。
    pub fn since(&self, task: TaskId, after: u64) -> Result<Vec<TaskEvent>> {
        read_since(&self.dir, task, after)
    }

    /// For reading it on another thread.
    pub(crate) fn reader(&self) -> Self {
        Self::new(self.dir.clone())
    }

    /// `key` is on record as having answered or done something; also when that can't be read.
    pub(crate) fn has_worked(&self, key: AgentKey) -> bool {
        let by = |event: &TaskEvent| match &event.kind {
            EventKind::Message { speaker: Speaker::Agent, agent, .. }
            | EventKind::Tool { agent, .. }
            | EventKind::Thought { agent, .. } => *agent == key.agent,
            _ => false,
        };
        self.since(key.task, 0).map_or(true, |events| events.iter().any(by))
    }

    /// Removes event logs (and their lock files) for tasks that no longer exist.
    pub fn prune(&mut self, keep: &[TaskId]) {
        let Ok(entries) = fs::read_dir(&self.dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let id = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|n| n.strip_suffix(".jsonl.lock").or_else(|| n.strip_suffix(".jsonl")))
                .and_then(|s| s.parse().ok())
                .map(TaskId);
            if id.is_some_and(|id| !keep.contains(&id)) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn file(dir: &Path, task: TaskId) -> PathBuf {
    dir.join(format!("{}.jsonl", task.0))
}

/// The events after `after` in a task's log under `dir` (all of them when `after` is 0), read without an [`EventLog`],
/// so without the engine's lock. Read from the end back, a block at a time, until `after`: the last few of a long task
/// cost only those few, in time and in memory.
pub fn read_since(dir: &Path, task: TaskId, after: u64) -> Result<Vec<TaskEvent>> {
    const BLOCK: u64 = 64 * 1024;
    #[derive(serde::Deserialize)]
    struct Seq {
        seq: u64,
    }
    let Ok(mut log) = fs::File::open(file(dir, task)) else { return Ok(Vec::new()) };
    let mut end = log.metadata()?.len();
    // Newest first.
    let mut lines: Vec<Vec<u8>> = Vec::new();
    // The start of a line whose beginning is in the block before.
    let mut carried: Vec<u8> = Vec::new();
    'read: while end > 0 {
        let start = end.saturating_sub(BLOCK);
        let mut block = vec![0; (end - start) as usize];
        log.seek(SeekFrom::Start(start))?;
        log.read_exact(&mut block)?;
        block.extend_from_slice(&carried);
        end = start;
        let mut parts = block.split(|b| *b == b'\n');
        // The first may go on in the block before, unless this is the start of the file.
        let first = if start > 0 { parts.next().map(<[u8]>::to_vec) } else { None };
        for line in parts.rev() {
            // A line written halfway (the app was killed) doesn't parse and is skipped.
            match serde_json::from_slice::<Seq>(line) {
                Ok(Seq { seq }) if seq <= after => break 'read,
                Ok(_) => lines.push(line.to_vec()),
                Err(_) => {}
            }
        }
        carried = first.unwrap_or_default();
    }
    Ok(lines.iter().rev().filter_map(|line| serde_json::from_slice(line).ok()).collect())
}

pub fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_core::Speaker;

    #[test]
    fn reads_the_last_events_of_a_long_log_across_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = EventLog::new(dir.path().to_path_buf());
        let task = TaskId(4);
        for n in 0..3000 {
            // Lines of different lengths, so they cross the 64 KB blocks anywhere.
            let text = "x".repeat(n % 97);
            let kind =
                EventKind::Message { transform: None, images: Vec::new(), speaker: Speaker::Agent, agent: 0, text };
            log.record(task, kind).unwrap();
        }
        log.flush(true);
        // A line written halfway at the end.
        fs::OpenOptions::new()
            .append(true)
            .open(file(dir.path(), task))
            .unwrap()
            .write_all(b"{\"task\":4,\"se")
            .unwrap();
        assert_eq!(read_since(dir.path(), task, 0).unwrap(), log.since(task, 0).unwrap());
        let last: Vec<u64> = read_since(dir.path(), task, 2990).unwrap().iter().map(|e| e.seq).collect();
        assert_eq!(last, (2991..=3000).collect::<Vec<_>>());
        assert!(read_since(dir.path(), task, 3000).unwrap().is_empty());
        log.record(task, EventKind::TaskClosed).unwrap();
        log.flush(true);
        assert_eq!(log.since(task, 3000).unwrap()[0].seq, 3001);
    }

    #[test]
    fn numbers_events_and_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = EventLog::new(dir.path().to_path_buf());
        let task = TaskId(4);
        let msg = |text: &str| EventKind::Message {
            transform: None,
            images: Vec::new(),
            speaker: Speaker::User,
            agent: 0,
            text: text.into(),
        };
        assert_eq!(log.record(task, msg("a")).unwrap().unwrap().seq, 1);
        assert_eq!(log.record(task, msg("b")).unwrap().unwrap().seq, 2);
        assert_eq!(log.record(TaskId(5), msg("other")).unwrap().unwrap().seq, 1);

        let mut log = EventLog::new(dir.path().to_path_buf());
        assert_eq!(log.record(task, msg("c")).unwrap().unwrap().seq, 3, "continue numbering after a restart");
        let after_one: Vec<u64> = log.since(task, 1).unwrap().iter().map(|e| e.seq).collect();
        assert_eq!(after_one, [2, 3]);
        let last: Vec<u64> = read_since(dir.path(), task, 2).unwrap().iter().map(|e| e.seq).collect();
        assert_eq!(last, [3], "read from the end, without the log");

        // 别的进程（命令行）记的：编号接着排，交给界面一次。
        let mut cli = EventLog::new(dir.path().to_path_buf());
        assert_eq!(cli.record(task, msg("from cli")).unwrap().unwrap().seq, 4);
        assert_eq!(log.record(task, msg("d")).unwrap().unwrap().seq, 5, "do not reuse another writer’s sequence");
        let seen: Vec<u64> = log.foreign(&[task]).iter().map(|e| e.seq).collect();
        assert_eq!(seen, [4]);
        assert!(log.foreign(&[task]).is_empty());
        assert!(log.foreign(&[TaskId(5)]).is_empty(), "第一次看的任务不算新记的");

        log.prune(&[task]);
        assert!(log.since(TaskId(5), 0).unwrap().is_empty(), "不存在的任务的事件被清理");
        assert!(!dir.path().join("5.jsonl.lock").exists(), "lock file for pruned task is also removed");
        assert_eq!(log.since(task, 0).unwrap().len(), 5, "还在的任务不动");
    }

    #[test]
    fn files_are_left_alone_while_the_marker_stands_still_but_not_for_long() {
        let dir = tempfile::tempdir().unwrap();
        let task = TaskId(1);
        let mut log = EventLog::new(dir.path().to_path_buf());
        let mut other = EventLog::new(dir.path().to_path_buf());
        let old = SystemTime::now() - Duration::from_secs(60);
        let marked = |at: SystemTime| {
            let marker = OpenOptions::new().write(true).open(written_marker(dir.path())).unwrap();
            marker.set_modified(at).unwrap();
        };
        other.record(task, EventKind::ConversationStarted).unwrap();
        marked(old);
        assert!(log.foreign(&[task]).is_empty(), "seen for the first time");

        // Its writer ended before it touched the marker.
        other.record(task, EventKind::ConversationStarted).unwrap();
        marked(old);
        assert!(log.foreign(&[task]).is_empty(), "the file is not looked at");
        log.looked = log.looked.map(|(marker, at)| (marker, at.checked_sub(LOOK_ANYWAY).unwrap()));
        assert_eq!(log.foreign(&[task]).len(), 1, "looked at anyway after a while");

        other.record(task, EventKind::ConversationStarted).unwrap();
        assert_eq!(log.foreign(&[task]).len(), 1, "the marker moved");
        // Within one tick of the file system's clock the marker's time stays the same.
        let now = SystemTime::now();
        marked(now);
        log.foreign(&[task]);
        other.record(task, EventKind::ConversationStarted).unwrap();
        marked(now);
        assert_eq!(log.foreign(&[task]).len(), 1, "a marker just touched is not trusted");
        // The clock was set back since.
        marked(now + Duration::from_secs(3600));
        log.foreign(&[task]);
        other.record(task, EventKind::ConversationStarted).unwrap();
        marked(now + Duration::from_secs(3600));
        assert_eq!(log.foreign(&[task]).len(), 1, "nor is one from the future");
        // A task that appears is read though nothing was recorded.
        marked(old);
        log.foreign(&[task]);
        log.foreign(&[task, TaskId(2)]);
        assert!(log.known.contains_key(&TaskId(2)));
    }

    #[test]
    fn lock_contention_preserves_order_and_does_not_block_other_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = EventLog::new(dir.path().to_path_buf());
        let task = TaskId(1);
        let lock = Store::new(log.file(task)).lock().unwrap();
        assert!(log.record(task, EventKind::ConversationStarted).unwrap().is_none());
        assert!(log.flush(false).is_empty());
        assert_eq!(log.record(TaskId(2), EventKind::TaskClosed).unwrap().unwrap().seq, 1);
        drop(lock);
        let mut other = EventLog::new(dir.path().to_path_buf());
        other.record(task, EventKind::ConversationStarted).unwrap().unwrap();
        assert!(log.record(task, EventKind::TaskClosed).unwrap().is_none());
        let written = log.flush(false);
        assert_eq!(written.len(), 2);
        assert_eq!(written[0].seq, 2);
        assert_eq!(written[1].seq, 3);
        assert!(matches!(written[1].kind, EventKind::TaskClosed));
        assert_eq!(log.since(task, 1).unwrap(), written);
        assert!(!log.has_deferred());
    }

    #[test]
    fn shutdown_flushes_a_contended_task_after_releasing_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = EventLog::new(dir.path().to_path_buf());
        let task = TaskId(1);
        let lock = Store::new(log.file(task)).lock().unwrap();
        assert!(log.record(task, EventKind::TaskClosed).unwrap().is_none());
        let finish = log.take_flush();
        assert!(!log.has_deferred());
        drop(lock);
        finish();
        assert_eq!(log.since(task, 0).unwrap().len(), 1);
    }

    #[test]
    fn concurrent_appends_never_duplicate_seq_or_skip_events() {
        let dir = tempfile::tempdir().unwrap();
        let task = TaskId(9);
        let threads = 4usize;
        let per_thread = 25usize;
        let mut seqs: Vec<u64> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|worker| {
                    let path = dir.path().to_path_buf();
                    scope.spawn(move || {
                        let mut log = EventLog::new(path);
                        let mut seqs = Vec::new();
                        for i in 0..per_thread {
                            let kind = EventKind::Message {
                                transform: None,
                                images: Vec::new(),
                                speaker: Speaker::User,
                                agent: 0,
                                text: format!("w{worker}-{i}"),
                            };
                            if let Some(event) = log.record(task, kind).unwrap() {
                                seqs.push(event.seq);
                            }
                        }
                        seqs.extend(log.flush(true).into_iter().map(|e| e.seq));
                        seqs
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
        });
        seqs.sort_unstable();
        let expected: Vec<u64> = (1..=(threads * per_thread) as u64).collect();
        assert_eq!(seqs, expected);
        let stored: Vec<u64> = read_since(dir.path(), task, 0).unwrap().into_iter().map(|e| e.seq).collect();
        assert_eq!(stored, expected);
    }
}

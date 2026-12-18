//! 任务事件的记录：每个任务一个只追加的文件 `~/.duolo/events/<任务编号>.jsonl`，一行一个事件。
//! 应用重启后接着原来的编号往下记；客户端用 [`EventLog::since`] 补齐断线期间的事件。
//! 别的进程（命令行、调度 bot 叫的审阅）也往同一个文件里记：记之前先读进它们记的，编号接着往下排，
//! 读到的交给界面（[`EventLog::foreign`]）。

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use duolo_core::{EventKind, Store, TaskEvent, TaskId};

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
        Self { dir, known: HashMap::new(), foreign: Vec::new() }
    }

    fn file(&self, task: TaskId) -> PathBuf {
        file(&self.dir, task)
    }

    /// Records an event and returns it with its assigned sequence number.
    pub fn append(&mut self, task: TaskId, kind: EventKind) -> Result<TaskEvent> {
        fs::create_dir_all(&self.dir).with_context(|| format!("cannot create {}", self.dir.display()))?;
        let path = self.file(task);
        let _lock = Store::new(&path).lock()?;
        let known = self.catch_up(task);
        let event = TaskEvent { task, seq: known.next, at: now_millis(), kind };
        let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
        let line = format!("{}\n", serde_json::to_string(&event)?);
        file.write_all(line.as_bytes())?;
        let len = file.metadata().map(|m| m.len()).unwrap_or(known.len + line.len() as u64);
        self.known.insert(task, Known { next: event.seq + 1, len });
        // Appending changes nothing a `stat` of the folder sees: this file's time tells other processes to read.
        let _ = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(written_marker(&self.dir))
            .and_then(|f| f.set_modified(SystemTime::now()));
        Ok(event)
    }

    /// 最后一条事件的编号，还没有事件时为 0。
    pub fn last_seq(&mut self, task: TaskId) -> u64 {
        self.catch_up(task).next - 1
    }

    /// 别的进程给这些任务记的新事件（第一次看的任务只记下读到哪里）。
    pub fn foreign(&mut self, tasks: &[TaskId]) -> Vec<TaskEvent> {
        for task in tasks {
            self.catch_up(*task);
        }
        std::mem::take(&mut self.foreign)
    }

    /// 读进文件里别的进程新记的事件，返回读到哪里。第一次读这个任务时不算新记的。
    fn catch_up(&mut self, task: TaskId) -> Known {
        let len = fs::metadata(self.file(task)).map_or(0, |m| m.len());
        let known = match self.known.get(&task) {
            Some(known) if known.len == len => return *known,
            Some(known) if known.len < len => *known,
            // 第一次读，或者文件变短了（不该发生）：从头读。
            _ => {
                let events = self.read(task).unwrap_or_default();
                let known = Known { next: events.last().map_or(1, |e| e.seq + 1), len };
                self.known.insert(task, known);
                return known;
            }
        };
        let mut tail = Vec::new();
        if let Ok(mut file) = fs::File::open(self.file(task)) {
            let _ = file.seek(SeekFrom::Start(known.len)).and_then(|_| file.read_to_end(&mut tail));
        }
        // 只要写完了的行，写到一半的下次再读。
        let complete = tail.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let mut next = known.next;
        for line in tail[..complete].split(|b| *b == b'\n') {
            if let Ok(event) = serde_json::from_slice::<TaskEvent>(line) {
                next = next.max(event.seq + 1);
                self.foreign.push(event);
            }
        }
        let known = Known { next, len: known.len + complete as u64 };
        self.known.insert(task, known);
        known
    }

    /// 第 `after` 条之后的事件（`after` 为 0 时是全部）。
    pub fn since(&self, task: TaskId, after: u64) -> Result<Vec<TaskEvent>> {
        read_since(&self.dir, task, after)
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

    fn read(&self, task: TaskId) -> Result<Vec<TaskEvent>> {
        let Ok(file) = fs::File::open(self.file(task)) else { return Ok(Vec::new()) };
        // Skip any truncated trailing line (e.g. after a hard crash) without stopping on invalid UTF-8.
        Ok(BufReader::new(file)
            .split(b'\n')
            .map_while(std::result::Result::ok)
            .filter_map(|line| serde_json::from_slice(&line).ok())
            .collect())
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
            log.append(task, kind).unwrap();
        }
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
        assert_eq!(log.append(task, msg("a")).unwrap().seq, 1);
        assert_eq!(log.append(task, msg("b")).unwrap().seq, 2);
        assert_eq!(log.append(TaskId(5), msg("other")).unwrap().seq, 1);

        let mut log = EventLog::new(dir.path().to_path_buf());
        assert_eq!(log.append(task, msg("c")).unwrap().seq, 3, "重启后接着编号");
        let after_one: Vec<u64> = log.since(task, 1).unwrap().iter().map(|e| e.seq).collect();
        assert_eq!(after_one, [2, 3]);
        let last: Vec<u64> = read_since(dir.path(), task, 2).unwrap().iter().map(|e| e.seq).collect();
        assert_eq!(last, [3], "read from the end, without the log");

        // 别的进程（命令行）记的：编号接着排，交给界面一次。
        let mut cli = EventLog::new(dir.path().to_path_buf());
        assert_eq!(cli.append(task, msg("from cli")).unwrap().seq, 4);
        assert_eq!(log.append(task, msg("d")).unwrap().seq, 5, "不和别的进程记的重号");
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
                        (0..per_thread)
                            .map(|i| {
                                let kind = EventKind::Message {
                                    transform: None,
                                    images: Vec::new(),
                                    speaker: Speaker::User,
                                    agent: 0,
                                    text: format!("w{worker}-{i}"),
                                };
                                log.append(task, kind).unwrap().seq
                            })
                            .collect::<Vec<_>>()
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

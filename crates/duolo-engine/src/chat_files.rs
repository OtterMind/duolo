//! What a chat keeps beside the task's events, in `~/.duolo/chat/`, one file of each kind per task:
//! - `<task>.calls.jsonl`: what each tool call was given and gave back ([`ToolDetail`]). The event only has its number:
//!   events are read whole and go to phones, and these are big and rarely opened. The last line with a number counts.
//! - `<task>.points.jsonl`: where the chat can go back to ([`Point`]).

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;
use duolo_chat::ToolDetail;
use duolo_core::{Paths, TaskId};
use serde::{Deserialize, Serialize};

/// A bigger file of calls is put aside as the older half, in place of the one before.
const MOST: u64 = 32 * 1024 * 1024;

/// A message of the user's the chat can go back to before. Written in parts: the files as they were are known later.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Point {
    /// The message's event.
    pub seq: u64,
    pub agent: u32,
    /// The agent's session, and what it calls the place there.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub session: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub place: String,
    /// A commit of the task's files as they were then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<String>,
}

fn calls(paths: &Paths, task: TaskId) -> PathBuf {
    paths.chat().join(format!("{}.calls.jsonl", task.0))
}

fn older_calls(paths: &Paths, task: TaskId) -> PathBuf {
    paths.chat().join(format!("{}.calls.old.jsonl", task.0))
}

fn points_file(paths: &Paths, task: TaskId) -> PathBuf {
    paths.chat().join(format!("{}.points.jsonl", task.0))
}

fn append(path: &Path, line: &impl Serialize) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut bytes = serde_json::to_vec(line)?;
    bytes.push(b'\n');
    // In one write: several threads may add lines.
    options.open(path)?.write_all(&bytes)?;
    Ok(())
}

pub(crate) fn save_call(paths: &Paths, task: TaskId, detail: &ToolDetail) {
    let path = calls(paths, task);
    if fs::metadata(&path).is_ok_and(|meta| meta.len() > MOST) {
        let _ = fs::rename(&path, older_calls(paths, task));
    }
    if let Err(err) = append(&path, detail) {
        eprintln!("cannot keep a tool call of task {}: {err:#}", task.0);
        duolo_core::errors::failed("chat.write", &err);
    }
}

/// Reads the task's file: not with the engine's lock held.
pub(crate) fn read_call(paths: &Paths, task: TaskId, id: &str) -> Option<ToolDetail> {
    let find = |path: PathBuf| {
        let lines = BufReader::new(fs::File::open(path).ok()?).lines().map_while(Result::ok);
        // Only the lines with the number in them are worth parsing.
        let found = lines.filter(|line| line.contains(id)).filter_map(|l| serde_json::from_str::<ToolDetail>(&l).ok());
        found.filter(|detail| detail.id == id).last()
    };
    find(calls(paths, task)).or_else(|| find(older_calls(paths, task)))
}

pub(crate) fn save_point(paths: &Paths, task: TaskId, point: &Point) {
    if let Err(err) = append(&points_file(paths, task), point) {
        eprintln!("cannot keep a point of task {}: {err:#}", task.0);
        duolo_core::errors::failed("chat.write", &err);
    }
}

/// Every point of the task, in order.
pub(crate) fn points(paths: &Paths, task: TaskId) -> Vec<Point> {
    let mut points: Vec<Point> = Vec::new();
    let text = fs::read_to_string(points_file(paths, task)).unwrap_or_default();
    for part in text.lines().filter_map(|line| serde_json::from_str::<Point>(line).ok()) {
        match points.iter_mut().find(|p| p.seq == part.seq) {
            Some(point) if part.place.is_empty() => point.files = part.files,
            Some(point) => *point = Point { files: part.files.or(point.files.take()), ..part },
            None => points.push(part),
        }
    }
    points.retain(|p| !p.place.is_empty());
    points.sort_by_key(|p| p.seq);
    points
}

/// Removes the files of tasks that no longer exist.
pub(crate) fn prune(paths: &Paths, keep: &[TaskId]) {
    for entry in fs::read_dir(paths.chat()).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let task = name.to_str().and_then(|n| n.split('.').next()).and_then(|id| id.parse().ok()).map(TaskId);
        if task.is_some_and(|task| !keep.contains(&task)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_and_points_are_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let task = TaskId(3);
        let call =
            |id: &str, output: &str| ToolDetail { id: id.into(), output: output.into(), ..ToolDetail::default() };
        save_call(&paths, task, &call("a", "running"));
        save_call(&paths, task, &call("b", "says a"));
        save_call(&paths, task, &call("a", "done"));
        assert_eq!(read_call(&paths, task, "a").unwrap().output, "done");
        assert!(read_call(&paths, task, "c").is_none());

        // The files' snapshot may be written first.
        let files = |seq, commit: &str| Point { seq, files: Some(commit.into()), ..Point::default() };
        let place = |seq, place: &str| Point { seq, place: place.into(), ..Point::default() };
        for part in [files(4, "c4"), place(4, "u4"), place(9, "u9"), files(9, "c9"), files(12, "c12")] {
            save_point(&paths, task, &part);
        }
        let found: Vec<_> = points(&paths, task).into_iter().map(|p| (p.seq, p.place, p.files.unwrap())).collect();
        assert_eq!(found, [(4, "u4".into(), "c4".into()), (9, "u9".into(), "c9".into())]);

        prune(&paths, &[TaskId(4)]);
        assert!(points(&paths, task).is_empty() && read_call(&paths, task, "a").is_none());
    }
}

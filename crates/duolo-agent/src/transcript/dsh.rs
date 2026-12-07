//! DeepSeek Harness: `<data>/sessions/--<worktree>--/<session id>/session.v<N>.jsonl[.zstd]`, the folder named
//! the way pi names it. Only the session id is read: the log is compressed once a session closes and its event
//! format is still changing (v4 in 0.2.2), so the conversation is not shown from it yet.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use super::{is_session_id, modified, pi::dir_name, Entry, Format};

#[derive(Debug)]
pub(super) struct Dsh;

impl Format for Dsh {
    fn locate(&self, data: &Path, worktree: &Path, since: SystemTime) -> Vec<PathBuf> {
        let folder = data.join("sessions").join(dir_name(worktree));
        fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| session_file(&e.path()))
            .filter(|p| modified(p).is_some_and(|m| m >= since))
            .collect()
    }

    /// The folder the log is in.
    fn session_id(&self, path: &Path) -> Option<String> {
        let id = path.parent()?.file_name()?.to_str()?;
        is_session_id(id).then(|| id.to_string())
    }

    fn find(&self, data: &Path, worktree: &Path, id: &str) -> Option<PathBuf> {
        session_file(&data.join("sessions").join(dir_name(worktree)).join(id))
    }

    fn parse(&self, _line: &Value) -> Vec<Entry> {
        Vec::new()
    }

    fn dated(&self) -> bool {
        false
    }

    fn has_entries(&self) -> bool {
        false
    }
}

/// The log in a session's folder, the newest format generation first.
fn session_file(folder: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("session") && n.contains(".jsonl"))
        })
        .collect();
    files.sort();
    files.pop()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_id_is_the_folder() {
        let data = tempfile::tempdir().unwrap();
        let worktree = Path::new("/work/shop");
        let folder = data.path().join("sessions/--work-shop--/e2766e87-6bd5-46ed-a5d3-37d2c0b1a85a");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("session.v4.jsonl.zstd"), b"").unwrap();
        fs::write(folder.join("session.lock"), b"").unwrap();
        let found = Dsh.locate(data.path(), worktree, SystemTime::UNIX_EPOCH);
        assert_eq!(found, [folder.join("session.v4.jsonl.zstd")]);
        assert_eq!(Dsh.session_id(&found[0]).as_deref(), Some("e2766e87-6bd5-46ed-a5d3-37d2c0b1a85a"));
        assert_eq!(Dsh.find(data.path(), worktree, "e2766e87-6bd5-46ed-a5d3-37d2c0b1a85a"), Some(found[0].clone()));
        assert!(Dsh.locate(data.path(), Path::new("/work/other"), SystemTime::UNIX_EPOCH).is_empty());
    }
}

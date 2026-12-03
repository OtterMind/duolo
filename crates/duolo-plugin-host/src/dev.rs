//! Poll registered development folders from the host pump, outside the host lock.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

type Files = BTreeMap<PathBuf, (SystemTime, u64)>;

#[derive(Default)]
pub(crate) struct Watch {
    last: Option<Instant>,
    folders: BTreeMap<PathBuf, Files>,
}

impl Watch {
    pub(crate) fn changed(&mut self, dirs: &[PathBuf], now: Instant) -> BTreeSet<PathBuf> {
        if self.last.is_some_and(|at| now.duration_since(at) < Duration::from_secs(1)) {
            return BTreeSet::new();
        }
        self.last = Some(now);
        self.folders.retain(|path, _| dirs.contains(path));
        let mut changed = BTreeSet::new();
        for dir in dirs {
            let files = snapshot(dir);
            if self.folders.get(dir).is_some_and(|previous| previous != &files) {
                changed.insert(dir.clone());
            }
            self.folders.insert(dir.clone(), files);
        }
        changed
    }
}

fn snapshot(root: &Path) -> Files {
    let mut files = Files::new();
    let mut directories = vec![root.to_owned()];
    while let Some(dir) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if !matches!(entry.file_name().to_str(), Some(".git" | "node_modules" | "target")) {
                    directories.push(entry.path());
                }
            } else if kind.is_file() {
                if let Ok(meta) = entry.metadata() {
                    if let Ok(time) = meta.modified() {
                        files.insert(entry.path(), (time, meta.len()));
                    }
                }
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_nested_edits_and_deletions() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = [temp.path().to_owned()];
        let dir = temp.path().join("lib");
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("action.mjs");
        let mut now = Instant::now();
        let mut watch = Watch::default();
        assert!(watch.changed(&dirs, now).is_empty());
        for value in [Some("initial"), Some("edited entry"), None] {
            now += Duration::from_secs(1);
            if let Some(text) = value {
                std::fs::write(&file, text).unwrap();
            } else {
                std::fs::remove_file(&file).unwrap();
            }
            assert_eq!(watch.changed(&dirs, now), BTreeSet::from(dirs.clone()));
        }
    }
}

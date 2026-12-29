//! What running programs told, for as long as this process runs: whether a file can be run, and its answers (its
//! version, its features). One record per file, written only when it is run ([`super::ask`]), so that what is known of a
//! file never disagrees with itself.
//!
//! - By the file as it is called, not the one it links to: two commands may be links to one launcher, which tells them
//!   apart by the name it was called by.
//! - By the folder too, for a file that may run another release in each ([`picks_by_folder`]).
//! - As long as the file stays the one it was: updated or replaced, nothing is known of it.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use super::Answer;

/// How long a program that took too long to answer isn't waited for again: each start of an agent asks.
const SLOW_FOR: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Known {
    file: Stamp,
    /// It can be run; None: not seen yet.
    runs: Option<bool>,
    /// What it said to some arguments, or how it failed to; never [`Answer::CannotRun`], which is `runs`.
    answers: HashMap<Vec<String>, Answer>,
    /// When it last took too long to answer some arguments.
    slow: HashMap<Vec<String>, Instant>,
    /// [`super::FeatureGate`]'s answers when some feature was refused, by the arguments with all of them.
    accepted: HashMap<Vec<String>, Vec<String>>,
}

/// The file behind a link, and when it was changed.
#[derive(Default, PartialEq, Eq)]
struct Stamp(PathBuf, Option<SystemTime>);

impl Stamp {
    fn of(file: &Path) -> Self {
        let real = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        let modified = std::fs::metadata(&real).and_then(|meta| meta.modified()).ok();
        Self(real, modified)
    }
}

type Key = (PathBuf, Option<PathBuf>);

fn table() -> MutexGuard<'static, HashMap<Key, Known>> {
    static KNOWN: LazyLock<Mutex<HashMap<Key, Known>>> = LazyLock::new(Default::default);
    KNOWN.lock().unwrap_or_else(|p| p.into_inner())
}

/// A program at the file it is called by, in the folder it runs in when that matters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) file: PathBuf,
    /// Some only when the file [`picks_by_folder`].
    folder: Option<PathBuf>,
}

impl Place {
    pub(super) fn anywhere(file: impl Into<PathBuf>) -> Self {
        Self { file: file.into(), folder: None }
    }

    pub(super) fn within(file: impl Into<PathBuf>, folder: Option<&Path>) -> Self {
        let file = file.into();
        let folder = folder.filter(|_| picks_by_folder(&file)).map(Path::to_path_buf);
        Self { file, folder }
    }

    /// It has to be asked in its folder.
    pub(super) fn by_folder(&self) -> bool {
        self.folder.is_some()
    }

    fn key(&self) -> Key {
        (self.file.clone(), self.folder.clone())
    }

    fn read<T>(&self, get: impl FnOnce(&Known) -> Option<T>) -> Option<T> {
        // Looked at the disk before taking the lock.
        let file = Stamp::of(&self.file);
        table().get(&self.key()).filter(|known| known.file == file).and_then(get)
    }

    fn write<T>(&self, set: impl FnOnce(&mut Known) -> T) -> T {
        let file = Stamp::of(&self.file);
        let mut table = table();
        if self.folder.is_some() {
            // A review's copy, a closed task's folder.
            table.retain(|(_, folder), _| folder.as_ref().is_none_or(|dir| dir.is_dir()));
        }
        let known = table.entry(self.key()).or_default();
        if known.file != file {
            *known = Known { file, ..Known::default() };
        }
        set(known)
    }

    /// What it said to `args`.
    pub(super) fn said(&self, args: &[String]) -> Option<String> {
        self.answer(args).and_then(|answer| match answer {
            Answer::Said(said) => Some(said),
            _ => None,
        })
    }

    /// How it last answered `args`.
    pub(super) fn answer(&self, args: &[String]) -> Option<Answer> {
        self.read(|known| known.answers.get(args).cloned())
    }

    /// Silence, or nothing printed, doesn't undo an earlier answer: the file is the same, so it is still true.
    pub(super) fn answered(&self, args: &[String], answer: Answer) {
        self.write(|known| {
            match answer {
                Answer::TimedOut => drop(known.slow.insert(args.to_vec(), Instant::now())),
                _ => drop(known.slow.remove(args)),
            }
            let tells = |answer: &Answer| matches!(answer, Answer::Said(said) if !said.trim().is_empty());
            if tells(&answer) || !known.answers.get(args).is_some_and(tells) {
                known.answers.insert(args.to_vec(), answer);
            }
        });
    }

    pub(super) fn runs(&self) -> Option<bool> {
        self.read(|known| known.runs)
    }

    /// Whether that is news: who looked for a program may pick another file now. One that can't be run (any more: its
    /// Node is gone) has said nothing that counts.
    pub(super) fn set_runs(&self, runs: bool) -> bool {
        self.write(|known| {
            if !runs {
                known.answers.clear();
                known.accepted.clear();
            }
            // Not seen yet counts as running (see [`super::is_unrunnable`]).
            known.runs.replace(runs).unwrap_or(true) != runs
        })
    }

    pub(super) fn accepted(&self, args: &[String]) -> Option<Vec<String>> {
        self.read(|known| known.accepted.get(args).cloned())
    }

    pub(super) fn accept(&self, args: Vec<String>, names: Vec<String>) {
        self.write(|known| drop(known.accepted.insert(args, names)));
    }

    /// It took too long to answer `args` a moment ago.
    pub(super) fn slow(&self, args: &[String]) -> bool {
        self.read(|known| known.slow.get(args).map(|at| at.elapsed() < SLOW_FOR)).unwrap_or(false)
    }

    /// About to run in its folder: which release that is may have changed since. Not that it was slow to answer.
    pub(super) fn forget(&self) {
        if let Some(known) = table().get_mut(&self.key()) {
            let Known { file, slow, .. } = std::mem::take(known);
            *known = Known { file, slow, ..Known::default() };
        }
    }
}

/// Any program has answered anything.
pub(super) fn anything() -> bool {
    table().values().any(|known| known.answers.values().any(|answer| matches!(answer, Answer::Said(_))))
}

/// The file may run another release in each folder, by what the project asks for: a version manager's (mise, asdf,
/// Volta) or a script, which may be a launcher of the user's own. Others are asked once for every folder: a program,
/// and what npm installed, which runs the one package it is part of (or, on Windows, was made for).
pub(super) fn picks_by_folder(file: &Path) -> bool {
    let shim = file.parent().is_some_and(|dir| dir.ends_with("shims"));
    let volta = || std::fs::canonicalize(file).is_ok_and(|real| real.file_stem().is_some_and(|n| n == "volta-shim"));
    shim || volta() || is_launcher(file)
}

fn is_launcher(file: &Path) -> bool {
    if super::is_batch_path(file.as_os_str()) {
        return std::fs::read(file).is_ok_and(|text| super::shim_target(&String::from_utf8_lossy(&text)).is_none());
    }
    let mut start = [0; 2];
    let script = std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut start)).is_ok() && start == *b"#!";
    let packaged =
        || std::fs::canonicalize(file).is_ok_and(|real| real.components().any(|c| c.as_os_str() == "node_modules"));
    script && !packaged()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn script(file: &Path, text: &str) {
        std::fs::write(file, text).unwrap();
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_record_is_of_the_file_as_it_is_called_and_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        script(&dir.path().join("launcher"), "#!/bin/sh\n");
        symlink("launcher", &one).unwrap();
        symlink("launcher", &two).unwrap();
        let (one, two) = (Place::anywhere(one), Place::anywhere(two));
        let args = ["--version".to_string()];
        one.answered(&args, Answer::Said("1.0.0".into()));
        two.answered(&args, Answer::Said("2.0.0".into()));
        assert_eq!((one.said(&args).unwrap(), two.said(&args).unwrap()), ("1.0.0".into(), "2.0.0".into()));

        // Silence isn't another version; not being able to run is.
        one.answered(&args, Answer::Refused);
        assert!(one.said(&args).is_some());
        assert!(one.set_runs(false) && !one.set_runs(false) && one.set_runs(true) && !one.set_runs(true));
        assert!(one.said(&args).is_none() && two.said(&args).is_some());

        // Updated: linked to another file.
        script(&dir.path().join("newer"), "#!/bin/sh\n");
        std::fs::remove_file(&two.file).unwrap();
        symlink("newer", &two.file).unwrap();
        assert_eq!(two.said(&args), None);
    }

    #[test]
    fn only_a_file_that_may_pick_a_release_is_asked_in_each_folder() {
        let dir = tempfile::tempdir().unwrap();
        let by_folder = |file: &Path| Place::within(file, Some(dir.path())).by_folder();
        let (small, large) = (dir.path().join("small"), dir.path().join("large"));
        script(&small, "#!/bin/sh\nexec tool\n");
        script(&large, &format!("#!/bin/sh\n# {}\nexec tool\n", "x".repeat(8192)));
        assert!(by_folder(&small) && by_folder(&large) && !by_folder(Path::new("/bin/sh")));
        // npm's command is a link into the package.
        let package = dir.path().join("lib/node_modules/tool");
        std::fs::create_dir_all(&package).unwrap();
        script(&package.join("cli.js"), "#!/usr/bin/env node\n");
        symlink(package.join("cli.js"), dir.path().join("installed")).unwrap();
        assert!(!by_folder(&dir.path().join("installed")));
        // A batch file of the user's own; npm's.
        let (own, npm) = (dir.path().join("own.cmd"), dir.path().join("npm.cmd"));
        std::fs::write(&own, "@tool %*\r\n").unwrap();
        std::fs::write(&npm, "@\"%dp0%\\node.exe\" \"%dp0%\\node_modules\\tool\\cli.js\" %*\r\n").unwrap();
        assert!(by_folder(&own) && !by_folder(&npm));
        std::fs::create_dir(dir.path().join("shims")).unwrap();
        let shim = dir.path().join("shims/tool");
        symlink("/bin/sh", &shim).unwrap();
        assert!(by_folder(&shim) && !Place::within(&shim, None).by_folder());
    }
}

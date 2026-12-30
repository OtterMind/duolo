//! Where what takes up space goes: the tasks' worktrees, quick tasks' folders, new projects and clones. By default in
//! the user's folder (`~/.duolo/wt` and `~/DuoloProjects`); one setting moves them all, to a `DuoloProjects` folder on
//! another drive for example. Only what is made from then on goes there: a task keeps the folder it was made in.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::paths::{same_folder, Paths};
use crate::settings::Settings;
use crate::UserError;

/// The folder Duolo makes in the one the user chose, so its own don't mix with what is there.
pub const FOLDER: &str = "DuoloProjects";

/// The worktrees' folder in it. Hidden: looking for repositories skips it, and no project can have the name.
const WORKTREES: &str = ".wt";

impl Paths {
    /// The folder the user has these in; None while they are in the usual places.
    pub fn storage_dir(&self) -> Option<PathBuf> {
        Settings::load(&self.settings_file()).unwrap_or_default().storage_dir().map(Path::to_path_buf)
    }

    /// Where new tasks' worktrees go: `<project>/<id>-<request>` in it.
    pub fn new_worktrees(&self) -> PathBuf {
        self.storage_dir().map_or_else(|| self.worktrees(), |dir| dir.join(WORKTREES))
    }

    /// Every other folder worktrees were put in than [`Paths::worktrees`], from the storage folders of now and before.
    pub fn moved_worktrees(&self) -> Vec<PathBuf> {
        let settings = Settings::load(&self.settings_file()).unwrap_or_default();
        settings.storage_dir().into_iter().chain(settings.earlier(None)).map(|dir| dir.join(WORKTREES)).collect()
    }
}

impl Settings {
    pub fn storage_dir(&self) -> Option<&Path> {
        self.storage_dir.as_deref().filter(|dir| !dir.as_os_str().is_empty())
    }

    /// The storage folders used before, `except` left out.
    fn earlier<'a>(&'a self, except: Option<&'a Path>) -> impl Iterator<Item = &'a Path> {
        self.earlier_storage_dirs
            .iter()
            .map(PathBuf::as_path)
            .filter(move |d| except.is_none_or(|e| !same_folder(d, e)))
    }

    /// Whether `dir` is a storage folder used before, not now.
    pub fn was_storage_dir(&self, dir: &Path) -> bool {
        self.earlier(self.storage_dir()).any(|d| same_folder(d, dir))
    }

    /// `dir` empty: the usual places, chosen by the user (never set, Duolo may still pick, see [`follow_install`]).
    fn move_storage(&mut self, dir: PathBuf) {
        let before = self.storage_dir().map(Path::to_path_buf);
        let mut earlier: Vec<PathBuf> = self.earlier(Some(&dir)).map(Path::to_path_buf).collect();
        if let Some(before) = before.filter(|b| !same_folder(b, &dir) && !earlier.iter().any(|e| same_folder(e, b))) {
            earlier.push(before);
        }
        self.earlier_storage_dirs = earlier;
        self.storage_dir = Some(dir);
    }
}

/// Puts what is made from now on in `chosen` (None: back in the usual places). Checked first: a folder Duolo can't
/// write to is refused.
pub fn choose(paths: &Paths, chosen: Option<&Path>) -> Result<()> {
    let dir = chosen.map(folder_in).filter(|dir| !same_folder(dir, &crate::process::default_projects_dir()));
    if let Some(dir) = &dir {
        check_writable(dir)?;
    }
    Settings::update(&paths.settings_file(), |s| s.move_storage(dir.unwrap_or_default()))
}

/// The folder used when the user picks `chosen`: picking the one Duolo made there before means that one.
fn folder_in(chosen: &Path) -> PathBuf {
    if chosen.file_name().is_some_and(|name| name.eq_ignore_ascii_case(FOLDER)) {
        chosen.to_path_buf()
    } else {
        chosen.join(FOLDER)
    }
}

fn unavailable(dir: &Path) -> anyhow::Error {
    UserError::StorageUnavailable { path: dir.display().to_string() }.into()
}

/// Makes `dir` when missing. Fails with what the user can do about it: its drive may be unplugged.
pub fn make_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).map_err(|err| {
        eprintln!("cannot make {}: {err}", dir.display());
        crate::errors::failed_std("storage.make", &err);
        unavailable(dir)
    })
}

fn check_writable(dir: &Path) -> Result<()> {
    make_dir(dir)?;
    let probe = dir.join(format!(".duolo-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|_| unavailable(dir))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// Whoever installed Duolo on another drive than their user folder's wants it off that one: what Duolo makes goes to
/// `DuoloProjects` on the drive it was installed on, without asking a second time. Only while the setting was never
/// touched, on a fixed drive, and when that folder isn't there yet (it could be another user's). `exe` is the running
/// program; only an installed one counts, which has its uninstaller beside it.
#[cfg(windows)]
pub fn follow_install(paths: &Paths, exe: &Path) -> Result<()> {
    let own_copy = std::env::var_os(crate::paths::HOME_ENV).is_some_and(|dir| !dir.is_empty());
    if own_copy || !exe.with_file_name("uninstall.exe").is_file() {
        return Ok(());
    }
    if Settings::load(&paths.settings_file())?.storage_dir.is_some() {
        return Ok(());
    }
    let Some(root) = other_drive(exe, &crate::process::home_dir()) else { return Ok(()) };
    let dir = root.join(FOLDER);
    if !is_fixed(&root) || dir.exists() || check_writable(&dir).is_err() {
        return Ok(());
    }
    Settings::update(&paths.settings_file(), |s| {
        // Chosen in Settings meanwhile: that stays.
        if s.storage_dir.is_none() {
            s.move_storage(dir);
        }
    })
}

/// The top of the drive `exe` is on (`D:\`), when `home` is on another one.
#[cfg(windows)]
fn other_drive(exe: &Path, home: &Path) -> Option<PathBuf> {
    let letter = |path: &Path| match path.components().next()? {
        std::path::Component::Prefix(prefix) => match prefix.kind() {
            std::path::Prefix::Disk(d) | std::path::Prefix::VerbatimDisk(d) => Some(d.to_ascii_uppercase() as char),
            _ => None,
        },
        _ => None,
    };
    let (exe, home) = (letter(exe)?, letter(home)?);
    (exe != home).then(|| PathBuf::from(format!(r"{exe}:\")))
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn is_fixed(root: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    // From winbase.h; windows-sys has it in a feature nothing else here needs.
    const DRIVE_FIXED: u32 = 3;
    let root: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-terminated string that outlives the call.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_choice_moves_what_is_made_from_then_on() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("home"));
        assert_eq!(paths.new_worktrees(), paths.worktrees());
        assert!(paths.moved_worktrees().is_empty());

        let (big, other) = (dir.path().join("big"), dir.path().join("other"));
        choose(&paths, Some(&big)).unwrap();
        assert_eq!(paths.storage_dir(), Some(big.join(FOLDER)));
        assert_eq!(paths.new_worktrees(), big.join(FOLDER).join(".wt"));
        assert_eq!(std::fs::read_dir(big.join(FOLDER)).unwrap().count(), 0, "the check leaves nothing");

        // Picking the folder made there is the same choice.
        choose(&paths, Some(&big.join(FOLDER))).unwrap();
        assert_eq!(paths.storage_dir(), Some(big.join(FOLDER)));
        assert_eq!(paths.moved_worktrees().len(), 1);

        // The folders used before are still known.
        choose(&paths, Some(&other)).unwrap();
        choose(&paths, None).unwrap();
        assert_eq!(paths.storage_dir(), None);
        assert_eq!(paths.new_worktrees(), paths.worktrees());
        assert_eq!(paths.moved_worktrees().len(), 2);
        let settings = Settings::load(&paths.settings_file()).unwrap();
        assert!(settings.storage_dir.is_some(), "the user's choice, not unset");
        assert!(settings.was_storage_dir(&big.join(FOLDER)));
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_refused_and_nothing_changes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("home"));
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let err = choose(&paths, Some(&file)).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::StorageUnavailable { .. })), "{err:#}");
        assert_eq!(paths.storage_dir(), None);
    }

    #[cfg(windows)]
    #[test]
    fn only_another_drive_than_the_home_folders_counts() {
        let home = Path::new(r"C:\Users\me");
        assert_eq!(other_drive(Path::new(r"D:\Apps\Duolo\duolo.exe"), home), Some(PathBuf::from(r"D:\")));
        assert_eq!(other_drive(Path::new(r"\\?\e:\Duolo\duolo.exe"), home), Some(PathBuf::from(r"E:\")));
        assert_eq!(other_drive(Path::new(r"c:\Apps\Duolo\duolo.exe"), home), None);
        assert_eq!(other_drive(Path::new(r"\\server\share\duolo.exe"), home), None);
    }
}

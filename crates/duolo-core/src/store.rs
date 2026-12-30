//! `state.json` 等 JSON 文件的读写。
//!
//! - 写入先写临时文件、落盘，再改名，中途崩溃或断电也不会留下半个文件；
//! - `state.json` 每次保存都另存一份 `state.json.bak`，读到损坏的文件时用它恢复；
//! - 桌面应用、终端界面和 `duolo new` 会同时用同一份 `state.json`：修改前用 [`Store::lock`] 独占，
//!   在锁里重新读一遍再改（见 `Engine::update`），不会互相覆盖。

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::model::State;
use crate::FileLock;

/// 等别的进程放开锁的最长时间。正常情况下只占用几毫秒。
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct Store {
    path: PathBuf,
}

/// Keeps other processes from writing the file, until dropped. Holds nothing where the file system has no locks.
#[derive(Debug)]
pub struct StoreLock {
    _lock: Option<FileLock>,
}

/// 打开时读到的内容。
#[derive(Debug)]
pub struct Loaded {
    pub state: State,
    /// `state.json` 损坏时，损坏的文件挪到了哪里。
    pub damaged: Option<PathBuf>,
    /// 损坏后用备份恢复了（否则是从空的开始）。
    pub restored: bool,
    /// 本来就没有 `state.json`。
    pub missing: bool,
}

/// `state.json` 的版本，变了说明别的进程改过。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp(SystemTime, u64);

enum Read {
    Missing,
    Damaged,
    /// Boxed: the state is large and the other two variants carry nothing.
    Ok(Box<State>),
}

impl Store {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn sibling(&self, suffix: &str) -> PathBuf {
        let mut name = self.path.file_name().unwrap_or_default().to_os_string();
        name.push(suffix);
        self.path.with_file_name(name)
    }

    /// 独占 `state.json`，别的进程正在改时等它改完。
    pub fn lock(&self) -> Result<StoreLock> {
        self.lock_for(LOCK_TIMEOUT)?.with_context(|| format!("{} is locked by another process", self.path.display()))
    }

    /// Returns immediately when another writer holds the lock.
    pub fn try_lock(&self) -> Result<Option<StoreLock>> {
        self.lock_for(Duration::ZERO)
    }

    fn lock_for(&self, timeout: Duration) -> Result<Option<StoreLock>> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let path = self.sibling(".lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        let deadline = Instant::now() + timeout;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(StoreLock { _lock: Some(FileLock::held(file)) })),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                Err(TryLockError::WouldBlock) => return Ok(None),
                // 有的文件系统（例如某些网络盘）不支持文件锁，只能不加锁。
                Err(TryLockError::Error(err)) if err.kind() == io::ErrorKind::Unsupported => {
                    return Ok(Some(StoreLock { _lock: None }));
                }
                Err(TryLockError::Error(err)) => {
                    return Err(err).with_context(|| format!("cannot lock {}", path.display()));
                }
            }
        }
    }

    /// 启动时读取。文件损坏时把它挪到一边，改用备份；备份也不能用就从空的开始。要先 [`Store::lock`]。
    pub fn load(&self) -> Result<Loaded> {
        self.remove_stale_temps();
        match self.read(&self.path)? {
            Read::Ok(state) => Ok(Loaded { state: *state, damaged: None, restored: false, missing: false }),
            Read::Missing => Ok(Loaded { state: State::default(), damaged: None, restored: false, missing: true }),
            Read::Damaged => {
                let backup = match self.read(&self.sibling(".bak")) {
                    Ok(Read::Ok(state)) => Some(*state),
                    _ => None,
                };
                let damaged = self.set_aside()?;
                let restored = backup.is_some();
                let state = backup.unwrap_or_default();
                self.save(&state)?;
                Ok(Loaded { state, damaged: Some(damaged), restored, missing: false })
            }
        }
    }

    /// 修改前重新读一遍，拿到别的进程刚写的内容。要先 [`Store::lock`]。
    /// 文件没了或损坏时返回 None，调用方接着用内存里的（损坏的文件挪到一边，不覆盖它）。
    pub fn reload(&self) -> Result<Option<State>> {
        match self.read(&self.path)? {
            Read::Ok(state) => Ok(Some(*state)),
            Read::Missing => Ok(None),
            Read::Damaged => {
                self.set_aside()?;
                Ok(None)
            }
        }
    }

    /// 只看一眼最新内容，不动文件，也不用加锁。读不到时返回 None。
    pub fn peek(&self) -> Option<State> {
        match self.read(&self.path) {
            Ok(Read::Ok(state)) => Some(*state),
            _ => None,
        }
    }

    pub fn stamp(&self) -> Option<Stamp> {
        let meta = std::fs::metadata(&self.path).ok()?;
        Some(Stamp(meta.modified().ok()?, meta.len()))
    }

    /// 保存，并更新备份。要先 [`Store::lock`]。
    pub fn save(&self, state: &State) -> Result<()> {
        save_json(&self.path, state)?;
        // 主文件已经安全落盘，备份写失败（例如磁盘刚好满了）不影响这次保存。
        let _ = save_json(&self.sibling(".bak"), state);
        Ok(())
    }

    /// 旧版本没有备份：启动时先补一份，不等下次保存。
    pub fn ensure_backup(&self, state: &State) {
        let backup = self.sibling(".bak");
        if !backup.exists() {
            let _ = save_json(&backup, state);
        }
    }

    fn read(&self, path: &Path) -> Result<Read> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(parse(&bytes).map_or(Read::Damaged, |state| Read::Ok(Box::new(native_paths(state))))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Read::Missing),
            Err(err) => Err(err).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    /// 写到一半被强制结束的进程留下的临时文件。刚写的不动，可能正要改名。
    fn remove_stale_temps(&self) {
        let Some(dir) = self.path.parent() else { return };
        let prefix = self.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|at| at.elapsed().unwrap_or_default() > Duration::from_secs(60));
            if old && name.starts_with(&prefix) && name.ends_with(".tmp") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// 把损坏的 `state.json` 改名留着，返回新的位置。
    fn set_aside(&self) -> Result<PathBuf> {
        let to = self.sibling(&format!(".damaged-{}", crate::text::now_secs()));
        replace_file(&self.path, &to).with_context(|| format!("cannot move {} aside", self.path.display()))?;
        Ok(to)
    }
}

/// Projects and tasks saved with the `D:/work/shop` git gave older versions read as `D:\work\shop` on Windows;
/// the file follows at the next save.
fn native_paths(mut state: State) -> State {
    use crate::paths::native;
    for project in &mut state.projects {
        project.root = native(std::mem::take(&mut project.root));
    }
    for task in &mut state.tasks {
        task.repo = task.repo.take().map(native);
        task.worktree = native(std::mem::take(&mut task.worktree));
    }
    state
}

/// 字段都有默认值，`{}`、`[]` 也能解析成空的状态，但我们写的文件一定有 `next_task_id`：没有就是坏了。
fn parse(bytes: &[u8]) -> Option<State> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    value.get("next_task_id")?;
    serde_json::from_value(value).ok()
}

/// 读取 JSON 文件；文件不存在时返回默认值。
pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match std::fs::read(path) {
        // Windows editors (Notepad, PowerShell 5's `-Encoding UTF8`) may start the file with a byte order mark.
        Ok(bytes) => serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes))
            .with_context(|| format!("file is corrupted: {}", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(err) => Err(err).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Atomically publish a formatted JSON document.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    save_bytes(path, &serde_json::to_vec_pretty(value)?)
}

/// Publish a complete file, including when multiple threads write to the same path.
pub fn save_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    publish_bytes(path, bytes, false, None)
}

/// Saves a document of the user's own, not Duolo's data: through a complete file moved into its place like the others,
/// but who may use it, whether it runs and (on macOS) its tags stay. Where a new file couldn't stand in for the old
/// one, it is written in place: another name of it (a hard link), another owner, a folder nothing can be added to, or
/// a WSL share, which doesn't tell Windows the file's mode.
pub fn replace_document(path: &Path, bytes: &[u8]) -> Result<()> {
    let cannot = || format!("cannot save {}", path.display());
    // A read-only file is refused here: moving another one over it would work.
    let mut file = match File::options().write(true).open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return publish_bytes(path, bytes, false, None),
        Err(err) => return Err(err).with_context(cannot),
    };
    if !only_in_place(path, &file) {
        match publish_bytes(path, bytes, false, Some(&file)) {
            Err(err) if denied(&err) => {}
            result => return result,
        }
    }
    file.write_all(bytes)
        .and_then(|()| file.set_len(bytes.len() as u64))
        .and_then(|()| file.sync_all())
        .with_context(cannot)
}

fn denied(err: &anyhow::Error) -> bool {
    err.chain().any(|e| e.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::PermissionDenied))
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn only_in_place(_path: &Path, file: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: takes nothing and can't fail.
    let user = unsafe { libc::geteuid() };
    file.metadata().is_ok_and(|meta| meta.nlink() > 1 || meta.uid() != user)
}

#[cfg(not(unix))]
fn only_in_place(path: &Path, _file: &File) -> bool {
    let path = path.to_string_lossy();
    path.starts_with(r"\\") && !path.starts_with(r"\\?\")
}

/// Whether this user can write the file, asked without opening it: programs watching the folder would take that for a
/// change. On Windows only opening it tells, which nothing hears of.
#[allow(unsafe_code)]
pub fn is_writable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
        // SAFETY: `path` ends with a NUL and lives through the call.
        unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
    }
    #[cfg(not(unix))]
    File::options().write(true).open(path).is_ok()
}

/// Gives `to` the group and permissions of `from`, and on macOS its access list and extended attributes (Finder's
/// tags). Fails when the user can't give a file to that group.
#[allow(unsafe_code)]
fn copy_access(from: &File, to: &File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: both descriptors are open for the whole call. Failing (a disk without them) only leaves them out.
        unsafe {
            libc::fcopyfile(
                from.as_raw_fd(),
                to.as_raw_fd(),
                std::ptr::null_mut(),
                libc::COPYFILE_ACL | libc::COPYFILE_XATTR,
            )
        };
    }
    let meta = from.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if to.metadata()?.gid() != meta.gid() {
            std::os::unix::fs::fchown(to, None, Some(meta.gid()))?;
        }
    }
    to.set_permissions(meta.permissions())
}

/// Set owner-only permissions before any secrets reach the temporary file.
pub fn save_private_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    publish_bytes(path, &serde_json::to_vec_pretty(value)?, true, None)
}

/// [`save_bytes`], for this user's eyes only.
pub fn save_private_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    publish_bytes(path, bytes, true, None)
}

/// Whether `name` is a file [`publish_bytes`] is still writing, or left behind when Duolo was ended in the middle.
pub fn is_temporary(name: &str) -> bool {
    let number = |part: Option<&str>| part.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let Some(rest) = name.strip_suffix(".tmp") else { return false };
    let mut parts = rest.rsplitn(3, '.');
    number(parts.next()) && number(parts.next()) && parts.next().is_some_and(|name| !name.is_empty())
}

fn publish_bytes(path: &Path, bytes: &[u8], private: bool, like: Option<&File>) -> Result<()> {
    let mut options = File::options();
    options.write(true).create_new(true);
    // One that gets another file's permissions has them once it is written: nobody else can read it until then.
    #[cfg(unix)]
    if private || like.is_some() {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let (tmp, mut file) = loop {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{}.{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let tmp = path.with_file_name(name);
        match options.open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err).with_context(|| format!("cannot create {}", tmp.display())),
        }
    };
    let written = file
        .write_all(bytes)
        .and_then(|()| like.map_or(Ok(()), |like| copy_access(like, &file)))
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = written.and_then(|()| replace_file(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("cannot save {}", path.display()));
    }
    Ok(())
}

/// Renames `from` over `to`. On Windows this fails for a moment while an antivirus scanner or another process has
/// the target open, so it waits and tries again; use it wherever a written-aside file is moved into place.
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 10;
    loop {
        tries -= 1;
        match std::fs::rename(from, to) {
            Err(err) if tries > 0 && crate::process::is_busy(&err) => {
                thread::sleep(Duration::from_millis(20));
            }
            result => return result,
        }
    }
}

/// Opens `path` to read only if it is a plain file, checked on what was opened: not through a link (which may lead
/// anywhere), and without waiting on a pipe nothing writes to. For files someone else may swap while they are read.
pub fn open_plain_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain file"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Project, ProjectId};

    /// A link or a pipe nothing writes to isn't opened, nor waited on.
    #[cfg(unix)]
    #[test]
    fn only_a_plain_file_is_opened() {
        let dir = tempfile::tempdir().unwrap();
        let (file, link, pipe) = (dir.path().join("file"), dir.path().join("link"), dir.path().join("pipe"));
        std::fs::write(&file, "text").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        assert!(open_plain_file(&file).is_ok());
        assert!(open_plain_file(&link).is_err());
        assert!(open_plain_file(&pipe).is_err());
        assert!(open_plain_file(dir.path()).is_err());
    }

    fn store_with_project() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("state.json"));
        let mut state = State::default();
        state.projects.push(Project {
            id: ProjectId("shop".into()),
            name: "shop".into(),
            root: "/r".into(),
            setup: None,
            databases: vec![],
            plugin_grants: Default::default(),
            extra_repos: Vec::new(),
            repo_bases: Default::default(),
        });
        state.allocate_task_id();
        store.save(&state).unwrap();
        (dir, store)
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let empty = Store::new(dir.path().join("state.json")).load().unwrap();
        assert!(empty.missing && empty.state.projects.is_empty());

        let (_dir, store) = store_with_project();
        let loaded = store.load().unwrap();
        assert!(!loaded.missing && loaded.damaged.is_none());
        assert_eq!(loaded.state.projects.len(), 1);
        assert_eq!(loaded.state.next_task_id, 2);
    }

    #[test]
    fn damaged_file_is_restored_from_backup() {
        let (_dir, store) = store_with_project();
        // 断电后常见的样子：空文件，或者只写了一半。
        for broken in ["", "{\"projects\":[", "{}", "[]", "null"] {
            std::fs::write(&store.path, broken).unwrap();
            let loaded = store.load().unwrap();
            assert!(loaded.restored);
            assert_eq!(loaded.state.projects.len(), 1);
            assert_eq!(std::fs::read_to_string(loaded.damaged.unwrap()).unwrap(), broken, "损坏的文件留着");
            assert!(store.load().unwrap().damaged.is_none(), "恢复后的文件是好的");
        }
    }

    #[test]
    fn damaged_file_without_backup_starts_empty() {
        let (_dir, store) = store_with_project();
        std::fs::write(&store.path, "oops").unwrap();
        std::fs::write(store.sibling(".bak"), "oops").unwrap();
        let loaded = store.load().unwrap();
        assert!(!loaded.restored && loaded.state.projects.is_empty());
        assert!(loaded.damaged.unwrap().exists());
    }

    #[test]
    fn reload_never_overwrites_what_it_cannot_read() {
        let (dir, store) = store_with_project();
        std::fs::write(&store.path, "oops").unwrap();
        assert!(store.reload().unwrap().is_none(), "接着用内存里的");
        let kept = std::fs::read_dir(dir.path()).unwrap().flatten().any(|e| {
            e.file_name().to_string_lossy().contains(".damaged-") && std::fs::read(e.path()).unwrap() == b"oops"
        });
        assert!(kept, "损坏的文件留着");
        assert!(store.reload().unwrap().is_none() && store.peek().is_none());
    }

    #[test]
    fn removes_stale_temp_files_only() {
        let (dir, store) = store_with_project();
        let (old, fresh) = (dir.path().join("state.json.1.tmp"), dir.path().join("state.json.2.tmp"));
        for path in [&old, &fresh] {
            std::fs::write(path, "half").unwrap();
        }
        let hour_ago = SystemTime::now() - Duration::from_secs(3600);
        File::options().write(true).open(&old).unwrap().set_modified(hour_ago).unwrap();
        store.load().unwrap();
        assert!(!old.exists() && fresh.exists());
    }

    /// Who may use a saved file doesn't change with it, and only what the user can write is said to be writable.
    #[cfg(unix)]
    #[allow(unsafe_code)]
    #[test]
    fn a_saved_document_keeps_its_group_and_mode() {
        use std::os::unix::fs::{fchown, MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.php");
        std::fs::write(&path, "one").unwrap();
        assert!(is_writable(&path));
        assert!(!is_writable(&dir.path().join("none")));
        let mut groups = [0; 64];
        // SAFETY: the array has as many entries as it says.
        let count = unsafe { libc::getgroups(groups.len() as i32, groups.as_mut_ptr()) }.max(0) as usize;
        let own = path.metadata().unwrap().gid();
        // A user in one group only has no other to try.
        if let Some(other) = groups[..count].iter().copied().find(|g| *g != own) {
            fchown(File::options().write(true).open(&path).unwrap(), None, Some(other)).unwrap();
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let before = path.metadata().unwrap();
        replace_document(&path, b"two").unwrap();
        let after = path.metadata().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!((after.gid(), after.mode()), (before.gid(), before.mode()));
        assert_ne!(after.ino(), before.ino(), "replaced, not written in place");
        // SAFETY: takes nothing and can't fail.
        if unsafe { libc::geteuid() } != 0 {
            assert!(!is_writable(Path::new("/etc/hosts")), "root's, though its owner can write it");
        }
    }

    #[test]
    fn simultaneous_snapshot_writers_each_publish_a_complete_document() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snapshot.json");
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for id in 0..8 {
                let (path, start) = (&path, &start);
                scope.spawn(move || {
                    start.wait();
                    save_json(path, &vec![id; 4096]).unwrap();
                });
            }
        });
        let snapshot: Vec<u8> = load_json(&path).unwrap();
        assert_eq!(snapshot.len(), 4096);
        assert!(snapshot.iter().all(|&id| id == snapshot[0]));
    }

    #[test]
    fn a_file_saved_with_a_byte_order_mark_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, b"\xEF\xBB\xBF{\"language\":\"en\",\"voice_enabled\":false}").unwrap();
        let settings: crate::settings::Settings = load_json(&path).unwrap();
        assert_eq!(settings.language, "en");
        assert_eq!(settings.voice_enabled, Some(false));
    }

    #[test]
    fn lock_is_exclusive() {
        let (_dir, store) = store_with_project();
        let first = store.lock().unwrap();
        let other = store.clone();
        let waiting = thread::spawn(move || {
            let started = Instant::now();
            other.lock().unwrap();
            started.elapsed()
        });
        thread::sleep(Duration::from_millis(200));
        drop(first);
        assert!(waiting.join().unwrap() >= Duration::from_millis(100), "要等前一个放开");
    }
}

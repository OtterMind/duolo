//! Where holders listen, and on Windows the program they run from.

use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
pub(crate) use std::os::unix::net::{UnixListener, UnixStream};
/// Windows has them too since the version that brought pseudo consoles (10 1809); only std doesn't.
#[cfg(windows)]
pub(crate) use uds_windows::{UnixListener, UnixStream};

/// Tells apart what shares a folder (FNV-1a).
fn hash(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5_u32, |hash, byte| (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193))
}

/// Where the sockets of data folder `root` are, and how their names begin.
#[cfg(unix)]
pub(super) fn sockets(root: &Path) -> io::Result<(PathBuf, String)> {
    use duolo_core::private_dir::{private_dir, short_dir, SOCKET_PATH_MAX};
    /// Length of a socket's name in the data folder: `hold-1a2b3c4d.sock`.
    const NAME_LEN: usize = 18;
    let dir = root.join("run");
    private_dir(&dir)?;
    if dir.as_os_str().len() + 1 + NAME_LEN <= SOCKET_PATH_MAX {
        return Ok((dir, "hold-".into()));
    }
    let hash = hash(dir.as_os_str().as_encoded_bytes());
    Ok((short_dir(&dir)?, format!("hold-{hash:08x}-")))
}

/// In the user's local application data, wherever the data folder is: only this user gets in there, and sockets need a
/// disk of this computer.
#[cfg(windows)]
pub(super) fn sockets(root: &Path) -> io::Result<(PathBuf, String)> {
    let dir = windows::local_dir()?;
    std::fs::create_dir_all(&dir)?;
    // Paths are the same in any case.
    let hash = hash(std::path::absolute(root)?.to_string_lossy().to_lowercase().as_bytes());
    Ok((dir, format!("{hash:08x}-")))
}

/// A socket for a new holder of data folder `root`.
#[doc(hidden)]
pub fn new_socket(root: &Path) -> io::Result<PathBuf> {
    let (dir, prefix) = sockets(root)?;
    Ok(dir.join(format!("{prefix}{}.sock", &uuid::Uuid::new_v4().simple().to_string()[..8])))
}

/// Whether a holder is there.
#[doc(hidden)]
pub fn listens(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok()
}

/// The program to run a holder with, for this version's `program`.
#[cfg(unix)]
pub(super) fn holder_program(program: &Path, _build: &str) -> PathBuf {
    program.to_path_buf()
}

#[cfg(windows)]
pub(super) use windows::holder_program;

/// A running program's file can't be replaced on Windows, and installers end whoever runs from it: a holder started
/// from the installed Duolo would not outlive an update. So it runs from a copy (Orca does the same), which stays until
/// the holder has ended.
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod windows {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    /// Kept in step with crates/duolo-app/windows/installer-hooks.nsh, which removes it all with Duolo.
    const DIR: &str = "duolo-hold";
    const PROGRAM: &str = "duolo-hold.exe";
    /// Microsoft's pseudo console, which installed versions bring along next to the program (release.yml).
    const BESIDE: [&str; 2] = ["conpty.dll", "x64/OpenConsole.exe"];
    /// Copies of other versions are removed once they are this old: one that is newer may be about to start.
    const OLD: Duration = Duration::from_secs(24 * 60 * 60);

    pub(super) fn local_dir() -> io::Result<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|dir| dir.is_absolute());
        let none = || io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA isn't set");
        Ok(local.ok_or_else(none)?.join(DIR))
    }

    /// The copy of `program`, or itself when none can be made: the holder then outlives Duolo, but not an update.
    pub(in super::super) fn holder_program(program: &Path, build: &str) -> PathBuf {
        let copied = local_dir().and_then(|dir| {
            let copy = copy_of(program, build, &dir)?;
            remove_unused(&dir, &copy, OLD);
            Ok(copy)
        });
        copied.unwrap_or_else(|err| {
            eprintln!("holder: runs from {}: {err}", program.display());
            duolo_core::errors::failed_std("holder.copy", &err);
            program.to_path_buf()
        })
    }

    /// The copy of `program` in `dir`, made when there is none. Complete or not there at all: it gets its name last.
    pub(super) fn copy_of(program: &Path, build: &str, dir: &Path) -> io::Result<PathBuf> {
        let about = program.metadata()?;
        let modified = about.modified()?.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        // Builds of the same version differ in these.
        let tag = super::hash(format!("{build} {} {}", about.len(), modified.as_nanos()).as_bytes());
        let folder = dir.join(format!("bin-{tag:08x}"));
        let copy = folder.join(PROGRAM);
        if copy.is_file() {
            return Ok(copy);
        }
        let new = dir.join(format!("new-{}", uuid::Uuid::new_v4().simple()));
        let made = copy_files(program, &new).and_then(|()| publish(&new, &folder));
        if made.is_err() {
            let _ = std::fs::remove_dir_all(&new);
        }
        // Another Duolo may have made it meanwhile.
        if copy.is_file() {
            Ok(copy)
        } else {
            made.map(|()| copy)
        }
    }

    fn copy_files(program: &Path, to: &Path) -> io::Result<()> {
        std::fs::create_dir_all(to)?;
        std::fs::copy(program, to.join(PROGRAM))?;
        let from = program.parent().unwrap_or(Path::new(""));
        for file in BESIDE {
            if from.join(file).is_file() {
                std::fs::create_dir_all(to.join(file).parent().unwrap_or(to))?;
                std::fs::copy(from.join(file), to.join(file))?;
            }
        }
        Ok(())
    }

    /// A virus scanner may hold on to files just written for a moment.
    fn publish(new: &Path, folder: &Path) -> io::Result<()> {
        let mut tries = 0;
        loop {
            match std::fs::rename(new, folder) {
                Err(_) if tries < 10 && !folder.exists() => tries += 1,
                done => return done,
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Removes copies older than `age` but `current`. One a holder still runs from can't be: its program goes first.
    pub(super) fn remove_unused(dir: &Path, current: &Path, age: Duration) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let folder = entry.path();
            let ours = name.starts_with("bin-") || name.starts_with("new-");
            let since = entry.metadata().and_then(|about| about.modified()).ok().and_then(|at| at.elapsed().ok());
            if !ours || current.starts_with(&folder) || since.is_none_or(|since| since < age) {
                continue;
            }
            match std::fs::remove_file(folder.join(PROGRAM)) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => {}
                _ => drop(std::fs::remove_dir_all(&folder)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::windows::{copy_of, remove_unused};

    #[test]
    fn each_build_gets_one_copy_with_what_it_needs_and_old_ones_go() {
        let dir = tempfile::tempdir().unwrap();
        let (installed, copies) = (dir.path().join("Duolo"), dir.path().join("local"));
        std::fs::create_dir_all(installed.join("x64")).unwrap();
        let program = installed.join("Duolo.exe");
        for file in ["Duolo.exe", "conpty.dll", "x64/OpenConsole.exe", "uninstall.exe"] {
            std::fs::write(installed.join(file), file).unwrap();
        }
        let first = copy_of(&program, "1.0", &copies).unwrap();
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "Duolo.exe");
        let folder = first.parent().unwrap();
        assert!(folder.join("conpty.dll").is_file() && folder.join("x64/OpenConsole.exe").is_file());
        assert!(!folder.join("uninstall.exe").exists());
        assert_eq!(copy_of(&program, "1.0", &copies).unwrap(), first, "made once");

        // Updated in place: the old copy stays as it is for whoever runs from it.
        std::fs::write(&program, "a later build").unwrap();
        let second = copy_of(&program, "1.0", &copies).unwrap();
        assert_ne!(second, first);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "Duolo.exe");
        remove_unused(&copies, &second, Duration::from_secs(60));
        assert!(first.is_file(), "it may be about to start");
        std::fs::write(copies.join("1a2b3c4d-5e6f7a8b.sock"), "").unwrap();
        remove_unused(&copies, &second, Duration::ZERO);
        let left = std::fs::read_dir(&copies).unwrap().count();
        assert!(!first.exists() && second.is_file() && left == 2, "the other copy, and nothing else");
    }

    #[test]
    fn a_copy_that_fails_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let copies = dir.path().join("local");
        assert!(copy_of(&dir.path().join("gone.exe"), "1.0", &copies).is_err());
        assert!(!copies.exists());
    }
}

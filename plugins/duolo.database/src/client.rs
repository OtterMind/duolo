//! Oracle's client library (Instant Client), which the Oracle driver loads when it first connects: the folder the
//! user chose, else one the system already has, else the one Duolo installed. Installing downloads Oracle's own
//! package of one known version for this platform, checks it against its SHA-256 and unpacks it into the plugin's
//! data folder: no administrator rights, nothing changed outside it. The library is loaded once per process.
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::PLUGIN_ID;

/// One of Oracle's Instant Client "Basic" packages: Basic Light is half the size, but it reads only a few character
/// sets, and many older databases (ZHS16GBK, for one) use another.
pub struct Package {
    pub version: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const PACKAGE: Option<Package> = Some(Package {
    version: "23.26.3",
    url: "https://download.oracle.com/otn_software/mac/instantclient/2326300/instantclient-basic-macos.arm64-23.26.3.0.0.dmg",
    sha256: "9ad4824c5dca702e6bb68d459e2cd738e6ee1e750c668e54a09a43fee9f5d08a",
    size: 136_025_314,
});
// Oracle builds no newer Instant Client for Intel Macs.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const PACKAGE: Option<Package> = Some(Package {
    version: "19.16",
    url: "https://download.oracle.com/otn_software/mac/instantclient/1916000/instantclient-basic-macos.x64-19.16.0.0.0dbru.dmg",
    sha256: "725eeb7c00041e926b57c3db508ea7439a1935a37f480c0ac6d46eddc4205331",
    size: 85_282_660,
});
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const PACKAGE: Option<Package> = Some(Package {
    version: "23.26.4",
    url: "https://download.oracle.com/otn_software/nt/instantclient/2326400/instantclient-basic-windows.x64-23.26.4.0.0.zip",
    sha256: "09e9b81cd492f5ce6f671317c23a0e1f5dee5e786258149d216321c3dad3023f",
    size: 144_192_755,
});
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const PACKAGE: Option<Package> = Some(Package {
    version: "23.26.4",
    url: "https://download.oracle.com/otn_software/linux/instantclient/2326400/instantclient-basic-linux.x64-23.26.4.0.0.zip",
    sha256: "cab59aa3b411b3b50898e456fa9aabfe48d67e25cbc1bb23303800390ce7de26",
    size: 137_184_838,
});
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const PACKAGE: Option<Package> = Some(Package {
    version: "23.26.4",
    url: "https://download.oracle.com/otn_software/linux/instantclient/2326400/instantclient-basic-linux.arm64-23.26.4.0.0.zip",
    sha256: "688df426cabb4e5945e8409ae022acd16b92ff06582c8d93af2f41e3fb9a42f3",
    size: 128_577_328,
});
#[cfg(not(any(
    all(target_os = "macos", any(target_arch = "aarch64", target_arch = "x86_64")),
    all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "aarch64"),
)))]
const PACKAGE: Option<Package> = None;

/// The file in an Instant Client folder that the driver loads.
const LIBRARY: &str = if cfg!(target_os = "macos") {
    "libclntsh.dylib"
} else if cfg!(windows) {
    "oci.dll"
} else {
    "libclntsh.so"
};

/// Where it all lives: `plugin-data/duolo.database/oracle-client/`, with the installed client in `client/` and
/// the folder the user chose, if any, in `location`.
fn root() -> Result<PathBuf> {
    Ok(duolo_core::paths::Paths::discover()?.plugin_data().join(PLUGIN_ID).join("oracle-client"))
}

fn installed() -> Option<PathBuf> {
    let dir = root().ok()?.join("client");
    dir.join(LIBRARY).exists().then_some(dir)
}

fn chosen() -> Option<PathBuf> {
    let text = fs::read_to_string(root().ok()?.join("location")).ok()?;
    Some(PathBuf::from(text.trim())).filter(|p| !p.as_os_str().is_empty())
}

/// Where the loaded client came from: `None` for the system's own.
static LOADED: Mutex<Option<Option<PathBuf>>> = Mutex::new(None);

/// Loads the client library, if not loaded yet. The error is for the user (and the agent), in their language.
pub fn load() -> Result<(), String> {
    let mut loaded = LOADED.lock().unwrap_or_else(|p| p.into_inner());
    if loaded.is_some() {
        return Ok(());
    }
    let mut candidates = Vec::new();
    candidates.extend(chosen().map(Some));
    candidates.push(None);
    candidates.extend(installed().map(Some));
    let mut last = String::new();
    for dir in candidates {
        let mut params = oracle::InitParams::new();
        params.default_driver_name("Duolo").map_err(|e| e.to_string())?;
        if let Some(dir) = &dir {
            params.oracle_client_lib_dir(dir.as_os_str()).map_err(|e| e.to_string())?;
        }
        match params.init() {
            Ok(_) => {
                *loaded = Some(dir);
                return Ok(());
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(duolo_core::tf("db.oracle.clientMissing", &[("detail", &first_line(&last))]))
}

/// ODPI-C's code and what failed, without the places it looked and where to read more.
fn first_line(text: &str) -> String {
    let text = text.trim_start_matches("DPI Error: ");
    let text = text.split(": \"").next().unwrap_or(text);
    text.split(". See").next().unwrap_or(text).lines().next().unwrap_or_default().to_owned()
}

/// What an install is doing, for the panel to show while it runs.
#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    running: bool,
    /// Bytes downloaded of `total`; both 0 while unpacking.
    done: u64,
    total: u64,
    error: Option<String>,
}

static INSTALL: Mutex<Progress> = Mutex::new(Progress { running: false, done: 0, total: 0, error: None });

fn progress(change: impl FnOnce(&mut Progress)) {
    change(&mut INSTALL.lock().unwrap_or_else(|p| p.into_inner()));
}

/// Whether an install is running.
pub fn installing() -> bool {
    INSTALL.lock().unwrap_or_else(|p| p.into_inner()).running
}

/// For the panel: whether a client is loaded (it tries to load one), an install's progress, and what to install.
pub fn status() -> Value {
    let install = INSTALL.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let error = if install.running { None } else { load().err() };
    let source = LOADED.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let version = source.is_some().then(|| oracle::Version::client().ok().map(|v| v.to_string())).flatten();
    #[cfg(target_os = "linux")]
    let setup = installed().filter(|_| error.is_some()).map(|dir| linux::setup(&dir));
    #[cfg(not(target_os = "linux"))]
    let setup: Option<Vec<String>> = None;
    json!({
        "state": if install.running { "installing" } else if error.is_some() { "missing" } else { "ready" },
        "version": version,
        "folder": source.flatten(),
        "error": error,
        "install": install,
        "package": PACKAGE.map(|p| json!({ "version": p.version, "size": p.size, "url": p.url })),
        // Linux: what only the administrator can do, as commands; empty when it's done and Duolo needs a restart.
        "setup": setup,
    })
}

/// Where an install comes from.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "from", rename_all = "lowercase")]
pub enum Source {
    /// Oracle's package, downloaded.
    Download,
    /// A package the user downloaded (a `.zip`, or a `.dmg` on macOS).
    File { path: PathBuf },
    /// A folder with a client already in it: used where it is.
    Folder { path: PathBuf },
}

/// Starts an install and answers at once (the panel follows it with [`status`]): a download takes minutes, more
/// than a command may.
pub fn install(source: Source) -> Result<Value> {
    if LOADED.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
        return Ok(status());
    }
    if let Source::Folder { path } = &source {
        let folder = client_folder(path).with_context(|| duolo_core::t("db.oracle.noClientIn"))?;
        let root = root()?;
        fs::create_dir_all(&root)?;
        fs::write(root.join("location"), folder.to_string_lossy().as_bytes())?;
        return Ok(status());
    }
    {
        let mut state = INSTALL.lock().unwrap_or_else(|p| p.into_inner());
        if state.running {
            return Ok(status());
        }
        *state = Progress { running: true, ..Progress::default() };
    }
    std::thread::spawn(move || {
        let result = run_install(source);
        progress(|p| {
            *p = Progress { error: result.err().map(|e| format!("{e:#}")), ..Progress::default() };
        });
    });
    Ok(status())
}

fn run_install(source: Source) -> Result<()> {
    let root = root()?;
    fs::create_dir_all(&root)?;
    let (archive, downloaded) = match source {
        Source::Download => {
            let Some(package) = PACKAGE else { bail!("{}", duolo_core::t("db.oracle.noPackage")) };
            let file = root.join(if package.url.ends_with(".dmg") { "download.dmg" } else { "download.zip" });
            download(&package, &file)?;
            (file, true)
        }
        Source::File { path } => (path, false),
        Source::Folder { .. } => unreachable!("used where it is"),
    };
    let staging = root.join("staging");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    let result = unpack(&archive, &staging)
        .and_then(|()| client_folder(&staging).with_context(|| duolo_core::t("db.oracle.noClientIn")))
        .and_then(|folder| {
            let client = root.join("client");
            if client.exists() {
                fs::remove_dir_all(&client)?;
            }
            fs::rename(folder, &client)?;
            Ok(())
        });
    let _ = fs::remove_dir_all(&staging);
    if downloaded {
        let _ = fs::remove_file(&archive);
    }
    result
}

fn download(package: &Package, file: &Path) -> Result<()> {
    progress(|p| p.total = package.size);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .user_agent("duolo")
        .build()
        .into();
    let mut response = agent.get(package.url).call().map_err(|e| anyhow::anyhow!("{}: {e}", package.url))?;
    let mut body = response.body_mut().as_reader().take(package.size + 1);
    let mut out = File::create(file)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    let mut done = 0;
    loop {
        let n = body.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        out.write_all(&buffer[..n])?;
        done += n as u64;
        progress(|p| p.done = done);
    }
    out.flush()?;
    progress(|p| (p.done, p.total) = (0, 0));
    ensure!(
        done == package.size && format!("{:x}", hash.finalize()) == package.sha256,
        "{}",
        duolo_core::t("db.oracle.badDownload")
    );
    Ok(())
}

fn unpack(archive: &Path, dir: &Path) -> Result<()> {
    if archive.extension().is_some_and(|e| e.eq_ignore_ascii_case("dmg")) {
        return dmg(archive, dir);
    }
    unzip(File::open(archive)?, dir)
}

/// A `.zip` with its symbolic links (the Linux packages link `libclntsh.so` to the versioned file), refusing
/// entries with paths outside `dir`.
fn unzip(file: impl Read + Seek, dir: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(file)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(name) = entry.enclosed_name() else { bail!("unsafe path in archive: {:?}", entry.name()) };
        let path = dir.join(name);
        if entry.is_dir() {
            fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        if entry.is_symlink() {
            let mut target = String::new();
            entry.read_to_string(&mut target)?;
            // Only to a file next to it.
            ensure!(!target.contains('/') && !target.contains(".."), "unsafe link in archive: {target}");
            std::os::unix::fs::symlink(target, &path)?;
            continue;
        }
        io::copy(&mut entry, &mut File::create(&path)?)?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(mode & 0o755))?;
        }
    }
    Ok(())
}

/// A disk image (the macOS packages), mounted read-only where nothing shows it, copied and ejected.
#[cfg(target_os = "macos")]
fn dmg(image: &Path, dir: &Path) -> Result<()> {
    use duolo_core::process::command;
    let mount = dir.with_extension("mount");
    fs::create_dir_all(&mount)?;
    let attached = command("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-noverify", "-mountpoint"])
        .arg(&mount)
        .arg(image)
        .output()?;
    ensure!(attached.status.success(), "hdiutil: {}", String::from_utf8_lossy(&attached.stderr).trim());
    let copied = copy_tree(&mount, dir);
    let _ = command("hdiutil").args(["detach", "-force"]).arg(&mount).output();
    let _ = fs::remove_dir(&mount);
    copied
}

#[cfg(not(target_os = "macos"))]
fn dmg(_image: &Path, _dir: &Path) -> Result<()> {
    bail!("{}", duolo_core::t("db.oracle.noClientIn"))
}

/// Copies a folder, links as links.
#[cfg(target_os = "macos")]
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&source)?, &target)?;
        } else if kind.is_dir() {
            fs::create_dir_all(&target)?;
            copy_tree(&source, &target)?;
        } else {
            fs::copy(&source, &target)?;
        }
    }
    Ok(())
}

/// The folder in `dir`, or `dir` itself, that holds the library: the packages unpack to `instantclient_23_26/`.
fn client_folder(dir: &Path) -> Option<PathBuf> {
    if dir.join(LIBRARY).exists() {
        return Some(dir.to_owned());
    }
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).find_map(|p| {
        if p.join(LIBRARY).exists() {
            return Some(p);
        }
        // One level more (a `.dmg` has the folder beside its install script).
        fs::read_dir(&p).ok()?.flatten().map(|e| e.path()).find(|p| p.join(LIBRARY).exists())
    })
}

/// Linux: the client's libraries name each other without saying where they are, so the loader has to find them
/// in the system's folders: the client's folder gets registered there (`ld.so.conf.d`). It also needs the system's
/// `libaio`, which newer Ubuntu and Debian renamed (`libaio.so.1t64`). Both need the administrator, once; the
/// loader reads its list of folders once per process, so Duolo restarts after.
#[cfg(target_os = "linux")]
mod linux {
    use std::path::{Path, PathBuf};

    const CONF: &str = "/etc/ld.so.conf.d/duolo-oracle.conf";

    fn find(name: &str) -> Option<PathBuf> {
        let mut dirs: Vec<PathBuf> =
            ["/lib", "/usr/lib", "/lib64", "/usr/lib64", "/usr/local/lib"].iter().map(PathBuf::from).collect();
        for base in ["/lib", "/usr/lib"] {
            if let Ok(entries) = std::fs::read_dir(base) {
                dirs.extend(
                    entries.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with("-linux-gnu")),
                );
            }
        }
        dirs.into_iter().map(|d| d.join(name)).find(|p| p.exists())
    }

    fn quoted(path: &Path) -> String {
        format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
    }

    /// The commands still to run, in order.
    pub(super) fn setup(client: &Path) -> Vec<String> {
        let mut commands = libaio();
        let registered =
            std::fs::read_to_string(CONF).is_ok_and(|text| text.lines().any(|l| Path::new(l.trim()) == client));
        if !registered {
            commands.push(format!("echo {} | sudo tee {CONF} >/dev/null && sudo ldconfig", quoted(client)));
        }
        commands
    }

    fn libaio() -> Vec<String> {
        if find("libaio.so.1").is_some() {
            return vec![];
        }
        if let Some(renamed) = find("libaio.so.1t64") {
            return vec![format!("sudo ln -s {} {}", quoted(&renamed), quoted(&renamed.with_file_name("libaio.so.1")))];
        }
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let field = |key: &str| {
            release
                .lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .unwrap_or_default()
                .trim_matches('"')
                .to_ascii_lowercase()
        };
        let family = format!("{} {}", field("ID"), field("ID_LIKE"));
        let has = |names: &[&str]| family.split_whitespace().any(|w| names.contains(&w));
        if has(&["debian", "ubuntu"]) {
            // Ubuntu 24.04 and Debian 13 have only the renamed package, whose file needs a link by the old name.
            vec![concat!(
                "sudo apt-get install -y libaio1 || { sudo apt-get install -y libaio1t64 && ",
                "f=$(ls /usr/lib/*-linux-gnu/libaio.so.1t64 | head -n1) && sudo ln -sf \"$f\" \"${f%t64}\"; }"
            )
            .into()]
        } else if has(&["rhel", "fedora", "centos", "ol", "rocky", "almalinux"]) {
            vec!["sudo dnf install -y libaio".into()]
        } else if has(&["suse", "opensuse"]) {
            vec!["sudo zypper install -y libaio1".into()]
        } else if has(&["arch"]) {
            vec!["sudo pacman -S --noconfirm libaio".into()]
        } else {
            vec![format!("# {}", duolo_core::t("db.oracle.libaioUnknown"))]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_sentence_of_odpis_message() {
        assert_eq!(
            first_line("DPI Error: DPI-1047: Cannot locate a 64-bit Oracle Client library: \"x\". See https://…"),
            "DPI-1047: Cannot locate a 64-bit Oracle Client library"
        );
        assert_eq!(
            first_line("DPI-1072: the Oracle Client library version is unsupported"),
            "DPI-1072: the Oracle Client library version is unsupported"
        );
    }

    #[test]
    fn finds_the_client_one_or_two_levels_down() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(client_folder(dir.path()), None);
        let nested = dir.path().join("instantclient_23_26");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join(LIBRARY), "").unwrap();
        assert_eq!(client_folder(dir.path()), Some(nested));
    }

    #[test]
    fn a_zip_keeps_its_files_inside_the_folder() {
        let mut bytes = io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut bytes);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("instantclient_23_26/libclntsh.so.23.1", options).unwrap();
            zip.write_all(b"lib").unwrap();
            zip.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        bytes.set_position(0);
        unzip(bytes, dir.path()).unwrap();
        assert_eq!(fs::read(dir.path().join("instantclient_23_26/libclntsh.so.23.1")).unwrap(), b"lib");
    }

    /// Installs a package and loads it: DUOLO_TEST_ORACLE_PACKAGE is the file Oracle publishes (or `download`),
    /// with DUOLO_HOME pointing at a scratch folder.
    #[test]
    #[ignore = "unpacks and loads an Instant Client package from DUOLO_TEST_ORACLE_PACKAGE"]
    fn installs_and_loads_a_package() {
        assert!(std::env::var_os(duolo_core::paths::HOME_ENV).is_some(), "set DUOLO_HOME to a scratch folder");
        let package = std::env::var("DUOLO_TEST_ORACLE_PACKAGE").unwrap();
        let source = match package.as_str() {
            "download" => Source::Download,
            path => Source::File { path: path.into() },
        };
        assert_eq!(install(source).unwrap()["state"], "installing");
        while INSTALL.lock().unwrap().running {
            std::thread::sleep(Duration::from_millis(200));
        }
        let status = status();
        assert_eq!(status["state"], "ready", "{status}");
        assert!(installed().is_some());
    }
}

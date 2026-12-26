//! Client libraries of databases that are reached only through their maker's own: Oracle's Instant Client, IBM's Db2
//! driver, and DuckDB, which is a library and too large to come with Duolo. Each is loaded when its driver first connects: from the folder the user chose, else one the system already
//! has, else the one Duolo installed. Installing downloads the maker's own package of one known version for this
//! platform, checks it against its SHA-256 and unpacks it into the plugin's data folder: no administrator rights,
//! nothing changed outside it. A library is loaded once per process.
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::model::DRIVERS;
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::PLUGIN_ID;

/// What Duolo downloads. Oracle's are the "Basic" ones: Basic Light is half the size, but it reads only a few
/// character sets, and many older databases (ZHS16GBK, for one) use another.
pub struct Package {
    pub version: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const ORACLE_PACKAGE: Option<Package> = Some(Package {
    version: "23.26.3",
    url: "https://download.oracle.com/otn_software/mac/instantclient/2326300/instantclient-basic-macos.arm64-23.26.3.0.0.dmg",
    sha256: "9ad4824c5dca702e6bb68d459e2cd738e6ee1e750c668e54a09a43fee9f5d08a",
    size: 136_025_314,
});
// Oracle builds no newer Instant Client for Intel Macs.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const ORACLE_PACKAGE: Option<Package> = Some(Package {
    version: "19.16",
    url: "https://download.oracle.com/otn_software/mac/instantclient/1916000/instantclient-basic-macos.x64-19.16.0.0.0dbru.dmg",
    sha256: "725eeb7c00041e926b57c3db508ea7439a1935a37f480c0ac6d46eddc4205331",
    size: 85_282_660,
});
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const ORACLE_PACKAGE: Option<Package> = Some(Package {
    version: "23.26.4",
    url: "https://download.oracle.com/otn_software/nt/instantclient/2326400/instantclient-basic-windows.x64-23.26.4.0.0.zip",
    sha256: "09e9b81cd492f5ce6f671317c23a0e1f5dee5e786258149d216321c3dad3023f",
    size: 144_192_755,
});
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const ORACLE_PACKAGE: Option<Package> = Some(Package {
    version: "23.26.4",
    url: "https://download.oracle.com/otn_software/linux/instantclient/2326400/instantclient-basic-linux.x64-23.26.4.0.0.zip",
    sha256: "cab59aa3b411b3b50898e456fa9aabfe48d67e25cbc1bb23303800390ce7de26",
    size: 137_184_838,
});
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const ORACLE_PACKAGE: Option<Package> = Some(Package {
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
const ORACLE_PACKAGE: Option<Package> = None;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const DB2_PACKAGE: Option<Package> = Some(Package {
    version: "12.1.4",
    url: "https://public.dhe.ibm.com/ibmdl/export/pub/software/data/db2/drivers/odbc_cli/v12.1.4/macarm64_odbc_cli.tar.gz",
    sha256: "188adacc6a6efd2381f5315bac16b42f0c719ea8c2fce0a1f7a8950e68f84011",
    size: 18_500_986,
});
// IBM builds no newer one for Intel Macs.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const DB2_PACKAGE: Option<Package> = Some(Package {
    version: "11.5.9",
    url:
        "https://public.dhe.ibm.com/ibmdl/export/pub/software/data/db2/drivers/odbc_cli/v11.5.9/macos64_odbc_cli.tar.gz",
    sha256: "8422b3ec74564ab737fc7a3caf173ab378d4654d1f2093bfca7db0a93ce154d8",
    size: 21_563_030,
});
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const DB2_PACKAGE: Option<Package> = Some(Package {
    version: "12.1.4",
    url: "https://public.dhe.ibm.com/ibmdl/export/pub/software/data/db2/drivers/odbc_cli/v12.1.4/ntx64_odbc_cli.zip",
    sha256: "28748e451e628c41a49676548439c980f02155890d4126342c167fed27a0d63f",
    size: 26_859_193,
});
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const DB2_PACKAGE: Option<Package> = Some(Package {
    version: "12.1.4",
    url: "https://public.dhe.ibm.com/ibmdl/export/pub/software/data/db2/drivers/odbc_cli/v12.1.4/linuxx64_odbc_cli.tar.gz",
    sha256: "77b754d19be2cd5c55f6feb8bd951c2b17aa6646289944855612c5a2ac555f55",
    size: 26_600_225,
});
#[cfg(not(any(
    all(target_os = "macos", any(target_arch = "aarch64", target_arch = "x86_64")),
    all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"),
)))]
const DB2_PACKAGE: Option<Package> = None;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const DUCKDB_PACKAGE: Option<Package> = Some(Package {
    version: "2.0.1",
    url: "https://github.com/duckdb/duckdb/releases/download/v2.0.1/duckdb-shared-libs-osx-arm64.tar.gz",
    sha256: "d71e4800350f1135bc3f80a2e5cbcc01e199ca03759edf5a376db308b514b341",
    size: 19_317_344,
});
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const DUCKDB_PACKAGE: Option<Package> = Some(Package {
    version: "2.0.1",
    url: "https://github.com/duckdb/duckdb/releases/download/v2.0.1/duckdb-shared-libs-osx-amd64.tar.gz",
    sha256: "e12f174ef01575590ec6e27a5d475308680a9e15292691623d9848c0fc5a9ba8",
    size: 21_632_950,
});
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const DUCKDB_PACKAGE: Option<Package> = Some(Package {
    version: "2.0.1",
    url: "https://github.com/duckdb/duckdb/releases/download/v2.0.1/duckdb-shared-libs-linux-amd64.tar.gz",
    sha256: "e25502612fed533a243b61f23a2a574daad030e7e88906222a5f0ab30d06769e",
    size: 28_207_066,
});
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const DUCKDB_PACKAGE: Option<Package> = Some(Package {
    version: "2.0.1",
    url: "https://github.com/duckdb/duckdb/releases/download/v2.0.1/duckdb-shared-libs-linux-arm64.tar.gz",
    sha256: "811e8b4d0226f5e531f583aadc798070ffb33b350e3823be563a2ebeb2c68593",
    size: 26_068_127,
});
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const DUCKDB_PACKAGE: Option<Package> = Some(Package {
    version: "2.0.1",
    url: "https://github.com/duckdb/duckdb/releases/download/v2.0.1/duckdb-shared-libs-windows-amd64.tar.gz",
    sha256: "d51f23831423b82418ee1d5bae324484f9fbe4a2c2424fa5b6be3392453c62ce",
    size: 20_136_584,
});
#[cfg(all(target_os = "windows", target_arch = "aarch64"))]
const DUCKDB_PACKAGE: Option<Package> = Some(Package {
    version: "2.0.1",
    url: "https://github.com/duckdb/duckdb/releases/download/v2.0.1/duckdb-shared-libs-windows-arm64.tar.gz",
    sha256: "8b5a2b23f78f96bcf8b22204629f02f6b49e08383717338c6b5f951874d1f09e",
    size: 18_730_993,
});
#[cfg(not(all(
    any(target_os = "macos", target_os = "linux", target_os = "windows"),
    any(target_arch = "aarch64", target_arch = "x86_64"),
)))]
const DUCKDB_PACKAGE: Option<Package> = None;

/// Loads a client from a folder, or as the system finds it; answers with its version when it tells one.
type Load = fn(Option<&Path>) -> Result<Option<String>, String>;

pub struct Client {
    /// Its folder in `plugin-data/duolo.database/`, with the installed client in `client/` and the folder the user
    /// chose, if any, in `location`.
    folder: &'static str,
    /// The file that is loaded, as it lies in the client's folder.
    library: &'static str,
    package: Option<Package>,
    load: Load,
    /// Linux: what only the administrator can do before the client in a folder loads, as commands, given why it didn't.
    setup: fn(&Path, &str) -> Option<Vec<String>>,
    /// Its row in the catalog, which has the client's name.
    kind: &'static str,
    license: &'static str,
    /// Where the loaded client came from (`None` for the system's own) and its version.
    loaded: Mutex<Option<(Option<PathBuf>, Option<String>)>>,
    install: Mutex<Progress>,
}

const IDLE: Progress = Progress { running: false, done: 0, total: 0, error: None };

pub static ORACLE: Client = Client {
    folder: "oracle-client",
    library: if cfg!(target_os = "macos") {
        "libclntsh.dylib"
    } else if cfg!(windows) {
        "oci.dll"
    } else {
        "libclntsh.so"
    },
    package: ORACLE_PACKAGE,
    load: load_oracle,
    #[cfg(target_os = "linux")]
    setup: |dir, _| Some(linux::setup(dir)),
    #[cfg(not(target_os = "linux"))]
    setup: |_, _| None,
    kind: "oracle",
    license: "https://www.oracle.com/downloads/licenses/oracle-free-license.html",
    loaded: Mutex::new(None),
    install: Mutex::new(IDLE),
};

pub static DB2: Client = Client {
    folder: "db2-client",
    library: if cfg!(target_os = "macos") {
        "lib/libdb2.dylib"
    } else if cfg!(windows) {
        r"bin\db2cli64.dll"
    } else {
        "lib/libdb2.so"
    },
    package: DB2_PACKAGE,
    load: crate::db2::load,
    #[cfg(target_os = "linux")]
    setup: |_, error| error.contains("libxml2").then(linux::libxml2),
    #[cfg(not(target_os = "linux"))]
    setup: |_, _| None,
    kind: "db2",
    license: "https://www.ibm.com/support/customer/csol/terms/?id=L-WNKS-F8PR3U",
    loaded: Mutex::new(None),
    install: Mutex::new(IDLE),
};

pub static DUCKDB: Client = Client {
    folder: "duckdb",
    library: if cfg!(target_os = "macos") {
        "libduckdb.dylib"
    } else if cfg!(windows) {
        "duckdb.dll"
    } else {
        "libduckdb.so"
    },
    package: DUCKDB_PACKAGE,
    load: crate::duckdb::load,
    setup: |_, _| None,
    kind: "duckdb",
    license: "https://github.com/duckdb/duckdb/blob/main/LICENSE",
    loaded: Mutex::new(None),
    install: Mutex::new(IDLE),
};

/// Why a library didn't load: on Windows the system's reason is behind the name of the call that failed.
pub(super) fn reason(e: &libloading::Error) -> String {
    let source = std::error::Error::source(e).map(|s| format!(": {s}")).unwrap_or_default();
    format!("{e}{source}").lines().next().unwrap_or_default().to_owned()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn load_oracle(dir: Option<&Path>) -> Result<Option<String>, String> {
    let mut params = oracle::InitParams::new();
    params.default_driver_name("Duolo").map_err(|e| e.to_string())?;
    if let Some(dir) = dir {
        params.oracle_client_lib_dir(dir.as_os_str()).map_err(|e| e.to_string())?;
    }
    params.init().map_err(|e| first_line(&e.to_string()))?;
    Ok(oracle::Version::client().ok().map(|v| v.to_string()))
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

/// Where an install comes from.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "from", rename_all = "lowercase")]
pub enum Source {
    /// The maker's package, downloaded.
    Download,
    /// A package the user downloaded (a `.zip` or `.tar.gz`, or a `.dmg` on macOS).
    File { path: PathBuf },
    /// A folder with a client already in it: used where it is.
    Folder { path: PathBuf },
}

impl Client {
    pub(super) fn library(&self) -> &'static str {
        self.library
    }

    pub fn name(&self) -> &'static str {
        DRIVERS.iter().find(|d| d.kind == self.kind).and_then(|d| d.client).unwrap_or_default()
    }

    fn none_there(&self) -> String {
        duolo_core::tf("db.client.noneThere", &[("client", &self.name())])
    }

    fn root(&self) -> Result<PathBuf> {
        Ok(duolo_core::paths::Paths::discover()?.plugin_data().join(PLUGIN_ID).join(self.folder))
    }

    fn installed(&self) -> Option<PathBuf> {
        let dir = self.root().ok()?.join("client");
        dir.join(self.library).exists().then_some(dir)
    }

    fn chosen(&self) -> Option<PathBuf> {
        let text = fs::read_to_string(self.root().ok()?.join("location")).ok()?;
        Some(PathBuf::from(text.trim())).filter(|p| !p.as_os_str().is_empty())
    }

    /// Loads the client library, if not loaded yet. The error is for the user (and the agent), in their language.
    pub fn load(&self) -> Result<(), String> {
        let mut loaded = lock(&self.loaded);
        if loaded.is_some() {
            return Ok(());
        }
        let mut candidates = Vec::new();
        candidates.extend(self.chosen().map(Some));
        candidates.push(None);
        candidates.extend(self.installed().map(Some));
        let mut last = String::new();
        for dir in candidates {
            match (self.load)(dir.as_deref()) {
                Ok(version) => {
                    *loaded = Some((dir, version));
                    return Ok(());
                }
                Err(e) => last = e,
            }
        }
        Err(duolo_core::tf("db.client.cantLoad", &[("client", &self.name()), ("detail", &last)]))
    }

    /// Whether an install is running.
    pub fn installing(&self) -> bool {
        lock(&self.install).running
    }

    /// For the panel: whether a client is loaded (it tries to load one), an install's progress, and what to install.
    pub fn status(&self) -> Value {
        let install = lock(&self.install).clone();
        let error = if install.running { None } else { self.load().err() };
        let (folder, version) = lock(&self.loaded).clone().unwrap_or_default();
        let setup = self.installed().zip(error.as_deref()).and_then(|(dir, error)| (self.setup)(&dir, error));
        // Db2's doesn't tell its version.
        let version = version.or_else(|| {
            let package = self.package.as_ref().filter(|_| folder.is_some() && folder == self.installed())?;
            Some(package.version.to_owned())
        });
        json!({
            "state": if install.running { "installing" } else if error.is_some() { "missing" } else { "ready" },
            "version": version,
            "folder": folder,
            "error": error,
            "install": install,
            "package": self.package.as_ref().map(|p| json!({ "version": p.version, "size": p.size, "url": p.url })),
            // Linux: what only the administrator can do, as commands; empty when it's done and Duolo needs a restart.
            "setup": setup,
            "license": self.license,
        })
    }

    /// Starts an install and answers at once (the panel follows it with [`Self::status`]): a download takes minutes,
    /// more than a command may.
    pub fn install(&'static self, source: Source) -> Result<Value> {
        if lock(&self.loaded).is_some() {
            return Ok(self.status());
        }
        if let Source::Folder { path } = &source {
            let folder = self.folder_in(path).with_context(|| self.none_there())?;
            let root = self.root()?;
            fs::create_dir_all(&root)?;
            fs::write(root.join("location"), folder.to_string_lossy().as_bytes())?;
            return Ok(self.status());
        }
        {
            let mut state = lock(&self.install);
            if state.running {
                drop(state);
                return Ok(self.status());
            }
            *state = Progress { running: true, ..IDLE };
        }
        std::thread::spawn(move || {
            let result = self.run_install(source);
            *lock(&self.install) = Progress { error: result.err().map(|e| format!("{e:#}")), ..IDLE };
        });
        Ok(self.status())
    }

    fn run_install(&self, source: Source) -> Result<()> {
        let root = self.root()?;
        fs::create_dir_all(&root)?;
        let (archive, downloaded) = match source {
            Source::Download => {
                let Some(package) = &self.package else {
                    bail!("{}", duolo_core::tf("db.client.noPackage", &[("client", &self.name())]))
                };
                let kind = ["dmg", "zip"].into_iter().find(|end| package.url.ends_with(end)).unwrap_or("tar.gz");
                let file = root.join(format!("download.{kind}"));
                self.download(package, &file)?;
                (file, true)
            }
            Source::File { path } => (path, false),
            Source::Folder { .. } => unreachable!("used where it is"),
        };
        let staging = root.join("staging");
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging)?;
        let result = unpack(&archive, &staging)
            .and_then(|()| self.folder_in(&staging).with_context(|| self.none_there()))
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

    fn download(&self, package: &Package, file: &Path) -> Result<()> {
        lock(&self.install).total = package.size;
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
            lock(&self.install).done = done;
        }
        out.flush()?;
        {
            let mut state = lock(&self.install);
            (state.done, state.total) = (0, 0);
        }
        ensure!(
            done == package.size && format!("{:x}", hash.finalize()) == package.sha256,
            "{}",
            duolo_core::t("db.client.badDownload")
        );
        Ok(())
    }

    /// The folder in `dir`, or `dir` itself, that holds the library: the packages unpack to `instantclient_23_26/` or
    /// `clidriver/`.
    fn folder_in(&self, dir: &Path) -> Option<PathBuf> {
        let holds = |p: &PathBuf| p.join(self.library).exists();
        let folders = |dir: &Path| -> Vec<PathBuf> {
            fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
        };
        if holds(&dir.to_owned()) {
            return Some(dir.to_owned());
        }
        // One level more (a `.dmg` has the folder beside its install script).
        folders(dir).into_iter().find_map(|p| if holds(&p) { Some(p) } else { folders(&p).into_iter().find(holds) })
    }
}

fn unpack(archive: &Path, dir: &Path) -> Result<()> {
    if archive.extension().is_some_and(|e| e.eq_ignore_ascii_case("dmg")) {
        return dmg(archive, dir);
    }
    if archive.extension().is_some_and(|e| e.eq_ignore_ascii_case("gz") || e.eq_ignore_ascii_case("tgz")) {
        // Entries with paths outside `dir` are left out, and so are links that lead there.
        return Ok(tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?)).unpack(dir)?);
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
    bail!("A disk image can only be opened on macOS")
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

/// Linux: Oracle's libraries name each other without saying where they are, so the loader has to find them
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

    /// What installs `libxml2.so.2`, which Db2's client needs. (The newest systems have only a later one.)
    pub(super) fn libxml2() -> Vec<String> {
        if find("libxml2.so.2").is_some() {
            return vec![];
        }
        let of = family();
        let command = if of(&["debian", "ubuntu"]) {
            "sudo apt-get install -y libxml2"
        } else if of(&["rhel", "fedora", "centos", "ol", "rocky", "almalinux"]) {
            "sudo dnf install -y libxml2"
        } else if of(&["suse", "opensuse"]) {
            "sudo zypper install -y libxml2-2"
        } else if of(&["arch"]) {
            "sudo pacman -S --noconfirm libxml2-legacy"
        } else {
            return vec![format!("# {}", duolo_core::tf("db.client.libraryUnknown", &[("library", &"libxml2")]))];
        };
        vec![command.into()]
    }

    /// Whether the distribution is one of those named, or made from one.
    fn family() -> impl Fn(&[&str]) -> bool {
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
        move |names| family.split_whitespace().any(|w| names.contains(&w))
    }

    fn libaio() -> Vec<String> {
        if find("libaio.so.1").is_some() {
            return vec![];
        }
        if let Some(renamed) = find("libaio.so.1t64") {
            return vec![format!("sudo ln -s {} {}", quoted(&renamed), quoted(&renamed.with_file_name("libaio.so.1")))];
        }
        let has = family();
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
            vec![format!("# {}", duolo_core::tf("db.client.libraryUnknown", &[("library", &"libaio")]))]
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
        assert_eq!(ORACLE.folder_in(dir.path()), None);
        let nested = dir.path().join("instantclient_23_26");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join(ORACLE.library), "").unwrap();
        assert_eq!(ORACLE.folder_in(dir.path()), Some(nested));
        let driver = dir.path().join("clidriver");
        fs::create_dir_all(driver.join(DB2.library).parent().unwrap()).unwrap();
        fs::write(driver.join(DB2.library), "").unwrap();
        assert_eq!(DB2.folder_in(dir.path()), Some(driver));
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

    /// Installs a package and loads it: DUOLO_TEST_ORACLE_PACKAGE or DUOLO_TEST_DB2_PACKAGE is the file its maker
    /// publishes (or `download`), with DUOLO_HOME pointing at a scratch folder.
    fn installs_and_loads(client: &'static Client, package: &str) {
        assert!(std::env::var_os(duolo_core::paths::HOME_ENV).is_some(), "set DUOLO_HOME to a scratch folder");
        let source = match std::env::var(package).unwrap() {
            path if path != "download" => Source::File { path: path.into() },
            _ => Source::Download,
        };
        assert_eq!(client.install(source).unwrap()["state"], "installing");
        while lock(&client.install).running {
            std::thread::sleep(Duration::from_millis(200));
        }
        let status = client.status();
        assert_eq!(status["state"], "ready", "{status}");
        assert!(client.installed().is_some());
    }

    #[test]
    #[ignore = "unpacks and loads an Instant Client package from DUOLO_TEST_ORACLE_PACKAGE"]
    fn installs_and_loads_oracles_package() {
        installs_and_loads(&ORACLE, "DUOLO_TEST_ORACLE_PACKAGE");
    }

    #[test]
    #[ignore = "unpacks and loads DuckDB's package from DUOLO_TEST_DUCKDB_PACKAGE"]
    fn installs_and_loads_duckdbs_package() {
        installs_and_loads(&DUCKDB, "DUOLO_TEST_DUCKDB_PACKAGE");
    }

    #[test]
    #[ignore = "unpacks and loads IBM's driver package from DUOLO_TEST_DB2_PACKAGE"]
    fn installs_and_loads_ibms_package() {
        installs_and_loads(&DB2, "DUOLO_TEST_DB2_PACKAGE");
    }
}

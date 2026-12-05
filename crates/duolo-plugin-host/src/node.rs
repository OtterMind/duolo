//! Node.js for JS plugins (docs/plugin-p0.md, "Node"). The user's own Node is used when it is new enough
//! ([`MIN_MAJOR`]); otherwise a pinned version is downloaded into `~/.duolo/runtime/node-<version>/` the first
//! time a JS plugin is turned on. The archive's SHA-256 is pinned in this file, so a changed or corrupted
//! download is refused, never run.
//!
//! The download goes through [`Fetch`], so tests run without the network.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// The Node version Duolo downloads.
pub const VERSION: &str = "22.22.1";
/// The oldest Node the user's own installation may be.
pub const MIN_MAJOR: u32 = 20;

/// How the archive is packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archive {
    TarGz,
    Zip,
}

/// One downloadable build of Node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dist {
    /// `darwin-arm64`, `win-x64`, …
    pub platform: String,
    pub archive: Archive,
    pub sha256: String,
    /// Bytes, to tell the user before downloading.
    pub size: u64,
}

/// Official builds of [`VERSION`] from nodejs.org (`SHASUMS256.txt`).
const DISTS: &[(&str, &str, &str, &str, u64)] = &[
    (
        "macos",
        "aarch64",
        "darwin-arm64",
        "679ad4966339e4ef4900f57996714864e4211b898825bb840c3086c419fbcef2",
        50_134_815,
    ),
    ("macos", "x86_64", "darwin-x64", "07b13722d558790fca20bb1ecf61bde24b7a4863111f7be77fc57251a407359a", 51_313_142),
    ("linux", "aarch64", "linux-arm64", "1d1690e9aba47e887a275abc6d8f7317e571a0700deaef493f768377e99155f5", 56_795_036),
    ("linux", "x86_64", "linux-x64", "07c8aafa60644fb81adefa1ee7da860eb1920851ffdc9a37020ab0be47fbc10e", 56_918_660),
    ("windows", "aarch64", "win-arm64", "d0722fcdefa1c08e4af31809e91ad4f23282f6c535c261607e8aa372d0ce61dd", 31_689_065),
    ("windows", "x86_64", "win-x64", "877cb93829e14fffbbc7903e7d8037336c9a79f3ea43c5d0b8c2379b79da56de", 35_945_338),
];

impl Dist {
    pub fn for_system(os: &str, arch: &str) -> Option<Self> {
        DISTS.iter().find(|(o, a, ..)| *o == os && *a == arch).map(|(os, _, platform, sha256, size)| Self {
            platform: platform.to_string(),
            archive: if *os == "windows" { Archive::Zip } else { Archive::TarGz },
            sha256: sha256.to_string(),
            size: *size,
        })
    }

    /// The build for this computer; `None` where Node has no official build.
    pub fn current() -> Option<Self> {
        Self::for_system(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// The folder at the top of the archive.
    pub fn folder(&self) -> String {
        format!("node-v{VERSION}-{}", self.platform)
    }

    pub fn file_name(&self) -> String {
        let ext = match self.archive {
            Archive::TarGz => "tar.gz",
            Archive::Zip => "zip",
        };
        format!("{}.{ext}", self.folder())
    }

    /// Where to download it: nodejs.org, or the mirror in [`MIRROR_ENV`] (nodejs.org is slow from some
    /// places). Any mirror is safe to use: the archive must still match the SHA-256 pinned here.
    pub fn url(&self) -> String {
        self.url_from(std::env::var(MIRROR_ENV).ok().as_deref())
    }

    pub fn url_from(&self, mirror: Option<&str>) -> String {
        let base = mirror.map(|m| m.trim().trim_end_matches('/')).filter(|m| m.starts_with("https://"));
        format!("{}/v{VERSION}/{}", base.unwrap_or(OFFICIAL), self.file_name())
    }
}

const OFFICIAL: &str = "https://nodejs.org/dist";
/// A Node mirror laid out like nodejs.org/dist, e.g. `https://npmmirror.com/mirrors/node`. HTTPS only.
pub const MIRROR_ENV: &str = "DUOLO_NODE_MIRROR";
/// Unfinished downloads (temporary folders) older than this are removed before the next one starts.
const STALE_STAGE: Duration = Duration::from_secs(60 * 60);

/// Where the downloaded Node goes.
pub fn install_dir(runtime: &Path) -> PathBuf {
    runtime.join(format!("node-{VERSION}"))
}

/// The `node` program inside an installation folder.
pub fn binary_in(dir: &Path) -> PathBuf {
    if cfg!(windows) {
        dir.join("node.exe")
    } else {
        dir.join("bin").join("node")
    }
}

/// The downloaded Node, when it is there.
pub fn installed(runtime: &Path) -> Option<PathBuf> {
    Some(binary_in(&install_dir(runtime))).filter(|p| p.is_file())
}

/// `v22.1.0` → 22.
pub fn major(version: &str) -> Option<u32> {
    version.trim().trim_start_matches('v').split('.').next()?.parse().ok()
}

/// The user's own Node, when it is on the PATH and new enough.
pub fn system() -> Option<PathBuf> {
    let program = duolo_core::process::find("node")?;
    let version = duolo_core::process::probe(&program.display().to_string(), &["--version".into()], PROBE)?;
    (major(&version)? >= MIN_MAJOR).then_some(program)
}

const PROBE: Duration = Duration::from_secs(5);

/// Node to run plugins with: the user's own, else the downloaded one.
pub fn find(runtime: &Path) -> Option<PathBuf> {
    system().or_else(|| installed(runtime))
}

/// Downloads a URL. `progress` gets the number of bytes received so far.
pub trait Fetch: Send + Sync {
    fn fetch(&self, url: &str, out: &mut dyn Write, progress: &mut dyn FnMut(u64)) -> Result<(), String>;
}

/// Over HTTPS, with `ureq`.
#[derive(Debug, Default)]
pub struct HttpFetch;

impl Fetch for HttpFetch {
    fn fetch(&self, url: &str, out: &mut dyn Write, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(30)))
            // A limit on the whole body, not on each read: generous enough for about 30 KB/s.
            .timeout_recv_body(Some(Duration::from_secs(30 * 60)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .user_agent("duolo")
            .build()
            .into();
        let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
        let mut reader = response.body_mut().as_reader();
        copy_with_progress(&mut reader, out, progress).map(|_| ()).map_err(|e| e.to_string())
    }
}

fn copy_with_progress(from: &mut dyn Read, to: &mut dyn Write, progress: &mut dyn FnMut(u64)) -> io::Result<u64> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(done),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(&buf[..n])?;
        done += n as u64;
        progress(done);
    }
}

/// Why Node could not be installed. Shown to the user through [`InstallError::message`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    /// No official build for this system.
    Unsupported,
    Download(String),
    /// The file was not the one expected.
    Checksum,
    Extract(String),
    Io(String),
}

impl InstallError {
    /// In the user's language.
    pub fn message(&self) -> String {
        match self {
            Self::Unsupported => duolo_core::t("plugin.node.unsupported"),
            Self::Download(detail) => duolo_core::tf("plugin.node.downloadFailed", &[("detail", detail)]),
            Self::Checksum => duolo_core::t("plugin.node.checksum"),
            Self::Extract(detail) | Self::Io(detail) => {
                duolo_core::tf("plugin.node.installFailed", &[("detail", detail)])
            }
        }
    }
}

fn io_error(err: impl std::fmt::Display) -> InstallError {
    InstallError::Io(err.to_string())
}

/// Downloads `dist` from `url`, checks its SHA-256, and unpacks it into [`install_dir`]. `progress` gets
/// `(received, expected)` bytes. Nothing is left in `runtime` when it fails, except an earlier installation.
pub fn install(
    runtime: &Path,
    dist: &Dist,
    url: &str,
    fetch: &dyn Fetch,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf, InstallError> {
    std::fs::create_dir_all(runtime).map_err(io_error)?;
    if let Some(path) = installed(runtime) {
        return Ok(path);
    }
    remove_stale_stages(runtime, STALE_STAGE);
    let stage = tempfile::tempdir_in(runtime).map_err(io_error)?;
    let part = stage.path().join("download");
    download_and_unpack(runtime, dist, url, fetch, progress, &part, stage.path())
}

fn download_and_unpack(
    runtime: &Path,
    dist: &Dist,
    url: &str,
    fetch: &dyn Fetch,
    progress: &mut dyn FnMut(u64, u64),
    part: &Path,
    unpack: &Path,
) -> Result<PathBuf, InstallError> {
    let file = File::create(part).map_err(io_error)?;
    // A little more than the expected size: a server sending more is refused before it fills the disk.
    let limit = dist.size + dist.size / 10 + 1024 * 1024;
    let mut hashing = HashingWriter { inner: io::BufWriter::new(file), hash: Sha256::new(), written: 0, limit };
    let expected = dist.size;
    fetch.fetch(url, &mut hashing, &mut |done| progress(done, expected)).map_err(InstallError::Download)?;
    hashing.inner.flush().map_err(io_error)?;
    let digest = to_hex(hashing.hash.finalize());
    if !digest.eq_ignore_ascii_case(&dist.sha256) {
        return Err(InstallError::Checksum);
    }
    let archive = File::open(part).map_err(io_error)?;
    match dist.archive {
        Archive::TarGz => unpack_tar_gz(archive, unpack),
        Archive::Zip => unpack_zip(archive, unpack),
    }
    .map_err(|e| InstallError::Extract(e.to_string()))?;
    let top = unpack.join(dist.folder());
    if !binary_in(&top).is_file() {
        return Err(InstallError::Extract(format!("{} has no node program", dist.file_name())));
    }
    let target = install_dir(runtime);
    if let Err(err) = std::fs::rename(&top, &target) {
        // A concurrent installer may have already published the same verified version.
        return installed(runtime).ok_or_else(|| io_error(err));
    }
    Ok(binary_in(&target))
}

/// Removes temporary folders that interrupted downloads left in `runtime` (about 50 MB each). Recent ones
/// are left alone: another Duolo may be downloading into them right now.
fn remove_stale_stages(runtime: &Path, older_than: Duration) {
    for entry in std::fs::read_dir(runtime).into_iter().flatten().flatten() {
        let stale =
            entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().unwrap_or_default() >= older_than);
        if stale && entry.file_name().to_string_lossy().starts_with(".tmp") && entry.path().is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn to_hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

struct HashingWriter<W: Write> {
    inner: W,
    hash: Sha256,
    written: u64,
    limit: u64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written + buf.len() as u64 > self.limit {
            return Err(io::Error::other("the download is larger than expected"));
        }
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        self.hash.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Unpacks a `.tar.gz`. Entries that would land outside `dir` are refused by `tar`; file modes (the executable
/// bit of `node`) are kept.
fn unpack_tar_gz(file: File, dir: &Path) -> io::Result<()> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(BufReader::new(file)));
    archive.set_overwrite(true);
    archive.unpack(dir)
}

/// Unpacks a `.zip`, refusing entries with paths outside `dir`.
fn unpack_zip(file: impl Read + Seek, dir: &Path) -> io::Result<()> {
    let mut archive = zip::ZipArchive::new(file).map_err(io::Error::other)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(io::Error::other)?;
        let Some(name) = entry.enclosed_name() else {
            return Err(io::Error::other(format!("unsafe path in archive: {:?}", entry.name())));
        };
        let path = dir.join(name);
        if entry.is_dir() {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&path)?;
        io::copy(&mut entry, &mut out)?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Serves fixed bytes, in chunks, and remembers what was asked for.
    struct FakeFetch {
        body: Result<Vec<u8>, String>,
        urls: Mutex<Vec<String>>,
    }

    impl Fetch for FakeFetch {
        fn fetch(&self, url: &str, out: &mut dyn Write, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
            self.urls.lock().unwrap().push(url.to_string());
            let body = self.body.clone()?;
            let mut done = 0;
            for chunk in body.chunks(1000) {
                out.write_all(chunk).map_err(|e| e.to_string())?;
                done += chunk.len() as u64;
                progress(done);
            }
            Ok(())
        }
    }

    fn fake(body: Result<Vec<u8>, String>) -> FakeFetch {
        FakeFetch { body, urls: Mutex::default() }
    }

    fn dist(archive: Archive, bytes: &[u8]) -> Dist {
        let platform = if archive == Archive::Zip { "win-x64" } else { "linux-x64" };
        Dist { platform: platform.into(), archive, sha256: to_hex(Sha256::digest(bytes)), size: bytes.len() as u64 }
    }

    /// A tar fixture with the binary layout expected by the host and a library file.
    fn tar_gz(top: &str) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        let mut add = |path: &str, body: &[u8], mode: u32| {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            builder.append_data(&mut header, path, body).unwrap();
        };
        let binary = if cfg!(windows) { "node.exe" } else { "bin/node" };
        add(&format!("{top}/{binary}"), b"#!/bin/sh\necho v22.22.1\n", 0o755);
        add(&format!("{top}/lib/README"), b"node", 0o644);
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn zip_file(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(body).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn every_system_with_an_official_build_has_a_pinned_archive() {
        for (os, arch) in [("macos", "aarch64"), ("macos", "x86_64"), ("linux", "x86_64"), ("windows", "x86_64")] {
            let dist = Dist::for_system(os, arch).unwrap();
            assert_eq!(dist.sha256.len(), 64);
            assert!(dist.url().starts_with("https://nodejs.org/dist/v22.22.1/node-v22.22.1-"));
        }
        assert_eq!(Dist::for_system("windows", "x86_64").unwrap().file_name(), "node-v22.22.1-win-x64.zip");
        assert_eq!(Dist::for_system("freebsd", "x86_64"), None);
    }

    #[test]
    #[ignore = "downloads the official Node archive for this computer"]
    fn official_node_runs_from_a_temporary_installation() {
        let runtime = tempfile::tempdir().unwrap();
        let dist = Dist::current().unwrap();
        let path = install(runtime.path(), &dist, &dist.url(), &HttpFetch, &mut |_, _| {}).unwrap();
        let version = duolo_core::process::probe(&path.to_string_lossy(), &["--version".into()], PROBE).unwrap();
        assert_eq!(version.trim(), format!("v{VERSION}"));
    }

    #[test]
    fn a_mirror_replaces_nodejs_org_but_only_over_https() {
        let dist = Dist::for_system("linux", "x86_64").unwrap();
        let official = format!("https://nodejs.org/dist/v{VERSION}/node-v{VERSION}-linux-x64.tar.gz");
        assert_eq!(dist.url_from(None), official);
        assert_eq!(
            dist.url_from(Some("https://npmmirror.com/mirrors/node/")),
            format!("https://npmmirror.com/mirrors/node/v{VERSION}/node-v{VERSION}-linux-x64.tar.gz")
        );
        assert_eq!(dist.url_from(Some("http://insecure.example/node")), official);
    }

    #[test]
    fn leftovers_of_interrupted_downloads_are_removed() {
        let runtime = tempfile::tempdir().unwrap();
        let stale = runtime.path().join(".tmpABC");
        std::fs::create_dir(&stale).unwrap();
        std::fs::write(stale.join("download"), b"half").unwrap();
        let keep = runtime.path().join("node-1.0.0");
        std::fs::create_dir(&keep).unwrap();
        remove_stale_stages(runtime.path(), Duration::ZERO);
        assert!(!stale.exists());
        assert!(keep.exists(), "only temporary folders");
        let fresh = runtime.path().join(".tmpNEW");
        std::fs::create_dir(&fresh).unwrap();
        remove_stale_stages(runtime.path(), Duration::from_secs(3600));
        assert!(fresh.exists(), "a download that may still be running is left alone");
    }

    #[test]
    fn a_download_larger_than_expected_is_cut_off() {
        let runtime = tempfile::tempdir().unwrap();
        let body = vec![7u8; 3 * 1024 * 1024];
        let dist = Dist { size: 1000, ..dist(Archive::TarGz, &body) };
        let err = install(runtime.path(), &dist, "https://x", &fake(Ok(body)), &mut |_, _| {}).unwrap_err();
        assert!(matches!(&err, InstallError::Download(d) if d.contains("larger")), "{err:?}");
    }

    #[test]
    fn reads_node_versions() {
        assert_eq!(major("v22.22.1\n"), Some(22));
        assert_eq!(major("18.0.0"), Some(18));
        assert_eq!(major("node"), None);
    }

    #[test]
    fn installs_a_tar_gz_and_reports_progress() {
        let runtime = tempfile::tempdir().unwrap();
        let dist = dist(Archive::TarGz, b"");
        let bytes = tar_gz(&dist.folder());
        let dist = Dist { sha256: to_hex(Sha256::digest(&bytes)), size: bytes.len() as u64, ..dist };
        let fetch = fake(Ok(bytes.clone()));
        let mut seen = Vec::new();
        let node =
            install(runtime.path(), &dist, "https://example.test/node.tgz", &fetch, &mut |d, t| seen.push((d, t)))
                .unwrap();
        assert_eq!(fetch.urls.lock().unwrap()[0], "https://example.test/node.tgz");
        assert_eq!(seen.last(), Some(&(bytes.len() as u64, bytes.len() as u64)));
        let dir = install_dir(runtime.path());
        assert!(dir.join("lib/README").is_file());
        if cfg!(unix) {
            assert_eq!(node, dir.join("bin/node"));
            assert_eq!(installed(runtime.path()), Some(node.clone()));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(&node).unwrap().permissions().mode() & 0o111, 0o111, "executable");
            }
        }
        let left: Vec<_> = std::fs::read_dir(runtime.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, [format!("node-{VERSION}")], "no download or unpack folder is left behind");
    }

    #[test]
    fn installs_a_zip() {
        let runtime = tempfile::tempdir().unwrap();
        let top = format!("node-v{VERSION}-win-x64");
        let node = format!("{top}/{}", if cfg!(windows) { "node.exe" } else { "bin/node" });
        let bytes = zip_file(&[(node.as_str(), b"MZ"), (&format!("{top}/npm"), b"npm")]);
        let dist = dist(Archive::Zip, &bytes);
        let path = install(runtime.path(), &dist, "u", &fake(Ok(bytes)), &mut |_, _| {}).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"MZ");
    }

    #[test]
    fn refuses_a_file_with_the_wrong_checksum() {
        let runtime = tempfile::tempdir().unwrap();
        let bytes = tar_gz(&format!("node-v{VERSION}-linux-x64"));
        let mut dist = dist(Archive::TarGz, &bytes);
        dist.sha256 = "0".repeat(64);
        let err = install(runtime.path(), &dist, "u", &fake(Ok(bytes)), &mut |_, _| {}).unwrap_err();
        assert_eq!(err, InstallError::Checksum);
        assert_eq!(std::fs::read_dir(runtime.path()).unwrap().count(), 0, "the download is deleted");
        assert_eq!(installed(runtime.path()), None);
    }

    #[test]
    fn download_errors_and_broken_archives_are_reported() {
        let runtime = tempfile::tempdir().unwrap();
        let err =
            install(runtime.path(), &dist(Archive::TarGz, b""), "u", &fake(Err("offline".into())), &mut |_, _| {});
        assert_eq!(err.unwrap_err(), InstallError::Download("offline".into()));

        let garbage = b"not an archive".to_vec();
        let err = install(runtime.path(), &dist(Archive::TarGz, &garbage), "u", &fake(Ok(garbage)), &mut |_, _| {});
        assert!(matches!(err, Err(InstallError::Extract(_))));

        // A well-formed archive without Node in it.
        let empty = zip_file(&[("readme.txt", b"hi")]);
        let err = install(runtime.path(), &dist(Archive::Zip, &empty), "u", &fake(Ok(empty)), &mut |_, _| {});
        assert!(matches!(err, Err(InstallError::Extract(_))));
        assert_eq!(std::fs::read_dir(runtime.path()).unwrap().count(), 0);
    }

    #[test]
    fn zip_entries_outside_the_folder_are_refused() {
        let target = tempfile::tempdir().unwrap();
        let evil = zip_file(&[("../evil.txt", b"x")]);
        assert!(unpack_zip(io::Cursor::new(evil), &target.path().join("in")).is_err());
        assert!(!target.path().join("evil.txt").exists());
    }

    #[test]
    fn errors_are_told_in_the_users_language() {
        duolo_core::i18n::set_locale("en");
        for err in [
            InstallError::Unsupported,
            InstallError::Download("x".into()),
            InstallError::Checksum,
            InstallError::Extract("x".into()),
        ] {
            assert!(!err.message().starts_with("plugin.node."), "{err:?} has no text");
        }
    }
}

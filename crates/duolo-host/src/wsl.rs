//! WSL distros as remote hosts (docs/design/wsl-host.md): their ids, paths between Windows and the distro, how to
//! start `duolo serve` in one and how to install it there. Plain logic, the same on every system so it is tested
//! everywhere; reading the registry and running `wsl.exe` is the Windows app's part.

use std::path::PathBuf;
use std::process::Output;
use std::time::Duration;

use duolo_core::UserError;
use duolo_plugin_host::node::Fetch;
use sha2::{Digest, Sha256};

use crate::Res;

/// The id a distro has as a host.
pub fn host_id(distro: &str) -> String {
    format!("wsl:{distro}")
}

/// The distro a host id names, for `wsl:<distro>`.
pub fn distro_of(host: &str) -> Option<&str> {
    host.strip_prefix("wsl:").filter(|d| !d.is_empty())
}

/// A distro as the registry lists it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Distro {
    pub name: String,
    /// 1 or 2; Duolo runs on WSL 2 only.
    pub version: u32,
    pub default: bool,
}

/// A Windows path inside a distro (`\\wsl.localhost\Ubuntu\home\me\shop`, or the older `\\wsl$\…`; either slash)
/// as the distro and its Linux path (`/home/me/shop`).
pub fn from_unc(path: &str) -> Option<(String, String)> {
    let path = path.replace('/', "\\");
    let rest = path.strip_prefix("\\\\")?;
    let (server, rest) = rest.split_once('\\')?;
    if !server.eq_ignore_ascii_case("wsl.localhost") && server != "wsl$" {
        return None;
    }
    let (distro, inner) = rest.split_once('\\').unwrap_or((rest, ""));
    if distro.is_empty() {
        return None;
    }
    let inner = inner.trim_end_matches('\\').replace('\\', "/");
    Some((distro.to_string(), format!("/{inner}")))
}

/// A Linux path in a distro as Windows sees it, for File Explorer.
pub fn to_unc(distro: &str, path: &str) -> String {
    format!("\\\\wsl.localhost\\{distro}{}", path.replace('/', "\\"))
}

/// A drive-qualified path from the Windows file picker.
pub fn is_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), Some(b'/' | b'\\'))
}

/// Resolve a Windows folder inside the target distro, including its automount and fstab settings.
pub fn mounted_folder(path: &str) -> Result<String, UserError> {
    let invalid = || UserError::NotAFolder { path: path.to_owned() };
    if !is_drive_path(path) {
        return Err(invalid());
    }
    let mut cmd = duolo_core::process::command("wslpath");
    cmd.args(["-u", path]);
    let out = duolo_core::process::output_tree_within(&mut cmd, Duration::from_secs(5)).map_err(|_| invalid())?;
    let raw = std::str::from_utf8(&out.stdout).map_err(|_| invalid())?;
    let linux = raw.strip_suffix('\n').unwrap_or(raw);
    if !out.status.success() || !linux.starts_with('/') || !std::path::Path::new(linux).is_dir() {
        return Err(invalid());
    }
    Ok(linux.to_string())
}

/// Windows drive mount points from the distro's live mount table. WSL 1 exposes drvfs directly;
/// WSL 2 exports it over 9p. procfs escapes whitespace and backslashes in mount points.
pub fn drive_mounts(table: &str) -> Vec<String> {
    table
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let source = fields.next()?;
            let mount = fields.next()?;
            let fs = fields.next()?;
            if !(fs == "drvfs" || (fs == "9p" && fields.next()?.contains("aname=drvfs")))
                || source.as_bytes().get(1) != Some(&b':')
            {
                return None;
            }
            Some(mount.replace(r"\040", " ").replace(r"\011", "\t").replace(r"\012", "\n").replace(r"\134", "\\"))
        })
        .collect()
}

/// What a file or folder pasted for an agent in `distro` becomes there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pasted {
    /// Already in the distro (`\\wsl.localhost\<distro>\…`): its Linux path.
    Inside(String),
    /// A Windows file: uploaded to the host, which gives its own path for it.
    Upload,
    /// A Windows folder: through the drive WSL mounts.
    WindowsFolder,
}

pub fn pasted(distro: &str, local: &str, is_dir: bool) -> Pasted {
    if let Some((owner, linux)) = from_unc(local) {
        if owner.eq_ignore_ascii_case(distro) {
            return Pasted::Inside(linux);
        }
    }
    if is_dir && is_drive_path(local) {
        Pasted::WindowsFolder
    } else {
        Pasted::Upload
    }
}

/// `wsl.exe`'s arguments for a terminal in `distro`, in `path`.
pub fn terminal_args(distro: &str, path: &str) -> Vec<String> {
    ["-d", distro, "--cd", path].map(String::from).to_vec()
}

/// Where Duolo keeps its programs in the distro, by build, relative to the home folder.
const BIN_DIR: &str = ".duolo/bin";

/// A build name safe to put in a path and a shell script.
fn safe_build(build: &str) -> String {
    build.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_')).collect()
}

/// `wsl.exe`'s arguments to start `duolo serve --stdio` of `build` in `distro`. `--exec` runs the program without
/// `wsl.exe` rewriting `$` and quotes in the arguments (it does under `--`); the one `sh` here finds the home folder.
pub fn serve_args(distro: &str, build: &str) -> Vec<String> {
    let program = format!("\"$HOME/{BIN_DIR}/{}/duolo\"", safe_build(build));
    let script = format!("exec {program} serve --stdio");
    ["-d", distro, "--exec", "/bin/sh", "-c", &script].map(String::from).to_vec()
}

/// `wsl.exe`'s arguments to run a shell `script` in `distro`.
pub fn script_args(distro: &str, script: &str) -> Vec<String> {
    ["-d", distro, "--exec", "/bin/sh", "-c", script].map(String::from).to_vec()
}

/// Prints the machine (`x86_64`, `aarch64`) and whether `build` is installed (`yes` or `no`), one per line.
pub fn probe_script(build: &str) -> String {
    let program = format!("\"$HOME/{BIN_DIR}/{}/duolo\"", safe_build(build));
    format!("uname -m; if [ -x {program} ]; then echo yes; else echo no; fi")
}

/// What [`probe_script`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub arch: String,
    pub installed: bool,
}

pub fn parse_probe(output: &str) -> Option<Probe> {
    let mut lines = output.lines().map(str::trim).filter(|l| !l.is_empty());
    let arch = lines.next()?.to_string();
    // A machine name, not a message that came out instead (an old wsl.exe prints its errors on standard output).
    if arch.is_empty() || !arch.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let installed = match lines.next()? {
        "yes" => true,
        "no" => false,
        _ => return None,
    };
    Some(Probe { arch, installed })
}

/// The release file with the `duolo` command for a distro's machine, or `None` for one Duolo isn't built for.
pub fn release_file(build: &str, arch: &str) -> Option<String> {
    let arch = match arch {
        "x86_64" | "amd64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        _ => return None,
    };
    Some(format!("duolo-{build}-linux-{arch}.tar.gz"))
}

/// Where a release file is downloaded from.
pub fn release_url(build: &str, file: &str) -> String {
    format!("https://github.com/OtterMind/duolo/releases/download/v{build}/{file}")
}

/// The SHA-256 a `.sha256` file states (`<hex>  <file>`).
pub fn parse_sha256(text: &str) -> Option<String> {
    let hex = text.split_whitespace().next()?;
    (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| hex.to_ascii_lowercase())
}

/// Installs `build` from the release archive on standard input: unpacks it in a temporary folder, checks that the
/// program runs, then moves it in place, so a broken or partial download never becomes the installed one. Keeps
/// the newest two builds.
pub fn install_script(build: &str) -> String {
    let build = safe_build(build);
    format!(
        r#"set -e
dir="$HOME/{BIN_DIR}"
mkdir -p "$dir"
tmp=$(mktemp -d "$dir/.install-XXXXXX")
trap 'rm -rf "$tmp"' EXIT
tar -xzf - -C "$tmp" duolo
chmod +x "$tmp/duolo"
"$tmp/duolo" --version >/dev/null
rm -rf "$dir/{build}"
mv "$tmp" "$dir/{build}"
trap - EXIT
ls -1t "$dir" | tail -n +3 | while read -r old; do [ "$old" = "{build}" ] || rm -rf "$dir/$old"; done
"#
    )
}

/// Runs shell scripts in a distro: `program args… <script>`, with input on the script's standard input. For WSL
/// that is `wsl.exe -d <distro> --exec /bin/sh -c <script>`; tests use a local `sh`.
#[derive(Debug, Clone)]
pub struct Shell {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl Shell {
    /// The distro's shell through `wsl.exe`. `WSL_UTF8` makes `wsl.exe`'s own messages UTF-8 rather than UTF-16.
    pub fn wsl(wsl_exe: PathBuf, distro: &str) -> Self {
        let mut args = script_args(distro, "");
        args.pop();
        Self { program: wsl_exe, args, env: vec![("WSL_UTF8".into(), "1".into())] }
    }

    pub fn run(&self, script: &str, input: &[u8]) -> std::io::Result<Output> {
        let mut cmd = duolo_core::process::command(&self.program);
        cmd.args(&self.args).arg(script).envs(self.env.iter().map(|(k, v)| (k, v)));
        // A wedged WSL service may never start the shell or accept any of the archive on stdin.
        let timeout = if input.is_empty() { Duration::from_secs(90) } else { Duration::from_secs(300) };
        duolo_core::process::output_tree_with_input(&mut cmd, input, timeout)
    }
}

/// Makes sure `build` of `duolo` is installed in the distro: when it isn't, gets the release archive for the
/// distro's machine from `archive` (given the file name) and installs it.
pub fn ensure_installed(
    distro: &str,
    build: &str,
    shell: &Shell,
    archive: impl FnOnce(&str) -> Res<Vec<u8>>,
) -> Res<()> {
    let failed = |detail: String| UserError::WslInstallFailed { distro: distro.to_string(), detail };
    let output = shell.run(&probe_script(build), &[]).map_err(|err| failed(err.to_string()))?;
    let probe = output.status.success().then(|| parse_probe(&decode(&output.stdout))).flatten();
    let probe = probe.ok_or_else(|| failed(reason(&output)))?;
    if probe.installed {
        return Ok(());
    }
    let file = release_file(build, &probe.arch)
        .ok_or_else(|| UserError::WslUnsupportedMachine { distro: distro.to_string(), arch: probe.arch.clone() })?;
    let bytes = archive(&file)?;
    let output = shell.run(&install_script(build), &bytes).map_err(|err| failed(err.to_string()))?;
    if !output.status.success() {
        return Err(failed(reason(&output)).into());
    }
    Ok(())
}

/// Downloads a release file and checks it against the `.sha256` next to it.
pub fn download_release(fetch: &dyn Fetch, build: &str, file: &str) -> Res<Vec<u8>> {
    let url = release_url(build, file);
    let get = |url: &str| {
        let mut bytes = Vec::new();
        fetch
            .fetch(url, &mut bytes, &mut |_| {})
            .map(|_| bytes)
            .map_err(|detail| UserError::DownloadFailed { url: url.to_string(), detail })
    };
    let sum = get(&format!("{url}.sha256"))?;
    let want = parse_sha256(&String::from_utf8_lossy(&sum));
    let bytes = get(&url)?;
    if want.as_deref() != Some(sha256_hex(&bytes).as_str()) {
        return Err(UserError::ChecksumMismatch { file: file.to_string() }.into());
    }
    Ok(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The last lines a failed script printed, for the message.
fn reason(output: &Output) -> String {
    let text = decode(if output.stderr.is_empty() { &output.stdout } else { &output.stderr });
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    match lines.len() {
        0 => output.status.to_string(),
        n => lines[n.saturating_sub(3)..].join(" "),
    }
}

/// Text a program printed: `wsl.exe`'s own messages are UTF-16 where it ignores `WSL_UTF8` (the WSL built into
/// older Windows), everything from Linux is UTF-8 (Orca #51600: UTF-16 read as UTF-8 came out garbled).
pub fn decode(bytes: &[u8]) -> String {
    // UTF-16 has zero bytes in ASCII text and is rarely valid UTF-8 otherwise (Chinese messages have no zeros).
    let utf8 = std::str::from_utf8(bytes).ok().filter(|text| !text.contains('\0'));
    let utf16 = bytes.starts_with(&[0xff, 0xfe]) || (utf8.is_none() && bytes.len().is_multiple_of(2));
    if !utf16 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    String::from_utf16_lossy(&units).trim_start_matches('\u{feff}').to_string()
}

/// What this computer has of WSL, read from the registry without starting anything: asking `wsl.exe` could start
/// the WSL service, or a distro, for someone who only opened Duolo.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detected {
    /// The WSL service is installed (from the Store, or Windows' own).
    pub installed: bool,
    /// Its distros, the default one first.
    pub distros: Vec<Distro>,
}

/// One distro's registry key (under `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss`) as read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DistroKey {
    /// The key's name, a GUID; the `DefaultDistribution` value names one.
    pub key: String,
    pub name: Option<String>,
    /// The `Flags` value. Whether it runs on WSL 2 is its `VM_MODE` bit; the key's `Version` value is the
    /// distro's file system format, 2 for any recent distro whichever WSL it runs on.
    pub flags: Option<u32>,
}

/// `LXSS_DISTRO_FLAGS_VM_MODE` (microsoft/WSL, wslservice.idl): the distro runs on WSL 2.
const FLAGS_VM_MODE: u32 = 0x8;

/// Distros the user installed, from their registry keys: without the ones Docker Desktop and Rancher Desktop run
/// for themselves, default first, then by name.
pub fn distros_from(keys: Vec<DistroKey>, default_key: Option<&str>) -> Vec<Distro> {
    let mut distros: Vec<Distro> = keys
        .into_iter()
        .filter_map(|key| {
            let name = key.name.filter(|n| !n.is_empty())?;
            if name.starts_with("docker-desktop") || name.starts_with("rancher-desktop") {
                return None;
            }
            let default = default_key.is_some_and(|d| d.eq_ignore_ascii_case(&key.key));
            // Without flags (not seen in practice) it is taken as WSL 2, the default since 2020.
            let version = match key.flags {
                Some(flags) if flags & FLAGS_VM_MODE == 0 => 1,
                _ => 2,
            };
            Some(Distro { name, version, default })
        })
        .collect();
    distros.sort_by(|a, b| b.default.cmp(&a.default).then_with(|| a.name.cmp(&b.name)));
    distros
}

/// WSL on this computer; nothing anywhere but Windows.
pub fn detect() -> Detected {
    #[cfg(windows)]
    {
        registry::detect()
    }
    #[cfg(not(windows))]
    {
        Detected::default()
    }
}

/// Reads WSL's registry keys.
#[cfg(windows)]
#[allow(unsafe_code)]
mod registry {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ,
        RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };

    use super::{distros_from, Detected, DistroKey};

    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    /// The service of WSL from the Store, and of the one built into Windows.
    const SERVICES: [&str; 2] =
        [r"SYSTEM\CurrentControlSet\Services\WslService", r"SYSTEM\CurrentControlSet\Services\LxssManager"];

    pub fn detect() -> Detected {
        let installed = SERVICES.iter().any(|path| Key::open(HKEY_LOCAL_MACHINE, path).is_some());
        let Some(lxss) = Key::open(HKEY_CURRENT_USER, LXSS) else {
            return Detected { installed, distros: Vec::new() };
        };
        let keys = lxss
            .subkeys()
            .into_iter()
            .map(|key| match Key::open(lxss.0, &key) {
                Some(k) => DistroKey { name: k.string("DistributionName"), flags: k.dword("Flags"), key },
                None => DistroKey { key, ..DistroKey::default() },
            })
            .collect();
        let default = lxss.string("DefaultDistribution");
        Detected { installed, distros: distros_from(keys, default.as_deref()) }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the key was opened by `open` and is closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }

    impl Key {
        fn open(root: HKEY, path: &str) -> Option<Self> {
            let mut key: HKEY = null_mut();
            // SAFETY: the path is NUL-terminated and outlives the call; `key` is written only on success.
            let found = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut key) };
            (found == ERROR_SUCCESS).then_some(Self(key))
        }

        fn string(&self, value: &str) -> Option<String> {
            let value = wide(value);
            let mut bytes = 0u32;
            // SAFETY: a size query, no buffer.
            let sized = unsafe {
                RegGetValueW(self.0, null(), value.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut bytes)
            };
            if sized != ERROR_SUCCESS {
                return None;
            }
            let mut text = vec![0u16; (bytes as usize).div_ceil(2)];
            // SAFETY: `text` holds `bytes` bytes.
            let read = unsafe {
                RegGetValueW(
                    self.0,
                    null(),
                    value.as_ptr(),
                    RRF_RT_REG_SZ,
                    null_mut(),
                    text.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            if read != ERROR_SUCCESS {
                return None;
            }
            let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
            Some(String::from_utf16_lossy(&text[..end]))
        }

        fn dword(&self, value: &str) -> Option<u32> {
            let value = wide(value);
            let (mut number, mut bytes) = (0u32, 4u32);
            // SAFETY: `number` holds the 4 bytes of a DWORD.
            let read = unsafe {
                RegGetValueW(
                    self.0,
                    null(),
                    value.as_ptr(),
                    RRF_RT_REG_DWORD,
                    null_mut(),
                    (&mut number as *mut u32).cast(),
                    &mut bytes,
                )
            };
            (read == ERROR_SUCCESS).then_some(number)
        }

        fn subkeys(&self) -> Vec<String> {
            let mut names = Vec::new();
            for index in 0.. {
                // Key names are at most 255 characters.
                let mut name = [0u16; 256];
                let mut len = name.len() as u32;
                // SAFETY: `name` holds `len` characters; the other outputs aren't asked for.
                let found = unsafe {
                    RegEnumKeyExW(
                        self.0,
                        index,
                        name.as_mut_ptr(),
                        &mut len,
                        null(),
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    )
                };
                if found != ERROR_SUCCESS {
                    break;
                }
                names.push(String::from_utf16_lossy(&name[..len as usize]));
            }
            names
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_windows_paths_into_a_distro() {
        let found = |p: &str| from_unc(p).map(|(d, p)| format!("{d}:{p}"));
        assert_eq!(found(r"\\wsl.localhost\Ubuntu\home\me\shop").as_deref(), Some("Ubuntu:/home/me/shop"));
        assert_eq!(found(r"\\WSL.LOCALHOST\Ubuntu-22.04\home\me\").as_deref(), Some("Ubuntu-22.04:/home/me"));
        assert_eq!(found(r"\\wsl$\Debian").as_deref(), Some("Debian:/"));
        assert_eq!(found("//wsl.localhost/Ubuntu/srv").as_deref(), Some("Ubuntu:/srv"));
        assert_eq!(found(r"\\server\share\x"), None);
        assert_eq!(found(r"C:\Users\me"), None);
        assert_eq!(found(r"\\wsl.localhost\"), None);
        assert_eq!(to_unc("Ubuntu", "/home/me/shop"), r"\\wsl.localhost\Ubuntu\home\me\shop");
        // Spaces, other scripts and shell characters come through as they are, both ways.
        for linux in ["/home/me/my shop", "/home/我/项目", "/srv/$HOME & `x`; 'q'"] {
            assert_eq!(from_unc(&to_unc("Ubuntu-24.04", linux)), Some(("Ubuntu-24.04".into(), linux.into())));
        }
    }

    #[test]
    fn lists_the_users_distros_default_first() {
        let key = |key: &str, name: Option<&str>, flags: Option<u32>| DistroKey {
            key: key.into(),
            name: name.map(String::from),
            flags,
        };
        // Flags as WSL writes them: 0x7 on WSL 1 (interop, Windows PATH, drives), 0xf on WSL 2.
        let keys = vec![
            key("{b}", Some("Ubuntu-22.04"), Some(0xf)),
            key("{d}", Some("docker-desktop"), Some(0xf)),
            key("{d2}", Some("docker-desktop-data"), Some(0xf)),
            key("{a}", Some("Debian"), Some(0x7)),
            key("{c}", Some("Ubuntu"), None),
            key("{e}", Some("Übuntu 测试"), Some(0x8)),
            key("{broken}", None, Some(0xf)),
        ];
        let found: Vec<(String, u32, bool)> =
            distros_from(keys, Some("{C}")).into_iter().map(|d| (d.name, d.version, d.default)).collect();
        assert_eq!(
            found,
            [
                ("Ubuntu".into(), 2, true),
                ("Debian".into(), 1, false),
                ("Ubuntu-22.04".into(), 2, false),
                ("Übuntu 测试".into(), 2, false)
            ]
        );
    }

    /// Off Windows there is never WSL; on Windows it reads the registry without failing, whatever is there.
    #[test]
    fn detects_without_starting_anything() {
        let detected = detect();
        eprintln!("wsl: {detected:?}");
        if !cfg!(windows) {
            assert_eq!(detected, Detected::default());
        }
    }

    #[test]
    fn reads_wsl_exe_messages_in_either_encoding() {
        let message =
            "There is no distribution with the supplied name.\r\nError code: Wsl/Service/WSL_E_DISTRO_NOT_FOUND";
        let utf16: Vec<u8> = message.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(&utf16), message);
        let with_bom: Vec<u8> = [0xff, 0xfe].into_iter().chain(utf16.iter().copied()).collect();
        assert_eq!(decode(&with_bom), message);
        let chinese: Vec<u8> = "不存在具有所提供名称的分发。".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(&chinese), "不存在具有所提供名称的分发。");
        assert_eq!(decode(message.as_bytes()), message);
        assert_eq!(decode("项目 ünïcode".as_bytes()), "项目 ünïcode");
    }

    #[test]
    fn pasted_files_become_paths_in_the_distro() {
        let inside = r"\\wsl.localhost\Ubuntu\home\me\a.png";
        assert_eq!(pasted("ubuntu", inside, false), Pasted::Inside("/home/me/a.png".into()));
        assert_eq!(pasted("Debian", inside, false), Pasted::Upload);
        assert_eq!(pasted("Ubuntu", r"C:\Users\me\Desktop\shot.png", false), Pasted::Upload);
        assert_eq!(pasted("Ubuntu", r"C:\Users\me\proj", true), Pasted::WindowsFolder);
        assert_eq!(terminal_args("Ubuntu", "/home/me/my shop"), ["-d", "Ubuntu", "--cd", "/home/me/my shop"]);
    }

    #[test]
    fn lists_the_actual_windows_mount_points() {
        let mounts = r"C:\134 /qa\040drives/c drvfs rw 0 0
D:\134 /other/d 9p rw,aname=drvfs;path=D:\134 0 0
none /mnt/wsl 9p rw,aname=other 0 0
/dev/sda /mnt/e ext4 rw 0 0";
        assert_eq!(drive_mounts(mounts), ["/qa drives/c", "/other/d"]);
    }

    #[test]
    fn host_ids_name_their_distro() {
        assert_eq!(host_id("Ubuntu"), "wsl:Ubuntu");
        assert_eq!(distro_of("wsl:Ubuntu"), Some("Ubuntu"));
        assert_eq!(distro_of("wsl:"), None);
        assert_eq!(distro_of("dev"), None);
    }

    #[test]
    fn starts_serve_without_letting_wsl_rewrite_the_arguments() {
        let args = serve_args("Ubuntu", "1.2.3");
        assert_eq!(args[..4], ["-d", "Ubuntu", "--exec", "/bin/sh"]);
        assert_eq!(args[5], r#"exec "$HOME/.duolo/bin/1.2.3/duolo" serve --stdio"#);
        // Whatever a build is called, it can't reach the shell.
        assert_eq!(
            serve_args("U", "1.0\"; rm -rf ~; \"")[5],
            r#"exec "$HOME/.duolo/bin/1.0rm-rf/duolo" serve --stdio"#
        );
        // A distro's name is its own argument, whatever it holds (Orca #51540: non-ASCII names were garbled).
        assert_eq!(serve_args("Übuntu 测试", "1.2.3")[1], "Übuntu 测试");
    }

    #[test]
    fn reads_the_probe_and_picks_the_release_file() {
        assert_eq!(parse_probe("x86_64\nno\n"), Some(Probe { arch: "x86_64".into(), installed: false }));
        assert_eq!(parse_probe("aarch64\r\nyes"), Some(Probe { arch: "aarch64".into(), installed: true }));
        assert_eq!(parse_probe("x86_64"), None);
        // What an old wsl.exe prints for a distro that isn't there, on standard output (seen on Windows Server 2022).
        assert_eq!(parse_probe("There is no distribution with the supplied name.\n\n"), None);
        assert_eq!(parse_probe("x86_64\nmaybe"), None);
        assert_eq!(release_file("1.2.3", "x86_64").as_deref(), Some("duolo-1.2.3-linux-x86_64.tar.gz"));
        assert_eq!(release_file("1.2.3", "arm64").as_deref(), Some("duolo-1.2.3-linux-aarch64.tar.gz"));
        assert_eq!(release_file("1.2.3", "riscv64"), None);
        let sum = "AB".repeat(32);
        assert_eq!(parse_sha256(&format!("{sum}  duolo.tar.gz\n")), Some("ab".repeat(32)));
        assert_eq!(parse_sha256("nope"), None);
    }

    /// A release archive with a `duolo` that prints its version.
    #[cfg(unix)]
    fn archive(dir: &std::path::Path) -> Vec<u8> {
        let program = dir.join("duolo");
        std::fs::write(&program, "#!/bin/sh\necho duolo 1\n").unwrap();
        let archive = dir.join("duolo.tar.gz");
        let packed =
            std::process::Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(dir).arg("duolo").status();
        assert!(packed.unwrap().success());
        std::fs::read(&archive).unwrap()
    }

    #[cfg(unix)]
    fn local_shell(home: &std::path::Path) -> Shell {
        let env = vec![("HOME".to_string(), home.display().to_string())];
        Shell { program: "/bin/sh".into(), args: vec!["-c".into()], env }
    }

    #[test]
    fn runs_scripts_in_the_distro_through_wsl() {
        let shell = Shell::wsl(r"C:\Windows\System32\wsl.exe".into(), "Ubuntu");
        assert_eq!(shell.args, ["-d", "Ubuntu", "--exec", "/bin/sh", "-c"]);
    }

    /// Installs once, then finds it installed; a machine without a build fails with its name.
    #[cfg(unix)]
    #[test]
    fn installs_what_is_missing_once() {
        let (home, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let bytes = archive(work.path());
        let shell = local_shell(home.path());
        let mut asked = Vec::new();
        ensure_installed("Ubuntu", "1.2.3", &shell, |file| {
            asked.push(file.to_string());
            Ok(bytes.clone())
        })
        .unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].starts_with("duolo-1.2.3-linux-"));
        assert!(home.path().join(".duolo/bin/1.2.3/duolo").is_file());
        ensure_installed("Ubuntu", "1.2.3", &shell, |_| panic!("downloaded again")).unwrap();
        // A broken archive is reported with what the script said.
        let err = ensure_installed("Ubuntu", "1.2.4", &shell, |_| Ok(b"junk".to_vec())).unwrap_err();
        assert_eq!(err.code(), "wslInstallFailed");
    }

    /// An old `wsl.exe` asked for a distro that isn't there: its message in UTF-16 on standard output, exit code
    /// -1. The probe fails with that message, readable, rather than taking it for the machine name (Windows Server
    /// 2022 in CI reported "Duolo isn't built for T\0h\0e\0r\0e…").
    #[cfg(unix)]
    #[test]
    fn a_wsl_exe_error_is_reported_as_it_reads() {
        let message = "There is no distribution with the supplied name.";
        let utf16: String = message.chars().map(|c| format!("{c}\\0")).collect();
        // `sh -c <fake> <script>`: the probe script only becomes $0.
        let fake = format!("printf '{utf16}\\r\\0\\n\\0'; exit 255");
        let shell = Shell { program: "/bin/sh".into(), args: vec!["-c".into(), fake], env: Vec::new() };
        let err = ensure_installed("Nope", "1.2.3", &shell, |_| panic!("downloaded")).unwrap_err();
        assert_eq!(err.code(), "wslInstallFailed");
        assert!(err.to_string().contains(message), "{err}");
    }

    struct Served(Vec<(String, Vec<u8>)>);

    impl Fetch for Served {
        fn fetch(&self, url: &str, out: &mut dyn std::io::Write, _: &mut dyn FnMut(u64)) -> Result<(), String> {
            let found = self.0.iter().find(|(u, _)| u == url).ok_or("404")?;
            out.write_all(&found.1).map_err(|e| e.to_string())
        }
    }

    #[test]
    fn downloads_only_what_matches_its_checksum() {
        let url = release_url("1.2.3", "d.tar.gz");
        let sum = format!("{}  d.tar.gz\n", sha256_hex(b"good"));
        let served =
            |body: &[u8]| Served(vec![(format!("{url}.sha256"), sum.clone().into()), (url.clone(), body.to_vec())]);
        assert_eq!(download_release(&served(b"good"), "1.2.3", "d.tar.gz").unwrap(), b"good");
        let bad = download_release(&served(b"bad"), "1.2.3", "d.tar.gz").unwrap_err();
        assert_eq!(bad.code(), "checksumMismatch");
        let missing = download_release(&Served(vec![]), "1.2.3", "d.tar.gz").unwrap_err();
        assert_eq!(missing.code(), "downloadFailed");
    }

    /// The install script, run by a real shell on an archive like the release's.
    #[cfg(unix)]
    #[test]
    fn installs_a_build_that_runs_and_keeps_two() {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let bytes = archive(work.path());
        let install = |build: &str, bytes: &[u8]| {
            let mut child = Command::new("/bin/sh")
                .args(["-c", &install_script(build)])
                .env("HOME", home.path())
                .stdin(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(bytes).unwrap();
            child.wait().unwrap().success()
        };
        for build in ["1.0.0", "1.0.1", "1.0.2"] {
            assert!(install(build, &bytes));
            std::thread::sleep(std::time::Duration::from_millis(1100));
        }
        let bin = home.path().join(".duolo/bin");
        let mut kept: Vec<String> =
            std::fs::read_dir(&bin).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        kept.sort();
        assert_eq!(kept, ["1.0.1", "1.0.2"]);
        assert!(bin.join("1.0.2/duolo").is_file());
        // A broken download leaves what was installed as it was.
        assert!(!install("1.0.2", b"not an archive"));
        assert!(bin.join("1.0.2/duolo").is_file());
        // So does a program that doesn't run, such as a truncated one (T3 #48433: a cut-off binary was installed,
        // marked complete and crashed in a loop).
        let broken = tempfile::tempdir().unwrap();
        std::fs::write(broken.path().join("duolo"), "#!/bin/sh\nexit 135\n").unwrap();
        let packed = std::process::Command::new("tar")
            .arg("-czf")
            .arg(broken.path().join("a.tar.gz"))
            .arg("-C")
            .arg(broken.path())
            .arg("duolo")
            .status();
        assert!(packed.unwrap().success());
        let before = std::fs::read(bin.join("1.0.2/duolo")).unwrap();
        assert!(!install("1.0.2", &std::fs::read(broken.path().join("a.tar.gz")).unwrap()));
        assert_eq!(std::fs::read(bin.join("1.0.2/duolo")).unwrap(), before);
        // Nothing half-installed is left behind.
        assert!(std::fs::read_dir(&bin).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".install")));
    }
}

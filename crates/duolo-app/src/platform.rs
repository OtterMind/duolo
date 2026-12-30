//! 各个系统不一样的地方：在文件管理器 / 终端里打开目录、打开系统设置、给 Agent 用的 `duolo` 命令、
//! 系统通知和 Dock / 任务栏图标上的数字。

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The destination comes exclusively from a native save dialog. No caller-supplied paths or overwrites.
pub fn export_csv(app: &tauri::AppHandle, data: String) -> anyhow::Result<()> {
    use std::io::Write;
    use tauri_plugin_dialog::DialogExt;
    let Some(file) = app.dialog().file().add_filter("CSV", &["csv"]).set_file_name("export.csv").blocking_save_file()
    else {
        return Ok(());
    };
    let path = file.into_path()?.with_extension("csv");
    let mut out = std::fs::OpenOptions::new().create_new(true).write(true).open(path)?;
    out.write_all(data.as_bytes())?;
    Ok(())
}

/// 登记到 Duolo 服务器上的平台名（手机上按它显示图标）。
pub const PLATFORM: &str = if cfg!(target_os = "macos") {
    "mac"
} else if cfg!(windows) {
    "windows"
} else {
    "linux"
};

/// 这台电脑的名字（手机上显示）：macOS 上是"电脑名称"，别的系统是主机名。
pub fn device_name() -> String {
    let output = if cfg!(target_os = "macos") {
        duolo_core::process::command("scutil").args(["--get", "ComputerName"]).output()
    } else {
        duolo_core::process::command("hostname").output()
    };
    // `hostname` on Windows writes in the system's code page.
    let name = output
        .ok()
        .filter(|o| o.status.success())
        .map(|o| duolo_core::text::decode_local(&o.stdout).trim().to_string());
    name.filter(|n| !n.is_empty()).unwrap_or_else(|| "Duolo".into())
}

/// 在系统的文件管理器里打开目录；给的是文件（或 `.app` 这种看着像文件夹的程序包）时打开它所在的目录并选中它，
/// 不用默认程序打开它，更不运行它。
pub fn reveal(path: &Path) -> io::Result<()> {
    // Windows 的资源管理器不认 `C:/Users/…`（git 给出的写法），会打开"文档"。
    let path: PathBuf = path.components().collect();
    let folder = path.is_dir() && !is_bundle(&path);
    if cfg!(target_os = "macos") {
        return Command::new("open").args(mac_reveal_args(&path, folder)).spawn().map(drop);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut explorer = Command::new("explorer");
        if folder {
            explorer.arg(&path);
        } else {
            // 资源管理器只认 `/select,"路径"` 这种写法，不能让标准库把整个参数加上引号。
            explorer.raw_arg(format!("/select,\"{}\"", path.display()));
        }
        explorer.spawn().map(drop)
    }
    #[cfg(not(windows))]
    {
        let target = if folder { path.as_path() } else { path.parent().unwrap_or(&path) };
        Command::new("xdg-open").arg(target).spawn().map(drop)
    }
}

/// macOS 上 `open` 的参数：文件夹直接打开，文件和程序包在访达里选中（`-R`），不打开、不运行。
fn mac_reveal_args(path: &Path, folder: bool) -> Vec<std::ffi::OsString> {
    let mut args = Vec::new();
    if !folder {
        args.push("-R".into());
    }
    args.push(path.as_os_str().to_owned());
    args
}

/// macOS 的程序包：在访达里是一个图标，`open` 它会运行。
fn is_bundle(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["app", "command", "workflow", "prefpane", "pkg", "mpkg", "saver", "action"]
                .iter()
                .any(|known| e.eq_ignore_ascii_case(known))
        })
}

pub fn path_readable(path: &Path) -> bool {
    if !cfg!(target_os = "macos") || !path.is_absolute() {
        return false;
    }
    if path.is_dir() {
        std::fs::read_dir(path).is_ok()
    } else {
        path.is_file() && std::fs::File::open(path).is_ok()
    }
}

/// Only local paths and the task's configured WSL share can be opened from agent output.
pub fn document_path(path: &str, worktree: &str, distro: Option<&str>) -> io::Result<PathBuf> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let valid = |s: &str| {
        !s.is_empty()
            && !s.chars().any(char::is_control)
            && !s.starts_with('\\')
            && !s.starts_with("//")
            && !s.starts_with("/\\")
            && (!s.contains(':') || (cfg!(windows) && duolo_host::wsl::is_drive_path(s) && !s[2..].contains(':')))
    };
    if !valid(path) || !valid(worktree) {
        return Err(invalid());
    }
    let file = if let Some(distro) = distro {
        if !worktree.starts_with('/') || path.starts_with("~/") || path.contains(['\\', ':']) {
            return Err(invalid());
        }
        let absolute = if path.starts_with('/') { path.to_owned() } else { format!("{worktree}/{path}") };
        PathBuf::from(duolo_host::wsl::to_unc(distro, &absolute))
    } else if let Some(relative) = path.strip_prefix("~/") {
        if !valid(relative) || Path::new(relative).has_root() {
            return Err(invalid());
        }
        duolo_core::process::home_dir().join(relative)
    } else {
        Path::new(worktree).join(path)
    };
    if !file.is_absolute() {
        return Err(invalid());
    }
    // Check the actual target, even for a link named e.g. screenshot.png.
    let target = file.canonicalize()?;
    #[cfg(windows)]
    {
        // The shell expects ordinary drive and UNC paths, not verbatim paths.
        let name = target.to_str().ok_or_else(invalid)?;
        if let Some(share) = name.strip_prefix(r"\\?\UNC\") {
            let unc = format!(r"\\{share}");
            let (name, _) = duolo_host::wsl::from_unc(&unc).ok_or_else(invalid)?;
            if distro.is_some_and(|d| d.eq_ignore_ascii_case(&name)) {
                return Ok(PathBuf::from(unc));
            }
            return Err(invalid());
        }
        let name = name.strip_prefix(r"\\?\").unwrap_or(name);
        if !duolo_host::wsl::is_drive_path(name) {
            return Err(invalid());
        }
        Ok(PathBuf::from(name))
    }
    #[cfg(not(windows))]
    Ok(target)
}

fn viewable_document(path: &Path) -> io::Result<bool> {
    let meta = path.metadata()?;
    if !meta.is_file() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 != 0 {
            return Ok(false);
        }
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    const DOCUMENTS: &[&str] = &[
        "png",
        "jpg",
        "jpeg",
        "gif",
        "webp",
        "bmp",
        "avif",
        "heic",
        "heif",
        "tif",
        "tiff",
        "svg",
        "ico",
        "pdf",
        "html",
        "htm",
        "md",
        "markdown",
        "txt",
        "rtf",
        "csv",
        "tsv",
        "log",
        "json",
        "toml",
        "yaml",
        "yml",
        "xml",
        "docx",
        "xlsx",
        "pptx",
        "odt",
        "ods",
        "odp",
        "mp3",
        "m4a",
        "wav",
        "flac",
        "mp4",
        "mov",
        "webm",
        "mkv",
        // Sources open in the user's editor. Not those a system runs when opened (js, py, sh, rb, bat, ...).
        "java",
        "kt",
        "rs",
        "go",
        "c",
        "h",
        "cc",
        "cpp",
        "hpp",
        "cs",
        "swift",
        "ts",
        "tsx",
        "jsx",
        "css",
        "scss",
        "less",
        "sql",
        "vue",
        "svelte",
        "proto",
        "ini",
        "conf",
        "properties",
        "gradle",
        "diff",
        "patch",
    ];
    Ok(DOCUMENTS.contains(&ext.as_str()))
}

/// Keep unknown formats, executable files and application bundles in the file manager.
pub fn open_document(path: &str, worktree: &str, distro: Option<&str>) -> io::Result<()> {
    let target = document_path(path, worktree, distro)?;
    if viewable_document(&target)? && launch_viewer(&target) {
        return Ok(());
    }
    reveal(&target)
}

/// Shows a file from agent output in the file manager.
pub fn reveal_document(path: &str, worktree: &str, distro: Option<&str>) -> io::Result<()> {
    reveal(&document_path(path, worktree, distro)?)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn launch_viewer(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: Both strings are NUL-terminated and live through the call. No command line is built.
    let result = unsafe {
        ShellExecuteW(std::ptr::null_mut(), windows_sys::w!("open"), file.as_ptr(), null(), null(), SW_SHOWNORMAL)
    };
    result as usize > 32
}

/// Shows `text` in the system's message box and waits until it is closed. Needs no window and no WebView.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn alert(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND};
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().filter(|unit| *unit != 0).chain([0]).collect() };
    let (title, text) = (wide(title), wide(text));
    // SAFETY: Both strings are NUL-terminated and live through the call; no owner window is given.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND)
    };
}

#[cfg(not(windows))]
fn launch_viewer(path: &Path) -> bool {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    duolo_core::process::command(opener).arg(path).status().is_ok_and(|status| status.success())
}

/// Moves a file or folder to the trash, where the user can get it back.
#[cfg(target_os = "macos")]
pub fn trash(path: &Path) -> io::Result<()> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let name = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(name));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|err| io::Error::other(err.localizedDescription().to_string()))
}

/// Moves a file or folder to the Recycle Bin. On a drive without one, Windows asks before removing it for good.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn trash(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE,
        SHFILEOPSTRUCTW,
    };
    // A list of names, ended by an empty one.
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    // SAFETY: zeroed is the documented "not given" for every field left out.
    let mut operation: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    operation.wFunc = FO_DELETE;
    operation.pFrom = from.as_ptr();
    operation.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING) as u16;
    // SAFETY: `from` lives through the call and ends with two NULs.
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 || operation.fAnyOperationsAborted != 0 {
        return Err(io::Error::other(format!("SHFileOperation: {code}")));
    }
    Ok(())
}

/// Moves a file or folder to the desktop's trash (GLib's tool, on every desktop with GTK).
#[cfg(not(any(windows, target_os = "macos")))]
pub fn trash(path: &Path) -> io::Result<()> {
    let output = duolo_core::process::command("gio").arg("trash").arg("--").arg(path).output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_string()))
}

/// Opens a desktop app (an agent's, which its plugin names); whether it opened.
///
/// On Linux it is the program itself: `xdg-open` opens documents, and would show a launcher script in an editor.
pub fn open_app(path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;
        let mut cmd = duolo_core::process::command(path);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
        let Ok(mut child) = cmd.spawn() else { return false };
        std::thread::spawn(move || child.wait());
        true
    }
    #[cfg(not(target_os = "linux"))]
    launch_viewer(path)
}

/// The browser command never accepts local files or custom application protocols.
pub fn open_url(url: &str) -> io::Result<()> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "only http and https links are opened"));
    }
    if cfg!(target_os = "macos") {
        return Command::new("open").arg(url).spawn().map(drop);
    }
    if cfg!(windows) {
        // 不经过 cmd：网址里的 & 会被它当成分隔符。
        return duolo_core::process::command("rundll32").arg("url.dll,FileProtocolHandler").arg(url).spawn().map(drop);
    }
    Command::new("xdg-open").arg(url).spawn().map(drop)
}

/// 剪贴板里的文件或图片，变成要粘贴给 Agent 的路径：复制的文件给它的路径，复制的图片先存成临时 PNG。
/// 都没有（只是文字）时为空，照常粘贴文字。Agent（Claude Code、Codex）认得出图片路径，会当成附件。
///
/// 不让 Agent 自己读剪贴板：在访达里复制文件时，剪贴板里附带的图像是文件图标，它读到的就是图标。
pub fn clipboard_paths() -> io::Result<Vec<String>> {
    // Every Ctrl+V in a terminal asks here first, and PowerShell takes from 0.3 to 2 seconds to start: only when
    // there is a file or an image to ask about.
    #[cfg(windows)]
    if !clipboard_has_files_or_image() {
        return Ok(Vec::new());
    }
    let dir = std::env::temp_dir().join("duolo-paste");
    std::fs::create_dir_all(&dir)?;
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let image = dir.join(format!("{millis}.png"));
    let image = image.to_string_lossy().to_string();
    let output = if cfg!(target_os = "macos") {
        Command::new("osascript").args(["-l", "JavaScript", "-e", CLIPBOARD_SCRIPT, &image]).output()?
    } else if cfg!(windows) {
        // UTF-8 output (without a byte order mark, which would stick to the first path): piped, PowerShell writes in
        // the console's code page (GBK on Chinese Windows), and a file with a Chinese name reached the agent as a
        // garbled path.
        let script = format!(
            "[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false; \
             Add-Type -AssemblyName System.Windows.Forms, System.Drawing; \
             $f = [Windows.Forms.Clipboard]::GetFileDropList(); \
             if ($f.Count -gt 0) {{ $f }} elseif ([Windows.Forms.Clipboard]::ContainsImage()) {{ \
             [Windows.Forms.Clipboard]::GetImage().Save('{}', [Drawing.Imaging.ImageFormat]::Png); '{}' }}",
            image.replace('\'', "''"),
            image.replace('\'', "''"),
        );
        duolo_core::process::command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script])
            .output()?
    } else {
        // Linux 先只粘贴文字。
        return Ok(Vec::new());
    };
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect())
}

/// Whether the clipboard holds copied files or an image. Asks without opening the clipboard, so it takes no time.
#[cfg(windows)]
#[allow(unsafe_code)]
fn clipboard_has_files_or_image() -> bool {
    use windows_sys::Win32::System::DataExchange::IsClipboardFormatAvailable;
    use windows_sys::Win32::System::Ole::{CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP};
    // SAFETY: only asks which formats are there; no handle or pointer is involved.
    [CF_HDROP, CF_BITMAP, CF_DIB, CF_DIBV5]
        .into_iter()
        .any(|format| unsafe { IsClipboardFormatAvailable(format.into()) } != 0)
}

/// 见 clipboard.js。osascript 用 `-e` 运行时，后面的参数就是 `run(argv)` 的 argv。
const CLIPBOARD_SCRIPT: &str = include_str!("clipboard.js");

/// 在终端里打开目录：macOS 用"终端"，Windows 优先 Windows Terminal，Linux 依次试常见的终端。
pub fn open_terminal(path: &Path) -> io::Result<()> {
    if !path.is_dir() || is_bundle(path) {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    if cfg!(target_os = "macos") {
        return Command::new("open").args(["-a", "Terminal"]).arg(path).spawn().map(drop);
    }
    if cfg!(windows) {
        if duolo_core::process::command("wt").arg("-d").arg(path).spawn().is_ok() {
            return Ok(());
        }
        return duolo_core::process::command("cmd").args(["/C", "start", "cmd"]).current_dir(path).spawn().map(drop);
    }
    let dir = path.display().to_string();
    let candidates: [(&str, Vec<String>); 4] = [
        ("x-terminal-emulator", vec![]),
        ("gnome-terminal", vec![format!("--working-directory={dir}")]),
        ("konsole", vec!["--workdir".into(), dir.clone()]),
        ("xterm", vec![]),
    ];
    for (program, args) in candidates {
        if which::which(program).is_ok() {
            return Command::new(program).args(args).current_dir(path).env("PWD", path).spawn().map(drop);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, "no terminal emulator found"))
}

/// Opens a terminal in a WSL distro (`wsl.exe` with `args`, see `duolo_host::wsl::terminal_args`): in Windows
/// Terminal when there is one, else in a console window of its own.
pub fn open_wsl_terminal(wsl_exe: &Path, args: &[String]) -> io::Result<()> {
    if !cfg!(windows) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "WSL is only on Windows"));
    }
    if duolo_core::process::command("wt").arg(wsl_exe).args(args).spawn().is_ok() {
        return Ok(());
    }
    // `start` opens a new console; its first quoted argument is the window title. The empty title goes in as an
    // empty argument, which comes out as `""`: written as `"\"\""`, it came out as `\"\"`, and `start` looked for a
    // program named `\`.
    duolo_core::process::command("cmd").args(["/C", "start", ""]).arg(wsl_exe).args(args).spawn().map(drop)
}

/// Opens a terminal window that runs `program` with `args`.
pub fn open_terminal_with(program: &Path, args: &[String]) -> io::Result<()> {
    if cfg!(windows) {
        if duolo_core::process::command("wt").arg(program).args(args).spawn().is_ok() {
            return Ok(());
        }
        return duolo_core::process::command("cmd").args(["/C", "start", ""]).arg(program).args(args).spawn().map(drop);
    }
    let quoted = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let words: Vec<String> = std::iter::once(program.display().to_string()).chain(args.iter().cloned()).collect();
    if cfg!(target_os = "macos") {
        // Terminal opens a `.command` file by running it; this one removes itself first.
        let line = words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ");
        let mut file = tempfile::Builder::new().prefix("duolo-").suffix(".command").tempfile()?;
        io::Write::write_all(&mut file, format!("#!/bin/sh\nrm -f \"$0\"\nclear\nexec {line}\n").as_bytes())?;
        #[cfg(unix)]
        file.as_file().set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        let (_, path) = file.keep().map_err(|err| err.error)?;
        return duolo_core::process::command("open").args(["-a", "Terminal"]).arg(path).spawn().map(drop);
    }
    for (terminal, before) in
        [("x-terminal-emulator", "-e"), ("gnome-terminal", "--"), ("konsole", "-e"), ("xterm", "-e")]
    {
        if which::which(terminal).is_ok() {
            return duolo_core::process::command(terminal).arg(before).args(&words).spawn().map(drop);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, "no terminal emulator found"))
}

/// Opens a folder of an SSH host in VS Code, by the link its Remote - SSH extension takes.
pub fn open_in_vscode(target: &str, path: &str) -> io::Result<()> {
    let encoded = |text: &str, plain: &[u8]| -> String {
        let keep = |b: u8| b.is_ascii_alphanumeric() || plain.contains(&b);
        text.bytes().map(|b| if keep(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
    };
    let url = format!("vscode://vscode-remote/ssh-remote+{}{}", encoded(target, b"-._@"), encoded(path, b"/-._~"));
    let failed = || io::Error::from(io::ErrorKind::NotFound);
    if cfg!(target_os = "macos") {
        // `open` fails when no app takes the link.
        let opened = duolo_core::process::command("open").arg(url).status()?;
        return opened.success().then_some(()).ok_or_else(failed);
    }
    if cfg!(windows) {
        return duolo_core::process::command("rundll32").arg("url.dll,FileProtocolHandler").arg(url).spawn().map(drop);
    }
    let opened = duolo_core::process::command("xdg-open").arg(url).status()?;
    opened.success().then_some(()).ok_or_else(failed)
}

/// Opens the OS settings for a permission or device.
pub fn open_settings(pane: &str) -> io::Result<()> {
    let url = match pane {
        "disk" if cfg!(target_os = "macos") => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"
        }
        "files" if cfg!(target_os = "macos") => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders"
        }
        "accessibility" if cfg!(target_os = "macos") => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
        "microphone" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        "speech" => "x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition",
        "sound" => "x-apple.systempreferences:com.apple.Sound-Settings.extension",
        "notifications" => "x-apple.systempreferences:com.apple.Notifications-Settings.extension",
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("unknown settings pane {pane}"))),
    };
    if cfg!(target_os = "macos") {
        duolo_core::process::command("open").arg(url).spawn().map(drop)
    } else if cfg!(windows) {
        // Windows 的对应页面：麦克风隐私设置、声音设置、通知设置。
        let page = match pane {
            "sound" => "ms-settings:sound",
            "notifications" => "ms-settings:notifications",
            _ => "ms-settings:privacy-microphone",
        };
        duolo_core::process::command("cmd").args(["/C", "start", "", page]).spawn().map(drop)
    } else {
        let notification = pane == "notifications";
        for (program, panel) in [
            ("gnome-control-center", if notification { "notifications" } else { "sound" }),
            ("systemsettings", if notification { "kcm_notifications" } else { "kcm_pulseaudio" }),
        ] {
            if which::which(program).is_ok() {
                return duolo_core::process::command(program).arg(panel).spawn().map(drop);
            }
        }
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The program the `duolo` command runs: normally the app itself (`exe`). When running from an AppImage on Linux,
/// the AppImage file (`APPIMAGE`) instead: the app itself lives in a temporary mount that is gone once it quits,
/// and updates replace the AppImage file in place.
pub fn cli_program(exe: PathBuf) -> PathBuf {
    if cfg!(target_os = "linux") {
        if let Some(appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
            return appimage;
        }
    }
    exe
}

/// Run as the command line when invoked as `duolo` (all lowercase), so Homebrew can link the app binary as the
/// `duolo` command without a wrapper script. The binary itself is `Duolo`, which is what a double-click, `open -a`
/// or a Linux menu launch uses. Not on Windows, where file names are case-insensitive.
pub fn invoked_as_cli(argv0: &std::ffi::OsStr) -> bool {
    cfg!(unix) && Path::new(argv0).file_name().is_some_and(|name| name == "duolo")
}

/// Puts a small script named `duolo` in `dir` that runs the desktop app itself (`exe`) with `__cli`: agents have this
/// folder on their PATH, so `duolo automation add` and the like work in a conversation. Rewritten on every start, so
/// it follows the app when it moves.
///
/// Windows gets `duolo.exe` (or, without it, `duolo.cmd`) for cmd.exe and PowerShell, and also the sh script, as npm
/// does for its commands: Claude Code and Codex run commands in Git Bash there, which doesn't find `duolo.cmd` by the
/// name `duolo`.
pub fn install_cli(dir: &Path, exe: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let console = exe.with_file_name(CONSOLE_PROGRAM);
    let exe = exe.display().to_string();
    if cfg!(windows) {
        // `%` is written `%%` in a batch file.
        let script = format!("@\"{}\" {} %*\r\n@exit /b %ERRORLEVEL%\r\n", exe.replace('%', "%%"), duolo_cli::CLI_ARG);
        write_if_changed(&dir.join("duolo.cmd"), &script)?;
        // `duolo.exe` comes before `duolo.cmd` for cmd.exe and PowerShell, and passes the app its output (see the
        // duolo-console crate). Installed builds have it next to the app.
        if console.is_file() {
            write_if_changed(&dir.join("duolo.target"), &exe)?;
            copy_if_changed(&console, &dir.join("duolo.exe"))?;
        }
    }
    let file = dir.join("duolo");
    write_if_changed(&file, &sh_script(&exe))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// The sh script for [`install_cli`]. A Windows path is written with `/` (`D:/Apps/Duolo.exe`), which Git Bash runs.
fn sh_script(exe: &str) -> String {
    let exe = if cfg!(windows) { exe.replace('\\', "/") } else { exe.to_string() };
    // A single quote inside single quotes is written '\''.
    let quoted = format!("'{}'", exe.replace('\'', "'\\''"));
    format!(
        "#!/bin/sh\n# Duolo's command line, written by the desktop app.\nexec {quoted} {} \"$@\"\n",
        duolo_cli::CLI_ARG
    )
}

/// The console program the Windows installer puts next to the app (the duolo-console crate), copied into the
/// `duolo` command's folder as `duolo.exe`.
const CONSOLE_PROGRAM: &str = "duolo-console.exe";

/// Copies `from` over `to` unless it is already the same. A `duolo` command running at that moment keeps its copy
/// in use: the new one goes in on the next start, and the old one meanwhile still runs the app in `duolo.target`.
fn copy_if_changed(from: &Path, to: &Path) -> io::Result<()> {
    let bytes = std::fs::read(from)?;
    if std::fs::read(to).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    let tmp = to.with_extension("new");
    std::fs::write(&tmp, &bytes)?;
    if let Err(err) = duolo_core::store::replace_file(&tmp, to) {
        let _ = std::fs::remove_file(&tmp);
        eprintln!("cannot update {}: {err}", to.display());
        duolo_core::errors::failed_std("cli.update", &err);
    }
    Ok(())
}

fn write_if_changed(file: &Path, text: &str) -> io::Result<()> {
    if std::fs::read_to_string(file).is_ok_and(|old| old == text) {
        return Ok(());
    }
    std::fs::write(file, text)
}

/// macOS 上桌面版原来的 Bundle ID：和 iOS 应用重名，系统不给它发通知，所以改成了 tauri.macos.conf.json 里的。
#[cfg(target_os = "macos")]
const OLD_BUNDLE_ID: &str = "io.duolo.app";

/// 界面的本地设置（WebKit 的存储：侧边栏宽度、分屏、终端字号等）和窗口大小按 Bundle ID 存放。
/// 第一次用新的 Bundle ID 启动时，从旧位置复制过来；新位置已经有了就什么也不做。旧的留着不删。
#[cfg(target_os = "macos")]
pub fn migrate_bundle_id(new_id: &str) {
    let library = duolo_core::process::home_dir().join("Library");
    for dir in ["WebKit", "Application Support"] {
        let (old, new) = (library.join(dir).join(OLD_BUNDLE_ID), library.join(dir).join(new_id));
        if old.is_dir() && !new.exists() {
            if let Err(err) = copy_dir(&old, &new) {
                eprintln!("cannot copy {} to {}: {err}", old.display(), new.display());
                duolo_core::errors::failed("storage.copy", &err.into());
            }
        }
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// 当命令行用时接上启动它的终端：Windows 的正式版是窗口程序，不接的话输出看不到。其他系统什么也不做。
#[allow(unsafe_code)]
pub fn attach_console() {
    #[cfg(windows)]
    // SAFETY: 只是请求接上父进程的控制台，失败（本来就有、或父进程没有）时什么也不变。
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}

/// Keeps what the app writes to stderr (its `eprintln!`s, and programs it starts that share it) in
/// `<dir>/duolo.log`, each line with its time. Opened from the desktop, stderr goes nowhere and failures leave no
/// trace. Stderr that goes somewhere (a terminal, a file or pipe it was sent to, the system's log) stays there.
#[allow(unsafe_code)]
pub fn log_stderr(dir: &Path) {
    use std::io::{BufRead, Read};
    duolo_core::log::keep_notes();
    if !stderr_discarded() {
        return;
    }
    let Ok((reader, writer)) = io::pipe() else { return };
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: both are open descriptors; fd 2 now refers to the pipe, and `writer` closing leaves it open.
        if unsafe { libc::dup2(writer.as_raw_fd(), libc::STDERR_FILENO) } < 0 {
            return;
        }
        drop(writer);
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::IntoRawHandle;
        // SAFETY: the handle stays open for the rest of the process (it is never closed), so stderr stays valid.
        unsafe {
            windows_sys::Win32::System::Console::SetStdHandle(
                windows_sys::Win32::System::Console::STD_ERROR_HANDLE,
                writer.into_raw_handle() as _,
            );
        }
    }
    let log = duolo_core::log::Log::new(dir, "duolo.log");
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let system = duolo_core::system::version().unwrap_or("?");
    log.write(&format!("started {} ({}) on {os} {system} {arch}", duolo_core::build(), std::process::id()));
    // Reads for as long as the app runs: a full pipe would make the next eprintln wait.
    let _ = std::thread::Builder::new().name("duolo-stderr".into()).spawn(move || {
        let mut lines = io::BufReader::new(reader);
        let mut line = Vec::new();
        // A program that writes without line breaks is logged a piece at a time, not held in memory.
        while (&mut lines).take(LOG_LINE_BYTES).read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            log.write(String::from_utf8_lossy(&line).trim_end());
            line.clear();
        }
    });
}

/// The longest piece of stderr written to the log as one line.
const LOG_LINE_BYTES: u64 = 16 << 10;

/// Whether what's written to stderr is lost: it is closed, or it is the null device (what the system gives an app
/// opened from the Dock or Finder).
#[allow(unsafe_code)]
fn stderr_discarded() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        // SAFETY: fstat only fills in `stat`, which is plain data.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(libc::STDERR_FILENO, &mut stat) } != 0 {
            return true;
        }
        std::fs::metadata("/dev/null").is_ok_and(|null| {
            null.file_type().is_char_device()
                && (stat.st_mode & libc::S_IFMT) == libc::S_IFCHR
                && null.rdev() == stat.st_rdev as u64
        })
    }
    #[cfg(windows)]
    {
        // SAFETY: only reads the process's standard handle.
        let handle = unsafe {
            windows_sys::Win32::System::Console::GetStdHandle(windows_sys::Win32::System::Console::STD_ERROR_HANDLE)
        };
        handle.is_null() || handle as isize == -1
    }
}

/// A permission the OS can report. Full Disk Access stays in System Settings:
/// reading an unrelated app's data to infer it could itself trigger a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum SystemPermission {
    Granted,
    Denied,
    /// No decision yet.
    NotDetermined,
    /// 这个系统上查不到（Windows、Linux，或者没有打包成 .app 的开发版）。
    Unknown,
}

impl SystemPermission {
    pub fn code(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Denied => "denied",
            Self::NotDetermined => "notDetermined",
            Self::Unknown => "unknown",
        }
    }
}

/// 点了通知要做的事（切到那个任务），启动时登记一次。
type OnClick = Box<dyn Fn(u64) + Send + Sync>;
static ON_NOTICE_CLICK: std::sync::OnceLock<OnClick> = std::sync::OnceLock::new();

#[cfg_attr(windows, allow(dead_code))]
fn notice_clicked(task: u64) {
    if let Some(on_click) = ON_NOTICE_CLICK.get() {
        on_click(task);
    }
}

/// 准备发通知：登记点了通知以后做什么。macOS 上同时接管通知中心的回调（点了哪条、应用在前台时也显示）。
pub fn init_notifications(on_click: impl Fn(u64) + Send + Sync + 'static) {
    let _ = ON_NOTICE_CLICK.set(Box::new(on_click));
    #[cfg(target_os = "macos")]
    mac_notify::init();
}

/// 发一条系统通知，`task` 是点了以后要打开的任务；同一个任务的新通知替换旧的。`app_id` 是应用的标识
/// （Windows 用它找到开始菜单里的 Duolo）。macOS 上第一次发时系统会问用户允不允许。不等系统，马上返回。
pub fn notify(app_id: &str, task: u64, title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = app_id;
        if !mac_notify::show(task, title, body) {
            // 没打包成 .app 的开发版用不了通知中心，改用 AppleScript 的通知（点了不会切任务）。
            let script = format!("display notification {} with title {}", apple_string(body), apple_string(title));
            let _ = Command::new("osascript").args(["-e", &script]).spawn();
        }
    }
    #[cfg(windows)]
    {
        // 用 PowerShell 调系统的通知接口，标题和正文从环境变量传，不拼进脚本。
        // 点了通知系统会唤起 Duolo，但切不到那个任务。
        let _ = duolo_core::process::command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", WINDOWS_TOAST])
            .env("DUOLO_NOTIFY_APP", app_id)
            .env("DUOLO_NOTIFY_TAG", format!("task-{task}"))
            .env("DUOLO_NOTIFY_TITLE", title)
            .env("DUOLO_NOTIFY_BODY", body)
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = app_id;
        let (title, body) = (title.to_string(), body.to_string());
        std::thread::spawn(move || {
            // 新版的 notify-send 能等用户点：点了输出动作名（default）。旧版不认这两个参数，就只发通知。
            let action = format!("--action=default={}", duolo_core::t("notify.open"));
            let args = ["--app-name=Duolo", action.as_str(), "--wait", "--", title.as_str(), body.as_str()];
            match duolo_core::process::command("notify-send").args(args).output() {
                Ok(out) if out.status.success() => {
                    if String::from_utf8_lossy(&out.stdout).trim() == "default" {
                        notice_clicked(task);
                    }
                }
                Ok(_) => {
                    let _ = duolo_core::process::command("notify-send")
                        .args(["--app-name=Duolo", "--", title.as_str(), body.as_str()])
                        .status();
                }
                Err(_) => {}
            }
        });
    }
}

/// 现在有没有发通知的权限。macOS 上要问系统（最多等一秒），其他系统查不到。
pub fn notify_permission() -> SystemPermission {
    #[cfg(target_os = "macos")]
    return mac_notify::permission();
    #[cfg(not(target_os = "macos"))]
    SystemPermission::Unknown
}

/// The UI never has to start a recording or send a test notification to ask.
#[allow(unsafe_code)]
pub fn microphone_permission(request: bool) -> SystemPermission {
    #[cfg(target_os = "macos")]
    {
        use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
        use objc2_foundation::{NSBundle, NSString};
        // A standalone development binary may lack the required usage string.
        if NSBundle::mainBundle()
            .objectForInfoDictionaryKey(&NSString::from_str("NSMicrophoneUsageDescription"))
            .is_none()
        {
            return SystemPermission::Unknown;
        }
        // SAFETY: The immutable audio type constant is supplied by AVFoundation.
        let Some(audio) = (unsafe { AVMediaTypeAudio }) else { return SystemPermission::Unknown };
        // SAFETY: AVMediaTypeAudio is a supported capture type.
        match unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) } {
            AVAuthorizationStatus::Authorized => SystemPermission::Granted,
            AVAuthorizationStatus::NotDetermined if request => {
                let (send, receive) = std::sync::mpsc::channel();
                let callback = block2::RcBlock::new(move |granted: objc2::runtime::Bool| {
                    let _ = send.send(granted.as_bool());
                });
                // SAFETY: The framework copies the block, which owns the sender.
                unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &callback) };
                permission_result(receive)
            }
            AVAuthorizationStatus::NotDetermined => SystemPermission::NotDetermined,
            _ => SystemPermission::Denied,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = request;
        SystemPermission::Unknown
    }
}

/// Whether Duolo may control other apps through Accessibility. Agents need it to click and type in other windows,
/// such as testing an app's interface, and macOS counts the programs Duolo starts as Duolo. `request` shows the
/// system's prompt and adds Duolo to the list in System Settings. The OS doesn't tell "not asked yet" from "turned
/// off", so it's undecided until asked once in this run.
#[allow(unsafe_code)]
pub fn accessibility_permission(request: bool) -> SystemPermission {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSDictionary, NSNumber, NSString};
        use std::sync::atomic::{AtomicBool, Ordering};
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn AXIsProcessTrusted() -> bool;
            fn AXIsProcessTrustedWithOptions(options: *const std::ffi::c_void) -> bool;
        }
        static ASKED: AtomicBool = AtomicBool::new(false);
        // SAFETY: Takes no arguments and only reads the process's trust.
        if unsafe { AXIsProcessTrusted() } {
            return SystemPermission::Granted;
        }
        if !request {
            return if ASKED.load(Ordering::Relaxed) {
                SystemPermission::Denied
            } else {
                SystemPermission::NotDetermined
            };
        }
        ASKED.store(true, Ordering::Relaxed);
        // The value of `kAXTrustedCheckOptionPrompt`.
        let key = NSString::from_str("AXTrustedCheckOptionPrompt");
        let options = NSDictionary::from_slices(&[&*key], &[&*NSNumber::new_bool(true)]);
        // SAFETY: An NSDictionary is toll-free bridged to the CFDictionary the function takes, and lives past the call.
        let trusted = unsafe { AXIsProcessTrustedWithOptions(objc2::rc::Retained::as_ptr(&options).cast()) };
        if trusted {
            SystemPermission::Granted
        } else {
            SystemPermission::Denied
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = request;
        SystemPermission::Unknown
    }
}

#[cfg(target_os = "macos")]
fn permission_result(receive: std::sync::mpsc::Receiver<bool>) -> SystemPermission {
    match receive.recv_timeout(std::time::Duration::from_secs(120)) {
        Ok(true) => SystemPermission::Granted,
        Ok(false) => SystemPermission::Denied,
        Err(_) => SystemPermission::Unknown,
    }
}

pub fn request_notification_permission() -> SystemPermission {
    #[cfg(target_os = "macos")]
    return mac_notify::request_permission();
    #[cfg(not(target_os = "macos"))]
    SystemPermission::Unknown
}

/// Dock / 任务栏图标上显示等你处理的任务数，0 时去掉。macOS、Linux（支持的桌面）显示数字；
/// Windows 的任务栏图标不能显示数字，改成在图标上叠一个小红点。
pub fn set_badge(window: &tauri::WebviewWindow, count: usize) {
    #[cfg(windows)]
    {
        let _ = window.set_overlay_icon((count > 0).then(red_dot));
    }
    #[cfg(not(windows))]
    {
        let _ = window.set_badge_count((count > 0).then_some(count as i64));
    }
}

/// 16×16 的红色圆点（叠在任务栏图标右下角）。
#[cfg(windows)]
fn red_dot() -> tauri::image::Image<'static> {
    const SIZE: u32 = 16;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (dx, dy) = (x as f32 - 7.5, y as f32 - 7.5);
            let inside = dx * dx + dy * dy <= 7.5 * 7.5;
            rgba.extend_from_slice(if inside { &[0xE5, 0x48, 0x4D, 0xFF] } else { &[0, 0, 0, 0] });
        }
    }
    tauri::image::Image::new_owned(rgba, SIZE, SIZE)
}

/// 标题和正文从环境变量读，转义后放进通知的 XML。
#[cfg(windows)]
const WINDOWS_TOAST: &str = r#"
$ErrorActionPreference = 'Stop'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$t = [Security.SecurityElement]::Escape($env:DUOLO_NOTIFY_TITLE)
$b = [Security.SecurityElement]::Escape($env:DUOLO_NOTIFY_BODY)
$x = New-Object Windows.Data.Xml.Dom.XmlDocument
$x.LoadXml("<toast><visual><binding template=""ToastGeneric""><text>$t</text><text>$b</text></binding></visual></toast>")
$n = [Windows.UI.Notifications.ToastNotification]::new($x)
$n.Tag = $env:DUOLO_NOTIFY_TAG
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($env:DUOLO_NOTIFY_APP).Show($n)
"#;

/// AppleScript 的字符串：引号和反斜杠要转义。
#[cfg(target_os = "macos")]
fn apple_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// macOS 的通知中心（UserNotifications）。只有 Objective-C 接口，这里要用 unsafe。
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac_notify {
    use std::ptr::NonNull;
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{define_class, msg_send, AllocAnyThread};
    use objc2_foundation::{NSBundle, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
        UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse, UNNotificationSettings,
        UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };

    use super::SystemPermission;

    /// 通知的编号：`duolo-task-<任务编号>`。
    const PREFIX: &str = "duolo-task-";

    define_class!(
        // SAFETY: NSObject 没有子类要遵守的额外规则；这个类没有实例变量，也不实现 Drop。
        #[unsafe(super(NSObject))]
        #[name = "DuoloNotificationDelegate"]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            /// Duolo 在前台时也显示：用户可能正在看另一个任务（在看这个任务时根本不会发）。
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                handler.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List
                    | UNNotificationPresentationOptions::Sound,));
            }

            /// 点了通知：切到那个任务。
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                handler: &block2::DynBlock<dyn Fn()>,
            ) {
                let id = response.notification().request().identifier().to_string();
                if let Some(task) = id.strip_prefix(PREFIX).and_then(|t| t.parse().ok()) {
                    super::notice_clicked(task);
                }
                handler.call(());
            }
        }
    );

    /// 只有打包好的 Duolo.app 能用通知中心：`cargo run` 出来的程序没有包标识，取通知中心会直接崩溃。
    fn center() -> Option<Retained<UNUserNotificationCenter>> {
        let bundle = NSBundle::mainBundle();
        bundle.bundleIdentifier()?;
        if !bundle.bundlePath().to_string().ends_with(".app") {
            return None;
        }
        Some(UNUserNotificationCenter::currentNotificationCenter())
    }

    pub fn init() {
        let Some(center) = center() else { return };
        // SAFETY: 这个类没有实例变量，用 NSObject 的 init 初始化就行。
        let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(), init] };
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        // 通知中心只弱引用代理，一直留着它。
        std::mem::forget(delegate);
    }

    /// 发通知；用不了通知中心时返回 false。先申请权限：第一次会弹出系统的询问，以后直接返回用户的选择。
    pub fn show(task: u64, title: &str, body: &str) -> bool {
        let Some(center) = center() else { return false };
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        content.setSound(Some(&UNNotificationSound::defaultSound()));
        // 同一个任务用同一个编号：新的替换旧的，通知中心里不会堆一串。
        let id = NSString::from_str(&format!("{PREFIX}{task}"));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        let target = center.clone();
        let handler = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
            if granted.as_bool() {
                target.addNotificationRequest_withCompletionHandler(&request, None);
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &handler,
        );
        true
    }

    pub fn request_permission() -> SystemPermission {
        let Some(center) = center() else { return SystemPermission::Unknown };
        let (send, receive) = std::sync::mpsc::channel();
        let handler = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
            let _ = send.send(granted.as_bool());
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &handler,
        );
        super::permission_result(receive)
    }

    pub fn permission() -> SystemPermission {
        let Some(center) = center() else { return SystemPermission::Unknown };
        let (tx, rx) = std::sync::mpsc::channel();
        let handler = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: 系统交来的设置对象在回调期间一直有效。
            let _ = tx.send(unsafe { settings.as_ref() }.authorizationStatus());
        });
        center.getNotificationSettingsWithCompletionHandler(&handler);
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(UNAuthorizationStatus::NotDetermined) => SystemPermission::NotDetermined,
            Ok(UNAuthorizationStatus::Denied) => SystemPermission::Denied,
            Ok(_) => SystemPermission::Granted,
            Err(_) => SystemPermission::Unknown,
        }
    }
}

/// AppIndicator can create an item even when no desktop component can display it.
/// Its GTK binding also panics if neither indicator library is installed.
#[cfg(target_os = "linux")]
pub fn tray_available() -> bool {
    use dbus::blocking::{stdintf::org_freedesktop_dbus::Properties, Connection};
    use libloading::Library;
    use std::sync::OnceLock;
    use std::time::Duration;

    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    let Ok(bus) = Connection::new_session() else { return false };
    let watcher = bus.with_proxy(WATCHER, "/StatusNotifierWatcher", Duration::from_millis(500));
    if !watcher.get::<bool>(WATCHER, "IsStatusNotifierHostRegistered").unwrap_or(false) {
        return false;
    }

    static INDICATOR: OnceLock<Option<Library>> = OnceLock::new();
    INDICATOR
        .get_or_init(|| {
            // Use the same system libraries as libappindicator-sys and keep the GTK library loaded.
            #[allow(unsafe_code)]
            [
                "libayatana-appindicator3.so.1",
                "libappindicator3.so.1",
                "libayatana-appindicator3.so",
                "libappindicator3.so",
            ]
            .into_iter()
            // SAFETY: these are the fixed GTK libraries that the tray backend itself loads.
            .find_map(|name| unsafe { Library::new(name) }.ok())
        })
        .is_some()
}

#[cfg(not(target_os = "linux"))]
pub fn tray_available() -> bool {
    true
}

// ---- Starting at login and staying awake (docs/design/background-service.md) ----

/// Whether Duolo starts in the background when the user logs in. `id` is the app's bundle identifier.
pub fn launch_at_login(id: &str) -> bool {
    login::enabled(id)
}

/// Turns starting at login on or off. It starts with [`crate::BACKGROUND_ARG`]: no window, only the tray icon.
pub fn set_launch_at_login(id: &str, on: bool) -> io::Result<()> {
    login::set(id, on)
}

/// On Windows the entry that starts Duolo at login holds the program's path: after installing into another folder it
/// is pointed at this one, and new tasks go to that drive too. Not by a development build, which shares the installed
/// one's identifier.
#[cfg(windows)]
pub fn follow_moved_app(id: &str, paths: &duolo_core::Paths) {
    if cfg!(debug_assertions) {
        return;
    }
    if let Err(err) = login::follow(id) {
        eprintln!("cannot update starting at login: {err}");
    }
    let followed =
        std::env::current_exe().map_err(Into::into).and_then(|exe| duolo_core::storage::follow_install(paths, &exe));
    if let Err(err) = followed {
        eprintln!("cannot choose where new tasks go: {err:#}");
        duolo_core::errors::failed("storage.follow", &err);
    }
}

#[cfg(target_os = "macos")]
mod login {
    use std::io;
    use std::path::PathBuf;

    /// A LaunchAgent of the user's own; macOS lists it under Login Items, where it can be turned off as well.
    fn plist(id: &str) -> PathBuf {
        duolo_core::process::home_dir().join("Library/LaunchAgents").join(format!("{id}.login.plist"))
    }

    pub fn enabled(id: &str) -> bool {
        plist(id).exists()
    }

    pub fn set(id: &str, on: bool) -> io::Result<()> {
        let path = plist(id);
        if !on {
            return super::remove_if_there(&path);
        }
        let exe = std::env::current_exe()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, super::login_plist(id, &exe))
    }
}

#[cfg(windows)]
mod login {
    use std::io;

    const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

    /// The value under the Run key; the identifier keeps a test build from taking the installed one's place.
    fn name(id: &str) -> String {
        format!("Duolo ({id})")
    }

    pub fn enabled(id: &str) -> bool {
        let query = duolo_core::process::command("reg").args(["query", RUN_KEY, "/v", &name(id)]).output();
        query.is_ok_and(|o| o.status.success())
    }

    fn line() -> io::Result<String> {
        Ok(format!("\"{}\" {}", std::env::current_exe()?.display(), crate::BACKGROUND_ARG))
    }

    /// Rewrites the entry, if there is one, when it starts another program than this.
    pub fn follow(id: &str) -> io::Result<()> {
        let out = duolo_core::process::command("reg").args(["query", RUN_KEY, "/v", &name(id)]).output()?;
        let current = duolo_core::text::decode_local(&out.stdout);
        if out.status.success() && !current.contains(&line()?) {
            set(id, true)?;
        }
        Ok(())
    }

    pub fn set(id: &str, on: bool) -> io::Result<()> {
        let mut reg = duolo_core::process::command("reg");
        if on {
            let line = line()?;
            reg.args(["add", RUN_KEY, "/v", &name(id), "/t", "REG_SZ", "/d", &line, "/f"]);
        } else if enabled(id) {
            reg.args(["delete", RUN_KEY, "/v", &name(id), "/f"]);
        } else {
            return Ok(());
        }
        let out = reg.output()?;
        if out.status.success() {
            return Ok(());
        }
        Err(io::Error::other(duolo_core::text::decode_local(&out.stderr).trim().to_string()))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod login {
    use std::io;
    use std::path::PathBuf;

    /// The XDG autostart entry, which desktop environments start at login.
    fn entry(id: &str) -> PathBuf {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| duolo_core::process::home_dir().join(".config"));
        config.join("autostart").join(format!("{id}.desktop"))
    }

    pub fn enabled(id: &str) -> bool {
        entry(id).exists()
    }

    pub fn set(id: &str, on: bool) -> io::Result<()> {
        let path = entry(id);
        if !on {
            return super::remove_if_there(&path);
        }
        // An AppImage runs from a mount that changes each time: start the AppImage file itself.
        let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).map_or_else(std::env::current_exe, Ok)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, super::autostart_entry(&exe))
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn remove_if_there(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// The LaunchAgent that starts Duolo at login. Inside an app bundle it goes through `open`, so macOS treats it as
/// the app the user opened (its permissions and its place in the Dock), and `-g` keeps it out of the way.
#[cfg(any(target_os = "macos", test))]
fn login_plist(id: &str, exe: &Path) -> String {
    let bundle = exe.ancestors().find(|dir| dir.extension().is_some_and(|ext| ext == "app"));
    let mut args: Vec<String> = match bundle {
        Some(bundle) => ["/usr/bin/open", "-g", "-a"]
            .map(String::from)
            .into_iter()
            .chain([bundle.display().to_string()])
            .chain(["--args".into()])
            .collect(),
        None => vec![exe.display().to_string()],
    };
    args.push(crate::BACKGROUND_ARG.into());
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let args: String = args.iter().map(|arg| format!("\n    <string>{}</string>", escape(arg))).collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{}.login</string>
  <key>ProgramArguments</key>
  <array>{args}
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>LimitLoadToSessionType</key>
  <string>Aqua</string>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#,
        escape(id)
    )
}

/// The XDG autostart entry that starts Duolo at login.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn autostart_entry(exe: &Path) -> String {
    // Inside double quotes an `Exec` line escapes `"`, `` ` ``, `$` and `\` with a backslash.
    let mut quoted = String::from("\"");
    for c in exe.display().to_string().chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    format!(
        "[Desktop Entry]\nType=Application\nName=Duolo\nExec={quoted} {}\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
        crate::BACKGROUND_ARG
    )
}

/// Keeps the computer from going to sleep on its own while held; the screen may still turn off, and closing the lid or
/// choosing Sleep still sleeps. Dropping the hold lets the computer sleep again.
#[derive(Debug, Default)]
pub struct KeepAwake {
    hold: std::sync::Mutex<Option<awake::Hold>>,
}

impl KeepAwake {
    pub fn set(&self, on: bool) {
        let mut hold = self.hold.lock().unwrap_or_else(|p| p.into_inner());
        if on && hold.is_none() {
            match awake::Hold::start() {
                Ok(started) => *hold = Some(started),
                Err(err) => {
                    eprintln!("keep awake: {err}");
                    duolo_core::errors::failed_std("awake.start", &err);
                }
            }
        } else if !on {
            // Dropping it releases the hold.
            hold.take();
        }
    }
}

#[cfg(target_os = "macos")]
mod awake {
    use std::io;
    use std::process::Child;

    /// `caffeinate -i` holds an assertion against idle sleep; `-w` ends it should Duolo itself go away.
    #[derive(Debug)]
    pub struct Hold(Child);

    impl Hold {
        pub fn start() -> io::Result<Self> {
            let pid = std::process::id().to_string();
            duolo_core::process::command("caffeinate").args(["-i", "-w", &pid]).spawn().map(Self)
        }
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod awake {
    use std::io;
    use std::process::Child;
    use std::time::Duration;

    use duolo_core::proctree::ProcessTree;

    /// A systemd idle inhibitor held by a command that lives as long as Duolo (`tail --pid`).
    #[derive(Debug)]
    pub struct Hold(Child, ProcessTree);

    impl Hold {
        pub fn start() -> io::Result<Self> {
            let pid = std::process::id().to_string();
            let mut cmd = duolo_core::process::command("systemd-inhibit");
            cmd.args(["--what=idle", "--who=Duolo", "--why=Agents are working", "--mode=block"])
                .args(["tail", &format!("--pid={pid}"), "-f", "/dev/null"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let (child, tree) = duolo_core::process::spawn_tree(&mut cmd)?;
            Ok(Self(child, tree))
        }
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            self.1.kill(None, Duration::from_secs(1));
            let _ = self.0.wait();
        }
    }
}

#[cfg(windows)]
mod awake {
    use std::io;
    use std::sync::mpsc;

    use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

    /// `SetThreadExecutionState` belongs to the thread that calls it: a thread of its own holds it until told to stop.
    #[derive(Debug)]
    pub struct Hold(Option<mpsc::Sender<()>>);

    impl Hold {
        #[allow(unsafe_code)] // The two Win32 calls below take only execution-state flags.
        pub fn start() -> io::Result<Self> {
            let (tx, rx) = mpsc::channel::<()>();
            std::thread::Builder::new().name("keep-awake".into()).spawn(move || {
                // SAFETY: plain flags; no pointers are passed.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                // Returns once the sender is dropped.
                let _ = rx.recv();
                // SAFETY: as above.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            })?;
            Ok(Self(Some(tx)))
        }
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            self.0.take();
        }
    }
}

#[cfg(test)]
mod login_tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn a_bundled_app_starts_through_open_in_the_background() {
        let plist = login_plist("io.duolo.desktop", Path::new("/Applications/Duo & Co.app/Contents/MacOS/Duolo"));
        assert!(plist.contains("<string>io.duolo.desktop.login</string>"));
        assert!(plist.contains("<string>/usr/bin/open</string>\n    <string>-g</string>\n    <string>-a</string>"));
        assert!(plist.contains("<string>/Applications/Duo &amp; Co.app</string>\n    <string>--args</string>\n    <string>--background</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
    }

    #[test]
    fn a_bare_binary_starts_directly() {
        let plist = login_plist("io.duolo.desktop", Path::new("/tmp/target/debug/duolo-app"));
        assert!(plist.contains("<string>/tmp/target/debug/duolo-app</string>\n    <string>--background</string>"));
        assert!(!plist.contains("/usr/bin/open"));
    }

    #[test]
    fn the_autostart_entry_quotes_the_path() {
        let entry = autostart_entry(Path::new("/opt/My $Apps/duolo"));
        assert!(entry.contains("Exec=\"/opt/My \\$Apps/duolo\" --background\n"), "{entry}");
    }
}

#[cfg(test)]
mod copy_tests {
    use super::copy_dir;

    #[test]
    fn copies_nested_files() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (root.path().join("old"), root.path().join("new"));
        std::fs::create_dir_all(from.join("WebsiteData/LocalStorage")).unwrap();
        std::fs::write(from.join("WebsiteData/LocalStorage/file.sqlite3"), "data").unwrap();
        std::fs::write(from.join("state.json"), "{}").unwrap();
        copy_dir(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("WebsiteData/LocalStorage/file.sqlite3")).unwrap(), "data");
        assert_eq!(std::fs::read_to_string(to.join("state.json")).unwrap(), "{}");
    }
}

#[cfg(test)]
mod document_tests {
    use super::{document_path, open_terminal, viewable_document};
    use std::fs;

    #[cfg(target_os = "macos")]
    #[test]
    fn checks_the_actual_requested_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("document.txt");
        assert!(super::path_readable(dir.path()));
        assert!(!super::path_readable(&file));
        fs::write(&file, "example").unwrap();
        assert!(super::path_readable(&file));
    }

    #[test]
    fn resolves_local_documents_and_keeps_other_files_out_of_viewers() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_str().unwrap();
        for (name, viewable) in [
            ("iOS preview.PNG", true),
            ("index.html", true),
            ("README.md", true),
            ("report.pdf", true),
            ("film 15s.mp4", true),
            ("Main.java", true),
            ("run.js", false),
            ("run.command", false),
            ("test.png.exe", false),
            ("file.desktop", false),
            ("link.lnk", false),
            ("unknown", false),
        ] {
            let file = dir.path().join(name);
            fs::write(&file, "").unwrap();
            let target = document_path(name, base, None).unwrap();
            assert_eq!(target, document_path(file.to_str().unwrap(), base, None).unwrap());
            assert_eq!(viewable_document(&target).unwrap(), viewable);
            assert!(open_terminal(&file).is_err());
        }
        assert!(!viewable_document(dir.path()).unwrap());
        assert!(document_path("gone.png", base, None).is_err());
        for invalid in ["//server/share.png", r"\\server\share.png", "ssh://host", "file:///x", "x.md\0"] {
            assert_eq!(document_path(invalid, base, None).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_and_executable_bits_cannot_disguise_programs_as_images() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("run.command");
        fs::write(&file, "").unwrap();
        symlink(&file, dir.path().join("fake.png")).unwrap();
        let target = document_path("fake.png", dir.path().to_str().unwrap(), None).unwrap();
        assert!(!viewable_document(&target).unwrap());
        let executable = dir.path().join("exec.png");
        fs::write(&executable, "").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!viewable_document(&executable).unwrap());
    }
}

#[cfg(test)]
mod url_tests {
    use super::open_url;

    /// Documents must go through the path checks instead of the web opener.
    #[test]
    fn only_web_links_are_opened() {
        for url in ["file:///etc/passwd", "javascript:alert(1)", "ssh://host", "/Applications/Calculator.app"] {
            assert_eq!(open_url(url).unwrap_err().kind(), std::io::ErrorKind::InvalidInput, "{url}");
        }
    }
}

#[cfg(all(test, unix))]
mod cli_tests {
    use std::ffi::OsStr;

    use super::{install_cli, invoked_as_cli};

    /// A link named `duolo` is the command line; the app binary (`Duolo`) is not.
    #[test]
    fn recognizes_the_duolo_link() {
        assert!(invoked_as_cli(OsStr::new("/opt/homebrew/bin/duolo")));
        assert!(invoked_as_cli(OsStr::new("duolo")));
        assert!(!invoked_as_cli(OsStr::new("/Applications/Duolo.app/Contents/MacOS/Duolo")));
        assert!(!invoked_as_cli(OsStr::new("/usr/bin/Duolo")));
        assert!(!invoked_as_cli(OsStr::new("/usr/bin/duolo-dev")));
    }

    /// 脚本带上 `__cli` 和原来的参数运行应用；路径里有空格、单引号也不出错。
    #[test]
    fn the_script_runs_the_app_as_cli() {
        let dir = tempfile::tempdir().unwrap();
        let app_dir = dir.path().join("It's an app");
        std::fs::create_dir(&app_dir).unwrap();
        let exe = app_dir.join("Duolo");
        std::fs::write(&exe, "#!/bin/sh\nprintf '%s|' \"$@\"\n").unwrap();
        let bin = dir.path().join("bin");
        for _ in 0..2 {
            install_cli(&bin, &exe).unwrap();
        }
        std::process::Command::new("chmod").arg("+x").arg(&exe).status().unwrap();
        let out = std::process::Command::new(bin.join("duolo")).args(["automation", "add", "a b"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "__cli|automation|add|a b|");
    }
}

/// On Windows both scripts are there, and Git Bash (where Claude Code and Codex run commands) runs the one named
/// `duolo`, path with a space and a quote included.
#[cfg(all(test, windows))]
mod windows_cli_tests {
    use super::install_cli;

    #[test]
    fn git_bash_finds_duolo() {
        let dir = tempfile::tempdir().unwrap();
        let app_dir = dir.path().join("It's an app");
        std::fs::create_dir(&app_dir).unwrap();
        // Stands in for Duolo.exe: Git Bash runs it the same way.
        let exe = app_dir.join("Duolo");
        std::fs::write(&exe, "#!/bin/sh\nprintf '%s|' \"$@\"\n").unwrap();
        let bin = dir.path().join("bin");
        install_cli(&bin, &exe).unwrap();
        assert!(bin.join("duolo.cmd").is_file());
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg("PATH=\"$(cygpath -u \"$1\"):$PATH\" duolo automation add 'a b'")
            .arg("sh")
            .arg(bin.display().to_string().replace('\\', "/"))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "__cli|automation|add|a b|", "{stderr}");
    }

    /// An installed build has the console program next to the app: it becomes `duolo.exe`, set to run the app.
    #[test]
    fn copies_the_console_program() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("Duolo.exe");
        std::fs::write(&exe, "app").unwrap();
        let bin = dir.path().join("bin");
        install_cli(&bin, &exe).unwrap();
        assert!(!bin.join("duolo.exe").exists());
        std::fs::write(dir.path().join(super::CONSOLE_PROGRAM), "console v1").unwrap();
        install_cli(&bin, &exe).unwrap();
        std::fs::write(dir.path().join(super::CONSOLE_PROGRAM), "console v2").unwrap();
        install_cli(&bin, &exe).unwrap();
        assert_eq!(std::fs::read_to_string(bin.join("duolo.exe")).unwrap(), "console v2");
        assert_eq!(std::fs::read_to_string(bin.join("duolo.target")).unwrap(), exe.display().to_string());
        assert!(!bin.join("duolo.new").exists());
    }
}

#[cfg(all(test, target_os = "macos"))]
mod reveal_tests {
    use std::path::Path;

    use super::{is_bundle, mac_reveal_args};

    /// 文件夹直接打开；文件、`.app` 这种程序包在访达里选中，不打开、不运行。
    #[test]
    fn reveals_files_and_bundles_instead_of_opening_them() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Evil.app");
        std::fs::create_dir(&app).unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "").unwrap();
        let args = |p: &Path| {
            let folder = p.is_dir() && !is_bundle(p);
            mac_reveal_args(p, folder).into_iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        assert_eq!(args(dir.path()), [dir.path().display().to_string()]);
        assert_eq!(args(&file), ["-R".to_string(), file.display().to_string()]);
        assert_eq!(args(&app), ["-R".to_string(), app.display().to_string()]);
        assert!(is_bundle(Path::new("/x/Tool.COMMAND")));
        assert!(!is_bundle(Path::new("/x/shop")));
    }
}

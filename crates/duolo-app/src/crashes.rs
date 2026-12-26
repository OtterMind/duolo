//! Crashes no panic hook sees (a bad memory access, an abort, a native library): the system writes a report of its
//! own, read here at the next start. Only the exception and where it was are kept (`duolo_core::errors::native`), not
//! registers, memory or paths. Linux writes none for an app to read; there and elsewhere a run that ended without
//! quitting is recorded as that.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use duolo_core::errors::Frame;

/// The time of the last look, so each crash is recorded once.
const SEEN: &str = "crashes-seen";
/// The system may still be writing the report when Duolo is opened again at once.
const SETTLE: Duration = Duration::from_secs(20);
const MAX_REPORT: u64 = 8 << 20;

#[derive(Debug, PartialEq, Eq)]
struct Crash {
    version: Option<String>,
    exception: String,
    frames: Vec<Frame>,
}

/// Records how the last run ended, on a thread. `unclean`: it didn't quit.
pub fn start(reports: PathBuf, unclean: bool) {
    let spawned = std::thread::Builder::new().name("crashes".into()).spawn(move || {
        if unclean {
            std::thread::sleep(SETTLE);
        }
        let crashes = since_last(&reports);
        if unclean && crashes.is_empty() {
            duolo_core::errors::unclean_exit();
        }
        for crash in crashes {
            duolo_core::errors::native(crash.version, &crash.exception, crash.frames);
        }
    });
    if let Err(err) = spawned {
        eprintln!("crashes: {err}");
    }
}

fn since_last(reports: &Path) -> Vec<Crash> {
    let now = SystemTime::now();
    let seen = reports.join(SEEN);
    let last = std::fs::read_to_string(&seen).ok().and_then(|text| text.trim().parse().ok()).map(Duration::from_secs);
    let _ = std::fs::create_dir_all(reports);
    let _ = std::fs::write(&seen, now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).to_string());
    // The first time: whatever is there happened before Duolo recorded crashes.
    last.map(|last| found(UNIX_EPOCH + last)).unwrap_or_default()
}

/// The system's reports of Duolo crashes written after `since`.
fn found(since: SystemTime) -> Vec<Crash> {
    let mut crashes = Vec::new();
    for (dir, name, read) in places() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let ours = entry.file_name().to_str().is_some_and(name);
            // `>=`: the time is kept in whole seconds.
            let new = entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| at >= since);
            if ours && new {
                crashes.extend(read(&entry.path()));
            }
        }
    }
    crashes
}

type Place = (PathBuf, fn(&str) -> bool, fn(&Path) -> Option<Crash>);

fn places() -> Vec<Place> {
    #[cfg(target_os = "macos")]
    return vec![(
        duolo_core::process::home_dir().join("Library/Logs/DiagnosticReports"),
        |name| ["Duolo-", "duolo-app-"].iter().any(|app| name.starts_with(app)) && name.ends_with(".ips"),
        |path| macos(&String::from_utf8_lossy(&bytes(path)?)),
    )];
    #[cfg(windows)]
    return std::env::var_os("LOCALAPPDATA")
        .into_iter()
        .flat_map(|local| {
            ["ReportArchive", "ReportQueue"].map(|dir| Path::new(&local).join("Microsoft/Windows/WER").join(dir))
        })
        .map(|dir| -> Place {
            (
                dir,
                |name| ["AppCrash_Duolo", "AppCrash_duolo-app"].iter().any(|app| name.starts_with(app)),
                |path| windows(&utf16(&bytes(&path.join("Report.wer"))?)),
            )
        })
        .collect();
    #[cfg(not(any(target_os = "macos", windows)))]
    Vec::new()
}

#[cfg(any(target_os = "macos", windows))]
fn bytes(path: &Path) -> Option<Vec<u8>> {
    (std::fs::metadata(path).ok()?.len() <= MAX_REPORT).then(|| std::fs::read(path).ok()).flatten()
}

/// An `.ips` file: a line of JSON about the report, then the report as JSON.
#[cfg(any(target_os = "macos", test))]
fn macos(text: &str) -> Option<Crash> {
    use serde_json::Value;

    let (about, report) = text.split_once('\n')?;
    let about: Value = serde_json::from_str(about).ok()?;
    let report: Value = serde_json::from_str(report).ok()?;
    let exception = &report["exception"];
    let exception = exception["signal"].as_str().or(exception["type"].as_str())?.to_string();
    let images = report["usedImages"].as_array()?;
    let thread = &report["threads"][usize::try_from(report["faultingThread"].as_u64()?).ok()?];
    let frames = thread["frames"].as_array()?.iter().enumerate().map(|(n, frame)| {
        let module = frame["imageIndex"].as_u64().and_then(|i| images.get(i as usize)?["name"].as_str());
        // But for the first, the address is the one to return to: one less is in the call.
        let offset = frame["imageOffset"].as_u64().map(|at| if n == 0 { at } else { at.saturating_sub(1) });
        // Duolo's own symbols are stripped: a name there is of whatever is exported nearby.
        let own = module.is_some_and(|name| name.to_lowercase().starts_with("duolo"));
        let name = frame["symbol"].as_str().filter(|_| !own).map(Into::into);
        Frame { module: module.map(Into::into), offset, name }
    });
    Some(Crash { version: version(about["app_version"].as_str()), exception, frames: frames.collect() })
}

/// A `Report.wer`: `key=value` lines. It names one address, the one that failed.
#[cfg(any(windows, test))]
fn windows(text: &str) -> Option<Crash> {
    let value = |key: &str| {
        text.lines().find_map(|line| line.trim_end().strip_prefix(key)?.strip_prefix('=')).filter(|v| !v.is_empty())
    };
    // Crashes the system stopped itself (a stack overrun) list the address before the code.
    let (code, offset) = match value("EventType")? {
        "APPCRASH" => ("Sig[6].Value", "Sig[7].Value"),
        "BEX" | "BEX64" => ("Sig[7].Value", "Sig[6].Value"),
        _ => return None,
    };
    let frame = Frame {
        module: value("Sig[3].Value").map(Into::into),
        offset: value(offset).and_then(|at| u64::from_str_radix(at, 16).ok()),
        name: None,
    };
    Some(Crash {
        version: version(value("Sig[1].Value")),
        exception: format!("0x{}", value(code)?),
        frames: vec![frame],
    })
}

/// The version that crashed, when it is told as Duolo's own: `1.2.3`, which Windows writes as `1.2.3.0`.
#[cfg(any(target_os = "macos", windows, test))]
fn version(text: Option<&str>) -> Option<String> {
    let text = text?.trim();
    let text = if text.split('.').count() == 4 { text.strip_suffix(".0")? } else { text };
    let known = text.starts_with(|c: char| c.is_ascii_digit()) && text.len() <= 40;
    // A build that isn't a release has the placeholder in its package.
    (known && text != "0.1.0").then(|| text.into())
}

#[cfg(any(windows, test))]
fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    String::from_utf16_lossy(&units).trim_start_matches('\u{feff}').into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_macos_report() {
        let text = concat!(
            r#"{"app_name":"Duolo","app_version":"0.3.1","bug_type":"309"}"#,
            "\n",
            r#"{"procPath":"/Users/USER/Duolo.app","exception":{"type":"EXC_BAD_ACCESS","signal":"SIGSEGV"},"#,
            r#""faultingThread":1,"threads":[{"frames":[]},{"frames":["#,
            r#"{"imageOffset":100,"symbol":"objc_msgSend","imageIndex":1},"#,
            r#"{"imageOffset":4097,"symbol":"main","imageIndex":0}]}],"#,
            r#""usedImages":[{"name":"Duolo","path":"/Users/USER/Duolo"},{"name":"libobjc.A.dylib"}]}"#
        );
        let frame = |module: &str, offset, name: Option<&str>| Frame {
            module: Some(module.into()),
            offset: Some(offset),
            name: name.map(Into::into),
        };
        let crash = Crash {
            version: Some("0.3.1".into()),
            exception: "SIGSEGV".into(),
            frames: vec![frame("libobjc.A.dylib", 100, Some("objc_msgSend")), frame("Duolo", 4096, None)],
        };
        assert_eq!(macos(text), Some(crash));
        assert_eq!(macos("not a report"), None);
    }

    #[test]
    fn reads_a_windows_report() {
        let text = "\u{feff}Version=1\r\nEventType=APPCRASH\r\nSig[0].Value=Duolo.exe\r\nSig[1].Name=Application Version\r\n\
                    Sig[1].Value=0.3.1.0\r\nSig[3].Value=ntdll.dll\r\nSig[6].Value=c0000005\r\nSig[7].Value=00000000000a1b2c\r\n";
        let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let crash = windows(&utf16(&bytes)).unwrap();
        assert_eq!((crash.version.as_deref(), crash.exception.as_str()), (Some("0.3.1"), "0xc0000005"));
        assert_eq!(crash.frames, [Frame { module: Some("ntdll.dll".into()), offset: Some(0xa1b2c), name: None }]);
        assert_eq!(windows("EventType=AppHangB1\r\n"), None);
    }

    #[test]
    fn nothing_from_before_the_first_look() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(since_last(dir.path()), []);
        assert!(dir.path().join(SEEN).exists());
    }
}

//! Commands whose output nobody reads to its end, as in `duolo ls | head -1`: they finish what they do and end as
//! usual, without a panic.

use std::path::Path;
use std::process::{Command, Stdio};

fn duolo(home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_duolo"));
    cmd.args(args).env("DUOLO_HOME", home).stdin(Stdio::null());
    cmd
}

/// The writing end of a pipe whose reader is gone.
fn closed() -> Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer.into()
}

fn assert_no_panic(home: &Path) {
    let errors = std::fs::read_to_string(home.join("logs/errors.log")).unwrap_or_default();
    assert_eq!(errors, "");
}

#[test]
fn a_reader_that_stops_early_is_no_error() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    for args in [&["ls"][..], &["automation", "ls"], &["status"]] {
        let out = duolo(&home, args).stdout(closed()).output().unwrap();
        assert!(out.status.success(), "{args:?}: {} {}", out.status, String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{args:?}");
    }
    assert_no_panic(&home);
}

#[test]
fn a_command_still_does_its_work() {
    let dir = tempfile::tempdir().unwrap();
    let (home, shop) = (dir.path().join("home"), dir.path().join("shop"));
    std::fs::create_dir_all(&shop).unwrap();
    assert!(duolo(&home, &["add"]).arg(&shop).stdout(closed()).status().unwrap().success());
    let listed = duolo(&home, &["ls"]).output().unwrap();
    assert!(String::from_utf8_lossy(&listed.stdout).contains("shop"), "{listed:?}");
    assert_no_panic(&home);
}

#[test]
fn an_error_nobody_reads_is_still_an_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let status = duolo(&home, &["log", "999"]).stdout(closed()).stderr(closed()).status().unwrap();
    assert_eq!(status.code(), Some(1));
    assert_no_panic(&home);
}

/// Unlike a reader that had enough, a full disk loses output somebody wanted.
#[cfg(target_os = "linux")]
#[test]
fn output_that_cannot_be_written_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let full = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
    let out = duolo(&home, &["ls"]).stdout(full).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("duolo: "), "{out:?}");
    assert_no_panic(&home);
}

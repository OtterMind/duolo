//! In a program of its own: what records errors is set once a process.
#![cfg(unix)]

use std::io::Read;
use std::time::{Duration, Instant};

use duolo_core::errors::{self, Program};
use duolo_core::reports::Reports;
use duolo_core::Paths;

/// The log is a pipe nobody reads yet: whoever writes to it waits, as on a disk that hangs.
#[test]
fn a_slow_disk_holds_up_neither_failures_nor_forgetting_them() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::at(temp.path());
    std::fs::create_dir_all(paths.logs()).unwrap();
    let log = paths.logs().join(errors::FILE);
    assert!(std::process::Command::new("mkfifo").arg(&log).status().unwrap().success());
    errors::install(&paths, Program::App);
    errors::write_behind();
    let begun = Instant::now();
    for name in ["update.install", "messages.save"] {
        errors::failure(name, "internal", Some("io.StorageFull"));
    }
    // Reports are turned on again while those from before still wait for the disk.
    let reports = Reports::new(&paths);
    errors::forget(&reports);
    assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
    errors::failure("tools.listen", "internal", None);

    std::thread::spawn(move || loop {
        let _ = std::fs::File::open(&log).unwrap().read_to_string(&mut String::new());
    });
    errors::settle();
    let due = serde_json::to_string(&reports.due()).unwrap();
    assert!(due.contains("tools.listen"), "{due}");
    assert!(!due.contains("update.install") && !due.contains("messages.save"), "{due}");
}

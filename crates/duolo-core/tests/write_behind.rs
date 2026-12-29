//! In a program of its own: what records errors is set once a process.

use duolo_core::errors::{self, Program};
use duolo_core::Paths;

#[test]
fn a_failure_left_for_the_thread_is_saved_once_settled() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::at(temp.path());
    errors::install(&paths, Program::App);
    errors::write_behind();
    for name in ["update.install", "messages.save"] {
        errors::failure(name, "internal", Some("io.StorageFull"));
    }
    errors::settle();
    let pending = std::fs::read_dir(temp.path().join("reports/pending")).unwrap().count();
    assert_eq!(pending, 2);
    let log = std::fs::read_to_string(paths.logs().join(errors::FILE)).unwrap();
    assert_eq!(log.lines().count(), 2, "{log}");
}

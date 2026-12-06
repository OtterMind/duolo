//! The performance baseline's measurements against the stored ones (`scripts/perf-baseline.sh`): a measurement that
//! got more than a quarter slower fails, beyond a small absolute slack for measurements of a few microseconds.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// How much slower than the baseline a measurement may be.
const TOLERANCE: f64 = 1.25;
/// What is always allowed on top, in the measurement's own unit (microseconds, bytes).
const SLACK: f64 = 50.0;

fn baseline_path() -> Option<PathBuf> {
    std::env::var_os("DUOLO_PERF_BASELINE").map(PathBuf::from)
}

/// Prints `measured` against the baseline, fails on a regression, and with `DUOLO_PERF_UPDATE` set stores it as the
/// new baseline (merged with what other measurements stored).
pub fn report(title: &str, measured: &[(&str, f64)]) {
    let path = baseline_path();
    let mut stored: BTreeMap<String, f64> = path
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    println!("== {title}");
    let mut slower = Vec::new();
    for (name, value) in measured {
        match stored.get(*name) {
            Some(&base) => {
                let ratio = value / base.max(f64::EPSILON);
                println!("{name:<28} {value:>12.1}   baseline {base:>12.1}   {:>+6.1}%", (ratio - 1.0) * 100.0);
                if *value > base * TOLERANCE + SLACK {
                    slower.push(format!("{name}: {value:.1} against {base:.1}"));
                }
            }
            None => println!("{name:<28} {value:>12.1}   (no baseline)"),
        }
    }
    if std::env::var_os("DUOLO_PERF_UPDATE").is_some() {
        if let Some(path) = &path {
            for (name, value) in measured {
                stored.insert(name.to_string(), (*value * 10.0).round() / 10.0);
            }
            let _ = std::fs::create_dir_all(path.parent().unwrap_or(path));
            std::fs::write(path, serde_json::to_string_pretty(&stored).unwrap() + "\n").unwrap();
            println!("stored as the baseline in {}", path.display());
        }
    }
    assert!(slower.is_empty(), "slower than the baseline: {}", slower.join("; "));
}

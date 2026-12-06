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

/// Typing in a host's terminal as the UI does it, for the latency scenarios (docs/design/wsl-host-tests.md): each key
/// is written over the connection, and the time is taken until its echo comes back in the host's `terminal`
/// notifications. Other terminals' output is read and dropped meanwhile, as the UI would draw it.
pub mod typing {
    use std::sync::mpsc::Receiver;
    use std::time::{Duration, Instant};

    use base64::Engine as _;
    use serde_json::json;

    use crate::hosts::{Event, Hosts};

    /// How long one key may take before the measurement gives up.
    const KEY_TIMEOUT: Duration = Duration::from_secs(20);
    /// Keys typed before the line is cleared, so it never wraps.
    const LINE: usize = 20;

    /// A terminal of a task on a host.
    pub struct Terminal<'a> {
        pub hosts: &'a Hosts,
        pub host: &'a str,
        pub events: &'a Receiver<Event>,
        pub task: u64,
        pub agent: u64,
    }

    impl std::fmt::Debug for Terminal<'_> {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Terminal")
                .field("host", &self.host)
                .field("task", &self.task)
                .field("agent", &self.agent)
                .finish()
        }
    }

    /// Round trips, and how many bytes other terminals printed meanwhile.
    #[derive(Debug)]
    pub struct Echoes {
        pub times: Vec<Duration>,
        pub other_bytes: usize,
    }

    impl Echoes {
        /// The `p`th percentile (0–100).
        pub fn percentile(&self, p: usize) -> Duration {
            let mut sorted = self.times.clone();
            sorted.sort();
            sorted.get((sorted.len().saturating_sub(1)) * p / 100).copied().unwrap_or_default()
        }

        pub fn summary(&self) -> String {
            let max = self.times.iter().max().copied().unwrap_or_default();
            format!(
                "{} keys: p50 {:.1}ms, p95 {:.1}ms, max {:.1}ms",
                self.times.len(),
                self.percentile(50).as_secs_f64() * 1000.0,
                self.percentile(95).as_secs_f64() * 1000.0,
                max.as_secs_f64() * 1000.0
            )
        }
    }

    impl Terminal<'_> {
        pub fn write(&self, data: &str) -> Result<(), String> {
            let params = json!({ "task": self.task, "agent": self.agent, "data": data });
            self.hosts.call(self.host, "write", params).map(drop).map_err(|e| e.to_string())
        }

        /// Reads notifications until this terminal printed nothing for `quiet`, within `timeout`; returns what it
        /// printed and how many bytes the others did.
        pub fn settle(&self, quiet: Duration, timeout: Duration) -> (Vec<u8>, usize) {
            let deadline = Instant::now() + timeout;
            let (mut mine, mut others) = (Vec::new(), 0);
            let mut last = Instant::now();
            while Instant::now() < deadline && last.elapsed() < quiet {
                if let Some((own, bytes)) = self.next(Duration::from_millis(20)) {
                    if own {
                        mine.extend(bytes);
                        last = Instant::now();
                    } else {
                        others += bytes.len();
                    }
                }
            }
            (mine, others)
        }

        /// The next terminal output: whether it is this terminal's, and its bytes.
        fn next(&self, wait: Duration) -> Option<(bool, Vec<u8>)> {
            let Ok(Event::Notify { method, params, .. }) = self.events.recv_timeout(wait) else { return None };
            if method != "terminal" {
                return None;
            }
            let data = params["data"].as_str().unwrap_or_default();
            let bytes = base64::engine::general_purpose::STANDARD.decode(data).unwrap_or_default();
            Some((params["task"] == self.task && params["agent"] == self.agent, bytes))
        }

        /// Types `keys` letters at the shell's prompt, one at a time, each once the last one's echo came back.
        pub fn echoes(&self, keys: usize) -> Result<Echoes, String> {
            let mut echoes = Echoes { times: Vec::with_capacity(keys), other_bytes: 0 };
            for i in 0..keys {
                if i > 0 && i % LINE == 0 {
                    // Ctrl-U clears the line; what the shell redraws isn't timed.
                    self.write("\u{15}")?;
                    echoes.other_bytes += self.settle(Duration::from_millis(150), Duration::from_secs(5)).1;
                }
                let key = b"abcdefghijklmnopqrstuvwxyz"[i % 26];
                let started = Instant::now();
                self.write(&(key as char).to_string())?;
                loop {
                    let left = KEY_TIMEOUT.saturating_sub(started.elapsed());
                    if left.is_zero() {
                        return Err(format!("key {i} didn't come back within {KEY_TIMEOUT:?}"));
                    }
                    match self.next(left.min(Duration::from_millis(100))) {
                        Some((true, bytes)) if bytes.contains(&key) => break,
                        Some((false, bytes)) => echoes.other_bytes += bytes.len(),
                        _ => {}
                    }
                }
                echoes.times.push(started.elapsed());
            }
            self.write("\u{15}")?;
            Ok(echoes)
        }
    }
}

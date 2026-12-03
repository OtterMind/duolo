//! Only the monitor widget samples system-wide counters. No process list is collected.

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use sysinfo::System;

#[derive(Clone, Copy, Default, Serialize)]
pub struct Sample {
    cpu: f32,
    used: u64,
    total: u64,
}

struct Sampler {
    system: System,
    previous: Option<(Instant, Sample)>,
}

pub fn sample() -> Sample {
    static SAMPLER: LazyLock<Mutex<Sampler>> =
        LazyLock::new(|| Mutex::new(Sampler { system: System::new(), previous: None }));
    let mut state = SAMPLER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, value)) = state.previous {
        if at.elapsed() < Duration::from_secs(1) {
            return value;
        }
    }
    state.system.refresh_cpu_usage();
    state.system.refresh_memory();
    let value = Sample {
        cpu: state.system.global_cpu_usage(),
        used: state.system.used_memory(),
        total: state.system.total_memory(),
    };
    state.previous = Some((Instant::now(), value));
    value
}

//! Usage providers run their own registered command with no attached account or task.
use super::{Host, Slot};
use duolo_plugin_api::{manifest::UsageSourceSpec, protocol::CommandRunParams, Capability};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(60);
const KEEP: Duration = Duration::from_secs(10 * 60);
const MAX_IN_FLIGHT: usize = 4;

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProviderWindow {
    pub minutes: u32,
    pub percent: f64,
    #[serde(default)]
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderUsage {
    pub plugin: String,
    pub id: String,
    pub title: String,
    pub windows: Vec<ProviderWindow>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    windows: Vec<ProviderWindow>,
}

pub(super) struct Reading {
    attempted: Instant,
    in_flight: bool,
    last: Option<(Instant, Vec<ProviderWindow>)>,
}

struct Request {
    plugin: String,
    source: String,
    command: String,
    slot: Arc<Mutex<()>>,
}

impl Host {
    pub fn reported_usage(&self) -> Vec<ProviderUsage> {
        let now = Instant::now();
        let mut state = self.state();
        let sources: Vec<_> = state
            .registry
            .active()
            .filter(|p| state.registry.granted(p).contains(&Capability::UsageProvide))
            .flat_map(|p| {
                p.manifest.iter().flat_map(move |m| {
                    m.contributes.usage_sources.iter().filter_map(move |s| match s {
                        UsageSourceSpec::Reported(s) => Some((p.id(), s.clone(), p.text(&s.title))),
                        _ => None,
                    })
                })
            })
            .collect();
        let mut busy = state.slots.values().flat_map(|s| s.usage.values()).filter(|r| r.in_flight).count();
        let mut jobs = Vec::new();
        let mut current = Vec::new();
        for (plugin, source, title) in sources {
            let Some(slot) = state.slots.get_mut(&plugin) else { continue };
            let needs = slot.usage.get(&source.id).is_none_or(|r| !r.in_flight && r.attempted.elapsed() >= REFRESH);
            if needs && busy < MAX_IN_FLIGHT {
                let reading = slot.usage.entry(source.id.clone()).or_insert(Reading {
                    attempted: now,
                    in_flight: false,
                    last: None,
                });
                reading.attempted = now;
                reading.in_flight = true;
                jobs.push(Request {
                    plugin: plugin.clone(),
                    source: source.id.clone(),
                    command: source.command.clone(),
                    slot: slot.start_lock.clone(),
                });
                busy += 1;
            }
            if let Some((at, windows)) = slot.usage.get(&source.id).and_then(|r| r.last.as_ref()) {
                if at.elapsed() < KEEP {
                    let mut windows = windows.clone();
                    for w in &mut windows {
                        if w.resets_at.is_some_and(|at| at <= duolo_core::text::now_secs()) {
                            w.percent = 0.0;
                            w.resets_at = None;
                        }
                    }
                    current.push(ProviderUsage { plugin, id: source.id, title, windows });
                }
            }
        }
        drop(state);
        for request in jobs {
            let host = self.clone();
            std::thread::spawn(move || host.refresh_usage(request));
        }
        current
    }

    fn refresh_usage(&self, request: Request) {
        let params = CommandRunParams { command: request.command, task: None, agent: None, args: vec![] };
        let windows = self.run_command(&request.plugin, params).ok().and_then(valid_windows);
        let mut state = self.state();
        let Some(Slot { usage, .. }) =
            state.slots.get_mut(&request.plugin).filter(|s| Arc::ptr_eq(&s.start_lock, &request.slot))
        else {
            return;
        };
        let Some(reading) = usage.get_mut(&request.source) else { return };
        reading.in_flight = false;
        if let Some(windows) = windows {
            reading.last = Some((Instant::now(), windows));
        }
        drop(state);
        self.inner.desk.usage_changed();
    }
}

fn valid_windows(value: serde_json::Value) -> Option<Vec<ProviderWindow>> {
    let mut report: Report = serde_json::from_value(value).ok()?;
    if report.windows.len() > 32 || report.windows.iter().any(|w| w.minutes == 0 || !(0.0..=100.0).contains(&w.percent))
    {
        return None;
    }
    report.windows.sort_by_key(|w| w.minutes);
    (!report.windows.windows(2).any(|pair| pair[0].minutes == pair[1].minutes)).then_some(report.windows)
}

#[cfg(test)]
mod tests {
    use super::valid_windows;
    use serde_json::json;
    #[test]
    fn rejects_unbounded_or_identifying_data() {
        let w = json!({"minutes":60,"percent":25,"resetsAt":null});
        assert_eq!(valid_windows(json!({"windows":[w.clone()]})).unwrap()[0].percent, 25.0);
        assert!(valid_windows(json!({"windows":[w.clone(),w]})).is_none());
        assert!(valid_windows(json!({"windows":[{"minutes":60,"percent":101}]})).is_none());
        assert!(valid_windows(json!({"windows":[],"email":"private@example.com"})).is_none());
        assert!(valid_windows(json!({"windows":[{"minutes":60,"percent":20,"account":"private"}]})).is_none());
    }
}

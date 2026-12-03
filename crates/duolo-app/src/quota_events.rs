//! Observe normalized usage windows for plugins. Credential material stays with the native provider.
use std::collections::{HashMap, HashSet};
use std::thread;
use std::time::Duration;

use duolo_engine::usage::UsageLevel;
use duolo_engine::UsageWindow;
use duolo_plugin_api::protocol::{QuotaEvent, QuotaKind};
use tauri::{AppHandle, Manager};

use crate::AppState;

type AccountKey = (String, String);
type Windows = HashMap<(u32, Option<String>), UsageWindow>;

#[derive(Default)]
struct Observer {
    next: u64,
    handles: HashMap<AccountKey, u64>,
    windows: HashMap<u64, Windows>,
}

impl Observer {
    fn handle(&mut self, key: &AccountKey) -> u64 {
        *self.handles.entry(key.clone()).or_insert_with(|| {
            self.next += 1;
            self.next
        })
    }

    fn limit(&mut self, key: &AccountKey, now: u64) -> QuotaEvent {
        QuotaEvent {
            kind: QuotaKind::QuotaLimit,
            at: now,
            agent: key.0.clone(),
            account: self.handle(key),
            minutes: None,
            percent: None,
            resets_at: None,
        }
    }

    fn observe(&mut self, key: &AccountKey, windows: &[UsageWindow], now: u64) -> Vec<QuotaEvent> {
        let mut events = Vec::new();
        let account = self.handle(key);
        let previous = self.windows.entry(account).or_default();
        let mut next = Windows::new();
        for window in windows.iter().filter(|w| w.percent.is_finite()) {
            let id = (window.minutes, window.model.clone());
            let old = previous.get(&id);
            let reset = old.is_some_and(|w| {
                w.resets_at.is_some_and(|at| {
                    w.resets_at != window.resets_at
                        && (at <= now || (window.resets_at > w.resets_at && window.percent < w.percent))
                })
            });
            let mut emit = |kind| {
                events.push(QuotaEvent {
                    kind,
                    at: now,
                    agent: key.0.clone(),
                    account,
                    minutes: Some(window.minutes),
                    percent: Some(window.percent),
                    resets_at: window.resets_at,
                })
            };
            if reset {
                emit(QuotaKind::QuotaReset);
            }
            if old != Some(window) {
                emit(QuotaKind::QuotaChanged);
                let prior = old.filter(|_| !reset).map_or(0.0, |w| w.percent);
                if UsageLevel::of(window.percent) != UsageLevel::Normal && UsageLevel::of(prior) == UsageLevel::Normal {
                    emit(QuotaKind::QuotaWarning);
                }
                if window.percent >= 100.0 && prior < 100.0 {
                    emit(QuotaKind::QuotaLimit);
                }
            }
            next.insert(id, window.clone());
        }
        // Some providers omit an idle window entirely after its reset.
        for (id, old) in previous.drain() {
            if next.contains_key(&id) {
                continue;
            }
            match old.resets_at {
                Some(deadline) if deadline <= now => events.push(QuotaEvent {
                    kind: QuotaKind::QuotaReset,
                    at: now,
                    agent: key.0.clone(),
                    account,
                    minutes: Some(old.minutes),
                    percent: Some(0.0),
                    resets_at: None,
                }),
                Some(_) => {
                    next.insert(id, old);
                }
                None => {}
            }
        }
        *previous = next;
        events
    }

    fn retain(&mut self, present: &HashSet<AccountKey>) {
        self.handles.retain(|key, handle| {
            if present.contains(key) {
                true
            } else {
                self.windows.remove(handle);
                false
            }
        });
    }
}

pub fn start(app: AppHandle) {
    thread::spawn(move || {
        let mut observer = Observer::default();
        loop {
            let state = app.state::<AppState>();
            let Some(host) = state.plugins.get() else { return };
            let limits = state.engine().take_quota_limits();
            if host.observes_quota() {
                let targets = {
                    let engine = state.engine();
                    engine
                        .agents()
                        .iter()
                        .filter(|p| p.usage_source().is_some())
                        .flat_map(|p| engine.usage_targets(&p.kind()))
                        .collect::<Vec<_>>()
                };
                let snapshots = state.usage.all(&targets, false);
                let now = duolo_core::text::now_secs();
                let mut present = HashSet::new();
                let mut events = Vec::new();
                for key in limits {
                    events.push(observer.limit(&key, now));
                    present.insert(key);
                }
                for usage in snapshots {
                    // A source can be switched off while its network request is in flight.
                    if state.engine().account_usage_target(&usage.agent, usage.account.clone()).is_none() {
                        continue;
                    }
                    let key = (usage.agent.0, usage.account.id());
                    if usage.checked_at.is_some() {
                        events.extend(observer.observe(&key, &usage.windows, now));
                    }
                    present.insert(key);
                }
                for source in host.reported_usage() {
                    let key = (source.plugin, source.id);
                    let windows: Vec<_> = source
                        .windows
                        .into_iter()
                        .map(|w| UsageWindow {
                            minutes: w.minutes,
                            percent: w.percent,
                            resets_at: w.resets_at,
                            model: None,
                        })
                        .collect();
                    events.extend(observer.observe(&key, &windows, now));
                    present.insert(key);
                }
                observer.retain(&present);
                host.deliver_quota(&events);
            } else {
                observer.retain(&HashSet::new());
            }
            thread::sleep(Duration::from_secs(15));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warnings_limits_and_resets_are_edges_and_events_hide_account_identity() {
        let mut observer = Observer::default();
        let key = ("agent".into(), "/accounts/private@example.com".into());
        let run = |state: &mut Observer, percent, resets_at, now| {
            state.observe(&key, &[UsageWindow { minutes: 300, percent, resets_at, model: None }], now)
        };
        let first = run(&mut observer, 20.0, Some(20), 1);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].kind, QuotaKind::QuotaChanged);
        let id = first[0].account;
        let warning = run(&mut observer, 80.0, Some(20), 2);
        assert_eq!(warning[1].kind, QuotaKind::QuotaWarning);
        assert!(run(&mut observer, 80.0, Some(20), 3).is_empty());
        assert_eq!(run(&mut observer, 100.0, Some(20), 4)[1].kind, QuotaKind::QuotaLimit);
        let reset = run(&mut observer, 5.0, Some(40), 21);
        assert_eq!(reset[0].kind, QuotaKind::QuotaReset);
        assert_eq!(reset[0].account, id);
        let raw = serde_json::to_string(&reset).unwrap();
        assert!(!raw.contains("private"));
        assert!(!raw.contains("/accounts"));
        assert!(observer.observe(&key, &[], 35).is_empty());
        assert_eq!(observer.observe(&key, &[], 41)[0].kind, QuotaKind::QuotaReset);
        assert!(observer.observe(&key, &[], 42).is_empty());
    }
}

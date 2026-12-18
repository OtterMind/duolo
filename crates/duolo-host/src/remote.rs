//! What the desktop keeps of each connected remote host for its own loops (reminders, phones, plugins): the tasks'
//! states it last reported, its share of the phones' overview (fetched again once the host's snapshot changed), and
//! task events not yet passed on. A host that goes away is forgotten, so its tasks stop counting.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use duolo_core::TaskEvent;
use serde_json::Value;

use crate::hosts::{HostEntry, Hosts};
use crate::live::StatesReport;
use crate::phone::RemotePart;

/// How long the desktop's own loops wait for a host: one that hangs mustn't hold them up.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default, Clone)]
pub struct Remote(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    hosts: BTreeMap<String, HostCache>,
    events: Vec<TaskEvent>,
    /// Raised when a host reports something, for the snapshot loop (see [`Remote::raise_on_change`]).
    changes: Option<Arc<duolo_core::wake::Signal>>,
}

#[derive(Default)]
struct HostCache {
    states: StatesReport,
    /// Its share of the phones' overview, and whether its snapshot changed since.
    phone: Option<RemotePart>,
    stale: bool,
    fetching: bool,
    /// Persistent servers keep running after the desktop quits, so their live agents are not interrupted by closing the
    /// desktop window.
    persistent: bool,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote").field("hosts", &self.lock().hosts.len()).finish()
    }
}

impl Remote {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Raise `changes` whenever a host reports new states, events or a changed snapshot.
    pub fn raise_on_change(&self, changes: Arc<duolo_core::wake::Signal>) {
        self.lock().changes = Some(changes);
    }

    fn raise(inner: &Inner) {
        if let Some(changes) = &inner.changes {
            changes.raise();
        }
    }

    /// Each host's tasks' states, for reminders.
    pub fn states(&self) -> Vec<(String, StatesReport)> {
        self.lock().hosts.iter().map(|(host, c)| (host.clone(), c.states.clone())).collect()
    }

    /// The agents' sessions and reviews currently live across all connected hosts.
    pub fn live_agents(&self) -> usize {
        self.lock().hosts.values().map(|c| c.states.live).sum()
    }

    /// The agents' sessions and reviews on ephemeral hosts (such as WSL) that quitting the desktop would stop.
    /// Persistent remote servers keep running independently in the background and are excluded.
    pub fn stopping_live_agents(&self) -> usize {
        self.lock().hosts.values().filter(|c| !c.persistent).map(|c| c.states.live).sum()
    }

    /// Records whether `host` is a persistent server whose lifecycle is independent of the desktop process.
    pub fn set_persistent(&self, host: &str, persistent: bool) {
        self.lock().hosts.entry(host.to_string()).or_default().persistent = persistent;
    }

    /// The hosts' task events since the last call, in the desktop's numbering.
    pub fn take_events(&self) -> Vec<TaskEvent> {
        std::mem::take(&mut self.lock().events)
    }

    /// The host's snapshot changed (or it connected): its share of the phones' overview is asked again.
    pub fn changed(&self, host: &str) {
        let mut inner = self.lock();
        inner.hosts.entry(host.to_string()).or_default().stale = true;
        Self::raise(&inner);
    }

    /// The host went away: its tasks stop counting.
    pub fn forget(&self, host: &str) {
        let mut inner = self.lock();
        inner.hosts.remove(host);
        Self::raise(&inner);
    }

    /// The host's `task-states`.
    pub fn set_states(&self, host: &str, states: StatesReport) {
        let mut inner = self.lock();
        inner.hosts.entry(host.to_string()).or_default().states = states;
        Self::raise(&inner);
    }

    /// The host's `task-events`, in its own numbering.
    pub fn add_events(&self, host: &str, events: Vec<TaskEvent>) {
        let events = events.into_iter().map(|e| crate::phone::remote_event(host, e));
        let mut inner = self.lock();
        inner.events.extend(events);
        Self::raise(&inner);
    }

    /// The connected hosts' projects, tasks and agents for phones. A host whose snapshot changed is asked again in the
    /// background, and what was there meanwhile is used, so a host that hangs never holds up the snapshot loop.
    /// With `wait`, a host nothing is known of yet is asked here (at most [`ASK_TIMEOUT`]): a phone's sync waits
    /// for its answer anyway.
    pub fn phone_parts(&self, hosts: &Arc<Hosts>, wait: bool) -> RemotePart {
        let mut all = RemotePart::default();
        for entry in hosts.connected() {
            let (cached, refresh) = {
                let mut inner = self.lock();
                let cache = inner.hosts.entry(entry.id.clone()).or_default();
                let refresh = (cache.stale || cache.phone.is_none()) && !cache.fetching;
                if refresh {
                    cache.fetching = true;
                    cache.stale = false;
                }
                (cache.phone.clone(), refresh)
            };
            let part = match (cached, refresh) {
                (None, true) if wait => self.fetch_phone_part(hosts, &entry),
                (cached, true) => {
                    let (remote, hosts, entry) = (self.clone(), hosts.clone(), entry.clone());
                    std::thread::spawn(move || {
                        remote.fetch_phone_part(&hosts, &entry);
                    });
                    cached
                }
                (cached, false) => cached,
            };
            if let Some(part) = part {
                all.merge(part);
            }
        }
        all
    }

    /// Asks a host for its share of the phones' overview and keeps it; `None` when it didn't answer in time.
    fn fetch_phone_part(&self, hosts: &Hosts, entry: &HostEntry) -> Option<RemotePart> {
        let answer = hosts.call_within(&entry.id, "phone_overview", Value::Null, ASK_TIMEOUT);
        let part = answer
            .ok()
            .and_then(|v| serde_json::from_value::<duolo_core::wire::Overview>(v).ok())
            .map(|overview| crate::phone::remote_part(&entry.id, &entry.name, overview));
        let mut inner = self.lock();
        let cache = inner.hosts.entry(entry.id.clone()).or_default();
        cache.fetching = false;
        match &part {
            Some(part) => {
                cache.phone = Some(part.clone());
                Self::raise(&inner);
            }
            // Asked again at the next round, whenever that comes: a host that keeps failing mustn't keep the loop busy.
            None => cache.stale = true,
        }
        part
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_persistent_hosts_from_stopping_live_agents() {
        let remote = Remote::default();
        remote.set_persistent("wsl:Ubuntu", false);
        remote.set_states("wsl:Ubuntu", StatesReport { live: 2, ..Default::default() });
        remote.set_persistent("server:prod", true);
        remote.set_states("server:prod", StatesReport { live: 5, ..Default::default() });

        assert_eq!(remote.live_agents(), 7);
        assert_eq!(remote.stopping_live_agents(), 2);

        remote.forget("wsl:Ubuntu");
        assert_eq!(remote.live_agents(), 5);
        assert_eq!(remote.stopping_live_agents(), 0);
    }
}

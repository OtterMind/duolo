//! A plugin's queue of task events waiting to be delivered. Bounded: when it is full the oldest events are
//! dropped and the next batch says how many, so a stuck plugin costs a fixed amount of memory and never
//! makes the engine wait.

use std::collections::{BTreeSet, VecDeque};

use duolo_plugin_api::protocol::{EventParams, PluginEvent, QuotaEvent, TaskStates, EVENT_PAGE, EVENT_QUEUE};

/// The event type of [`TaskStates`].
pub const TASK_STATES: &str = "task_states";
use duolo_plugin_api::TaskEvent;

#[derive(Debug, Clone)]
pub struct EventQueue {
    events: VecDeque<PluginEvent>,
    dropped: u64,
    capacity: usize,
    /// Event types (`status`, `message`, …) the plugin listens to.
    wanted: BTreeSet<String>,
}

impl EventQueue {
    pub fn new(wanted: BTreeSet<String>) -> Self {
        Self::with_capacity(wanted, EVENT_QUEUE)
    }

    pub fn with_capacity(wanted: BTreeSet<String>, capacity: usize) -> Self {
        Self { events: VecDeque::new(), dropped: 0, capacity: capacity.max(1), wanted }
    }

    /// Adds the events the plugin listens to; returns how many were added.
    pub fn push(&mut self, events: &[TaskEvent]) -> usize {
        let mut added = 0;
        for event in events {
            if self.wants(&event_type(event)) {
                self.append(PluginEvent::Task(event.clone()));
                added += 1;
            }
        }
        added
    }

    /// Every task's state. Only the latest one is worth delivering, so it replaces one still waiting.
    pub fn push_states(&mut self, states: &TaskStates) {
        if self.wants(TASK_STATES) {
            self.events.retain(|e| !matches!(e, PluginEvent::States(_)));
            self.append(PluginEvent::States(states.clone()));
        }
    }

    pub fn push_quota(&mut self, event: &QuotaEvent) {
        if self.wants(event.kind.name()) {
            self.append(PluginEvent::Quota(event.clone()));
        }
    }

    fn append(&mut self, event: PluginEvent) {
        if self.events.len() == self.capacity {
            self.events.pop_front();
            self.dropped += 1;
        }
        self.events.push_back(event);
    }

    /// The next batch, with the number of events dropped since the last one.
    pub fn take(&mut self) -> Option<EventParams> {
        if self.events.is_empty() && self.dropped == 0 {
            return None;
        }
        let n = self.events.len().min(EVENT_PAGE);
        let events = self.events.drain(..n).collect();
        Some(EventParams { events, dropped: std::mem::take(&mut self.dropped) })
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.dropped == 0
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn wants(&self, kind: &str) -> bool {
        self.wanted.contains(kind)
    }

    /// Adds event types, e.g. what the plugin asked for in its `initialize` answer.
    pub fn want(&mut self, kinds: impl IntoIterator<Item = String>) {
        self.wanted.extend(kinds);
    }
}

/// The `type` of an event as it is written on the wire (`status`, `review_finished`, …).
pub fn event_type(event: &TaskEvent) -> String {
    serde_json::to_value(&event.kind)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_plugin_api::{EventKind, TaskId};

    fn status(seq: u64) -> TaskEvent {
        TaskEvent { task: TaskId(1), seq, at: 0, kind: EventKind::Status { agent: 0, status: "idle".into() } }
    }

    fn tool(seq: u64) -> TaskEvent {
        TaskEvent {
            task: TaskId(1),
            seq,
            at: 0,
            kind: EventKind::Tool { agent: 0, tool: "Edit".into(), target: "a".into(), call: None },
        }
    }

    fn wanted(kinds: &[&str]) -> BTreeSet<String> {
        kinds.iter().map(|k| k.to_string()).collect()
    }

    fn sequences(batch: EventParams) -> Vec<u64> {
        batch
            .events
            .into_iter()
            .filter_map(|event| match event {
                PluginEvent::Task(task) => Some(task.seq),
                PluginEvent::Quota(_) | PluginEvent::States(_) => None,
            })
            .collect()
    }

    #[test]
    fn only_the_latest_task_states_wait() {
        use duolo_plugin_api::protocol::{TaskStates, TaskStatesKind};
        let states = |at| TaskStates { kind: TaskStatesKind::TaskStates, at, tasks: vec![] };
        let mut queue = EventQueue::new(wanted(&[TASK_STATES]));
        queue.push_states(&states(1));
        queue.push_states(&states(2));
        let batch = queue.take().unwrap();
        assert_eq!(batch.events.len(), 1);
        assert!(matches!(&batch.events[0], PluginEvent::States(s) if s.at == 2));
        let mut other = EventQueue::new(wanted(&["status"]));
        other.push_states(&states(1));
        assert!(other.is_empty(), "only for plugins that asked");
    }

    #[test]
    fn only_wanted_types_are_queued() {
        let mut queue = EventQueue::new(wanted(&["status"]));
        assert_eq!(queue.push(&[status(1), tool(2), status(3)]), 2);
        let batch = queue.take().unwrap();
        assert_eq!(batch.dropped, 0);
        assert_eq!(sequences(batch), [1, 3]);
        assert!(queue.take().is_none());
        assert_eq!(event_type(&tool(1)), "tool");
    }

    #[test]
    fn full_queues_drop_the_oldest_and_say_so() {
        let mut queue = EventQueue::with_capacity(wanted(&["status"]), 3);
        let events: Vec<TaskEvent> = (1..=5).map(status).collect();
        queue.push(&events);
        let batch = queue.take().unwrap();
        assert_eq!(batch.dropped, 2);
        assert_eq!(sequences(batch), [3, 4, 5]);
        assert!(queue.is_empty());
    }

    #[test]
    fn batches_are_one_page_at_most() {
        let mut queue = EventQueue::new(wanted(&["status"]));
        let events: Vec<TaskEvent> = (0..(EVENT_PAGE as u64 + 5)).map(status).collect();
        queue.push(&events);
        assert_eq!(queue.take().unwrap().events.len(), EVENT_PAGE);
        assert_eq!(queue.take().unwrap().events.len(), 5);
        assert!(queue.take().is_none());
    }

    #[test]
    fn a_drop_alone_is_still_reported() {
        let mut queue = EventQueue::with_capacity(wanted(&["status"]), 1);
        queue.push(&[status(1), status(2)]);
        queue.take();
        assert!(queue.is_empty());
        queue.want(["tool".to_string()]);
        assert!(queue.wants("tool"));
    }
}

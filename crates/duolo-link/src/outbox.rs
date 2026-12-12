//! What the link thread writes to the server, and in what order (docs/design/realtime-sync.md, A1, A5).
//!
//! The way out is often slower than what the computer has to say: a few hundred KB a second, while an overview is
//! about a hundred KB. A plain queue let minutes of stale overviews pile up, with a phone's results and everything the
//! server said behind them. Here what someone waits for goes first, and an overview that a newer one replaces
//! before it went is dropped.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How urgent a frame is; earlier lanes go first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lane {
    /// Command results and the web tunnel's replies: someone is waiting for them.
    Urgent,
    /// Answers to what a phone asked for: a review, accounts, changes, a diff.
    Reply,
    /// A task's events, pushed or fetched, in the order they were made.
    Events,
    /// The overview: only the newest for each phone is kept, and one goes to a phone at most every [`OVERVIEW_EVERY`].
    /// Queued from [`Outbox::push_overview`] without its frame.
    Overview,
}

impl Lane {
    /// How long a frame may wait to go out before it is dropped: by then the phone has asked again (a reply), or will
    /// find the gap and fetch (events). Results and the web tunnel's replies always go.
    fn deadline(self) -> Option<Duration> {
        match self {
            Lane::Urgent | Lane::Overview => None,
            Lane::Reply => Some(Duration::from_secs(30)),
            Lane::Events => Some(Duration::from_secs(5)),
        }
    }
}

/// Overviews a phone gets at most this often; the changes in between go in the next one.
pub(crate) const OVERVIEW_EVERY: Duration = Duration::from_secs(1);

/// An overview not said to have come (`overview_ack`) holds the next one back this long at most: by then it was lost,
/// or the phone went, and the next one finds out which (a patch on what it doesn't have makes it ask for all).
pub(crate) const ACK_WAIT: Duration = Duration::from_secs(10);

/// An overview that has waited this long goes ahead of replies and events: a phone whose open task keeps talking still
/// sees the list move (Orca's phone merges changes for at most 2 s too).
pub(crate) const OVERVIEW_MAX_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub(crate) struct Queued {
    pub phone: String,
    pub frame: String,
    pub lane: Lane,
    /// When it was queued.
    pub at: Instant,
}

#[derive(Default)]
pub(crate) struct Outbox(Mutex<State>);

#[derive(Default)]
struct State {
    /// Urgent, reply and events, each first in, first out.
    queues: [VecDeque<Queued>; 3],
    /// The newest overview for each phone not sent yet.
    overviews: HashMap<String, Queued>,
    /// When each phone last got an overview.
    overview_sent: HashMap<String, Instant>,
    /// The phones whose last overview hasn't been said to have come: their next one waits for it, [`ACK_WAIT`] at most.
    unacked: HashSet<String>,
    /// When each phone last said it has the overview it was waited on for.
    acked_at: HashMap<String, Instant>,
}

impl Outbox {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn push(&self, lane: Lane, phone: &str, frame: String) {
        let queued = Queued { phone: phone.to_string(), frame, lane, at: Instant::now() };
        let mut state = self.state();
        match lane {
            Lane::Urgent => state.queues[0].push_back(queued),
            Lane::Reply => state.queues[1].push_back(queued),
            Lane::Events => state.queues[2].push_back(queued),
            Lane::Overview => {
                // Waiting since the first one that wasn't sent: how stale the phone's list is.
                let at = state.overviews.get(phone).map_or(queued.at, |old| old.at);
                state.overviews.insert(phone.to_string(), Queued { at, ..queued });
            }
        }
    }

    /// A phone is due the current overview; its frame is made when it goes (`Link::overview_frame`), so it is always the
    /// newest and, for a phone that reads patches, only what changed since the one before.
    pub(crate) fn push_overview(&self, phone: &str) {
        self.push(Lane::Overview, phone, String::new());
    }

    /// The next frame to write at `now`: the most urgent first, then the overview that has waited longest among the
    /// phones that may have one again.
    pub(crate) fn next(&self, now: Instant) -> Option<Queued> {
        let mut state = self.state();
        for i in 0..state.queues.len() {
            // After results: an overview that waited too long behind a stream of events (see OVERVIEW_MAX_WAIT).
            if i == 1 {
                if let Some(overview) = Self::overview(&mut state, now, OVERVIEW_MAX_WAIT) {
                    return Some(overview);
                }
            }
            let queue = &mut state.queues[i];
            while let Some(queued) = queue.pop_front() {
                let late = queued.lane.deadline().is_some_and(|d| now.saturating_duration_since(queued.at) > d);
                if !late {
                    return Some(queued);
                }
            }
        }
        Self::overview(&mut state, now, Duration::ZERO)
    }

    /// The overview that has waited longest, at least `waited`, among the phones that may have one again.
    fn overview(state: &mut State, now: Instant, waited: Duration) -> Option<Queued> {
        let due = |phone: &String, q: &Queued| {
            let wait = if state.unacked.contains(phone) { ACK_WAIT } else { OVERVIEW_EVERY };
            now.saturating_duration_since(q.at) >= waited
                && state.overview_sent.get(phone).is_none_or(|sent| now.saturating_duration_since(*sent) >= wait)
        };
        let phone = state.overviews.iter().filter(|(phone, q)| due(phone, q)).min_by_key(|(_, q)| q.at)?.0.clone();
        // Waiting from when it might go: the wait for the last one to come, or a second after it, is meant.
        let free = state.overview_sent.get(&phone).map(|sent| {
            let acked = state.acked_at.get(&phone).filter(|at| *at > sent);
            match acked {
                Some(acked) => (*sent + OVERVIEW_EVERY).max(*acked),
                None if state.unacked.contains(&phone) => *sent + ACK_WAIT,
                None => *sent + OVERVIEW_EVERY,
            }
        });
        state.overview_sent.insert(phone.clone(), now);
        let queued = state.overviews.remove(&phone)?;
        Some(Queued { at: free.map_or(queued.at, |free| queued.at.max(free)), ..queued })
    }

    /// An overview went to a phone that says when it has it ([`Outbox::acked`]): the next waits for that.
    pub(crate) fn await_ack(&self, phone: &str) {
        self.state().unacked.insert(phone.to_string());
    }

    /// Whether an overview is on its way to a phone: sent less than [`ACK_WAIT`] ago and not said to have come.
    pub(crate) fn in_flight(&self, phone: &str, now: Instant) -> bool {
        let state = self.state();
        state.unacked.contains(phone)
            && state.overview_sent.get(phone).is_some_and(|sent| now.saturating_duration_since(*sent) < ACK_WAIT)
    }

    /// The phone has the last overview, or asked for the current state (a `sync`): the next may go, a second after the
    /// last at the earliest.
    pub(crate) fn acked(&self, phone: &str) {
        let mut state = self.state();
        if state.unacked.remove(phone) {
            state.acked_at.insert(phone.to_string(), Instant::now());
        }
    }

    /// Whether anything waits to go out, now or once a phone may have its next overview.
    pub(crate) fn pending(&self) -> bool {
        let state = self.state();
        state.queues.iter().any(|q| !q.is_empty()) || !state.overviews.is_empty()
    }

    /// Drops what was pushed to a phone that went away: it asks for the current state when it is back. Results stay.
    pub(crate) fn forget_pushes(&self, phone: &str) {
        let mut state = self.state();
        state.overviews.remove(phone);
        state.unacked.remove(phone);
        state.acked_at.remove(phone);
        state.queues[2].retain(|q| q.phone != phone);
        state.queues[1].retain(|q| q.phone != phone);
    }

    /// The connection is gone: nothing queued for it goes.
    pub(crate) fn clear(&self) {
        *self.state() = State::default();
    }

    /// How many frames and bytes wait, for the log.
    pub(crate) fn backlog(&self) -> (usize, usize) {
        let state = self.state();
        let all = state.queues.iter().flatten().chain(state.overviews.values());
        all.fold((0, 0), |(n, bytes), q| (n + 1, bytes + q.frame.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(outbox: &Outbox, now: Instant) -> Vec<String> {
        std::iter::from_fn(|| outbox.next(now)).map(|q| q.frame).collect()
    }

    #[test]
    fn what_someone_waits_for_goes_first() {
        let outbox = Outbox::default();
        outbox.push(Lane::Overview, "p", "overview".into());
        outbox.push(Lane::Events, "p", "events 1".into());
        outbox.push(Lane::Reply, "p", "changes".into());
        outbox.push(Lane::Events, "p", "events 2".into());
        outbox.push(Lane::Urgent, "p", "result".into());
        assert_eq!(frames(&outbox, Instant::now()), ["result", "changes", "events 1", "events 2", "overview"]);
        assert!(!outbox.pending());
    }

    #[test]
    fn an_overview_that_waited_long_goes_ahead_of_a_stream_of_events() {
        let outbox = Outbox::default();
        let start = Instant::now();
        outbox.push(Lane::Overview, "p", "overview".into());
        outbox.push(Lane::Urgent, "p", "result".into());
        for n in 0..3 {
            outbox.push(Lane::Events, "p", format!("events {n}"));
        }
        let first: Vec<_> = [outbox.next(start), outbox.next(start)].into_iter().map(|q| q.unwrap().frame).collect();
        assert_eq!(first, ["result", "events 0"], "events first while it is fresh");
        outbox.push(Lane::Urgent, "p", "result 2".into());
        let later = Instant::now() + OVERVIEW_MAX_WAIT;
        assert_eq!(frames(&outbox, later), ["result 2", "overview", "events 1", "events 2"]);
    }

    #[test]
    fn only_the_newest_overview_goes_and_at_most_once_a_second() {
        let outbox = Outbox::default();
        let start = Instant::now();
        outbox.push(Lane::Overview, "p", "rev 1".into());
        outbox.push(Lane::Overview, "p", "rev 2".into());
        outbox.push(Lane::Overview, "q", "q rev 1".into());
        let first = outbox.next(start).unwrap();
        assert_eq!(first.frame, "rev 2", "rev 1 was replaced; p's has waited longest");
        assert_eq!(outbox.next(start).unwrap().frame, "q rev 1");
        outbox.push(Lane::Overview, "p", "rev 3".into());
        assert!(outbox.next(start + Duration::from_millis(500)).is_none(), "p had one half a second ago");
        assert!(outbox.pending());
        assert_eq!(outbox.next(start + OVERVIEW_EVERY).unwrap().frame, "rev 3");
    }

    /// A phone that says when it has an overview gets the next only then, or once [`ACK_WAIT`] is over; the others'
    /// don't wait for it. Each has waited from when it might go.
    #[test]
    fn the_next_overview_waits_for_the_last_to_come() {
        let outbox = Outbox::default();
        let start = Instant::now();
        outbox.push(Lane::Overview, "p", "rev 1".into());
        assert_eq!(outbox.next(start).unwrap().frame, "rev 1");
        outbox.await_ack("p");
        outbox.push(Lane::Overview, "p", "rev 2".into());
        outbox.push(Lane::Overview, "q", "q rev 1".into());
        assert_eq!(frames(&outbox, start + OVERVIEW_EVERY * 3), ["q rev 1"]);
        outbox.acked("p");
        let acked = Instant::now();
        let second = outbox.next(start + OVERVIEW_EVERY * 3).unwrap();
        assert_eq!(second.frame, "rev 2");
        assert!(second.at >= acked.max(start + OVERVIEW_EVERY), "from when the first came");
        outbox.await_ack("p");
        outbox.push(Lane::Overview, "p", "rev 3".into());
        let later = start + OVERVIEW_EVERY * 3;
        assert!(outbox.next(later + ACK_WAIT - Duration::from_millis(1)).is_none());
        let third = outbox.next(later + ACK_WAIT).unwrap();
        assert_eq!(third.frame, "rev 3", "given up on");
        assert_eq!(third.at, later + ACK_WAIT, "from when it was given up on");
    }

    #[test]
    fn what_waited_too_long_is_dropped_but_results_always_go() {
        let outbox = Outbox::default();
        outbox.push(Lane::Events, "p", "events".into());
        outbox.push(Lane::Reply, "p", "changes".into());
        outbox.push(Lane::Urgent, "p", "result".into());
        let later = Instant::now() + Duration::from_secs(10);
        assert_eq!(frames(&outbox, later), ["result", "changes"]);
        outbox.push(Lane::Reply, "p", "accounts".into());
        assert_eq!(frames(&outbox, Instant::now() + Duration::from_secs(31)), Vec::<String>::new());
    }

    #[test]
    fn a_phone_that_went_away_keeps_only_its_results() {
        let outbox = Outbox::default();
        outbox.push(Lane::Overview, "p", "overview".into());
        outbox.push(Lane::Events, "p", "events".into());
        outbox.push(Lane::Reply, "p", "accounts".into());
        outbox.push(Lane::Urgent, "p", "result".into());
        outbox.push(Lane::Events, "q", "q events".into());
        outbox.forget_pushes("p");
        assert_eq!(outbox.backlog().0, 2);
        assert_eq!(frames(&outbox, Instant::now()), ["result", "q events"]);
    }
}

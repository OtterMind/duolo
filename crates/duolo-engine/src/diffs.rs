//! Each task's change count. In a big repository it takes seconds, so it runs in the background and callers (who
//! hold the engine's lock) only take the latest result.
//!
//! A count starts several git processes, so a task is counted only as often as its count is likely to change: every
//! ten seconds while its agent writes or the user looks at it, then less and less often while the count stays the
//! same. What git does there (a commit, a checkout, a fetch, the base branch moving) shows in [`duolo_git::refs_stamp`]
//! without starting git and is counted within seconds, as is an agent's turn ending ([`Diffs::touch`]).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::TaskId;
use duolo_git::{DiffStat, RefsStamp};

/// The shortest wait between two counts of a task, when something it depends on changed ([`Slot::stale`]).
const GAP: Duration = Duration::from_secs(3);
/// Slow repositories are counted less often: the wait is at least this many times the last count's duration.
const REST_FACTOR: u32 = 5;
/// Otherwise the wait starts at this...
const REFRESH: Duration = Duration::from_secs(10);
/// ...and each count that comes out the same doubles it, up to this while the task is [`Need::Live`]...
const LIVE_MAX: Duration = Duration::from_secs(30);
/// ...and up to this otherwise.
const IDLE_MAX: Duration = Duration::from_secs(300);
/// How often to look at the refs for something git did.
const STAMP_EVERY: Duration = Duration::from_secs(1);
/// How long the commit counted from is kept while the refs look the same: the stamp doesn't cover every ref it can
/// come from (another remote's branch, the default branch once the base is gone).
const ORIGIN_KEEP: Duration = Duration::from_secs(60);

/// How fresh a caller needs the count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// Nothing Duolo knows of is changing the task's files.
    Idle,
    /// Its agent is writing, or the user is looking at it.
    Live,
}

#[derive(Debug, Default)]
struct Slot {
    /// The base branch it counts against.
    base: String,
    /// Goes up each time the base changes: a count started before is dropped, even if the base changed back.
    epoch: u64,
    stat: Option<DiffStat>,
    /// When the last count finished; `None` before the first.
    done: Option<Instant>,
    took: Duration,
    running: bool,
    /// Counts in a row that came out the same as the one before.
    unchanged: u32,
    /// The refs at the last look, and when that was.
    stamp: Option<RefsStamp>,
    stamp_at: Option<Instant>,
    /// The commit counted from, while the refs stay as they were when it was found.
    origin: Option<Origin>,
    /// Something the count depends on changed since the last count started: count again as soon as the wait allows.
    stale: bool,
}

/// A fork point found by a count, for the next ones.
#[derive(Debug, Clone)]
struct Origin {
    /// The refs before it was found.
    stamp: RefsStamp,
    from: String,
    found: Instant,
}

impl Slot {
    /// The shortest wait after the last count: longer for a slow repository.
    fn gap(&self) -> Duration {
        GAP.max(self.took * REST_FACTOR)
    }

    fn due(&self, need: Need, now: Instant) -> bool {
        let Some(done) = self.done else { return true };
        let gap = self.gap();
        let max = match need {
            Need::Live => LIVE_MAX,
            Need::Idle => IDLE_MAX,
        };
        let wait = REFRESH.saturating_mul(2u32.saturating_pow(self.unchanged)).min(max).max(gap);
        let elapsed = now.saturating_duration_since(done);
        elapsed >= gap && (self.stale || elapsed >= wait)
    }
}

/// A task's checkout: 0 is its main worktree, then its other repositories' in order (a multi-repo task's, see
/// `Task::checkouts`). Each is counted on its own: only the one whose refs moved is counted again.
type Key = (TaskId, usize);

#[derive(Debug, Default, Clone)]
pub(crate) struct Diffs {
    slots: Arc<Mutex<HashMap<Key, Slot>>>,
    /// Raised when a count finishes, for whoever shows it (see [`crate::Engine::changes`]).
    counted: Arc<duolo_core::wake::Signal>,
}

impl Diffs {
    pub(crate) fn new(counted: Arc<duolo_core::wake::Signal>) -> Self {
        Self { slots: Default::default(), counted }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Key, Slot>> {
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The latest count of checkout `part` of the task; when it is due, a new one starts in the background.
    pub(crate) fn get(&self, id: TaskId, part: usize, worktree: &Path, base: &str, need: Need) -> Option<DiffStat> {
        let mut slots = self.lock();
        let slot = slots.entry((id, part)).or_default();
        if slot.base != base {
            // The base changed: a count against the old one still running doesn't count.
            *slot = Slot { base: base.to_string(), epoch: slot.epoch + 1, ..Slot::default() };
        }
        if slot.running {
            return slot.stat;
        }
        if slot.stamp_at.is_none_or(|at| at.elapsed() >= STAMP_EVERY) {
            let stamp = duolo_git::refs_stamp(worktree, base);
            slot.stale |= slot.stamp_at.is_some() && stamp != slot.stamp;
            slot.stamp = stamp;
            slot.stamp_at = Some(Instant::now());
        }
        if slot.due(need, Instant::now()) {
            slot.running = true;
            slot.stale = false;
            // Looked at again: git may have just moved something (a merge, say) that the last look missed.
            let stamp = duolo_git::refs_stamp(worktree, base);
            slot.stamp = stamp.clone();
            slot.stamp_at = Some(Instant::now());
            let origin = slot
                .origin
                .clone()
                .filter(|origin| Some(&origin.stamp) == stamp.as_ref() && origin.found.elapsed() < ORIGIN_KEEP);
            let (diffs, worktree, base, epoch) = (self.clone(), worktree.to_path_buf(), base.to_string(), slot.epoch);
            thread::spawn(move || {
                let started = Instant::now();
                // Only a fork point is kept. Without one (no common commit, or git failing this once) the count is
                // from the base itself, and the next count looks again.
                let (from, origin) = match origin {
                    Some(origin) => (origin.from.clone(), Some(origin)),
                    None => match duolo_git::fork_point(&worktree, &base) {
                        // Kept only if the refs were old enough to tell a later write apart.
                        Ok(from) => {
                            let stamp = stamp.filter(RefsStamp::settled);
                            (from.clone(), stamp.map(|stamp| Origin { stamp, from, found: started }))
                        }
                        Err(_) => (duolo_git::base_ref(&worktree, &base), None),
                    },
                };
                let stat = duolo_git::diff_stat_from(&worktree, &from).ok();
                // The task may have closed meanwhile, or its base changed: then this count is not kept.
                if let Some(slot) = diffs.lock().get_mut(&(id, part)).filter(|slot| slot.epoch == epoch) {
                    slot.unchanged = if slot.done.is_some() && slot.stat == stat { slot.unchanged + 1 } else { 0 };
                    slot.stat = stat;
                    slot.done = Some(Instant::now());
                    slot.took = started.elapsed();
                    slot.running = false;
                    slot.origin = origin;
                }
                diffs.counted.raise();
            });
        }
        slot.stat
    }

    /// The task's files may have just changed (its agent finished a turn): count again soon.
    pub(crate) fn touch(&self, id: TaskId) {
        for (_, slot) in self.lock().iter_mut().filter(|(key, _)| key.0 == id) {
            slot.stale = true;
        }
    }

    /// Its agent started writing: count at the starting pace again, however long the count stayed the same before.
    pub(crate) fn wake(&self, id: TaskId) {
        for (_, slot) in self.lock().iter_mut().filter(|(key, _)| key.0 == id) {
            slot.unchanged = 0;
        }
    }

    /// A count is due as soon as the wait after the last one allows ([`GAP`], longer for a slow repository): it comes
    /// by the clock, so whoever asks for counts keeps asking often until then.
    pub(crate) fn waiting(&self) -> bool {
        let now = Instant::now();
        self.lock().values().any(|slot| {
            slot.stale
                && !slot.running
                && slot.done.is_some_and(|done| now.saturating_duration_since(done) < slot.gap())
        })
    }

    /// The first count hasn't finished yet.
    pub(crate) fn pending(&self, id: TaskId) -> bool {
        self.lock().iter().any(|(key, slot)| key.0 == id && slot.done.is_none() && slot.running)
    }

    pub(crate) fn remove(&self, id: TaskId) {
        self.lock().retain(|key, _| key.0 != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a count that finished `ago` seconds before, after `unchanged` same ones, is due.
    fn due(slot: Slot, ago: u64, need: Need) -> bool {
        // Counted now, asked later: no `Instant` before the clock's start, which may be recent (a fresh CI machine).
        let done = Instant::now();
        Slot { done: Some(done), ..slot }.due(need, done + Duration::from_secs(ago))
    }

    fn counted(unchanged: u32) -> Slot {
        Slot { unchanged, ..Slot::default() }
    }

    #[test]
    fn unchanged_counts_wait_longer_up_to_a_limit() {
        assert!(Slot::default().due(Need::Idle, Instant::now()), "never counted");
        assert!(!due(counted(0), 9, Need::Live));
        assert!(due(counted(0), 10, Need::Idle));
        // Two unchanged counts in a row: 40 seconds, but no more than 30 while live.
        assert!(!due(counted(2), 29, Need::Live));
        assert!(due(counted(2), 30, Need::Live));
        assert!(!due(counted(2), 39, Need::Idle));
        // Many: five minutes when idle.
        assert!(!due(counted(40), 299, Need::Idle));
        assert!(due(counted(40), 300, Need::Idle));
    }

    #[test]
    fn a_change_counts_once_the_shortest_wait_is_over() {
        let stale = || Slot { stale: true, ..counted(40) };
        assert!(!due(stale(), 1, Need::Idle));
        assert!(due(stale(), 3, Need::Idle));
        // A slow repository rests longer, changed or not.
        let slow = Slot { took: Duration::from_secs(2), ..stale() };
        assert!(!due(slow, 9, Need::Live));
    }

    #[test]
    fn a_count_waiting_out_the_gap_keeps_the_caller_looking() {
        let diffs = Diffs::default();
        let now = Instant::now();
        diffs.lock().insert((TaskId(1), 0), Slot { done: Some(now), ..counted(0) });
        assert!(!diffs.waiting(), "nothing changed");
        diffs.touch(TaskId(1));
        assert!(diffs.waiting(), "changed: due in a few seconds");
        // Asked for no more (its agent stopped) long after: not waited for forever.
        let long_ago = now.checked_sub(Duration::from_secs(60));
        if let Some(long_ago) = long_ago {
            diffs.lock().get_mut(&(TaskId(1), 0)).unwrap().done = Some(long_ago);
            assert!(!diffs.waiting());
        }
    }

    #[test]
    fn an_agent_writing_again_counts_at_the_starting_pace() {
        let diffs = Diffs::default();
        let id = TaskId(1);
        diffs.lock().insert((id, 0), counted(40));
        diffs.lock().insert((id, 1), counted(40));
        diffs.wake(id);
        assert!(due(diffs.lock().remove(&(id, 1)).unwrap(), 10, Need::Live), "every checkout of the task");
        let slot = diffs.lock().remove(&(id, 0)).unwrap();
        assert!(due(slot, 10, Need::Live));
    }
}

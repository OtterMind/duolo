//! 提醒的规则：任务的状态怎么变了才提醒用户。电脑上的系统通知和手机推送用同一套规则，只是渠道不同
//! （电脑上正在看这个任务时不弹，手机开着应用时服务器不推）。不依赖界面和网络，桌面应用每次生成快照后调用。
//!
//! 输入是列表上显示的状态（[`TaskState`]，由 Agent 自己报告的状态和审阅结果推导，不认屏幕上的字）。
//! 要克制、不打扰：
//! - 状态要稳定一会儿才算数，短暂变化又回来（Agent 重绘、两次工具调用之间）不提醒；
//!   "做完了"等得久一些：写完马上开始审阅的，只在审完时提醒一次；
//! - 只在"在干活"之后变成"等你处理 / 做完了 / 出错"时提醒，刚打开 Duolo 时已经是这样的不提醒；
//! - 同一个任务的同一类提醒，短时间内只发一次。
//! - Besides the state, each task says what it waits on the user for, one key per thing (`TaskStateEntry::waiting`):
//!   a key that wasn't there before is a new thing to confirm — another question right after the last, a second plan
//!   while the first still waits — and is reminded of once, cooldown or not.

use std::collections::{HashMap, VecDeque};

use duolo_core::wire::TaskState;

/// 等你处理、出错要稳定多久才提醒（毫秒）。Agent 自己报告的状态很少抖动，等得短一些。
const SETTLE_ATTENTION_MS: u64 = 2_000;
/// 做完了要稳定多久才提醒（毫秒）：一轮里两次调用之间会短暂空闲，写完也常常马上开始审阅。
const SETTLE_DONE_MS: u64 = 8_000;
/// 同一个任务的同一类提醒，多久之内不再发（毫秒）。
pub const COOLDOWN_MS: u64 = 60_000;

/// Which kind a reminder is; the user turns each on or off in settings.
pub use duolo_plugin_api::protocol::NoticeKind;

/// How many reminded keys that are gone a task remembers, so one that goes and comes back isn't reminded of again. Keys
/// still there are all kept: forgetting one would remind of it again on the next snapshot.
const REMEMBER_GONE_KEYS: usize = 64;

/// 要发的一条提醒。文案由各个渠道按 `state` 写。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub task: u64,
    pub state: TaskState,
    pub kind: NoticeKind,
    /// The new waiting keys it is about; empty for a plain state change.
    pub keys: Vec<String>,
}

/// A task as the watcher sees it: its state and what it waits on the user for.
#[derive(Debug, Clone, Copy)]
pub struct Seen<'a> {
    pub id: u64,
    pub state: TaskState,
    pub waiting: &'a [String],
}

/// 从 `from` 稳定地变成 `to` 时要不要提醒、算哪一类。
pub fn notice_kind(from: TaskState, to: TaskState) -> Option<NoticeKind> {
    use TaskState::*;
    match (from, to) {
        (_, NeedsYou) => Some(NoticeKind::NeedsYou),
        // 干着活或等着你的时候异常退出；做完以后才退出的多半是用户自己关的。
        (Writing | Reviewing | NeedsYou, Crashed) => Some(NoticeKind::NeedsYou),
        (Reviewing, ReviewFailed) => Some(NoticeKind::NeedsYou),
        (Writing, Written) => Some(NoticeKind::Done),
        // 写完还没稳定就开始审阅的，稳定的状态还是"在写"，审完时照样算。
        (Reviewing | Writing, Passed | Issues | Reviewed) => Some(NoticeKind::Done),
        _ => None,
    }
}

fn settle_ms(state: TaskState) -> u64 {
    match state {
        // 开始干活马上算数：只干了一两秒就做完的，也要知道它干过活（不然看成"没开始 → 做完了"，不提醒）。
        TaskState::Writing | TaskState::Reviewing => 0,
        TaskState::NeedsYou | TaskState::Crashed | TaskState::ReviewFailed => SETTLE_ATTENTION_MS,
        _ => SETTLE_DONE_MS,
    }
}

#[derive(Debug)]
struct Track {
    /// 已经稳定下来的状态。
    stable: TaskState,
    /// 变成了别的、还没稳定的状态，和从什么时候开始。
    pending: Option<(TaskState, u64)>,
    /// 每一类上次提醒的时间。
    sent: HashMap<NoticeKind, u64>,
    /// The waiting keys there now, and since when.
    keys: HashMap<String, u64>,
    /// Keys already reminded of (or there when the task was first seen), oldest first.
    reminded: VecDeque<String>,
}

impl Track {
    fn remember(&mut self, keys: &[String]) {
        for key in keys {
            if !self.reminded.contains(key) {
                self.reminded.push_back(key.clone());
            }
        }
        let mut gone = self.reminded.iter().filter(|k| !self.keys.contains_key(*k)).count();
        while gone > REMEMBER_GONE_KEYS {
            let Some(oldest) = self.reminded.iter().position(|k| !self.keys.contains_key(k)) else { break };
            self.reminded.remove(oldest);
            gone -= 1;
        }
    }

    /// The state change worth a reminder, once `state` has settled; None while it settles or when it isn't one.
    fn state_change(&mut self, now: u64, state: TaskState) -> Option<NoticeKind> {
        if state == self.stable {
            self.pending = None;
            return None;
        }
        let since = match self.pending {
            Some((pending, since)) if pending == state => since,
            _ => {
                self.pending = Some((state, now));
                now
            }
        };
        if now.saturating_sub(since) < settle_ms(state) {
            return None;
        }
        let from = std::mem::replace(&mut self.stable, state);
        self.pending = None;
        let kind = notice_kind(from, state)?;
        if self.sent.get(&kind).is_some_and(|&at| now.saturating_sub(at) < COOLDOWN_MS) {
            return None;
        }
        self.sent.insert(kind, now);
        Some(kind)
    }
}

/// 记着每个任务的状态，看出该提醒的变化。
#[derive(Debug, Default)]
pub struct Watcher {
    tasks: HashMap<u64, Track>,
}

impl Watcher {
    /// Reset the baseline when off so re-enabling never replays old reminders.
    pub fn observe_enabled(&mut self, enabled: bool, now: u64, tasks: &[(u64, TaskState)]) -> Vec<Notice> {
        let seen: Vec<Seen> = tasks.iter().map(|&(id, state)| Seen { id, state, waiting: &[] }).collect();
        self.observe_waiting_enabled(enabled, now, &seen)
    }

    /// Like [`Watcher::observe_enabled`], with what each task waits for.
    pub fn observe_waiting_enabled(&mut self, enabled: bool, now: u64, tasks: &[Seen]) -> Vec<Notice> {
        if enabled {
            self.observe_waiting(now, tasks)
        } else {
            *self = Self::new();
            Vec::new()
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// 看一遍所有任务现在的状态（`now` 是单调递增的毫秒数），返回该提醒的变化。
    /// 不在 `tasks` 里的任务（已经关了）忘掉。
    pub fn observe(&mut self, now: u64, tasks: &[(u64, TaskState)]) -> Vec<Notice> {
        let seen: Vec<Seen> = tasks.iter().map(|&(id, state)| Seen { id, state, waiting: &[] }).collect();
        self.observe_waiting(now, &seen)
    }

    /// Like [`Watcher::observe`], with what each task waits for: a key that is new and has stayed
    /// [`SETTLE_ATTENTION_MS`] is reminded of once (as NeedsYou), even when the state didn't change or the cooldown
    /// would hold a state change back.
    pub fn observe_waiting(&mut self, now: u64, tasks: &[Seen]) -> Vec<Notice> {
        self.tasks.retain(|id, _| tasks.iter().any(|t| t.id == *id));
        let mut notices = Vec::new();
        for task in tasks {
            let Some(track) = self.tasks.get_mut(&task.id) else {
                // 第一次看到（刚打开 Duolo、刚建的任务）：记下来，不提醒。
                let mut track = Track {
                    stable: task.state,
                    pending: None,
                    sent: HashMap::new(),
                    keys: task.waiting.iter().map(|k| (k.clone(), now)).collect(),
                    reminded: VecDeque::new(),
                };
                track.remember(task.waiting);
                self.tasks.insert(task.id, track);
                continue;
            };
            track.keys.retain(|k, _| task.waiting.contains(k));
            for key in task.waiting {
                track.keys.entry(key.clone()).or_insert(now);
            }
            let new_keys = |track: &Track, settled: bool| -> Vec<String> {
                task.waiting
                    .iter()
                    .filter(|k| !track.reminded.contains(k))
                    .filter(|k| {
                        !settled || track.keys.get(*k).is_some_and(|&at| now.saturating_sub(at) >= SETTLE_ATTENTION_MS)
                    })
                    .cloned()
                    .collect()
            };
            let mut notice = track.state_change(now, task.state).map(|kind| Notice {
                task: task.id,
                state: task.state,
                kind,
                // Waiting for the user: what for, everything new at once.
                keys: if kind == NoticeKind::NeedsYou { new_keys(track, false) } else { Vec::new() },
            });
            let due: Vec<String> = new_keys(track, true)
                .into_iter()
                .filter(|k| notice.as_ref().is_none_or(|n| !n.keys.contains(k)))
                .collect();
            if !due.is_empty() {
                match notice.as_mut() {
                    // Done and something new to confirm at once: one reminder, the more urgent kind.
                    Some(n) => {
                        n.kind = NoticeKind::NeedsYou;
                        n.keys.extend(due);
                    }
                    None => {
                        track.sent.insert(NoticeKind::NeedsYou, now);
                        notice =
                            Some(Notice { task: task.id, state: task.state, kind: NoticeKind::NeedsYou, keys: due });
                    }
                }
            }
            if let Some(notice) = notice {
                track.remember(&notice.keys);
                notices.push(notice);
            }
        }
        notices
    }
}

/// Dock / 任务栏图标上显示的数字：等你确认、回答的任务数。
pub fn badge_count(tasks: &[(u64, TaskState)]) -> usize {
    tasks.iter().filter(|(_, state)| *state == TaskState::NeedsYou).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskState::*;

    /// 按时间依次喂状态，收集发出的提醒。
    fn run(watcher: &mut Watcher, steps: &[(u64, TaskState)]) -> Vec<(u64, TaskState)> {
        steps.iter().flat_map(|&(at, state)| watcher.observe(at, &[(1, state)])).map(|n| (n.task, n.state)).collect()
    }

    /// 每 250ms 一次快照：从 `from` 毫秒到 `to` 毫秒都是 `state`。
    fn hold(from: u64, to: u64, state: TaskState) -> Vec<(u64, TaskState)> {
        (from..=to).step_by(250).map(|at| (at, state)).collect()
    }

    fn timeline(parts: &[(u64, u64, TaskState)]) -> Vec<(u64, TaskState)> {
        parts.iter().flat_map(|&(from, to, state)| hold(from, to, state)).collect()
    }

    #[test]
    fn finished_work_is_announced_once_it_settles() {
        let mut w = Watcher::new();
        let steps = timeline(&[(0, 5_000, Writing), (5_250, 12_000, Written)]);
        assert!(run(&mut w, &steps).is_empty(), "not settled yet");
        let steps = hold(13_250, 20_000, Written);
        assert_eq!(run(&mut w, &steps), vec![(1, Written)], "exactly once");
    }

    #[test]
    fn quick_work_on_a_new_task_is_announced() {
        let mut w = Watcher::new();
        // 刚建的任务：Agent 只干了两秒就做完了（"干活"还没稳定下来就变成了做完）。
        let steps = timeline(&[(0, 1_000, NotStarted), (1_250, 3_000, Writing), (3_250, 14_000, Written)]);
        assert_eq!(run(&mut w, &steps), vec![(1, Written)]);
    }

    #[test]
    fn asking_for_you_is_announced_quickly() {
        let mut w = Watcher::new();
        let steps = timeline(&[(0, 1_000, Writing), (1_250, 3_500, NeedsYou)]);
        let notices: Vec<_> = steps.iter().flat_map(|&(at, s)| w.observe(at, &[(1, s)])).collect();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, NoticeKind::NeedsYou);
    }

    #[test]
    fn a_review_right_after_writing_is_announced_once_when_it_ends() {
        let mut w = Watcher::new();
        let steps = timeline(&[
            (0, 5_000, Writing),
            (5_250, 7_000, Written),
            (7_250, 60_000, Reviewing),
            (60_250, 70_000, Passed),
        ]);
        assert_eq!(run(&mut w, &steps), vec![(1, Passed)]);
    }

    #[test]
    fn flicker_is_ignored() {
        let mut w = Watcher::new();
        // 一轮里短暂空闲几秒又接着干，等你确认只闪了一下。
        let steps = timeline(&[
            (0, 2_000, Writing),
            (2_250, 6_000, Written),
            (6_250, 8_000, Writing),
            (8_250, 9_500, NeedsYou),
            (9_750, 12_000, Writing),
        ]);
        assert!(run(&mut w, &steps).is_empty());
    }

    #[test]
    fn what_was_already_there_at_startup_is_not_announced() {
        let mut w = Watcher::new();
        let steps = timeline(&[(0, 10_000, NeedsYou)]);
        assert!(run(&mut w, &steps).is_empty());
        // 刚建的任务也一样。
        assert!(w.observe(10_250, &[(1, NeedsYou), (2, Written)]).is_empty());
    }

    #[test]
    fn only_transitions_out_of_work_count() {
        for (from, to, expected) in [
            (Writing, Written, Some(NoticeKind::Done)),
            (Reviewing, Passed, Some(NoticeKind::Done)),
            (Reviewing, Issues, Some(NoticeKind::Done)),
            (Reviewing, Reviewed, Some(NoticeKind::Done)),
            (Writing, Passed, Some(NoticeKind::Done)),
            (Reviewing, ReviewFailed, Some(NoticeKind::NeedsYou)),
            (Writing, Crashed, Some(NoticeKind::NeedsYou)),
            (Written, NeedsYou, Some(NoticeKind::NeedsYou)),
            (Writing, NeedsYou, Some(NoticeKind::NeedsYou)),
            // 用户自己退出、取消审阅、刚启动。
            (Written, Ended, None),
            (Written, Crashed, None),
            (Reviewing, Written, None),
            (NotStarted, Writing, None),
            (NeedsYou, Writing, None),
            (NeedsYou, Written, None),
        ] {
            assert_eq!(notice_kind(from, to), expected, "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn the_same_kind_is_not_repeated_within_the_cooldown() {
        let mut w = Watcher::new();
        let steps = timeline(&[
            (0, 1_000, Writing),
            (1_250, 10_000, Written),
            (10_250, 14_000, Writing),
            (14_250, 24_000, Written),
            // 等你确认是另一类，照常提醒。
            (24_250, 28_000, Writing),
            (28_250, 32_000, NeedsYou),
            // 过了冷却时间又做完了。
            (32_250, 80_000, Writing),
            (80_250, 90_000, Written),
        ]);
        assert_eq!(run(&mut w, &steps), vec![(1, Written), (1, NeedsYou), (1, Written)]);
    }

    #[test]
    fn closed_tasks_are_forgotten() {
        let mut w = Watcher::new();
        w.observe(0, &[(1, Writing)]);
        w.observe(250, &[]);
        // 同一个编号再出现当作新任务，不提醒。
        assert!(w.observe(5_000, &[(1, Written)]).is_empty());
        assert!(w.observe(20_000, &[(1, Written)]).is_empty());
    }

    #[test]
    fn badge_counts_tasks_waiting_for_you() {
        assert_eq!(badge_count(&[(1, NeedsYou), (2, Writing), (3, NeedsYou), (4, Crashed)]), 2);
    }
    /// Every 250ms from `from` to `to`: the task in `state`, waiting for `keys`.
    fn wait(w: &mut Watcher, from: u64, to: u64, state: TaskState, keys: &[&str]) -> Vec<(TaskState, Vec<String>)> {
        let keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
        (from..=to)
            .step_by(250)
            .flat_map(|at| w.observe_waiting(at, &[Seen { id: 1, state, waiting: &keys }]))
            .map(|n| (n.state, n.keys))
            .collect()
    }

    fn keys(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }

    /// Answered from the phone, the agent asks again half a minute later: the cooldown held that back, the new
    /// question isn't.
    #[test]
    fn a_new_question_within_the_cooldown_is_reminded() {
        let mut w = Watcher::new();
        assert!(wait(&mut w, 0, 1_000, Writing, &[]).is_empty());
        assert_eq!(wait(&mut w, 1_250, 4_000, NeedsYou, &["prompt-5"]), vec![(NeedsYou, keys(&["prompt-5"]))]);
        assert!(wait(&mut w, 4_250, 20_000, Writing, &[]).is_empty());
        assert_eq!(wait(&mut w, 20_250, 24_000, NeedsYou, &["prompt-9"]), vec![(NeedsYou, keys(&["prompt-9"]))]);
    }

    /// Duolo Bot already waits on one plan and drafts another: the state stays, the new plan is reminded of alone.
    #[test]
    fn a_second_plan_while_the_first_waits_is_reminded() {
        let mut w = Watcher::new();
        assert!(wait(&mut w, 0, 5_000, NeedsYou, &["plan-1"]).is_empty(), "there at startup");
        assert_eq!(wait(&mut w, 5_250, 9_000, NeedsYou, &["plan-1", "plan-2"]), vec![(NeedsYou, keys(&["plan-2"]))]);
        // The first approved, the second still waiting: nothing new.
        assert!(wait(&mut w, 9_250, 20_000, NeedsYou, &["plan-2"]).is_empty());
    }

    #[test]
    fn a_review_to_decide_on_is_reminded_without_a_state_change() {
        let mut w = Watcher::new();
        assert!(wait(&mut w, 0, 5_000, Written, &[]).is_empty());
        assert_eq!(wait(&mut w, 5_250, 9_000, Written, &["review-2-3"]), vec![(Written, keys(&["review-2-3"]))]);
    }

    #[test]
    fn a_key_that_goes_and_comes_back_is_not_reminded_again() {
        let mut w = Watcher::new();
        assert!(wait(&mut w, 0, 1_000, Written, &[]).is_empty());
        assert_eq!(wait(&mut w, 1_250, 4_000, Written, &["review-1-1"]).len(), 1);
        assert!(wait(&mut w, 4_250, 5_000, Written, &[]).is_empty());
        assert!(wait(&mut w, 5_250, 9_000, Written, &["review-1-1"]).is_empty());
    }

    /// More keys waiting at once than are remembered of the gone ones: each is reminded of once, not again on every
    /// snapshot.
    #[test]
    fn many_keys_waiting_at_once_are_reminded_once() {
        let mut w = Watcher::new();
        assert!(wait(&mut w, 0, 1_000, Written, &[]).is_empty());
        let many: Vec<String> = (0..REMEMBER_GONE_KEYS + 10).map(|n| format!("review-1-{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let reminded = wait(&mut w, 1_250, 4_000, Written, &many);
        assert_eq!(reminded.len(), 1);
        assert_eq!(reminded[0].1.len(), many.len());
        assert!(wait(&mut w, 4_250, 20_000, Written, &many).is_empty());
    }

    #[test]
    fn a_key_that_flickers_is_not_reminded() {
        let mut w = Watcher::new();
        assert!(wait(&mut w, 0, 1_000, Written, &[]).is_empty());
        assert!(wait(&mut w, 1_250, 2_000, Written, &["review-1-1"]).is_empty());
        assert!(wait(&mut w, 2_250, 9_000, Written, &[]).is_empty());
    }

    #[test]
    fn disabling_discards_pending_reminders() {
        let mut watcher = Watcher::new();
        watcher.observe_enabled(true, 0, &[(1, TaskState::Writing)]);
        watcher.observe_enabled(true, 100, &[(1, TaskState::NeedsYou)]);
        assert!(watcher.observe_enabled(false, 3000, &[(1, TaskState::NeedsYou)]).is_empty());
        assert!(watcher.observe_enabled(true, 4000, &[(1, TaskState::NeedsYou)]).is_empty());
        watcher.observe_enabled(true, 4100, &[(1, TaskState::Writing)]);
        watcher.observe_enabled(true, 4200, &[(1, TaskState::Written)]);
        assert_eq!(watcher.observe_enabled(true, 20000, &[(1, TaskState::Written)]).len(), 1);
    }
}

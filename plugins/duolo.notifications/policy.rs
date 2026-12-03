//! 提醒的规则：任务的状态怎么变了才提醒用户。电脑上的系统通知和手机推送用同一套规则，只是渠道不同
//! （电脑上正在看这个任务时不弹，手机开着应用时服务器不推）。不依赖界面和网络，桌面应用每次生成快照后调用。
//!
//! 输入是列表上显示的状态（[`TaskState`]，由 Agent 自己报告的状态和审阅结果推导，不认屏幕上的字）。
//! 要克制、不打扰：
//! - 状态要稳定一会儿才算数，短暂变化又回来（Agent 重绘、两次工具调用之间）不提醒；
//!   "做完了"等得久一些：写完马上开始审阅的，只在审完时提醒一次；
//! - 只在"在干活"之后变成"等你处理 / 做完了 / 出错"时提醒，刚打开 Duolo 时已经是这样的不提醒；
//! - 同一个任务的同一类提醒，短时间内只发一次。

use std::collections::HashMap;

use duolo_core::wire::TaskState;

pub const PLUGIN_ID: &str = "duolo.notifications";

/// 等你处理、出错要稳定多久才提醒（毫秒）。Agent 自己报告的状态很少抖动，等得短一些。
const SETTLE_ATTENTION_MS: u64 = 2_000;
/// 做完了要稳定多久才提醒（毫秒）：一轮里两次调用之间会短暂空闲，写完也常常马上开始审阅。
const SETTLE_DONE_MS: u64 = 8_000;
/// 同一个任务的同一类提醒，多久之内不再发（毫秒）。
pub const COOLDOWN_MS: u64 = 60_000;

/// 提醒归哪一类，设置里分别开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoticeKind {
    /// 等你确认、回答问题，或者出错了。
    NeedsYou,
    /// 写完了、审完了。
    Done,
}

/// 要发的一条提醒。文案由各个渠道按 `state` 写。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notice {
    pub task: u64,
    pub state: TaskState,
    pub kind: NoticeKind,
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
}

/// 记着每个任务的状态，看出该提醒的变化。
#[derive(Debug, Default)]
pub struct Watcher {
    tasks: HashMap<u64, Track>,
}

impl Watcher {
    /// Reset the baseline when off so re-enabling never replays old reminders.
    pub fn observe_enabled(&mut self, enabled: bool, now: u64, tasks: &[(u64, TaskState)]) -> Vec<Notice> {
        if enabled {
            self.observe(now, tasks)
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
        self.tasks.retain(|id, _| tasks.iter().any(|(t, _)| t == id));
        let mut notices = Vec::new();
        for &(id, state) in tasks {
            let Some(track) = self.tasks.get_mut(&id) else {
                // 第一次看到（刚打开 Duolo、刚建的任务）：记下来，不提醒。
                self.tasks.insert(id, Track { stable: state, pending: None, sent: HashMap::new() });
                continue;
            };
            if state == track.stable {
                track.pending = None;
                continue;
            }
            let since = match track.pending {
                Some((pending, since)) if pending == state => since,
                _ => {
                    track.pending = Some((state, now));
                    now
                }
            };
            if now.saturating_sub(since) < settle_ms(state) {
                continue;
            }
            let from = std::mem::replace(&mut track.stable, state);
            track.pending = None;
            let Some(kind) = notice_kind(from, state) else { continue };
            if track.sent.get(&kind).is_some_and(|&at| now.saturating_sub(at) < COOLDOWN_MS) {
                continue;
            }
            track.sent.insert(kind, now);
            notices.push(Notice { task: id, state, kind });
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

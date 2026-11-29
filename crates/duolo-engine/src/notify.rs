//! 系统通知的规则：任务的状态怎么变了才提醒用户，不依赖界面，桌面应用每次生成快照后调用。
//!
//! 输入是列表上显示的状态（[`TaskState`]，由 Agent 自己报告的状态和审阅结果推导，不认屏幕上的字）。
//! 要克制、不打扰：
//! - 状态要稳定一会儿才算数，短暂变化又回来（Agent 重绘、两次工具调用之间）不提醒；
//! - 只在"在干活"之后变成"等你处理 / 做完了 / 出错"时提醒，刚打开 Duolo 时已经是这样的不提醒；
//! - 用户正在看这个任务（窗口在前台、任务在右侧显示）时不提醒；
//! - 同一个任务的同一类提醒，短时间内只发一次。

use std::collections::HashMap;

use duolo_core::wire::TaskState;

/// 等你处理、出错要稳定多久才提醒（毫秒）。Agent 自己报告的状态很少抖动，等得短一些。
const SETTLE_ATTENTION_MS: u64 = 1_500;
/// 做完了要稳定多久才提醒（毫秒）：一轮里两次调用之间也可能短暂空闲。
const SETTLE_DONE_MS: u64 = 3_000;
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

/// 要发的一条提醒。文案由调用方按 `state` 翻译（`notify.<state>`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notice {
    pub task: u64,
    pub state: TaskState,
    pub kind: NoticeKind,
}

/// 这次判断时的环境。
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// 用户正在看的任务（窗口在前台时，右侧显示的那些）；窗口不在前台时为空。
    pub viewing: &'a [u64],
    /// 设置里开着"等你处理"。
    pub needs_you: bool,
    /// 设置里开着"做完了"。
    pub done: bool,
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
        (Reviewing, Passed | Issues | Reviewed) => Some(NoticeKind::Done),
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
    pub fn new() -> Self {
        Self::default()
    }

    /// 看一遍所有任务现在的状态（`now` 是单调递增的毫秒数），返回要发的提醒。
    /// 不在 `tasks` 里的任务（已经关了）忘掉。
    pub fn observe(&mut self, now: u64, tasks: &[(u64, TaskState)], cx: Context<'_>) -> Vec<Notice> {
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
            let enabled = match kind {
                NoticeKind::NeedsYou => cx.needs_you,
                NoticeKind::Done => cx.done,
            };
            if !enabled || cx.viewing.contains(&id) {
                continue;
            }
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

    const ALL: Context<'static> = Context { viewing: &[], needs_you: true, done: true };

    /// 按时间依次喂状态，收集发出的提醒。
    fn run(watcher: &mut Watcher, steps: &[(u64, TaskState)], cx: Context<'_>) -> Vec<(u64, TaskState)> {
        steps
            .iter()
            .flat_map(|&(at, state)| watcher.observe(at, &[(1, state)], cx))
            .map(|n| (n.task, n.state))
            .collect()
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
        let steps = timeline(&[(0, 5_000, Writing), (5_250, 7_000, Written)]);
        assert!(run(&mut w, &steps, ALL).is_empty(), "not settled yet");
        let steps = hold(7_250, 9_000, Written);
        assert_eq!(run(&mut w, &steps, ALL), vec![(1, Written)], "exactly once");
    }

    #[test]
    fn quick_work_on_a_new_task_is_announced() {
        let mut w = Watcher::new();
        // 刚建的任务：Agent 只干了两秒就做完了（"干活"还没稳定下来就变成了做完）。
        let steps = timeline(&[(0, 1_000, NotStarted), (1_250, 3_000, Writing), (3_250, 9_000, Written)]);
        assert_eq!(run(&mut w, &steps, ALL), vec![(1, Written)]);
    }

    #[test]
    fn asking_for_you_is_announced_quickly() {
        let mut w = Watcher::new();
        let steps = timeline(&[(0, 1_000, Writing), (1_250, 3_000, NeedsYou)]);
        let notices: Vec<_> = steps.iter().flat_map(|&(at, s)| w.observe(at, &[(1, s)], ALL)).collect();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, NoticeKind::NeedsYou);
    }

    #[test]
    fn flicker_is_ignored() {
        let mut w = Watcher::new();
        // 一轮里短暂空闲两秒又接着干，等你确认只闪了一下。
        let steps = timeline(&[
            (0, 2_000, Writing),
            (2_250, 4_000, Written),
            (4_250, 6_000, Writing),
            (6_250, 7_000, NeedsYou),
            (7_250, 9_000, Writing),
        ]);
        assert!(run(&mut w, &steps, ALL).is_empty());
    }

    #[test]
    fn what_was_already_there_at_startup_is_not_announced() {
        let mut w = Watcher::new();
        let steps = timeline(&[(0, 10_000, NeedsYou)]);
        assert!(run(&mut w, &steps, ALL).is_empty());
        // 刚建的任务也一样。
        assert!(w.observe(10_250, &[(1, NeedsYou), (2, Written)], ALL).is_empty());
    }

    #[test]
    fn only_transitions_out_of_work_count() {
        for (from, to, expected) in [
            (Writing, Written, Some(NoticeKind::Done)),
            (Reviewing, Passed, Some(NoticeKind::Done)),
            (Reviewing, Issues, Some(NoticeKind::Done)),
            (Reviewing, Reviewed, Some(NoticeKind::Done)),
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
    fn nothing_while_you_are_looking_at_the_task() {
        let mut w = Watcher::new();
        let viewing = Context { viewing: &[1], ..ALL };
        let steps = timeline(&[(0, 1_000, Writing), (1_250, 6_000, Written)]);
        assert!(run(&mut w, &steps, viewing).is_empty());
        // 看的是别的任务时照常提醒。
        let mut w = Watcher::new();
        let other = Context { viewing: &[2], ..ALL };
        assert_eq!(run(&mut w, &steps, other), vec![(1, Written)]);
    }

    #[test]
    fn each_kind_can_be_turned_off() {
        let steps = timeline(&[(0, 1_000, Writing), (1_250, 6_000, Written)]);
        let mut w = Watcher::new();
        assert!(run(&mut w, &steps, Context { done: false, ..ALL }).is_empty());
        let mut w = Watcher::new();
        assert_eq!(run(&mut w, &steps, Context { needs_you: false, ..ALL }), vec![(1, Written)]);

        let steps = timeline(&[(0, 1_000, Writing), (1_250, 6_000, NeedsYou)]);
        let mut w = Watcher::new();
        assert!(run(&mut w, &steps, Context { needs_you: false, ..ALL }).is_empty());
    }

    #[test]
    fn the_same_kind_is_not_repeated_within_the_cooldown() {
        let mut w = Watcher::new();
        let steps = timeline(&[
            (0, 1_000, Writing),
            (1_250, 6_000, Written),
            (6_250, 10_000, Writing),
            (10_250, 15_000, Written),
            // 等你确认是另一类，照常提醒。
            (15_250, 20_000, Writing),
            (20_250, 25_000, NeedsYou),
            // 过了冷却时间又做完了。
            (25_250, 80_000, Writing),
            (80_250, 85_000, Written),
        ]);
        assert_eq!(run(&mut w, &steps, ALL), vec![(1, Written), (1, NeedsYou), (1, Written)]);
    }

    #[test]
    fn closed_tasks_are_forgotten() {
        let mut w = Watcher::new();
        w.observe(0, &[(1, Writing)], ALL);
        w.observe(250, &[], ALL);
        // 同一个编号再出现当作新任务，不提醒。
        assert!(w.observe(5_000, &[(1, Written)], ALL).is_empty());
        assert!(w.observe(10_000, &[(1, Written)], ALL).is_empty());
    }

    #[test]
    fn badge_counts_tasks_waiting_for_you() {
        assert_eq!(badge_count(&[(1, NeedsYou), (2, Writing), (3, NeedsYou), (4, Crashed)]), 2);
    }
}

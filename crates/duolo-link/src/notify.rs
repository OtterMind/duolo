//! 什么时候提醒手机（推送通知）。只看任务状态的变化，不碰网络，方便测试。
//!
//! 规则要克制：
//! - 只在任务变成"要你处理"（等你确认、审出问题、审阅失败、异常退出）或"做完了"（写完、审过）时提醒；
//! - 状态要稳定一会儿才算（Agent 界面重绘、写完马上开始审阅时，中间的状态不提醒）；
//! - 同一个任务一分钟内只提醒一次，同一个任务的同一种状态十分钟内只提醒一次；
//! - 刚启动时看到的状态不提醒（不然一开应用就收到一堆）。

use std::collections::HashMap;

use duolo_core::wire::{Notice, StateGroup, TaskState};
use duolo_core::TaskId;

/// "要你处理"的状态稳定多久才提醒（毫秒）。
pub const SETTLE_ATTENTION_MS: u64 = 3_000;
/// "做完了"稳定多久才提醒：写完常常马上开始审阅，等审完再说。
pub const SETTLE_DONE_MS: u64 = 10_000;
/// 同一个任务两次提醒至少隔多久。
pub const TASK_GAP_MS: u64 = 60_000;
/// 同一个任务的同一种状态多久内不重复提醒。
pub const REPEAT_GAP_MS: u64 = 10 * 60_000;

/// 推送里的标题、正文最多多少个字符：APNs、FCM 一条推送不到 4 KB，加密后还会大三分之一。
const MAX_TITLE: usize = 120;
const MAX_TEXT: usize = 240;

/// 截短标题和正文，免得超过推送的上限。
pub fn shorten(mut notice: Notice) -> Notice {
    fn cut(text: &mut String, max: usize) {
        if let Some((end, _)) = text.char_indices().nth(max) {
            text.truncate(end);
            text.push('…');
        }
    }
    cut(&mut notice.title, MAX_TITLE);
    cut(&mut notice.text, MAX_TEXT);
    notice
}

/// 这个状态值不值得提醒；值得时返回要稳定多久。
pub fn settle_time(state: TaskState) -> Option<u64> {
    match state {
        TaskState::Writing | TaskState::Reviewing | TaskState::Ended | TaskState::NotStarted => None,
        s if s.group() == StateGroup::Attention => Some(SETTLE_ATTENTION_MS),
        _ => Some(SETTLE_DONE_MS),
    }
}

#[derive(Debug, Clone)]
struct Seen {
    state: TaskState,
    /// 进入这个状态的时间。
    since: u64,
    /// 这个状态还没决定提不提醒。
    pending: bool,
    /// 上次提醒的状态和时间。
    sent: Option<(TaskState, u64)>,
}

/// 跟着任务状态，决定哪些要提醒。
#[derive(Debug, Default)]
pub struct Watch {
    tasks: HashMap<TaskId, Seen>,
    started: bool,
}

impl Watch {
    /// 看一眼现在的状态（`now` 是 Unix 毫秒），返回该提醒的任务和状态。没有的任务忘掉。
    pub fn observe(&mut self, tasks: &[(TaskId, TaskState)], now: u64) -> Vec<(TaskId, TaskState)> {
        let first = !self.started;
        self.started = true;
        self.tasks.retain(|id, _| tasks.iter().any(|(task, _)| task == id));
        let mut due = Vec::new();
        for &(id, state) in tasks {
            let seen = self.tasks.entry(id).or_insert(Seen { state, since: now, pending: !first, sent: None });
            if seen.state != state {
                *seen = Seen { state, since: now, pending: true, sent: seen.sent };
            }
            if !seen.pending {
                continue;
            }
            let Some(settle) = settle_time(state) else {
                seen.pending = false;
                continue;
            };
            if now.saturating_sub(seen.since) < settle {
                continue;
            }
            seen.pending = false;
            let quiet = match seen.sent {
                None => true,
                Some((last, at)) => {
                    let gap = now.saturating_sub(at);
                    gap >= TASK_GAP_MS && (last != state || gap >= REPEAT_GAP_MS)
                }
            };
            if quiet {
                seen.sent = Some((state, now));
                due.push((id, state));
            }
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: TaskId = TaskId(1);

    fn run(watch: &mut Watch, state: TaskState, at: u64) -> Vec<(TaskId, TaskState)> {
        watch.observe(&[(T, state)], at)
    }

    #[test]
    fn shortens_long_text_to_fit_a_push() {
        let notice = Notice {
            task: T,
            project: "shop".into(),
            title: "t".repeat(500),
            untitled: false,
            state: TaskState::NeedsYou,
            issues: 0,
            text: "字".repeat(1_000),
        };
        let short = shorten(notice);
        assert_eq!(short.title.chars().count(), MAX_TITLE + 1);
        assert!(short.text.ends_with('…') && short.text.chars().count() == MAX_TEXT + 1);
        // 加密前不到 1 KB 多一点，服务器的上限是加密后 2 KB。
        let size = crate::desk::encode(duolo_core::wire::DesktopMessage::Notify(short)).len();
        assert!(size < 1_400, "{size}");
    }

    #[test]
    fn stays_quiet_at_startup() {
        let mut w = Watch::default();
        assert!(run(&mut w, TaskState::NeedsYou, 0).is_empty());
        assert!(run(&mut w, TaskState::NeedsYou, 60_000).is_empty());
    }

    #[test]
    fn notifies_once_the_state_settles() {
        let mut w = Watch::default();
        run(&mut w, TaskState::Writing, 0);
        assert!(run(&mut w, TaskState::NeedsYou, 1_000).is_empty());
        assert!(run(&mut w, TaskState::NeedsYou, 3_000).is_empty());
        assert_eq!(run(&mut w, TaskState::NeedsYou, 4_000), vec![(T, TaskState::NeedsYou)]);
        // 只提醒一次。
        assert!(run(&mut w, TaskState::NeedsYou, 5_000).is_empty());
    }

    #[test]
    fn ignores_flicker_and_states_that_need_nothing() {
        let mut w = Watch::default();
        run(&mut w, TaskState::Writing, 0);
        // 答得很快：还没稳定就回到写代码。
        run(&mut w, TaskState::NeedsYou, 1_000);
        assert!(run(&mut w, TaskState::Writing, 2_000).is_empty());
        assert!(run(&mut w, TaskState::Writing, 60_000).is_empty());
        // 写完马上开始审阅：写完不提醒，审完才提醒。
        run(&mut w, TaskState::Written, 61_000);
        assert!(run(&mut w, TaskState::Reviewing, 65_000).is_empty());
        run(&mut w, TaskState::Passed, 120_000);
        assert!(run(&mut w, TaskState::Passed, 125_000).is_empty());
        assert_eq!(run(&mut w, TaskState::Passed, 130_000), vec![(T, TaskState::Passed)]);
        assert!(run(&mut w, TaskState::Ended, 300_000).is_empty());
    }

    #[test]
    fn spaces_out_notifications_for_the_same_task() {
        let mut w = Watch::default();
        run(&mut w, TaskState::Writing, 0);
        run(&mut w, TaskState::NeedsYou, 1_000);
        assert_eq!(run(&mut w, TaskState::NeedsYou, 4_000).len(), 1);
        // 一分钟内又要确认一次：不提醒。
        run(&mut w, TaskState::Writing, 10_000);
        run(&mut w, TaskState::NeedsYou, 20_000);
        assert!(run(&mut w, TaskState::NeedsYou, 30_000).is_empty());
        // 过了一分钟、换了状态：提醒。
        run(&mut w, TaskState::Crashed, 100_000);
        assert_eq!(run(&mut w, TaskState::Crashed, 104_000), vec![(T, TaskState::Crashed)]);
        // 同一种状态十分钟内不重复。
        run(&mut w, TaskState::Writing, 200_000);
        run(&mut w, TaskState::Crashed, 300_000);
        assert!(run(&mut w, TaskState::Crashed, 304_000).is_empty());
        run(&mut w, TaskState::Writing, 800_000);
        run(&mut w, TaskState::Crashed, 900_000);
        assert_eq!(run(&mut w, TaskState::Crashed, 904_000).len(), 1);
    }

    #[test]
    fn new_tasks_count_and_closed_ones_are_forgotten() {
        let mut w = Watch::default();
        assert!(w.observe(&[], 0).is_empty());
        w.observe(&[(T, TaskState::Writing)], 1_000);
        assert_eq!(w.observe(&[(T, TaskState::Issues)], 2_000), vec![]);
        assert_eq!(w.observe(&[(T, TaskState::Issues)], 5_000), vec![(T, TaskState::Issues)]);
        w.observe(&[], 6_000);
        assert!(w.tasks.is_empty());
    }
}

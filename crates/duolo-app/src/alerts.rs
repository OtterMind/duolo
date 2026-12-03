//! 提醒：每次生成快照后按 `duolo_engine::notify` 的规则看出该提醒的变化，交给两个渠道——这里的系统通知
//! （`platform::notify`，用户正在看这个任务、设置里关了的不弹）和手机推送（`duolo_link`，手机开着应用时服务器不推）。
//! 还有 Dock 图标上的数字。点了通知打开 Duolo、切到那个任务（界面收 `open-task`）。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use duolo_core::wire::TaskState;
use duolo_core::Settings;
use duolo_engine::notify::{self, Notice, NoticeKind, Watcher};
use duolo_plugin_api::manifest::SoundEvent;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::view::{Role, Snapshot, TaskView};

/// 设置里的通知开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyPrefs {
    /// 等你确认、回答问题，或者出错了。
    pub needs_you: bool,
    /// 写完了、审完了。
    pub done: bool,
}

impl NotifyPrefs {
    /// 没有设置过时都开着。
    pub fn from_settings(settings: &Settings) -> Self {
        Self { needs_you: settings.notify_needs_you(), done: settings.notify_done() }
    }
}

#[derive(Debug)]
pub struct Alerts {
    watcher: Mutex<Watcher>,
    prefs: Mutex<NotifyPrefs>,
    /// 界面右侧显示的任务（并排时是几格）。
    viewing: Mutex<Vec<u64>>,
    /// 主窗口在前台。
    focused: AtomicBool,
    /// 图标上现在的数字；还没设过时是 `usize::MAX`。
    badge: AtomicUsize,
    started: Instant,
}

impl Alerts {
    pub fn new(prefs: NotifyPrefs) -> Self {
        Self {
            watcher: Mutex::new(Watcher::new()),
            prefs: Mutex::new(prefs),
            viewing: Mutex::new(Vec::new()),
            focused: AtomicBool::new(true),
            badge: AtomicUsize::new(usize::MAX),
            started: Instant::now(),
        }
    }

    pub fn prefs(&self) -> NotifyPrefs {
        *self.prefs.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn set_prefs(&self, prefs: NotifyPrefs) {
        *self.prefs.lock().unwrap_or_else(|p| p.into_inner()) = prefs;
    }

    pub fn set_viewing(&self, tasks: Vec<u64>) {
        *self.viewing.lock().unwrap_or_else(|p| p.into_inner()) = tasks;
    }

    pub fn set_focused(&self, focused: bool) {
        self.focused.store(focused, Ordering::Relaxed);
    }

    /// 看一遍新快照，返回该提醒的变化（两个渠道共用，见 [`Alerts::show`]）。
    /// 定时任务建的任务做完了不提醒：结果交给调度 bot，正常的进每天的汇总，有问题的 bot 会告诉你。
    pub fn observe(&self, snapshot: &Snapshot, enabled: bool) -> Vec<Notice> {
        let states: Vec<(u64, TaskState)> = tasks(snapshot).map(|t| (t.id, t.state)).collect();
        let now = self.started.elapsed().as_millis() as u64;
        let mut notices = self.watcher.lock().unwrap_or_else(|p| p.into_inner()).observe_enabled(enabled, now, &states);
        notices.retain(|n| {
            n.kind != NoticeKind::Done
                || tasks(snapshot).find(|t| t.id == n.task).is_none_or(|t| t.automation.is_none())
        });
        notices
    }

    /// 电脑上的渠道：发系统通知（用户正在看这个任务、设置里关了这一类的不发），更新图标上的数字。
    pub fn show(&self, app: &AppHandle, snapshot: &Snapshot, notices: &[Notice], enabled: bool) {
        // 窗口不在前台（隐藏、最小化、切到别的程序）时谁也没在看。
        let viewing = if self.focused.load(Ordering::Relaxed) {
            self.viewing.lock().map(|v| v.clone()).unwrap_or_default()
        } else {
            Vec::new()
        };
        let app_id = app.config().identifier.clone();
        let due = if enabled { due_here(notices, self.prefs(), &viewing) } else { Vec::new() };
        for notice in &due {
            let Some(task) = tasks(snapshot).find(|t| t.id == notice.task) else { continue };
            let title = if task.untitled { duolo_core::t("task.untitled") } else { task.title.clone() };
            crate::platform::notify(&app_id, task.id, &title, &body(task, notice.state));
        }
        // Plugin sounds play at the same moments; the UI picks the file and the volume.
        let events = sound_events(&due);
        if !events.is_empty() {
            let _ = app.emit("alert-sound", AlertSound { events });
        }
        let states: Vec<(u64, TaskState)> = tasks(snapshot).map(|t| (t.id, t.state)).collect();
        let count = if enabled { notify::badge_count(&states) } else { 0 };
        if self.badge.swap(count, Ordering::Relaxed) != count {
            if let Some(window) = app.get_webview_window("main") {
                crate::platform::set_badge(&window, count);
            }
        }
    }
}

/// What the UI hears on `alert-sound`.
#[derive(Debug, Clone, Serialize)]
struct AlertSound {
    events: Vec<SoundEvent>,
}

/// Notices this computer shows: the user turned that kind on, and isn't looking at the task right now.
fn due_here(notices: &[Notice], prefs: NotifyPrefs, viewing: &[u64]) -> Vec<Notice> {
    notices
        .iter()
        .filter(|n| match n.kind {
            NoticeKind::NeedsYou => prefs.needs_you,
            NoticeKind::Done => prefs.done,
        })
        .filter(|n| !viewing.contains(&n.task))
        .copied()
        .collect()
}

/// Which sound a notice plays: something broke, the task needs you, or it is done.
fn sound_event(notice: &Notice) -> SoundEvent {
    match (notice.kind, notice.state) {
        (_, TaskState::Crashed | TaskState::ReviewFailed) => SoundEvent::Failed,
        (NoticeKind::NeedsYou, _) => SoundEvent::NeedsYou,
        (NoticeKind::Done, _) => SoundEvent::Done,
    }
}

/// One sound per kind, even when several tasks change at once.
fn sound_events(notices: &[Notice]) -> Vec<SoundEvent> {
    let mut events = Vec::new();
    for event in notices.iter().map(sound_event) {
        if !events.contains(&event) {
            events.push(event);
        }
    }
    events
}

fn tasks(snapshot: &Snapshot) -> impl Iterator<Item = &TaskView> {
    snapshot.projects.iter().flat_map(|p| &p.tasks)
}

/// 通知的正文：谁、发生了什么。
fn body(task: &TaskView, state: TaskState) -> String {
    let writer = || task.agents.iter().find(|a| a.role == Role::Writer).map(|a| a.name.clone()).unwrap_or_default();
    let reviewer = task.reviewer.name.clone();
    let issues = task.review.as_ref().map_or(0, |r| r.issues).to_string();
    match state {
        TaskState::NeedsYou => duolo_core::tf("notify.needsYou", &[("agent", &writer())]),
        TaskState::Crashed => duolo_core::tf("notify.crashed", &[("agent", &writer())]),
        TaskState::Written => duolo_core::tf("notify.written", &[("agent", &writer())]),
        TaskState::Passed => duolo_core::tf("notify.passed", &[("agent", &reviewer)]),
        TaskState::Issues => duolo_core::tf("notify.issues", &[("agent", &reviewer), ("count", &issues)]),
        TaskState::ReviewFailed => duolo_core::tf("notify.reviewFailed", &[("agent", &reviewer)]),
        _ => duolo_core::tf("notify.reviewed", &[("agent", &reviewer)]),
    }
}

/// 点了通知：打开 Duolo，切到那个任务。
pub fn open_task(app: &AppHandle, task: u64) {
    crate::show_main_window(app);
    let _ = app.emit("open-task", task);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(task: u64, state: TaskState, kind: NoticeKind) -> Notice {
        Notice { task, state, kind }
    }

    #[test]
    fn shows_what_the_user_wants_and_is_not_looking_at() {
        let notices = [
            notice(1, TaskState::NeedsYou, NoticeKind::NeedsYou),
            notice(2, TaskState::Written, NoticeKind::Done),
            notice(3, TaskState::Passed, NoticeKind::Done),
        ];
        let all = NotifyPrefs { needs_you: true, done: true };
        let ids = |due: Vec<Notice>| due.iter().map(|n| n.task).collect::<Vec<_>>();
        assert_eq!(ids(due_here(&notices, all, &[])), [1, 2, 3]);
        assert_eq!(ids(due_here(&notices, all, &[2])), [1, 3], "not for the task on screen");
        assert_eq!(ids(due_here(&notices, NotifyPrefs { needs_you: true, done: false }, &[])), [1]);
        assert_eq!(ids(due_here(&notices, NotifyPrefs { needs_you: false, done: false }, &[])), Vec::<u64>::new());
    }

    #[test]
    fn picks_one_sound_per_kind() {
        assert_eq!(sound_event(&notice(1, TaskState::NeedsYou, NoticeKind::NeedsYou)), SoundEvent::NeedsYou);
        assert_eq!(sound_event(&notice(1, TaskState::Crashed, NoticeKind::NeedsYou)), SoundEvent::Failed);
        assert_eq!(sound_event(&notice(1, TaskState::ReviewFailed, NoticeKind::NeedsYou)), SoundEvent::Failed);
        assert_eq!(sound_event(&notice(1, TaskState::Issues, NoticeKind::Done)), SoundEvent::Done);
        let many = [
            notice(1, TaskState::Written, NoticeKind::Done),
            notice(2, TaskState::Passed, NoticeKind::Done),
            notice(3, TaskState::Crashed, NoticeKind::NeedsYou),
        ];
        assert_eq!(sound_events(&many), [SoundEvent::Done, SoundEvent::Failed]);
        assert_eq!(sound_events(&[]), []);
    }
}

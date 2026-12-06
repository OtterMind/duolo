//! Reminders. When to remind is a plugin's business (the built-in `duolo.notifications`, docs/builtin-plugins.md):
//! each snapshot, every task's state goes to plugins as `task_states`, and a plugin asks for a reminder with
//! `notify/task`. This module is the channels: a system notification here (`platform::notify`; not for the task
//! the user is looking at, and only the kinds turned on in settings), a push to the phone (`duolo_link`), a
//! sound, and the number a plugin puts on the icon. Clicking a notification opens that task (`open-task`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use duolo_core::wire::TaskState;
use duolo_core::{Settings, TaskId};
use duolo_host::live::{StatesReport, TaskStatus};
use duolo_plugin_api::manifest::SoundEvent;
use duolo_plugin_api::protocol::{NoticeKind, TaskStateEntry, TaskStates, TaskStatesKind};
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

/// A reminder a plugin asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notice {
    pub task: u64,
    pub state: TaskState,
    pub kind: NoticeKind,
}

#[derive(Debug)]
pub struct Alerts {
    /// Reminders plugins asked for since the last snapshot.
    pending: Mutex<Vec<Notice>>,
    /// The number each plugin puts on the icon; the icon shows the largest.
    badges: Mutex<BTreeMap<String, u32>>,
    prefs: Mutex<NotifyPrefs>,
    /// 界面右侧显示的任务（并排时是几格）。
    viewing: Mutex<Vec<u64>>,
    /// 主窗口在前台。
    focused: AtomicBool,
    /// 图标上现在的数字；还没设过时是 `usize::MAX`。
    badge: AtomicUsize,
}

impl Alerts {
    pub fn new(prefs: NotifyPrefs) -> Self {
        Self {
            pending: Mutex::new(Vec::new()),
            badges: Mutex::new(BTreeMap::new()),
            prefs: Mutex::new(prefs),
            viewing: Mutex::new(Vec::new()),
            focused: AtomicBool::new(true),
            badge: AtomicUsize::new(usize::MAX),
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

    /// A plugin asked for a reminder (`notify/task`); it goes out with the next snapshot.
    pub fn push(&self, notice: Notice) {
        self.pending.lock().unwrap_or_else(|p| p.into_inner()).push(notice);
    }

    /// The reminders asked for since the last call (both channels use them, see [`Alerts::show`]).
    pub fn take(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.pending.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// A plugin's number on the icon (`badge/set`); `None` when the plugin stopped.
    pub fn set_badge(&self, app: &AppHandle, plugin: &str, count: Option<u32>) {
        let count = {
            let mut badges = self.badges.lock().unwrap_or_else(|p| p.into_inner());
            match count {
                Some(count) => badges.insert(plugin.to_string(), count),
                None => badges.remove(plugin),
            };
            badges.values().copied().max().unwrap_or(0) as usize
        };
        if self.badge.swap(count, Ordering::Relaxed) != count {
            if let Some(window) = app.get_webview_window("main") {
                crate::platform::set_badge(&window, count);
            }
        }
    }

    /// The computer's channel: a system notification (not for the task the user is looking at, nor for kinds
    /// turned off in settings) and a sound.
    pub fn show(&self, app: &AppHandle, snapshot: &Snapshot, remote: &[(String, StatesReport)], notices: &[Notice]) {
        // 窗口不在前台（隐藏、最小化、切到别的程序）时谁也没在看。
        let viewing = if self.focused.load(Ordering::Relaxed) {
            self.viewing.lock().map(|v| v.clone()).unwrap_or_default()
        } else {
            Vec::new()
        };
        let app_id = app.config().identifier.clone();
        let due = due_here(notices, self.prefs(), &viewing);
        for notice in &due {
            let Some(task) = tasks(snapshot).find(|t| t.id == notice.task) else {
                // A remote host's task (a WSL distro's).
                if let Some((_, t)) = remote_task(remote, notice.task) {
                    let title = if t.untitled { duolo_core::t("task.untitled") } else { t.title.clone() };
                    let body = body_text(notice.state, &t.writer, &t.reviewer, t.issues);
                    crate::platform::notify(&app_id, notice.task, &title, &body);
                }
                continue;
            };
            if Some(task.id) == snapshot.bot {
                if let Some(text) = bot_waiting(snapshot).filter(|_| notice.state == TaskState::NeedsYou) {
                    crate::platform::notify(&app_id, task.id, &duolo_core::t("bot.name"), &text);
                    continue;
                }
            }
            let title = if task.untitled { duolo_core::t("task.untitled") } else { task.title.clone() };
            crate::platform::notify(&app_id, task.id, &title, &body(task, notice.state));
        }
        // Plugin sounds play at the same moments; the UI picks the file and the volume.
        let events = sound_events(&due);
        if !events.is_empty() {
            let _ = app.emit("alert-sound", AlertSound { events });
        }
    }
}

/// Every task's state, as the task list shows it, for plugins (`task_states`). Duolo Bot counts as waiting for you while
/// a plan waits for approval or it asks you to pick (see [`bot_waiting`]), so the usual reminders cover it.
pub fn task_states(snapshot: &Snapshot, remote: &[(String, StatesReport)], at: u64) -> TaskStates {
    let waiting = bot_waiting(snapshot).is_some();
    let mut tasks: Vec<TaskStateEntry> = tasks(snapshot)
        .map(|t| {
            let state = if waiting && Some(t.id) == snapshot.bot { TaskState::NeedsYou } else { t.state };
            TaskStateEntry { task: TaskId(t.id), state, automation: t.automation.is_some() }
        })
        .collect();
    // The remote hosts' tasks too, in the desktop's numbering, so the same reminders cover them.
    for (host, report) in remote {
        tasks.extend(report.tasks.iter().map(|t| TaskStateEntry {
            task: TaskId(duolo_host::hosts::remote_task(host, t.id)),
            state: t.state,
            automation: t.automation,
        }));
    }
    TaskStates { kind: TaskStatesKind::TaskStates, at, tasks }
}

/// A remote host's task by its number in the desktop's numbering.
fn remote_task(remote: &[(String, StatesReport)], task: u64) -> Option<(&str, &TaskStatus)> {
    remote.iter().find_map(|(host, report)| {
        report.tasks.iter().find(|t| duolo_host::hosts::remote_task(host, t.id) == task).map(|t| (host.as_str(), t))
    })
}

/// A push to the phone for a remote host's task.
pub fn remote_notice(remote: &[(String, StatesReport)], notice: &Notice) -> Option<duolo_core::wire::Notice> {
    let (host, t) = remote_task(remote, notice.task)?;
    Some(duolo_core::wire::Notice {
        task: TaskId(notice.task),
        project: duolo_host::hosts::remote_project(host, &t.project),
        title: t.title.clone(),
        untitled: t.untitled,
        state: notice.state,
        issues: t.issues,
        text: t.last.clone(),
    })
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

/// What Duolo Bot waits on you for, as a notification says it: the oldest plan to approve, or its question. Tasks it
/// dispatched that wait for you remind on their own.
pub fn bot_waiting(snapshot: &Snapshot) -> Option<String> {
    snapshot.bot?;
    if let Some(plan) = snapshot
        .plans
        .iter()
        .filter(|p| p.status == duolo_core::PlanStatus::Proposed && !p.direct)
        .min_by_key(|p| p.created_at)
    {
        return Some(duolo_core::tf("notify.botPlan", &[("title", &plan.title)]));
    }
    let ask = snapshot.bot_ask.as_ref()?;
    let question = if ask.question.is_empty() { ask.options.join(" / ") } else { ask.question.clone() };
    Some(duolo_core::tf("notify.botAsk", &[("question", &question)]))
}

fn tasks(snapshot: &Snapshot) -> impl Iterator<Item = &TaskView> {
    snapshot.projects.iter().flat_map(|p| &p.tasks)
}

/// 通知的正文：谁、发生了什么。
fn body(task: &TaskView, state: TaskState) -> String {
    let writer = task.agents.iter().find(|a| a.role == Role::Writer).map(|a| a.name.clone()).unwrap_or_default();
    let issues = task.review.as_ref().map_or(0, |r| r.issues);
    body_text(state, &writer, &task.reviewer.name, issues)
}

fn body_text(state: TaskState, writer: &str, reviewer: &str, issues: u32) -> String {
    let issues = issues.to_string();
    match state {
        TaskState::NeedsYou => duolo_core::tf("notify.needsYou", &[("agent", &writer)]),
        TaskState::Crashed => duolo_core::tf("notify.crashed", &[("agent", &writer)]),
        TaskState::Written => duolo_core::tf("notify.written", &[("agent", &writer)]),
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

    fn ubuntu() -> Vec<(String, StatesReport)> {
        let task = TaskStatus {
            id: 3,
            project: "shop".into(),
            title: "Fix the cart".into(),
            untitled: false,
            state: TaskState::NeedsYou,
            automation: false,
            issues: 0,
            writer: "W".into(),
            reviewer: "R".into(),
            last: "Run the tests?".into(),
        };
        vec![("wsl:Ubuntu".into(), StatesReport { tasks: vec![task], running: 0, needs_input: 1 })]
    }

    /// A WSL host's tasks get the same reminders: plugins see their states in the desktop's numbering, and a
    /// reminder for one becomes a phone push with its title and last words (Orca #57733: phones saw nothing of them).
    #[test]
    fn remote_tasks_are_reminded_too() {
        let id = duolo_host::hosts::remote_task("wsl:Ubuntu", 3);
        let snapshot = Snapshot {
            projects: vec![],
            projects_by_recent: false,
            automations: vec![],
            automations_project: None,
            bot: None,
            bot_project: None,
            dispatch: false,
            plans: vec![],
            bot_ask: None,
            running: 0,
            needs_input: 0,
        };
        let states = task_states(&snapshot, &ubuntu(), 1);
        assert!(states.tasks.iter().any(|t| t.task == TaskId(id) && t.state == TaskState::NeedsYou));
        let push = remote_notice(&ubuntu(), &notice(id, TaskState::NeedsYou, NoticeKind::NeedsYou)).unwrap();
        assert_eq!(push.task, TaskId(id));
        assert_eq!(push.project, duolo_host::hosts::remote_project("wsl:Ubuntu", "shop"));
        assert_eq!((push.title.as_str(), push.text.as_str()), ("Fix the cart", "Run the tests?"));
        assert_eq!(remote_notice(&ubuntu(), &notice(3, TaskState::NeedsYou, NoticeKind::NeedsYou)), None);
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

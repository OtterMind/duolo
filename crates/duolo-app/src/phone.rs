//! 手机端：把引擎接到 `duolo_link` 上。总览由这里按快照算出来，命令交给 `duolo_engine::ops::execute`。

use std::sync::atomic::{AtomicBool, Ordering};

use duolo_core::wire::{Notice, Overview, TaskState};
use duolo_core::{Command, CommandResult, TaskEvent, TaskId};
use duolo_engine::Engine;
use duolo_host::phone::PhoneView;
use tauri::{AppHandle, Manager};

use crate::view::Snapshot;
use crate::AppState;

pub struct AppHost {
    app: AppHandle,
    view: PhoneView,
    localhost: AtomicBool,
}

impl std::fmt::Debug for AppHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppHost")
    }
}

impl AppHost {
    pub fn new(app: AppHandle, settings: &duolo_core::Settings) -> Self {
        let localhost = AtomicBool::new(localhost_enabled(settings));
        Self { app, view: PhoneView::default(), localhost }
    }

    pub fn set_localhost(&self, on: bool) {
        self.localhost.store(on, Ordering::Relaxed);
    }

    fn state(&self) -> tauri::State<'_, AppState> {
        self.app.state::<AppState>()
    }

    /// This computer's overview, with the phone theme the desktop chose.
    pub fn overview(&self, engine: &mut Engine, snapshot: &Snapshot) -> Overview {
        let mut overview = self.view.overview(engine, snapshot);
        overview.theme = crate::phone_theme::current();
        overview
    }
}

/// 快照里每个任务的状态，给 `Link::watch` 判断要不要提醒手机。
/// 要提醒手机的任务写成通知：在等的提示、审阅的结论，或者最后一句话。
pub fn notices(engine: &mut Engine, snapshot: &Snapshot, due: &[crate::alerts::Notice]) -> Vec<Notice> {
    let mut out = Vec::new();
    for project in &snapshot.projects {
        for task in &project.tasks {
            let id = TaskId(task.id);
            let Some(state) = due.iter().find(|n| n.task == task.id).map(|n| n.state) else { continue };
            let digest = engine.digest(id);
            let review = task.review.as_ref();
            // Duolo Bot reminds you of a plan to approve or its question (see `alerts::bot_waiting`).
            let bot = (snapshot.bot == Some(task.id) && state == TaskState::NeedsYou)
                .then(|| crate::alerts::bot_waiting(snapshot))
                .flatten();
            if let Some(text) = bot {
                out.push(Notice {
                    task: id,
                    project: project.id.clone(),
                    title: duolo_core::t("bot.name"),
                    untitled: false,
                    state,
                    issues: 0,
                    text,
                });
                continue;
            }
            let text = match state {
                TaskState::NeedsYou => digest.prompt.as_ref().map(|(_, question, ..)| question.clone()),
                TaskState::Issues | TaskState::ReviewFailed | TaskState::Passed | TaskState::Reviewed => {
                    review.map(|r| r.summary.clone()).filter(|s| !s.is_empty())
                }
                _ => None,
            }
            .unwrap_or(digest.last);
            out.push(Notice {
                task: id,
                project: project.id.clone(),
                title: task.title.clone(),
                untitled: task.untitled,
                state,
                issues: review.map_or(0, |r| r.issues),
                text,
            });
        }
    }
    out
}

impl duolo_link::Host for AppHost {
    fn overview(&self) -> Overview {
        let state = self.state();
        let mut engine = state.engine();
        let snapshot = state.snapshot(&mut engine);
        self.overview(&mut engine, &snapshot)
    }

    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent> {
        self.state().engine().events_since(task, after).unwrap_or_default()
    }

    fn review(&self, task: TaskId) -> Option<(u64, String)> {
        let state = self.state();
        let engine = state.engine();
        let review = engine.state().task(task)?.review.clone()?;
        Some((review.finished_at * 1000, review.output))
    }

    fn execute(&self, id: &str, command: Command) -> CommandResult {
        duolo_engine::ops::execute_from(&self.state().engine, Some(id), command)
    }

    fn created_by(&self, id: &str) -> Option<TaskId> {
        duolo_engine::ops::created_by(&self.state().engine, id)
    }

    fn localhost_enabled(&self) -> bool {
        self.localhost.load(Ordering::Relaxed)
    }
}

/// 设置 → 手机 → 打开电脑上的网页：没设置过时开着（能配对的手机本来就能让 Agent 在这台电脑上运行命令，
/// 这个开关不多给权限，只是省得在手机上看不了开发服务器）。
pub fn localhost_enabled(settings: &duolo_core::Settings) -> bool {
    settings.phone_localhost()
}

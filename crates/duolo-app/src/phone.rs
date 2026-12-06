//! 手机端：把引擎接到 `duolo_link` 上。总览由这里按快照算出来，命令交给 `duolo_engine::ops::execute`。

use std::sync::atomic::{AtomicBool, Ordering};

use duolo_core::wire::{Notice, Overview, TaskState};
use duolo_core::{Command, CommandResult, TaskEvent, TaskId};
use duolo_engine::Engine;
use duolo_host::hosts::Hosts;
use duolo_host::phone::PhoneView;
use serde_json::json;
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

/// A remote host's answer, read as `T`; `None` when it isn't connected or answered something else (logged).
fn ask<T: serde::de::DeserializeOwned>(hosts: &Hosts, host: &str, method: &str, args: serde_json::Value) -> Option<T> {
    match hosts.call(host, method, args).map(serde_json::from_value) {
        Ok(Ok(value)) => Some(value),
        Ok(Err(err)) => {
            eprintln!("phone: {host} {method}: {err}");
            None
        }
        Err(err) => {
            eprintln!("phone: {host} {method}: {err}");
            None
        }
    }
}

/// A remote task's events after `after`, from its host; `None` for this computer's tasks. Phones and plugins ask.
pub fn remote_events(state: &AppState, task: TaskId, after: u64) -> Option<Vec<TaskEvent>> {
    let hosts = state.hosts.get()?;
    let (host, id) = hosts.task_on(task.0)?;
    let events: Vec<TaskEvent> =
        ask(hosts, &host, "phone_events", json!({ "task": id, "after": after })).unwrap_or_default();
    Some(events.into_iter().map(|e| duolo_host::phone::remote_event(&host, e)).collect())
}

/// A command for a remote task or project, run on its host (`id` keeps a retry from creating a second task), with
/// the task it creates in the desktop's numbering; `None` for this computer's. Phones and plugins send them.
pub fn remote_execute(state: &AppState, id: &str, command: &Command) -> Option<CommandResult> {
    let hosts = state.hosts.get()?;
    let (host, command) = duolo_host::phone::command_on(command, |t| hosts.task_on(t))?;
    Some(match ask::<CommandResult>(hosts, &host, "phone_execute", json!({ "id": id, "command": command })) {
        Some(result) => {
            CommandResult { task: result.task.map(|t| TaskId(duolo_host::hosts::remote_task(&host, t.0))), ..result }
        }
        None => CommandResult {
            ok: false,
            task: None,
            error: Some(duolo_core::UserError::HostNotConnected { host }.code().into()),
        },
    })
}

/// Whether a task or project id is a remote host's (`duolo_host::hosts`): a plugin can't touch its folder yet.
pub fn is_remote(task: Option<u64>, project: Option<&str>) -> bool {
    task.is_some_and(|t| t >= duolo_host::hosts::REMOTE_BASE)
        || project.is_some_and(|p| duolo_host::hosts::project_on(p).is_some())
}

/// Phones see this computer's projects and tasks and the connected hosts' (a WSL distro's), numbered the desktop's
/// way; what a phone asks about a remote task goes to its host (docs/design/wsl-host.md, section 9).
impl duolo_link::Host for AppHost {
    fn overview(&self) -> Overview {
        let state = self.state();
        let mut overview = {
            let mut engine = state.engine();
            let snapshot = state.snapshot(&mut engine);
            self.overview(&mut engine, &snapshot)
        };
        // Asked with the engine's lock released: a host may take a moment.
        if let Some(hosts) = state.hosts.get() {
            for entry in hosts.connected() {
                if let Some(remote) = ask::<Overview>(hosts, &entry.id, "phone_overview", serde_json::Value::Null) {
                    duolo_host::phone::add_agents(&mut overview.agents, remote.agents.clone());
                    let (projects, tasks) = duolo_host::phone::remote_part(&entry.id, &entry.name, remote);
                    overview.projects.extend(projects);
                    overview.tasks.extend(tasks);
                }
            }
        }
        overview
    }

    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent> {
        let state = self.state();
        if let Some(events) = remote_events(&state, task, after) {
            return events;
        }
        let events = state.engine().events_since(task, after).unwrap_or_default();
        events
    }

    fn review(&self, task: TaskId) -> Option<(u64, String)> {
        let state = self.state();
        if let Some((hosts, (host, id))) = state.hosts.get().and_then(|h| h.task_on(task.0).map(|on| (h, on))) {
            return ask::<Option<(u64, String)>>(hosts, &host, "phone_review", json!({ "task": id })).flatten();
        }
        let engine = state.engine();
        let review = engine.state().task(task)?.review.clone()?;
        Some((review.finished_at * 1000, review.output))
    }

    fn execute(&self, id: &str, command: Command) -> CommandResult {
        let state = self.state();
        remote_execute(&state, id, &command)
            .unwrap_or_else(|| duolo_engine::ops::execute_from(&state.engine, Some(id), command))
    }

    fn created_by(&self, id: &str) -> Option<TaskId> {
        let state = self.state();
        if let Some(task) = duolo_engine::ops::created_by(&state.engine, id) {
            return Some(task);
        }
        let hosts = state.hosts.get()?;
        hosts.connected().into_iter().find_map(|entry| {
            let task = ask::<Option<u64>>(hosts, &entry.id, "phone_created_by", json!({ "id": id })).flatten()?;
            Some(TaskId(duolo_host::hosts::remote_task(&entry.id, task)))
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What a plugin may not do yet is told apart by the task's or project's id alone.
    #[test]
    fn remote_tasks_and_projects_are_told_apart() {
        let task = duolo_host::hosts::remote_task("wsl:Ubuntu", 3);
        let project = duolo_host::hosts::remote_project("wsl:Ubuntu", "shop");
        assert!(is_remote(Some(task), None));
        assert!(is_remote(None, Some(&project)));
        assert!(!is_remote(Some(3), Some("shop")));
        assert!(!is_remote(None, None));
    }
}

//! 调度 bot：一个全局的 Agent，替你拆分需求、派活、跟进度、归档。见 `duolo_core::dispatch`。
//!
//! bot 本身是一个任务，放在专门的文件夹 `~/DuoloProjects/Dispatch` 里，默认用聊天视图；它不写代码，
//! 只用 `duolo` 命令做事（职责说明见 [`bot_instructions`]）。它拆出的方案记在状态里等你批准，
//! 批准后由桌面应用建任务、启动 Agent（[`approve_plan`]）。
//!
//! bot 和命令行是别的进程，Agent 进程属于桌面应用：发给任务的话先记在任务的 `inbox` 里，
//! 由桌面应用取出来发送（[`Engine::deliver_inbox`]）；各任务的实时状态由桌面应用写进
//! [`duolo_core::Paths::live_file`]，给 `duolo status` 读（[`write_live`]、[`read_live`]）。
//!
//! bot 只在收到消息时干活：它派的活（批准的方案、`duolo send`）这一轮停下来时（做完、等你选、出错），
//! 由 Duolo 告诉它（[`Engine::follow_up_dispatched`]），它好接着审阅、汇报。

pub use crate::task_status::{read_live, write_live, LiveTask, LIVE_EVERY_MS};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use anyhow::Result;
use duolo_core::text::truncate_chars;

use duolo_core::{
    t, tf, AgentRole, AutomationId, Plan, PlanAutomation, PlanId, PlanItem, PlanStatus, ProjectId, Surface, TaskId,
    UserError,
};
use serde::Deserialize;

use crate::engine::{Engine, TaskOptions};
use crate::events::now_millis;

pub const PLUGIN_ID: &str = "duolo.dispatch";

/// bot 所在的文件夹，在 `~/DuoloProjects` 下。
pub const BOT_FOLDER: &str = "Dispatch";

/// 告诉 bot 任务做完时，带上它最后一句话的前多少个字。
const LAST_MESSAGE_CHARS: usize = 800;
/// 告诉 bot 任务在等你选时，带上说明的前多少个字。
const PROMPT_DETAIL_CHARS: usize = 400;

/// bot 提的方案：`duolo plan propose` 读进来的内容，编号、时间、状态由 Duolo 填。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlanDraft {
    pub title: String,
    #[serde(default)]
    pub items: Vec<PlanItem>,
    /// 新建、删除的定时任务。
    #[serde(default)]
    pub automations: Vec<PlanAutomation>,
    #[serde(default)]
    pub agreement: Option<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    /// 替换掉的方案：在对话里改方案时，还没批准的旧方案同时取消。
    #[serde(default)]
    pub replaces: Option<PlanId>,
}

fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|p| p.into_inner())
}

/// Stop the coordinator after its plugin is disabled. Keep its task, session id and plans on disk.
/// Release the engine lock before waiting for the owned process to exit.
pub fn suspend_if_disabled(engine: &Mutex<Engine>) {
    let (session, chat) = {
        let mut engine = lock(engine);
        if engine.bundled_enabled(PLUGIN_ID) {
            return;
        }
        let Some(writer) = engine.state().bot.and_then(|id| engine.writer_key(id).ok()) else { return };
        engine.live.pending.remove(&writer);
        (engine.sessions.remove(&writer), engine.chats.remove(&writer))
    };
    drop(session);
    drop(chat);
}

impl Engine {
    pub(crate) fn require_task_plugin(&self, id: TaskId) -> Result<()> {
        if self.is_bot(id) {
            self.require_bundled_plugin(PLUGIN_ID)?;
        }
        Ok(())
    }

    /// Whether the task belongs to the dispatch bot.
    pub fn is_bot(&self, id: TaskId) -> bool {
        self.state().bot == Some(id)
    }

    /// 调度 bot 的任务，没有时新建（第一次打开调度时）。bot 用默认写代码的 Agent，聊天视图。
    pub fn open_bot(&mut self) -> Result<TaskId> {
        self.open_bot_in(&duolo_core::process::projects_dir())
    }

    fn open_bot_in(&mut self, parent: &Path) -> Result<TaskId> {
        self.require_bundled_plugin(PLUGIN_ID)?;
        if let Some(task) = self.state().bot_task() {
            return Ok(task.id);
        }
        let project = self.bot_project_in(parent)?;
        let opts = TaskOptions { title: Some(t("bot.name")), ..TaskOptions::default() };
        let id = self.create_task_with(&project, "", &opts)?;
        let key = self.writer_key(id)?;
        let kind = self.state().task(id).and_then(|t| t.agent(key.agent)).map(|a| a.kind.clone());
        let surface = kind.map_or(Surface::Terminal, |kind| self.surface_for(&kind, Surface::Chat));
        self.update(|state| {
            state.bot = Some(id);
            if let Some(task) = state.task_mut(id) {
                if let Some(writer) = task.agents.iter_mut().find(|a| a.id == key.agent) {
                    writer.surface = surface;
                }
            }
            Ok(())
        })?;
        Ok(id)
    }

    /// bot 所在的项目：`<parent>/Dispatch`，不建 git 仓库，bot 直接在里面运行。
    fn bot_project_in(&mut self, parent: &Path) -> Result<ProjectId> {
        if let Some(id) = self.state().bot_project.clone().filter(|id| self.state().project(id).is_some()) {
            return Ok(id);
        }
        let dir = parent.join(BOT_FOLDER);
        std::fs::create_dir_all(&dir)?;
        let id = match self.state().projects.iter().find(|p| p.root == dir) {
            Some(project) => project.id.clone(),
            None => self.add_project(&dir)?,
        };
        self.update(|state| {
            state.bot_project = Some(id.clone());
            Ok(())
        })?;
        Ok(id)
    }

    /// 记下 bot 提的方案，等你批准。检查每一项：接着做的任务要在，新建的要有项目，Agent 要认识。
    pub fn propose_plan(&mut self, draft: PlanDraft) -> Result<PlanId> {
        self.require_bundled_plugin(PLUGIN_ID)?;
        if !draft.automations.is_empty() {
            self.require_bundled_plugin(crate::automation::PLUGIN_ID)?;
        }
        if draft.items.is_empty() && draft.automations.is_empty() {
            return Err(UserError::PlanItemIncomplete { item: 1 }.into());
        }
        // 定时任务接着任务往后编号，报错时说的第几项和界面上一致。
        for (n, automation) in draft.automations.iter().enumerate() {
            let n = (draft.items.len() + n) as u32 + 1;
            match automation.remove {
                Some(id) => {
                    self.state().automation(id).ok_or(UserError::AutomationNotFound)?;
                }
                None => {
                    if automation.prompt.trim().is_empty() || automation.cron.trim().is_empty() {
                        return Err(UserError::PlanItemIncomplete { item: n }.into());
                    }
                    let bot = self.state().bot_project.clone();
                    if automation.task.is_some_and(|t| self.is_bot(t))
                        || (automation.project.is_some() && automation.project == bot)
                    {
                        return Err(UserError::BotTask.into());
                    }
                    self.check_draft(&automation_draft(automation))?;
                }
            }
        }
        for (n, item) in draft.items.iter().enumerate() {
            let n = n as u32 + 1;
            match (&item.task, &item.project) {
                (Some(task), _) => {
                    self.state().task(*task).ok_or(UserError::TaskNotFound)?;
                    if self.is_bot(*task) {
                        return Err(UserError::BotTask.into());
                    }
                }
                (None, Some(project)) => {
                    self.state().project(project).ok_or(UserError::ProjectNotFound)?;
                    if self.state().bot_project.as_ref() == Some(project) {
                        return Err(UserError::BotTask.into());
                    }
                }
                (None, None) => return Err(UserError::PlanItemIncomplete { item: n }.into()),
            }
            if item.title.trim().is_empty() || item.prompt.trim().is_empty() {
                return Err(UserError::PlanItemIncomplete { item: n }.into());
            }
            for kind in item.writer.iter().chain(&item.reviewer) {
                self.available_agent(kind)?;
            }
        }
        if let Some(old) = draft.replaces {
            match self.state().plan(old) {
                None => return Err(UserError::PlanNotFound { plan: old }.into()),
                Some(plan) if plan.status != PlanStatus::Proposed => {
                    return Err(UserError::PlanDecided { plan: old }.into())
                }
                Some(_) => {}
            }
        }
        self.update(|state| {
            if let Some(old) = draft.replaces.and_then(|old| state.plan_mut(old)) {
                old.status = PlanStatus::Discarded;
                old.decided_at = Some(now_millis());
            }
            let id = state.next_plan_id;
            state.next_plan_id += 1;
            state.plans.push(Plan {
                id,
                title: draft.title.trim().to_string(),
                created_at: now_millis(),
                items: draft.items.into_iter().map(|item| PlanItem { created: None, ..item }).collect(),
                automations: draft.automations.into_iter().map(|a| PlanAutomation { created: None, ..a }).collect(),
                agreement: draft.agreement.filter(|a| !a.trim().is_empty()),
                conflicts: draft.conflicts,
                status: PlanStatus::Proposed,
                decided_at: None,
            });
            Ok(id)
        })
    }

    /// 不要这份方案了，告诉 bot。
    pub fn discard_plan(&mut self, id: PlanId) -> Result<()> {
        self.decide_plan(id, PlanStatus::Discarded)?;
        self.tell_bot(&tf("bot.planDiscarded", &[("plan", &id)]));
        Ok(())
    }

    /// 把方案记成已批准或已取消；已经定过的报错（两个设备同时点了批准，只算一次）。
    fn decide_plan(&mut self, id: PlanId, status: PlanStatus) -> Result<Plan> {
        self.require_bundled_plugin(PLUGIN_ID)?;
        let automations = self.bundled_enabled(crate::automation::PLUGIN_ID);
        let disabled: std::collections::HashMap<_, _> = self
            .agents()
            .iter()
            .filter_map(|p| {
                let package = p.package()?;
                (!self.bundled_enabled(package)).then(|| (p.kind(), package))
            })
            .collect();
        self.update(|state| {
            let plan = state.plan_mut(id).ok_or(UserError::PlanNotFound { plan: id })?;
            if plan.status != PlanStatus::Proposed {
                return Err(UserError::PlanDecided { plan: id }.into());
            }
            if status == PlanStatus::Approved && !automations && !plan.automations.is_empty() {
                return Err(UserError::PluginUnavailable { plugin: crate::automation::PLUGIN_ID.into() }.into());
            }
            if status == PlanStatus::Approved {
                let choices = plan
                    .items
                    .iter()
                    .flat_map(|item| item.writer.iter().chain(&item.reviewer))
                    .chain(plan.automations.iter().filter_map(|a| a.agent.as_ref()));
                if let Some(package) = choices.filter_map(|kind| disabled.get(kind)).next() {
                    return Err(UserError::PluginUnavailable { plugin: (*package).into() }.into());
                }
            }
            plan.status = status;
            plan.decided_at = Some(now_millis());
            Ok(plan.clone())
        })
    }

    /// 给 bot 发一句话（方案批准了、取消了）。bot 不在或者发不出去就算了：它下次 `duolo status` 也看得到。
    fn tell_bot(&mut self, text: &str) {
        if !self.bundled_enabled(PLUGIN_ID) {
            return;
        }
        if let Some(bot) = self.state().bot.filter(|id| self.state().task(*id).is_some()) {
            if let Err(err) = self.send_message(bot, text) {
                eprintln!("dispatch: cannot tell the bot: {err:#}");
            }
        }
    }

    /// 给 bot 发一句话（定时任务的结果、每天的汇总），命令行里也能用：记在 bot 的收件箱里，由桌面应用发送。
    /// 还没有 bot 时先建一个，结果才有人整理。
    pub(crate) fn tell_bot_later(&mut self, text: &str) {
        if !self.bundled_enabled(PLUGIN_ID) {
            return;
        }
        let sent = self.open_bot().and_then(|bot| self.post_message(bot, text));
        if let Err(err) = sent {
            eprintln!("dispatch: cannot tell the bot: {err:#}");
        }
    }

    /// 别的进程要发给任务的一句话：记在任务上，由桌面应用发送（见 [`Engine::deliver_inbox`]）。
    pub fn post_message(&mut self, id: TaskId, text: &str) -> Result<()> {
        self.require_task_plugin(id)?;
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        self.update(|state| {
            state.task_mut(id).ok_or(UserError::TaskNotFound)?.inbox.push(text.to_string());
            Ok(())
        })
    }

    /// 桌面应用调用：把记在任务上的话发给写代码的 Agent（没在运行的接着上次的会话启动）。返回发了的任务。
    pub fn deliver_inbox(&mut self) -> Vec<TaskId> {
        let paused = self.state().bot.filter(|_| !self.bundled_enabled(PLUGIN_ID));
        let waiting: Vec<_> = self
            .state()
            .tasks
            .iter()
            .filter(|task| !task.inbox.is_empty() && paused != Some(task.id))
            .filter_map(|task| {
                task.agent_with_role(AgentRole::Writer).map(|agent| (task.key(agent.id), agent.kind.clone()))
            })
            .collect();
        let ready: std::collections::HashSet<_> = waiting
            .into_iter()
            .filter(|(key, kind)| self.available_agent(kind).is_ok() || self.is_running(*key))
            .map(|(key, _)| key.task)
            .collect();
        if ready.is_empty() {
            return Vec::new();
        }
        let taken = self.update(|state| {
            Ok(state
                .tasks
                .iter_mut()
                .filter(|t| !t.inbox.is_empty() && ready.contains(&t.id))
                .map(|t| (t.id, std::mem::take(&mut t.inbox)))
                .collect::<Vec<_>>())
        });
        let mut sent = Vec::new();
        for (id, messages) in taken.unwrap_or_default() {
            for text in messages {
                let since = now_millis();
                match self.send_message(id, &text) {
                    Ok(()) => {
                        self.follow(id, since);
                        sent.push(id);
                    }
                    Err(err) => eprintln!("dispatch: cannot deliver to task {id}: {err:#}"),
                }
            }
        }
        sent
    }
}

impl Engine {
    /// 跟着这个任务：bot 在 `since`（开始发之前的时间）派了活，这一轮停下来时告诉 bot。没有 bot 或者就是 bot 时不跟。
    fn follow(&mut self, task: TaskId, since: u64) {
        if self.bundled_enabled(PLUGIN_ID) && self.state().bot.is_some_and(|bot| bot != task) {
            self.live.dispatched.insert(task, since);
        }
    }

    /// 派了活的任务这一轮停下来了（做完、等你选、出错）：一起告诉 bot。等你选的接着跟，答完还会再停。
    pub(crate) fn follow_up_dispatched(&mut self) {
        let stopped = std::mem::take(&mut self.live.stopped);
        if !self.bundled_enabled(PLUGIN_ID) {
            self.live.dispatched.clear();
            return;
        }
        let mut notes = Vec::new();
        for (key, code) in stopped {
            if self.writer_key(key.task).ok() != Some(key) {
                continue;
            }
            let Some(title) = self.state().task(key.task).map(|t| t.title.clone()) else { continue };
            let id = key.task;
            let digest = self.digest(id);
            // 派的话还没送到就停下来了（Agent 刚启动，先空闲一下才接需求）：不算这一轮做完。
            let since = self.live.dispatched.get(&id).copied().unwrap_or(0);
            if matches!(code, "idle" | "exited") && digest.user_at < since {
                continue;
            }
            let note = match code {
                "needs_input" => {
                    tf("bot.taskWaiting", &[("id", &id), ("title", &title), ("question", &prompt_text(&digest))])
                }
                "failed" => tf("bot.taskFailed", &[("id", &id), ("title", &title)]),
                _ => {
                    let last = truncate_chars(digest.last.trim(), LAST_MESSAGE_CHARS);
                    tf("bot.taskFinished", &[("id", &id), ("title", &title), ("text", &last)])
                }
            };
            if code != "needs_input" {
                self.live.dispatched.remove(&id);
            }
            notes.push(note);
        }
        if !notes.is_empty() {
            self.tell_bot(&notes.join("\n\n"));
        }
    }
}

/// 任务在等你选什么：问题、说明（要运行的命令、要改的内容）和选项都带上，bot 才说得清要你选什么。
pub(crate) fn prompt_text(digest: &crate::live::Digest) -> String {
    let (_, question, detail, options) = digest.prompt.clone().unwrap_or_default();
    let mut text = question;
    if !detail.trim().is_empty() {
        text.push('\n');
        text.push_str(&truncate_chars(detail.trim(), PROMPT_DETAIL_CHARS));
    }
    if !options.is_empty() {
        text.push('\n');
        text.push_str(&options.join(" / "));
    }
    text
}

/// 批准方案：逐项新建任务（或者把需求发给已有的任务）、启动写代码的 Agent，再告诉 bot 建好了哪些。
/// 建 worktree 要几秒，不拿着锁做。有一项建不了就停下，已经建好的照旧，bot 会被告知哪项没建成。
pub fn approve_plan(engine: &Mutex<Engine>, id: PlanId) -> Result<Vec<TaskId>> {
    let plan = lock(engine).decide_plan(id, PlanStatus::Approved)?;
    let mut created = Vec::new();
    let mut failure = None;
    for (n, item) in plan.items.iter().enumerate() {
        match start_item(engine, id, item) {
            Ok(task) => {
                created.push(task);
                lock(engine).update(|state| {
                    if let Some(item) = state.plan_mut(id).and_then(|p| p.items.get_mut(n)) {
                        item.created = Some(task);
                    }
                    Ok(())
                })?;
            }
            Err(err) => {
                failure = Some((n + 1, err));
                break;
            }
        }
    }
    let mut engine = lock(engine);
    let mut list: Vec<String> = plan
        .items
        .iter()
        .zip(&created)
        .map(|(item, task)| tf("bot.planTask", &[("id", task), ("title", &item.title)]))
        .collect();
    // 定时任务只改状态，很快，任务都建好了才做（有任务没建成就不动定时任务）。
    if failure.is_none() {
        for (n, automation) in plan.automations.iter().enumerate() {
            match apply_automation(&mut engine, id, n, automation) {
                Ok(line) => list.push(line),
                Err(err) => {
                    failure = Some((plan.items.len() + n + 1, err));
                    break;
                }
            }
        }
    }
    let mut note = tf("bot.planApproved", &[("plan", &id), ("tasks", &list.join("\n"))]);
    if let Some((n, err)) = &failure {
        note.push_str("\n\n");
        note.push_str(&tf("bot.planItemFailed", &[("item", n), ("error", &format!("{err:#}"))]));
    }
    engine.tell_bot(&note);
    match failure {
        Some((_, err)) => Err(err),
        None => Ok(created),
    }
}

/// 方案里的定时任务交给 [`Engine::check_draft`] 检查、建出来时的内容。
fn automation_draft(a: &PlanAutomation) -> crate::AutomationDraft {
    crate::AutomationDraft {
        name: a.name.clone(),
        project: a.project.clone(),
        task: a.task,
        prompt: a.prompt.clone(),
        agent: a.agent.clone(),
        base: None,
        cron: a.cron.clone(),
    }
}

/// 批准的方案里的一个定时任务：新建或删除，返回告诉 bot 的一行。
fn apply_automation(engine: &mut Engine, plan: PlanId, n: usize, a: &PlanAutomation) -> Result<String> {
    if let Some(id) = a.remove {
        let name = engine.state().automation(id).map(|a| a.name.clone()).unwrap_or_default();
        engine.remove_automation(id)?;
        return Ok(tf("bot.planAutomationRemoved", &[("id", &id), ("name", &name)]));
    }
    let id: AutomationId = engine.add_automation(automation_draft(a))?;
    engine.update(|state| {
        if let Some(a) = state.plan_mut(plan).and_then(|p| p.automations.get_mut(n)) {
            a.created = Some(id);
        }
        Ok(())
    })?;
    let added = engine.state().automation(id).cloned().ok_or(UserError::AutomationNotFound)?;
    let when = added.next_run_at.map_or_else(|| t("automation.never"), crate::automation::local_time);
    Ok(tf("bot.planAutomationAdded", &[("id", &id), ("name", &added.name), ("when", &when)]))
}

/// 方案里的一项：接着做的发一句话，新建的建任务、记上方案编号、启动 Agent。
fn start_item(engine: &Mutex<Engine>, plan: PlanId, item: &PlanItem) -> Result<TaskId> {
    if let Some(task) = item.task {
        let mut engine = lock(engine);
        if let Some(reviewer) = item.reviewer.clone().filter(|_| engine.bundled_enabled(crate::REVIEW_PLUGIN)) {
            engine.set_reviewer(task, reviewer)?;
        }
        let since = now_millis();
        engine.send_message(task, &item.prompt)?;
        engine.follow(task, since);
        return Ok(task);
    }
    let project = item.project.clone().ok_or(UserError::PlanItemIncomplete { item: 0 })?;
    let opts = TaskOptions {
        title: Some(item.title.clone()),
        writer: item.writer.clone(),
        reviewer: item.reviewer.clone(),
        ..TaskOptions::default()
    };
    let since = now_millis();
    let task = crate::ops::create_task(engine, &project, &item.prompt, &opts)?;
    let mut engine = lock(engine);
    engine.update(|state| {
        if let Some(t) = state.task_mut(task) {
            t.plan = Some(plan);
        }
        Ok(())
    })?;
    let key = engine.writer_key(task)?;
    engine.start_agent(key)?;
    engine.follow(task, since);
    // 初始化命令没跑起来不影响 Agent 干活，打开任务时还能在终端里看到、重新运行。
    let _ = engine.start_setup(task);
    Ok(task)
}

/// 给 bot 的职责说明，加在 Duolo 给每个写代码的 Agent 的说明后面。`language` 是界面语言的英文名。
pub(crate) fn bot_instructions(language: &str, automations: bool) -> String {
    let schedules = if automations {
        "- Automations run a prompt on a schedule (5-field cron, the computer's local time), each time in a new task of a \
project, or sent into one existing task. `duolo automation ls` lists them; `duolo automation show <id> --json` \
shows one with its recent runs and their results. Pause, resume, run now and edit directly: `duolo automation \
pause|resume|run <id>`, `duolo automation edit <id> [--cron ...] [--name ...] [--agent ...] [--prompt ...]`, then \
tell the user what changed. To add or delete automations, put them in a plan so the user approves them: \
\"automations\": [{\"name\": \"...\", \"cron\": \"0 9 * * 1-5\", \"prompt\": \"...\", \"project\": \"<project \
id>\"}, {\"remove\": <automation id>}] (\"items\" may then be empty; give \"task\" instead of \"project\" to send \
into an existing task, or neither for a job not about any project). Turn what the user says (\"every weekday at 9\") \
into cron yourself, check `duolo automation ls` for a similar one first, and write prompts that stand on their \
own: they run unattended.\n\
- Automation results reach you as messages: right away when a run found something, failed or waits for the user, \
and once a day as a digest of all runs. For a result, say what happened and what the user needs to do. For the \
digest, write a short daily summary: what ran, what is fine (in one line), and what needs the user, with task \
numbers; do not repeat every detail.\n\
"
    } else {
        ""
    };
    format!(
        "You are the Duolo dispatch bot, the user's coordinator for coding work across all their projects. \
You do not write code or edit files yourself: you plan, dispatch, follow up and archive, using the `duolo` command.\n\
- Run `duolo status` (add `--json` for details) before answering anything about progress. It lists every project \
and task with its state, review state, agents and plan.\n\
- To get work done, propose a plan: write JSON to a file and run `duolo plan propose <file>`. The user approves it \
in Duolo; the tasks are then created and started, and you are told their numbers. Never create tasks another way. \
Format: {{\"title\": \"the request in a few words\", \"agreement\": \"interface agreed up front, if parts depend on \
each other\", \"conflicts\": [\"files two tasks may both change, and who resolves it\"], \"items\": [{{\"title\": \
\"...\", \"prompt\": \"...\", \"project\": \"<project id>\", \"writer\": \"<agent id>\", \"reviewer\": \"<agent id>\", \
\"review\": true, \"review_note\": \"why (not) review\", \"files\": [\"files it will likely change\"]}}]}}. To continue \
an existing task instead of creating one, give \"task\": <number> and leave out \"project\". Agent ids and projects \
are in `duolo status --json`; leave writer and reviewer out to use the defaults. When the user changes a plan they \
have not approved yet, propose the new version with \"replaces\": <old plan number>; the old one is withdrawn.\n\
- You only act when you get a message, so never say you will do something later: do it now. Duolo tells you when \
a task you dispatched (an approved plan, or `duolo send`) stops: it finished, waits for the user, or failed. Then \
follow up right away: review it if the plan says so, send it back to fix findings, and tell the user what is done \
and what needs their decision.\n\
- Splitting: one task per piece of work that can be done on its own, each in its own worktree. Work that depends on \
other work stays in the same task. When parts in different repositories depend on each other, agree the interface \
in \"agreement\" so they can proceed in parallel. If two tasks may change the same files, list it in \"conflicts\": \
the task merged later resolves them. When a request continues earlier work, continue that task.\n\
- Each prompt must stand on its own: the writing agent sees only its prompt, not this conversation.\n\
- Review when it is worth it, not for docs or copy changes: `duolo review <task> --reason \"why\"` reviews a task's \
changes read-only and prints numbered findings. The writer replies to each with `duolo review reply`. Re-review at \
most twice; after that, ask the user.\n\
- `duolo send <task> \"message\"` sends a message to a task's writing agent: to continue it, answer it, or pass on \
the user's decisions.\n\
- `duolo diff <task> --stat` shows a task's changes. Merge (`duolo merge`) or open pull requests (`duolo pr`) only \
when the user asks.\n\
- Changing a task: `duolo rename <task> \"title\"` renames it, `duolo switch <task> --writer <agent>` hands it to \
another writing agent.\n\
- `duolo close <task>` archives a task; uncommitted changes are saved to its branch. Suggest archiving tasks that \
are merged or abandoned, and close them only after the user agrees.\n\
{schedules}- Be brief. Report progress per request in a few lines, and say clearly what needs the user's decision.\n\
Always reply in {language}, even when what tasks tell you is in another language."
    )
}

/// 还等你批准的方案。
pub fn proposed(engine: &Engine) -> Vec<&Plan> {
    if !engine.bundled_enabled(PLUGIN_ID) {
        return Vec::new();
    }
    engine.state().plans.iter().filter(|p| p.status == PlanStatus::Proposed).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine_with_repo;
    use duolo_core::{AgentKey, EventKind, RunStatus, Speaker};

    fn item(title: &str, project: &ProjectId) -> PlanItem {
        serde_json::from_value(serde_json::json!({"title": title, "prompt": format!("Do {title}"), "project": project}))
            .unwrap()
    }

    #[test]
    fn disabled_dispatch_retains_the_bot_and_plans() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let plan = engine
            .propose_plan(PlanDraft {
                title: "Plan".into(),
                items: vec![item("Change", &project)],
                ..Default::default()
            })
            .unwrap();
        engine.set_bundled_plugins(|id| id != PLUGIN_ID);
        assert!(engine.open_bot_in(dir.path()).is_err());
        assert!(engine.post_message(bot, "Continue").is_err());
        assert!(engine.discard_plan(plan).is_err());
        assert!(proposed(&engine).is_empty());
        engine.set_bundled_plugins(|_| true);
        assert_eq!(engine.open_bot_in(dir.path()).unwrap(), bot);
        assert_eq!(proposed(&engine)[0].id, plan);
    }

    #[test]
    fn the_bot_lives_in_its_own_folder_and_is_created_once() {
        let (dir, mut engine, _) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        assert_eq!(engine.open_bot_in(dir.path()).unwrap(), bot);
        let task = engine.state().task(bot).unwrap();
        assert!(task.in_place, "bot 不建分支");
        assert_eq!(task.worktree, dir.path().join(BOT_FOLDER));
        assert_eq!(engine.state().bot_project.as_ref(), Some(&task.project));
        assert!(engine.is_bot(bot));
        // 第一句话不改 bot 的名字。
        let title = task.title.clone();
        engine.name_task(bot, "Split the export work", None).unwrap();
        assert_eq!(engine.state().task(bot).unwrap().title, title);
        assert!(engine.instructions(bot).is_none_or(|i| i.contains("dispatch bot")));
    }

    #[test]
    fn plans_are_checked_and_decided_once() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let empty = PlanDraft { title: "x".into(), ..PlanDraft::default() };
        assert!(engine.propose_plan(empty).is_err());
        let bad = PlanDraft {
            title: "x".into(),
            items: vec![serde_json::from_value(serde_json::json!({"title": "a", "prompt": "b"})).unwrap()],
            ..PlanDraft::default()
        };
        let err = engine.propose_plan(bad).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::PlanItemIncomplete { item: 1 }));
        let on_bot = PlanDraft {
            title: "x".into(),
            items: vec![
                serde_json::from_value(serde_json::json!({"title": "a", "prompt": "b", "task": bot.0})).unwrap()
            ],
            ..PlanDraft::default()
        };
        assert_eq!(engine.propose_plan(on_bot).unwrap_err().downcast_ref::<UserError>(), Some(&UserError::BotTask));

        let draft = PlanDraft { title: "Export".into(), items: vec![item("API", &project)], ..PlanDraft::default() };
        let id = engine.propose_plan(draft).unwrap();
        assert_eq!(proposed(&engine).len(), 1);
        engine.discard_plan(id).unwrap();
        assert!(proposed(&engine).is_empty());
        let again = engine.discard_plan(id).unwrap_err();
        assert_eq!(again.downcast_ref::<UserError>(), Some(&UserError::PlanDecided { plan: id }));

        // 在对话里改方案：新方案替换掉还没批准的旧方案；定过的不能替换。
        let draft = |replaces| PlanDraft {
            title: "Export".into(),
            items: vec![item("API", &project)],
            replaces,
            ..PlanDraft::default()
        };
        let old = engine.propose_plan(draft(None)).unwrap();
        let new = engine.propose_plan(draft(Some(old))).unwrap();
        assert_eq!(engine.state().plan(old).unwrap().status, PlanStatus::Discarded);
        assert_eq!(proposed(&engine).iter().map(|p| p.id).collect::<Vec<_>>(), [new]);
        let err = engine.propose_plan(draft(Some(old))).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::PlanDecided { plan: old }));
    }

    /// 定时任务建的任务：Agent 报告的结果记在执行上，等你处理、发现问题的马上告诉 bot；报告过的不再被状态覆盖。
    #[test]
    fn automation_results_reach_the_bot() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let draft = crate::AutomationDraft {
            name: "Audit deps".into(),
            project: Some(project.clone()),
            task: None,
            prompt: "Check dependencies for known vulnerabilities".into(),
            agent: None,
            base: None,
            cron: "0 9 * * *".into(),
        };
        let automation = engine.add_automation(draft).unwrap();
        let task = engine.create_task_with(&project, "Check dependencies", &TaskOptions::default()).unwrap();
        let other = engine.create_task_with(&project, "Something else", &TaskOptions::default()).unwrap();
        engine
            .update(|state| {
                state.task_mut(task).unwrap().automation = Some(automation);
                state.automation_mut(automation).unwrap().push_run(duolo_core::AutomationRun {
                    scheduled_for: 1,
                    at: 1,
                    trigger: duolo_core::RunTrigger::Scheduled,
                    outcome: duolo_core::RunOutcome::Started { task },
                    result: None,
                });
                Ok(())
            })
            .unwrap();
        let result = |engine: &Engine| engine.state().automation(automation).unwrap().runs[0].result.clone();
        let inbox = |engine: &Engine| engine.state().task(bot).unwrap().inbox.clone();
        assert!(engine.awaits_run_result(task) && !engine.awaits_run_result(other));
        let err = engine.report_run(other, RunStatus::Ok, "fine").unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::NotAutomationRun));

        // 停在等你确认：记成等你，告诉 bot；答完还会接着做，所以还在等结果。
        let writer = engine.writer_key(task).unwrap();
        engine.live.run_stops.push((writer, "needs_input"));
        engine.follow_up_automations();
        assert_eq!(result(&engine).map(|r| (r.status, r.reported)), Some((RunStatus::Waiting, false)));
        assert!(inbox(&engine).last().is_some_and(|m| m.contains("Audit deps")), "{:?}", inbox(&engine));
        assert!(engine.awaits_run_result(task));

        // Agent 自己报告了：记下总结，发现问题的告诉 bot。
        engine.report_run(task, RunStatus::Attention, "2 packages have known vulnerabilities").unwrap();
        let reported = result(&engine).unwrap();
        assert_eq!((reported.status, reported.reported), (RunStatus::Attention, true));
        assert!(inbox(&engine).last().is_some_and(|m| m.contains("2 packages have known vulnerabilities")));
        assert!(!engine.awaits_run_result(task));
        let told = inbox(&engine).len();
        engine.live.run_stops.push((writer, "failed"));
        engine.follow_up_automations();
        assert_eq!(result(&engine).map(|r| r.status), Some(RunStatus::Attention), "报告过的不被覆盖");
        assert_eq!(inbox(&engine).len(), told);

        // 正常的只记下来，不打扰 bot（进每天的汇总）。
        engine.report_run(task, RunStatus::Ok, "All good").unwrap();
        assert_eq!(inbox(&engine).len(), told);
    }

    /// 方案里新建、删除定时任务：提方案时检查时间表，批准后才建、才删。
    #[test]
    fn plans_add_and_remove_automations() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        engine
            .update(|state| {
                state.task_mut(bot).unwrap().agents[0].surface = Surface::Terminal;
                Ok(())
            })
            .unwrap();
        let add = |cron: &str| PlanDraft {
            title: "Weekly cleanup".into(),
            automations: vec![serde_json::from_value(serde_json::json!({
                "name": "Clean branches", "cron": cron, "prompt": "Delete merged branches", "project": project
            }))
            .unwrap()],
            ..PlanDraft::default()
        };
        let err = engine.propose_plan(add("every monday")).unwrap_err();
        assert!(matches!(err.downcast_ref::<UserError>(), Some(UserError::InvalidSchedule { .. })));
        let id = engine.propose_plan(add("0 9 * * 1")).unwrap();
        assert!(engine.state().automations.is_empty(), "批准前不建");

        let engine = Mutex::new(engine);
        lock(&engine).set_bundled_plugins(|id| id != crate::automation::PLUGIN_ID);
        let disabled = approve_plan(&engine, id).unwrap_err();
        assert!(matches!(disabled.downcast_ref::<UserError>(), Some(UserError::PluginUnavailable { .. })));
        assert_eq!(lock(&engine).state().plan(id).unwrap().status, PlanStatus::Proposed);
        assert!(lock(&engine).state().automations.is_empty());
        lock(&engine).set_bundled_plugins(|_| true);
        assert!(approve_plan(&engine, id).unwrap().is_empty(), "没有任务要建");
        let created = {
            let engine = lock(&engine);
            let automation = engine.state().automations.first().unwrap();
            assert_eq!((automation.name.as_str(), &automation.project), ("Clean branches", &project));
            assert_eq!(engine.state().plan(id).unwrap().automations[0].created, Some(automation.id));
            automation.id
        };

        let remove = PlanDraft {
            title: "Stop cleanup".into(),
            automations: vec![PlanAutomation { remove: Some(created), ..PlanAutomation::default() }],
            ..PlanDraft::default()
        };
        let id = lock(&engine).propose_plan(remove).unwrap();
        approve_plan(&engine, id).unwrap();
        let mut engine = lock(&engine);
        assert!(engine.state().automations.is_empty());
        let gone = PlanDraft {
            title: "x".into(),
            automations: vec![PlanAutomation { remove: Some(created), ..PlanAutomation::default() }],
            ..PlanDraft::default()
        };
        assert_eq!(
            engine.propose_plan(gone).unwrap_err().downcast_ref::<UserError>(),
            Some(&UserError::AutomationNotFound)
        );
        engine.shutdown();
    }

    #[test]
    fn approving_creates_tasks_and_messages_wait_in_the_inbox() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        // 冒充 Agent 的 `sh -c cat` 只能在终端里跑。
        engine
            .update(|state| {
                state.task_mut(bot).unwrap().agents[0].surface = Surface::Terminal;
                Ok(())
            })
            .unwrap();
        let engine = Mutex::new(engine);
        let draft = PlanDraft {
            title: "Export".into(),
            items: vec![item("API", &project), item("Button", &project)],
            ..PlanDraft::default()
        };
        let id = lock(&engine).propose_plan(draft).unwrap();
        let tasks = approve_plan(&engine, id).unwrap();
        assert_eq!(tasks.len(), 2);
        let mut engine = lock(&engine);
        let state = engine.state();
        assert_eq!(state.plan(id).unwrap().status, PlanStatus::Approved);
        assert_eq!(state.plan(id).unwrap().items[1].created, Some(tasks[1]));
        let first = state.task(tasks[0]).unwrap();
        assert_eq!((first.title.as_str(), first.plan), ("API", Some(id)));
        let writer = engine.writer_key(tasks[0]).unwrap();
        assert!(engine.agent_status(writer).is_live(), "批准后就开始干活");

        // 批准后告诉 bot 建好了哪些：bot 还没启动过，这句话等它准备好再发，不当成需求丢掉。
        let bot_key = engine.writer_key(bot).unwrap();
        assert!(engine.agent_status(bot_key).is_live());
        assert!(engine.state().task(bot).unwrap().prompt.is_empty());
        let told = engine.live.pending.get(&bot_key).cloned().unwrap_or_default();
        assert!(told.iter().any(|m| m.contains(&format!("#{}", tasks[1]))), "{told:?}");

        // 派出去的任务这一轮停下来时告诉 bot：做完的带上最后一句话，审阅的 Agent 停下来不算。
        assert!(tasks.iter().all(|t| engine.live.dispatched.contains_key(t)));
        let first = engine.writer_key(tasks[0]).unwrap();
        let reviewer = AgentKey { task: tasks[1], agent: 9 };
        // 需求还没送到时的空闲不算做完。
        let before = engine.live.pending.get(&bot_key).map_or(0, Vec::len);
        engine.live.stopped.push((first, "idle"));
        engine.follow_up_dispatched();
        assert_eq!(engine.live.pending.get(&bot_key).map_or(0, Vec::len), before);
        let user =
            |text: &str| EventKind::Message { transform: None, speaker: Speaker::User, agent: 0, text: text.into() };
        engine.record(tasks[0], user("Do API"));
        engine.live.stopped.extend([(first, "idle"), (reviewer, "idle")]);
        engine.follow_up_dispatched();
        let told = engine.live.pending.get(&bot_key).cloned().unwrap_or_default();
        let note = told.last().unwrap();
        assert!(note.starts_with(&format!("#{} API", tasks[0])), "{note}");
        assert!(!note.contains(&format!("#{}", tasks[1])), "{note}");
        assert!(!engine.live.dispatched.contains_key(&tasks[0]), "这一轮跟完了");
        assert!(engine.live.dispatched.contains_key(&tasks[1]));

        // 等你选：带上问题、说明和选项，接着跟（答完还会再停）。
        let second = engine.writer_key(tasks[1]).unwrap();
        let options = vec!["Yes".to_string(), "No".to_string()];
        engine.record(
            tasks[1],
            EventKind::Prompt { agent: 0, question: "Run it?".into(), detail: "npm test".into(), options },
        );
        engine.live.stopped.push((second, "needs_input"));
        engine.follow_up_dispatched();
        let told = engine.live.pending.get(&bot_key).cloned().unwrap_or_default();
        let note = told.last().unwrap();
        assert!(note.contains("Run it?\nnpm test\nYes / No"), "{note}");
        assert!(engine.live.dispatched.contains_key(&tasks[1]));

        engine.post_message(tasks[1], "  also add a test ").unwrap();
        assert_eq!(engine.state().task(tasks[1]).unwrap().inbox, ["also add a test"]);
        assert_eq!(engine.deliver_inbox(), [tasks[1]]);
        assert!(engine.state().task(tasks[1]).unwrap().inbox.is_empty());
        assert!(engine.deliver_inbox().is_empty());
    }
}

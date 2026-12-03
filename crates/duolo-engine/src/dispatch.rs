//! 调度 bot：一个全局的 Agent，替你拆分需求、派活、跟进度、归档。见 `duolo_core::dispatch`。
//!
//! bot 本身是一个任务，放在专门的文件夹 `~/DuoloProjects/Dispatch` 里，默认用聊天视图；它不写代码，
//! 只用 `duolo` 命令做事（职责说明见 [`bot_instructions`]）。它拆出的方案记在状态里等你批准，
//! 批准后由桌面应用建任务、启动 Agent（[`approve_plan`]）。
//!
//! bot 和命令行是别的进程，Agent 进程属于桌面应用：发给任务的话先记在任务的 `inbox` 里，
//! 由桌面应用取出来发送（[`Engine::deliver_inbox`]）；各任务的实时状态由桌面应用写进
//! [`Paths::live_file`]，给 `duolo status` 读（[`write_live`]、[`read_live`]）。
//!
//! bot 只在收到消息时干活：它派的活（批准的方案、`duolo send`）这一轮停下来时（做完、等你选、出错），
//! 由 Duolo 告诉它（[`Engine::follow_up_dispatched`]），它好接着审阅、汇报。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use anyhow::Result;
use duolo_core::text::truncate_chars;
use duolo_core::wire::TaskState;
use duolo_core::{t, tf, Paths, Plan, PlanId, PlanItem, PlanStatus, ProjectId, Surface, TaskId, UserError};
use serde::{Deserialize, Serialize};

use crate::engine::{Engine, TaskOptions};
use crate::events::now_millis;

/// bot 所在的文件夹，在 `~/DuoloProjects` 下。
pub const BOT_FOLDER: &str = "Dispatch";

/// 告诉 bot 任务做完时，带上它最后一句话的前多少个字。
const LAST_MESSAGE_CHARS: usize = 800;
/// 告诉 bot 任务在等你选时，带上说明的前多少个字。
const PROMPT_DETAIL_CHARS: usize = 400;

/// 实时状态文件多久没更新就当桌面应用没开（它每 [`LIVE_EVERY_MS`] 写一次）。
const LIVE_STALE_MS: u64 = 10_000;
/// 桌面应用多久写一次实时状态。
pub const LIVE_EVERY_MS: u64 = 2_000;

/// bot 提的方案：`duolo plan propose` 读进来的内容，编号、时间、状态由 Duolo 填。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlanDraft {
    pub title: String,
    pub items: Vec<PlanItem>,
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

impl Engine {
    /// 这个任务是不是调度 bot。
    pub fn is_bot(&self, id: TaskId) -> bool {
        self.state().bot == Some(id)
    }

    /// 调度 bot 的任务，没有时新建（第一次打开调度时）。bot 用默认写代码的 Agent，聊天视图。
    pub fn open_bot(&mut self) -> Result<TaskId> {
        self.open_bot_in(&duolo_core::process::projects_dir())
    }

    fn open_bot_in(&mut self, parent: &Path) -> Result<TaskId> {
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
        if draft.items.is_empty() {
            return Err(UserError::PlanItemIncomplete { item: 1 }.into());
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
                self.agents().get(kind)?;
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
        self.update(|state| {
            let plan = state.plan_mut(id).ok_or(UserError::PlanNotFound { plan: id })?;
            if plan.status != PlanStatus::Proposed {
                return Err(UserError::PlanDecided { plan: id }.into());
            }
            plan.status = status;
            plan.decided_at = Some(now_millis());
            Ok(plan.clone())
        })
    }

    /// 给 bot 发一句话（方案批准了、取消了）。bot 不在或者发不出去就算了：它下次 `duolo status` 也看得到。
    fn tell_bot(&mut self, text: &str) {
        if let Some(bot) = self.state().bot.filter(|id| self.state().task(*id).is_some()) {
            if let Err(err) = self.send_message(bot, text) {
                eprintln!("dispatch: cannot tell the bot: {err:#}");
            }
        }
    }

    /// 别的进程要发给任务的一句话：记在任务上，由桌面应用发送（见 [`Engine::deliver_inbox`]）。
    pub fn post_message(&mut self, id: TaskId, text: &str) -> Result<()> {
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
        if self.state().tasks.iter().all(|t| t.inbox.is_empty()) {
            return Vec::new();
        }
        let taken = self.update(|state| {
            Ok(state
                .tasks
                .iter_mut()
                .filter(|t| !t.inbox.is_empty())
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
        if self.state().bot.is_some_and(|bot| bot != task) {
            self.live.dispatched.insert(task, since);
        }
    }

    /// 派了活的任务这一轮停下来了（做完、等你选、出错）：一起告诉 bot。等你选的接着跟，答完还会再停。
    pub(crate) fn follow_up_dispatched(&mut self) {
        let stopped = std::mem::take(&mut self.live.stopped);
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
                    // 问题、说明（要运行的命令、要改的内容）和选项都带上，bot 才说得清要你选什么。
                    let (_, question, detail, options) = digest.prompt.unwrap_or_default();
                    let mut text = question;
                    if !detail.trim().is_empty() {
                        text.push('\n');
                        text.push_str(&truncate_chars(detail.trim(), PROMPT_DETAIL_CHARS));
                    }
                    if !options.is_empty() {
                        text.push('\n');
                        text.push_str(&options.join(" / "));
                    }
                    tf("bot.taskWaiting", &[("id", &id), ("title", &title), ("question", &text)])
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
    let list: Vec<String> = plan
        .items
        .iter()
        .zip(&created)
        .map(|(item, task)| tf("bot.planTask", &[("id", task), ("title", &item.title)]))
        .collect();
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

/// 方案里的一项：接着做的发一句话，新建的建任务、记上方案编号、启动 Agent。
fn start_item(engine: &Mutex<Engine>, plan: PlanId, item: &PlanItem) -> Result<TaskId> {
    if let Some(task) = item.task {
        let mut engine = lock(engine);
        if let Some(reviewer) = item.reviewer.clone() {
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
pub(crate) fn bot_instructions(language: &str) -> String {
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
- `duolo close <task>` archives a task; uncommitted changes are saved to its branch. Suggest archiving tasks that \
are merged or abandoned, and close them only after the user agrees.\n\
- Be brief. Report progress per request in a few lines, and say clearly what needs the user's decision.\n\
Always reply in {language}, even when what tasks tell you is in another language."
    )
}

/// 桌面应用写下的一个任务的实时状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveTask {
    pub state: TaskState,
    /// 正在审阅。
    #[serde(default)]
    pub reviewing: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LiveFile {
    /// Unix 毫秒。
    at: u64,
    tasks: BTreeMap<u64, LiveTask>,
}

/// 桌面应用定时调用：写下各任务的实时状态。
pub fn write_live(paths: &Paths, tasks: impl IntoIterator<Item = (TaskId, LiveTask)>) -> Result<()> {
    let file = LiveFile { at: now_millis(), tasks: tasks.into_iter().map(|(id, live)| (id.0, live)).collect() };
    let path = paths.live_file();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&file)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// 读桌面应用写下的实时状态；桌面应用没开（文件太旧或者没有）时为 None。
pub fn read_live(paths: &Paths) -> Option<BTreeMap<TaskId, LiveTask>> {
    let file: LiveFile = serde_json::from_slice(&std::fs::read(paths.live_file()).ok()?).ok()?;
    if now_millis().saturating_sub(file.at) > LIVE_STALE_MS {
        return None;
    }
    Some(file.tasks.into_iter().map(|(id, live)| (TaskId(id), live)).collect())
}

/// 还等你批准的方案。
pub fn proposed(engine: &Engine) -> Vec<&Plan> {
    engine.state().plans.iter().filter(|p| p.status == PlanStatus::Proposed).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine_with_repo;
    use duolo_core::{AgentKey, EventKind, Speaker};

    fn item(title: &str, project: &ProjectId) -> PlanItem {
        serde_json::from_value(serde_json::json!({"title": title, "prompt": format!("Do {title}"), "project": project}))
            .unwrap()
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
        let user = |text: &str| EventKind::Message { speaker: Speaker::User, agent: 0, text: text.into() };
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

    #[test]
    fn live_states_are_read_only_while_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        assert!(read_live(&paths).is_none());
        let live = LiveTask { state: TaskState::Writing, reviewing: false };
        write_live(&paths, [(TaskId(3), live)]).unwrap();
        assert_eq!(read_live(&paths).unwrap()[&TaskId(3)], live);
        let old = serde_json::json!({"at": 1, "tasks": {}});
        std::fs::write(paths.live_file(), old.to_string()).unwrap();
        assert!(read_live(&paths).is_none(), "桌面应用没开");
    }
}

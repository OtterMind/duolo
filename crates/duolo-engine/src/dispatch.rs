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

pub use crate::task_status::{read_live, write_live, LiveTask, LiveWriter, LIVE_EVERY_MS};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Mutex;

use anyhow::Result;
use duolo_agent::{InstructionsVia, Plugin};
use duolo_core::store::save_bytes;
use duolo_core::text::{now_secs, truncate_chars};

use duolo_core::{
    t, tf, ActionOutcome, ActionStatus, AgentKey, AgentKind, AgentRole, AgentSpec, AutomationId, Departure, EventKind,
    Plan, PlanAction, PlanAutomation, PlanId, PlanItem, PlanStatus, ProjectId, Settings, Speaker, Surface, TaskEvent,
    TaskId, UserError,
};
use serde::Deserialize;

use crate::engine::{Engine, TaskOptions};
use crate::events::now_millis;

/// bot 所在的文件夹，在 `~/DuoloProjects` 下。
pub const BOT_FOLDER: &str = "Dispatch";

/// The file in the bot's folder with the end of its previous conversation (see [`Engine::new_bot_conversation`]).
pub const PREVIOUS_CONVERSATION: &str = "previous-conversation.md";
/// How many of the previous conversation's messages that file keeps, and how much of each.
const PREVIOUS_MESSAGES: usize = 40;
const PREVIOUS_MESSAGE_CHARS: usize = 2000;

/// The first line of an instructions file Duolo writes in the bot's folder, by which it knows the file for its own.
pub(crate) const BOT_FILE_MARK: &str = "<!-- Written by Duolo each time Duolo Bot starts: changes here are lost. -->";
/// Where a file of the user's by that name has the instructions: between these lines, which Duolo rewrites.
const BOT_BLOCK_BEGIN: &str = "<!-- duolo:begin (Duolo Bot's instructions, rewritten at each start) -->";
const BOT_BLOCK_END: &str = "<!-- duolo:end -->";
/// The file with Duolo Bot's instructions for an agent that takes them in none of its declared ways
/// ([`InstructionsVia::Message`]): the first message of each new session asks it to read them ([`BOT_BRIEF`]).
pub(crate) const BOT_BRIEF_FILE: &str = "duolo-bot.md";
/// That first message. It also opens a request the user sent along (after [`crate::handoff::REQUEST_INTRO`]);
/// without one, it ends with [`BOT_READY`].
pub(crate) const BOT_BRIEF: &str = "Read duolo-bot.md in this folder before anything else: it says who you are here \
and how you work (Duolo writes it at each start; don't edit it), and read it again whenever you are unsure what to do.";
const BOT_READY: &str = " Then reply with one short line that you are ready.";

/// 告诉 bot 任务做完时，带上它最后一句话的前多少个字。
const LAST_MESSAGE_CHARS: usize = 800;
/// 告诉 bot 任务在等你选时，带上说明的前多少个字。
const PROMPT_DETAIL_CHARS: usize = 400;

/// The span of Duolo's block in a file of the user's ([`BOT_BLOCK_BEGIN`] to [`BOT_BLOCK_END`]).
fn bot_block(text: &str) -> Option<(usize, usize)> {
    let start = text.find(BOT_BLOCK_BEGIN)?;
    let end = start + text[start..].find(BOT_BLOCK_END)? + BOT_BLOCK_END.len();
    Some((start, end))
}

/// What an instructions file holds once Duolo Bot's instructions (`text`) are in it: `whole` for none yet (`existing`)
/// or one of Duolo's, else the user's with `text` in Duolo's block, in place of the one there or added at its end.
fn with_bot_block(existing: Option<&str>, whole: &str, text: &str) -> String {
    let Some(existing) = existing.filter(|s| !s.contains(BOT_FILE_MARK)) else { return whole.to_string() };
    let block = format!("{BOT_BLOCK_BEGIN}\n{}\n{BOT_BLOCK_END}", text.trim_end());
    match bot_block(existing) {
        Some((start, end)) => format!("{}{block}{}", &existing[..start], &existing[end..]),
        None => format!("{}\n\n{block}\n", existing.trim_end()),
    }
}

/// `path` is a file in `folder` itself, not one a link leads out to (the file, or a folder on the way, being a link
/// elsewhere): what Duolo writes and removes stays in the bot's folder.
fn stays_in(folder: &Path, path: &Path) -> bool {
    let link = path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink());
    // The nearest folder on the way that exists, `folder` at worst.
    let near = path.ancestors().skip(1).find(|dir| dir.exists()).and_then(|dir| dir.canonicalize().ok());
    let folder = folder.canonicalize().ok();
    !link && near.zip(folder).is_some_and(|(near, folder)| near.starts_with(folder))
}

/// The messages but Duolo's asking the bot to read its instructions, which belongs to the session it went to.
pub(crate) fn without_bot_brief(messages: Vec<duolo_chat::Outgoing>) -> Vec<duolo_chat::Outgoing> {
    messages.into_iter().filter(|m| !m.text.starts_with(BOT_BRIEF)).collect()
}

/// A file of the user's without Duolo's block, when it has one.
fn without_bot_block(existing: &str) -> Option<String> {
    let (start, end) = bot_block(existing)?;
    Some(format!("{}{}", existing[..start].trim_end(), &existing[end..]))
}

/// bot 提的方案：`duolo plan propose` 读进来的内容，编号、时间、状态由 Duolo 填。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlanDraft {
    pub title: String,
    #[serde(default)]
    pub items: Vec<PlanItem>,
    /// 新建、删除的定时任务。
    #[serde(default)]
    pub automations: Vec<PlanAutomation>,
    /// Generic actions (see `crate::actions`).
    #[serde(default)]
    pub actions: Vec<PlanAction>,
    #[serde(default)]
    pub agreement: Option<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    /// 替换掉的方案：在对话里改方案时，还没批准的旧方案同时取消。
    #[serde(default)]
    pub replaces: Option<PlanId>,
    /// The bot wants the user to approve this one first (they asked to see it, or it is unsure), whatever the autonomy level.
    #[serde(default)]
    pub ask: bool,
}

/// A plan with this many new tasks, or one touching several projects, waits for approval at [`duolo_core::Autonomy::Auto`].
pub const BIG_PLAN_TASKS: usize = 3;

/// What became of a submitted plan: the part that starts right away and the part that waits for approval.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Submitted {
    pub started: Option<PlanId>,
    pub waiting: Option<PlanId>,
}

#[track_caller]
fn lock(engine: &Mutex<Engine>) -> crate::held::Held<'_> {
    crate::held::lock(engine)
}

/// Stop the coordinator after it was turned off in settings. Keep its task, session id and plans on disk.
/// Release the engine lock before waiting for the owned process to exit.
pub fn suspend_if_disabled(engine: &Mutex<Engine>) {
    let (session, chat) = {
        let mut engine = lock(engine);
        if engine.dispatch_enabled() {
            return;
        }
        let Some(writer) = engine.state().bot.and_then(|id| engine.writer_key(id).ok()) else { return };
        engine.live.pending.remove(&writer);
        engine.release_chat(writer);
        (engine.sessions.remove(&writer), engine.chats.remove(&writer))
    };
    drop(session);
    drop(chat);
}

impl Engine {
    pub(crate) fn require_task_plugin(&self, id: TaskId) -> Result<()> {
        if self.is_bot(id) {
            self.require_dispatch()?;
        }
        Ok(())
    }

    /// Whether the task belongs to the dispatch bot.
    pub fn is_bot(&self, id: TaskId) -> bool {
        self.state().bot == Some(id)
    }

    /// Duolo Bot's task, created when there is none (the first time it is opened). It runs on
    /// [`Engine::bot_agent`], in chat mode when that takes its instructions.
    pub fn open_bot(&mut self) -> Result<TaskId> {
        self.open_bot_in(&duolo_core::process::projects_dir())
    }

    pub(crate) fn open_bot_in(&mut self, parent: &Path) -> Result<TaskId> {
        self.require_dispatch()?;
        if let Some(task) = self.state().bot_task() {
            return Ok(task.id);
        }
        let project = self.bot_project_in(parent)?;
        let kind = self.bot_agent();
        let opts = TaskOptions { title: Some(t("bot.name")), writer: Some(kind.clone()), ..TaskOptions::default() };
        let id = self.create_task_with(&project, "", &opts)?;
        let key = self.writer_key(id)?;
        let surface = self.bot_surface(&kind);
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

    /// Starts Duolo Bot over in a new conversation: its agent stops and its next session starts fresh, and the end of
    /// this conversation goes to [`PREVIOUS_CONVERSATION`] for it to read when needed. Plans, tasks, follow-ups, wakes,
    /// what waits for the user and its notes live in Duolo's state and carry on (its instructions point it at
    /// `memory.md` and `duolo status`).
    pub fn new_bot_conversation(&mut self) -> Result<()> {
        self.require_dispatch()?;
        let bot = self.state().bot.filter(|id| self.state().task(*id).is_some()).ok_or(UserError::TaskNotFound)?;
        let key = self.writer_key(bot)?;
        self.save_previous_conversation(bot)?;
        let running = self.is_running(key);
        self.stop_agent(key);
        // What waited for this conversation goes with it (`chat_new_session` keeps it for the new one).
        self.live.pending.remove(&key);
        self.update(|state| {
            if let Some(agent) = state.task_mut(bot).and_then(|t| t.agent_mut(key.agent)) {
                agent.launched = false;
                agent.session = None;
                agent.resume_note = None;
                agent.prompt = None;
            }
            Ok(())
        })?;
        if running {
            self.record(bot, EventKind::Status { agent: key.agent, status: "exited".into() });
        }
        self.record(bot, EventKind::ConversationStarted);
        Ok(())
    }

    fn save_previous_conversation(&self, bot: TaskId) -> Result<()> {
        self.make_own_folder(bot)?;
        let folder = self.state().task(bot).map(|t| t.worktree.clone()).ok_or(UserError::TaskNotFound)?;
        let events = self.live.log.since(bot, 0)?;
        std::fs::write(folder.join(PREVIOUS_CONVERSATION), previous_conversation(&events))?;
        Ok(())
    }

    /// The agent a new Duolo Bot runs on: the one chosen in Settings → Duolo Bot, else the default writing agent
    /// when it can take the bot's instructions, else the first installed agent that can.
    pub fn bot_agent(&self) -> AgentKind {
        let chosen = Settings::load(&self.paths().settings_file()).unwrap_or_default().bot_agent;
        if let Some(kind) = chosen.filter(|kind| self.available_agent(kind).is_ok_and(Plugin::is_installed)) {
            return kind;
        }
        let writer = self.default_writer();
        let sure = |p: &Plugin| p.bot_surface().1 != InstructionsVia::Message;
        if self.available_agent(&writer).is_ok_and(|p| p.is_installed() && sure(p)) {
            return writer;
        }
        let available = self.available_agents();
        let found = available.iter().find(|p| p.known_installed() && sure(p)).map(|p| p.kind());
        found.unwrap_or(writer)
    }

    /// How Duolo Bot runs on `kind`: where its instructions get through best ([`Plugin::bot_surface`]).
    fn bot_surface(&self, kind: &AgentKind) -> Surface {
        let plugin = match self.state().bot {
            Some(bot) => self.plugin_in(bot, kind).ok(),
            None => self.agents.get(kind).ok(),
        };
        plugin.map_or_else(
            || self.surface_for(self.state().bot, kind, Surface::Chat),
            |p| self.surface_for(self.state().bot, kind, p.bot_surface().0),
        )
    }

    /// Runs Duolo Bot on `kind` from now on (Settings → Duolo Bot). A bot already there starts a new conversation
    /// on it, as [`Engine::new_bot_conversation`] does: the one so far goes to [`PREVIOUS_CONVERSATION`] and the
    /// agent before is retired. Plans, follow-ups and its notes carry on.
    pub fn set_bot_agent(&mut self, kind: AgentKind) -> Result<()> {
        self.require_dispatch()?;
        let plugin = self.available_agent(&kind)?;
        if !plugin.is_installed() {
            return Err(UserError::CommandNotFound { program: plugin.command().into() }.into());
        }
        let surface = self.bot_surface(&kind);
        let bot = self.state().bot.filter(|id| self.state().task(*id).is_some());
        let old = bot.map(|bot| self.writer_key(bot)).transpose()?;
        let current = |old: &AgentKey| self.state().task(old.task).and_then(|t| t.agent(old.agent)).map(|a| &a.kind);
        let moving = old.filter(|old| current(old) != Some(&kind));
        let save =
            |engine: &Self| Settings::update(&engine.paths().settings_file(), |s| s.bot_agent = Some(kind.clone()));
        let Some(old) = moving else { return save(self) };
        let bot = old.task;
        self.check_open(bot)?;
        self.save_previous_conversation(bot)?;
        let running = self.is_running(old);
        let departure = Departure { at: now_secs(), seq: self.live.log.last_seq(bot), commit: None };
        // Taking its place stops the old agent and hands what it had not sent yet to the new one (`Engine::adopt`).
        let next = self.replace_writer(bot, old.agent, departure, |t| {
            Ok(AgentSpec { surface, ..AgentSpec::new(t.next_agent_id(), kind.clone(), AgentRole::Writer) })
        })?;
        let key = AgentKey { task: bot, agent: next };
        save(self)?;
        if running {
            self.record(bot, EventKind::Status { agent: old.agent, status: "exited".into() });
        }
        self.record(bot, EventKind::WriterChanged { from: old.agent, to: next, kind: kind.0.clone() });
        self.record(bot, EventKind::ConversationStarted);
        // Drop the old session's request to read its instructions before starting the new one.
        let waiting: Vec<_> =
            [key, old].iter().filter_map(|k| self.live.pending.remove(k)).flat_map(without_bot_brief).collect();
        if !waiting.is_empty() {
            self.live.pending.insert(key, waiting);
        }
        // It is on the new agent now: one that cannot start shows that in the task, as a fresh session does.
        if running {
            if let Err(err) = self.start_agent(key) {
                eprintln!("cannot start Duolo Bot's new agent: {err:#}");
                duolo_core::errors::failed("bot.start", &err);
            }
        }
        Ok(())
    }

    /// Duolo Bot's folder is Duolo's own, so the bot's instructions (`text`) go there for an agent that gets them
    /// neither by its options (`passed`) nor as its session opens (in `chat` mode): into the file it reads
    /// (`instructions_file`), else into [`BOT_BRIEF_FILE`], which a new session is then asked to read first
    /// (returns true: the caller sends [`BOT_BRIEF`]). A file of the user's by that name keeps what they wrote, with
    /// the instructions in a block of Duolo's at its end. What was written there for another agent before is
    /// removed, so none reads it stale or twice. Nothing for another task, nor for the bot's terminals.
    pub(crate) fn prepare_bot_instructions(
        &self,
        key: AgentKey,
        plugin: &Plugin,
        chat: bool,
        text: Option<&str>,
        passed: bool,
    ) -> Result<bool> {
        let writer = self.state().task(key.task).and_then(|t| t.agent(key.agent)).map(|a| a.role);
        if !self.is_bot(key.task) || writer != Some(AgentRole::Writer) {
            return Ok(false);
        }
        let Some(folder) = self.state().task(key.task).map(|t| t.worktree.clone()) else { return Ok(false) };
        let meta = chat && matches!(plugin.instructions_via(true), InstructionsVia::Session | InstructionsVia::Meta);
        let via = text.filter(|_| !passed && !meta).map(|_| plugin.instructions_file().unwrap_or(BOT_BRIEF_FILE));
        if let (Some(name), Some(text)) = (via, text) {
            let marked = format!("{BOT_FILE_MARK}\n\n{text}");
            let whole = if name == BOT_BRIEF_FILE { marked } else { plugin.instructions_file_text(&marked) };
            let path = folder.join(name);
            // A file that can't be read (not UTF-8) is not taken for none and written over.
            let existing = match std::fs::read_to_string(&path) {
                Ok(existing) => Some(existing),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => return Err(err.into()),
            };
            let body = with_bot_block(existing.as_deref(), &format!("{}\n", whole.trim_end()), text);
            if stays_in(&folder, &path) {
                save_bytes(&path, body.as_bytes())?;
            }
        }
        let mut names: BTreeSet<&str> = self.agents.iter().filter_map(Plugin::instructions_file).collect();
        names.insert(BOT_BRIEF_FILE);
        for name in names.into_iter().filter(|name| via != Some(*name)) {
            let path = folder.join(name);
            let Ok(existing) = std::fs::read_to_string(&path) else { continue };
            if !stays_in(&folder, &path) {
                continue;
            }
            let _ = if existing.contains(BOT_FILE_MARK) {
                std::fs::remove_file(&path).map_err(anyhow::Error::from)
            } else {
                without_bot_block(&existing).map_or(Ok(()), |rest| save_bytes(&path, rest.as_bytes()))
            };
        }
        Ok(via == Some(BOT_BRIEF_FILE))
    }

    /// The first message of a new session of Duolo Bot's: [`BOT_BRIEF`] when `brief`, with the request the user
    /// sent along (`prompt`) after it. A resumed session gets it too, without a request, as the next message: the
    /// file is new at each start, and the session may have had its instructions another way.
    pub(crate) fn with_bot_brief(brief: bool, prompt: Option<String>) -> Option<String> {
        match brief {
            true if prompt.as_deref().is_none_or(|p| p.trim().is_empty()) => Some(format!("{BOT_BRIEF}{BOT_READY}")),
            true => crate::switch::with_request(Some(BOT_BRIEF.into()), prompt.as_deref().unwrap_or_default()),
            false => prompt,
        }
    }

    /// bot 所在的项目：`<parent>/Dispatch`，不建 git 仓库，bot 直接在里面运行。
    fn bot_project_in(&mut self, parent: &Path) -> Result<ProjectId> {
        if let Some(id) = self.state().bot_project.clone().filter(|id| self.state().project(id).is_some()) {
            return Ok(id);
        }
        let dir = parent.join(BOT_FOLDER);
        duolo_core::storage::make_dir(&dir)?;
        let id = match self.state().projects.iter().find(|p| duolo_core::paths::same_folder(&p.root, &dir)) {
            Some(project) => project.id.clone(),
            None => self.add_project(&dir)?,
        };
        self.update(|state| {
            state.bot_project = Some(id.clone());
            Ok(())
        })?;
        Ok(id)
    }

    /// Records the bot's plan to wait for approval, whatever the autonomy level (see [`Engine::submit_plan`]).
    pub fn propose_plan(&mut self, mut draft: PlanDraft) -> Result<PlanId> {
        self.check_plan(&mut draft, true)?;
        self.record_plan(draft, false, true)
    }

    /// Records the bot's plan and decides by the [`duolo_core::Autonomy`] setting what starts without approval. Tasks and automations start
    /// unless the level asks for this plan (or the bot did); actions whose risk needs approval are split off into a plan that waits.
    /// What starts is recorded approved and `starting`; the desktop app carries it out ([`start_pending`]).
    /// The autonomy level is the bot's: a plan not `by_bot` (another task's agent, the user's own terminal) waits for
    /// approval whatever the level, and is recorded [`Plan::by_others`](duolo_core::Plan::by_others).
    pub fn submit_plan(&mut self, mut draft: PlanDraft, by_bot: bool) -> Result<Submitted> {
        self.check_plan(&mut draft, by_bot)?;
        let settings = Settings::load(&self.paths().settings_file()).unwrap_or_default();
        if !by_bot || draft.ask || settings.bot_autonomy().asks_for_plan(self.is_big(&draft)) {
            return Ok(Submitted { started: None, waiting: Some(self.record_plan(draft, false, by_bot)?) });
        }
        let mut asked = Vec::new();
        for action in std::mem::take(&mut draft.actions) {
            let act = self.action(&action.kind)?;
            if act.mandatory_approval() || settings.needs_approval(act.risk()) {
                asked.push(action);
            } else {
                draft.actions.push(action);
            }
        }
        let rest = (!asked.is_empty()).then(|| PlanDraft {
            title: draft.title.clone(),
            actions: asked,
            replaces: None,
            ..PlanDraft::default()
        });
        let mut submitted = Submitted::default();
        if !(draft.items.is_empty() && draft.automations.is_empty() && draft.actions.is_empty()) {
            submitted.started = Some(self.record_plan(draft, true, true)?);
        } else if let Some(old) = draft.replaces {
            // Nothing starts, but the plan it replaces is still withdrawn: the waiting part takes its place.
            self.decide_plan(old, PlanStatus::Discarded, None)?;
        }
        if let Some(rest) = rest {
            submitted.waiting = Some(self.record_plan(rest, false, true)?);
        }
        Ok(submitted)
    }

    /// Big plans wait for approval at [`duolo_core::Autonomy::Auto`]: [`BIG_PLAN_TASKS`] new tasks or more, or work in more than one project.
    fn is_big(&self, draft: &PlanDraft) -> bool {
        let new = draft.items.iter().filter(|i| i.task.is_none()).count();
        let projects: std::collections::HashSet<_> = draft
            .items
            .iter()
            .filter_map(|i| match i.task {
                Some(task) => self.state().task(task).map(|t| t.project.clone()),
                None => i.project.clone(),
            })
            .collect();
        new >= BIG_PLAN_TASKS || projects.len() > 1
    }

    /// Checks each item of a plan: a continued task must exist, a new one needs a project, agents must be known. The bot may
    /// replace any waiting plan ("Change" on a plan asks the bot for the new version); anyone else only one not the bot's.
    fn check_plan(&mut self, draft: &mut PlanDraft, by_bot: bool) -> Result<()> {
        self.require_dispatch()?;
        if draft.items.is_empty() && draft.automations.is_empty() && draft.actions.is_empty() {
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
        // Actions follow tasks and automations; the kind must be known, and that kind checks its own params.
        for (n, action) in draft.actions.iter_mut().enumerate() {
            let n = (draft.items.len() + draft.automations.len() + n) as u32 + 1;
            if action.kind.trim().is_empty() {
                return Err(UserError::PlanItemIncomplete { item: n }.into());
            }
            self.action(&action.kind)?.prepare(self, &mut action.params)?;
        }
        if let Some(old) = draft.replaces {
            match self.state().plan(old) {
                None => return Err(UserError::PlanNotFound { plan: old }.into()),
                Some(plan) if plan.status != PlanStatus::Proposed => {
                    return Err(UserError::PlanDecided { plan: old }.into())
                }
                Some(plan) if !by_bot && !plan.by_others => return Err(UserError::PlanNotYours { plan: old }.into()),
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// Records a checked plan: waiting for approval, or (`auto`) approved and waiting for the desktop app to start it.
    fn record_plan(&mut self, draft: PlanDraft, auto: bool, by_bot: bool) -> Result<PlanId> {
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
                items: draft.items.into_iter().map(|item| PlanItem { created: None, skipped: false, ..item }).collect(),
                automations: draft
                    .automations
                    .into_iter()
                    .map(|a| PlanAutomation { created: None, skipped: false, ..a })
                    .collect(),
                actions: draft.actions.into_iter().map(|a| PlanAction { outcome: None, ..a }).collect(),
                direct: false,
                auto,
                starting: auto,
                by_others: !by_bot,
                agreement: draft.agreement.filter(|a| !a.trim().is_empty()),
                conflicts: draft.conflicts,
                status: if auto { PlanStatus::Approved } else { PlanStatus::Proposed },
                decided_at: auto.then(now_millis),
            });
            Ok(id)
        })
    }

    /// Records another process's answer (from 0) to the prompt `task`'s agent waits on now; the desktop app gives it
    /// ([`Engine::deliver_inbox`]). `promptChanged` when the agent waits on nothing or has fewer options.
    pub fn queue_answer(&mut self, task: TaskId, option: usize) -> Result<()> {
        self.state().task(task).ok_or(UserError::TaskNotFound)?;
        let crate::DigestPrompt { seq: prompt, options, .. } =
            self.digest(task).prompt.ok_or(UserError::PromptChanged)?;
        if option >= options.len() {
            return Err(UserError::PromptChanged.into());
        }
        self.update(|state| {
            let t = state.task_mut(task).ok_or(UserError::TaskNotFound)?;
            t.answers.retain(|a| a.prompt != prompt);
            t.answers.push(duolo_core::QueuedAnswer { option, prompt });
            Ok(())
        })
    }

    /// Gives the queued answers; one whose prompt is no longer the one waiting (you answered first) is dropped.
    fn deliver_answers(&mut self) {
        if self.state().tasks.iter().all(|t| t.answers.is_empty()) {
            return;
        }
        let taken = self.update(|state| {
            Ok(state
                .tasks
                .iter_mut()
                .filter(|t| !t.answers.is_empty())
                .map(|t| (t.id, std::mem::take(&mut t.answers)))
                .collect::<Vec<_>>())
        });
        for (id, answers) in taken.unwrap_or_default() {
            for a in answers {
                if let Err(err) = self.answer(id, a.option, Some(a.prompt)) {
                    eprintln!("dispatch: answer for task {id} not given: {err:#}");
                    duolo_core::errors::failed("bot.answer", &err);
                }
            }
        }
    }

    /// The bot asks you to pick one of a few options at the end of its last message (see [`duolo_core::BotAsk`]), and when it said
    /// it. Gone once you answer (your message comes last) or it says something else.
    pub fn bot_ask(&mut self) -> Option<(u64, duolo_core::BotAsk)> {
        let bot = self.state().bot.filter(|id| self.dispatch_enabled() && self.state().task(*id).is_some())?;
        let digest = self.digest(bot);
        if digest.last_from_user {
            return None;
        }
        duolo_core::BotAsk::parse(&digest.last).map(|ask| (digest.last_at, ask))
    }

    /// Discards a plan, and tells the bot when the plan was its own.
    pub fn discard_plan(&mut self, id: PlanId) -> Result<()> {
        let plan = self.decide_plan(id, PlanStatus::Discarded, None)?;
        if !plan.by_others {
            self.tell_bot(&tf("bot.planDiscarded", &[("plan", &id)]));
        }
        Ok(())
    }

    /// 把方案记成已批准或已取消；已经定过的报错（两个设备同时点了批准，只算一次）。
    /// On approval `selected` holds the ticked items (from 1: tasks, automations, actions); the rest are marked skipped. None means all.
    fn decide_plan(&mut self, id: PlanId, status: PlanStatus, selected: Option<&[u32]>) -> Result<Plan> {
        self.require_dispatch()?;
        let disabled: std::collections::HashMap<_, _> = self
            .agents()
            .iter()
            .filter_map(|p| {
                let package = p.package()?;
                (!self.package_enabled(package)).then(|| (p.kind(), package))
            })
            .collect();
        self.update(|state| {
            let plan = state.plan_mut(id).ok_or(UserError::PlanNotFound { plan: id })?;
            if plan.status != PlanStatus::Proposed {
                return Err(UserError::PlanDecided { plan: id }.into());
            }
            if status == PlanStatus::Approved {
                if let Some(selected) = selected {
                    skip_unselected(plan, selected);
                }
                let choices = plan
                    .items
                    .iter()
                    .filter(|item| !item.skipped)
                    .flat_map(|item| item.writer.iter().chain(&item.reviewer))
                    .chain(plan.automations.iter().filter(|a| !a.skipped).filter_map(|a| a.agent.as_ref()));
                if let Some(package) = choices.filter_map(|kind| disabled.get(kind)).next() {
                    return Err(UserError::PluginUnavailable { plugin: (*package).into() }.into());
                }
            }
            plan.status = status;
            plan.decided_at = Some(now_millis());
            Ok(plan.clone())
        })
    }

    /// Tells the bot something (a plan approved or discarded). No bot, or it can't be told: never mind, `duolo status`
    /// shows it too. One that doesn't run gets it with the messages left for it, which start it.
    fn tell_bot(&mut self, text: &str) {
        if !self.dispatch_enabled() {
            return;
        }
        if let Some(bot) = self.state().bot.filter(|id| self.state().task(*id).is_some()) {
            let told = match self.writer_key(bot).is_ok_and(|key| self.is_running(key)) {
                true => {
                    self.told_bot(bot, text);
                    self.send_message(bot, text)
                }
                false => self.post_message(bot, text, false),
            };
            if let Err(err) = told {
                eprintln!("dispatch: cannot tell the bot: {err:#}");
                duolo_core::errors::failed("bot.tell", &err);
            }
        }
    }

    /// 给 bot 发一句话（定时任务的结果、每天的汇总），命令行里也能用：记在 bot 的收件箱里，由桌面应用发送。
    /// 还没有 bot 时先建一个，结果才有人整理。
    pub(crate) fn tell_bot_later(&mut self, text: &str) {
        if !self.dispatch_enabled() {
            return;
        }
        let sent = self.open_bot().and_then(|bot| self.post_message(bot, text, false));
        if let Err(err) = sent {
            eprintln!("dispatch: cannot tell the bot: {err:#}");
            duolo_core::errors::failed("bot.tell", &err);
        }
    }

    /// A message another process sends a task: recorded on the task for the desktop app to send (see
    /// [`Engine::deliver_inbox`]). A message `by_bot` (`duolo send` run in the bot's task) is the bot dispatching work:
    /// Duolo follows the task for it.
    pub fn post_message(&mut self, id: TaskId, text: &str, by_bot: bool) -> Result<()> {
        self.require_task_plugin(id)?;
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        self.update(|state| {
            let task = state.task_mut(id).ok_or(UserError::TaskNotFound)?;
            // Older versions kept no sender: their messages count as not the bot's.
            task.inbox_by_bot.resize(task.inbox.len(), false);
            task.inbox.push(text.to_string());
            task.inbox_by_bot.push(by_bot);
            Ok(())
        })
    }

    /// The writers that messages left on their tasks can go to now ([`Engine::deliver_inbox`]).
    pub(crate) fn messaged(&self) -> Vec<AgentKey> {
        let waiting = |task: &&duolo_core::Task| !task.inbox.is_empty();
        if !self.state().tasks.iter().any(|task| waiting(&task)) {
            return Vec::new();
        }
        let paused = self.state().bot.filter(|_| !self.dispatch_enabled());
        let running = |key: &AgentKey| self.sessions.contains_key(key) || self.chats.contains_key(key);
        let writers = self.state().tasks.iter().filter(waiting).filter(|task| paused != Some(task.id));
        writers
            .filter_map(|task| task.agent_with_role(AgentRole::Writer).map(|agent| (task.key(agent.id), &agent.kind)))
            .filter(|(key, kind)| self.available_agent(kind).is_ok() || running(key))
            .map(|(key, _)| key)
            .collect()
    }

    /// Gives the messages left on tasks to their writers, starting those that don't run, on their last session.
    /// Returns the tasks that got theirs. With an engine others wait for: `ops::deliver_messages`.
    pub fn deliver_inbox(&mut self) -> Vec<TaskId> {
        self.deliver_answers();
        let ready: std::collections::HashSet<_> = self.messaged().into_iter().map(|key| key.task).collect();
        if ready.is_empty() {
            return Vec::new();
        }
        let taken = self.update(|state| {
            Ok(state
                .tasks
                .iter_mut()
                .filter(|t| !t.inbox.is_empty() && ready.contains(&t.id))
                .map(|t| (t.id, std::mem::take(&mut t.inbox), std::mem::take(&mut t.inbox_by_bot)))
                .collect::<Vec<_>>())
        });
        let mut sent = Vec::new();
        let bot = self.state().bot;
        for (id, messages, by_bot) in taken.unwrap_or_default() {
            let by_bot = by_bot.into_iter().chain(std::iter::repeat(false));
            for (text, by_bot) in messages.into_iter().zip(by_bot) {
                // What waited for the bot is Duolo's (follow-ups, summaries, patrols, reminders), not the user's.
                if Some(id) == bot {
                    self.told_bot(id, &text);
                }
                let since = now_millis();
                match self.send_message(id, &text) {
                    Ok(()) => {
                        // Only work the bot dispatched is followed up for it, not what an agent or the user sent.
                        if by_bot {
                            self.follow(id, since);
                        }
                        sent.push(id);
                    }
                    Err(err) => {
                        eprintln!("dispatch: cannot deliver to task {id}: {err:#}");
                        duolo_core::errors::failed("bot.deliver", &err);
                    }
                }
            }
        }
        sent
    }
}

/// How long a notice to the bot waits to come back from its transcript or chat before it is forgotten.
const NOTICE_KEPT_MS: u64 = 30 * 60 * 1000;

/// A message's words with its spacing evened out: a transcript may keep them with other line breaks than were sent.
fn words_of(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Engine {
    /// Remembers that Duolo told the bot `text` on its own, to record it as a notice when it comes back.
    fn told_bot(&mut self, bot: TaskId, text: &str) {
        let now = now_millis();
        let kept = self.live.notices.entry(bot).or_default();
        kept.retain(|(_, at)| now.saturating_sub(*at) < NOTICE_KEPT_MS);
        kept.push((words_of(text), now));
    }

    /// Whether `text`, coming back as the user's from a task's transcript or chat, is something Duolo told the bot on
    /// its own ([`Engine::told_bot`]); it is taken off the list then.
    pub(crate) fn take_notice(&mut self, task: TaskId, text: &str) -> bool {
        let Some(kept) = self.live.notices.get_mut(&task) else { return false };
        let words = words_of(text);
        let Some(i) = kept.iter().position(|(sent, _)| *sent == words) else { return false };
        kept.remove(i);
        true
    }

    /// Whether `text` is something Duolo told the bot on its own, still on its way (see [`Engine::take_notice`]).
    pub(crate) fn is_notice(&self, task: TaskId, text: &str) -> bool {
        let Some(kept) = self.live.notices.get(&task) else { return false };
        let words = words_of(text);
        kept.iter().any(|(sent, _)| *sent == words)
    }

    /// 跟着这个任务：bot 在 `since`（开始发之前的时间）派了活，这一轮停下来时告诉 bot。没有 bot 或者就是 bot 时不跟。
    fn follow(&mut self, task: TaskId, since: u64) {
        if self.dispatch_enabled() && self.state().bot.is_some_and(|bot| bot != task) {
            self.live.dispatched.insert(task, since);
        }
    }

    /// 派了活的任务这一轮停下来了（做完、等你选、出错）：一起告诉 bot。等你选的接着跟，答完还会再停。
    pub(crate) fn follow_up_dispatched(&mut self) {
        let stopped = std::mem::take(&mut self.live.stopped);
        if !self.dispatch_enabled() {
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

/// The last messages of the bot's current conversation (after its latest [`EventKind::ConversationStarted`]), for
/// [`PREVIOUS_CONVERSATION`].
fn previous_conversation(events: &[TaskEvent]) -> String {
    let start = events.iter().rposition(|e| e.kind == EventKind::ConversationStarted).map_or(0, |i| i + 1);
    let said: Vec<(Speaker, &str)> = events[start..]
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Message { speaker, text, .. } => Some((*speaker, text.as_str())),
            _ => None,
        })
        .collect();
    let mut out = String::from("# The end of the previous conversation\n");
    for (speaker, text) in &said[said.len().saturating_sub(PREVIOUS_MESSAGES)..] {
        let who = match speaker {
            Speaker::User => "User",
            Speaker::Agent => "You",
        };
        out.push_str(&format!("\n## {who}\n\n{}\n", truncate_chars(text.trim(), PREVIOUS_MESSAGE_CHARS)));
    }
    out
}

/// 任务在等你选什么：问题、说明（要运行的命令、要改的内容）和选项都带上，bot 才说得清要你选什么。
pub(crate) fn prompt_text(digest: &crate::live::Digest) -> String {
    let crate::DigestPrompt { question, detail, options, questions, .. } = digest.prompt.clone().unwrap_or_default();
    let mut text = question;
    if !detail.trim().is_empty() {
        text.push('\n');
        text.push_str(&truncate_chars(detail.trim(), PROMPT_DETAIL_CHARS));
    }
    if !options.is_empty() {
        text.push('\n');
        let numbered: Vec<String> = options.iter().enumerate().map(|(n, o)| format!("{}. {o}", n + 1)).collect();
        text.push_str(&numbered.join(" / "));
    }
    // A form: each question with its options (the first is already the headline when there is one).
    for (n, q) in questions.iter().enumerate() {
        if n > 0 || q.question != text {
            text.push('\n');
            text.push_str(&q.question);
        }
        if !q.options.is_empty() {
            text.push('\n');
            let labels: Vec<&str> = q.options.iter().map(|o| o.label.as_str()).collect();
            text.push_str(&labels.join(" / "));
        }
    }
    text
}

/// Marks unticked items as skipped (numbered from 1: tasks, automations, actions).
fn skip_unselected(plan: &mut Plan, selected: &[u32]) {
    let mut n = 0;
    let mut chosen = || {
        n += 1;
        selected.contains(&n)
    };
    for item in &mut plan.items {
        item.skipped = !chosen();
    }
    for automation in &mut plan.automations {
        automation.skipped = !chosen();
    }
    for action in &mut plan.actions {
        if !chosen() {
            action.outcome =
                Some(ActionOutcome { status: ActionStatus::Skipped, note: String::new(), at: now_millis() });
        }
    }
}

/// Approves a plan: creates each task (or sends the request to an existing one) and starts its coding agent, then automations and actions, and
/// finally tells the bot what was done. `selected` as in [`Engine::decide_plan`]. Worktrees and actions take seconds, so not under the lock.
/// A failed item doesn't stop the others (they're independent); only automations wait for every task to exist. Returns the created tasks,
/// or the first error when something failed, keeping what succeeded.
pub fn approve_plan(engine: &Mutex<Engine>, id: PlanId, selected: Option<&[u32]>) -> Result<Vec<TaskId>> {
    let plan = lock(engine).decide_plan(id, PlanStatus::Approved, selected)?;
    carry_out(engine, &plan)
}

/// Starts the plans the bot submitted that need no approval (`starting`). The desktop app calls this often: agents run in its
/// process. Each plan is claimed under the lock first, so two callers never start it twice.
pub fn start_pending(engine: &Mutex<Engine>) {
    loop {
        let claimed = {
            let mut engine = lock(engine);
            let Some(id) = engine.state().plans.iter().find(|p| p.starting).map(|p| p.id) else { return };
            engine.update(|state| {
                let plan = state.plan_mut(id).ok_or(UserError::PlanNotFound { plan: id })?;
                plan.starting = false;
                Ok(plan.clone())
            })
        };
        match claimed {
            Ok(plan) => {
                if let Err(err) = carry_out(engine, &plan) {
                    eprintln!("dispatch: plan {}: {err:#}", plan.id);
                    duolo_core::errors::failed("bot.plan", &err);
                }
            }
            Err(err) => {
                eprintln!("dispatch: cannot start a plan: {err:#}");
                duolo_core::errors::failed("bot.plan", &err);
                return;
            }
        }
    }
}

/// Carries out an approved plan; see [`approve_plan`].
fn carry_out(engine: &Mutex<Engine>, plan: &Plan) -> Result<Vec<TaskId>> {
    let id = plan.id;
    let mut created = Vec::new();
    let mut lines = Vec::new();
    let mut failures = Vec::new();
    for (n, item) in plan.items.iter().enumerate().filter(|(_, item)| !item.skipped) {
        match start_item(engine, plan, item) {
            Ok(task) => {
                created.push(task);
                lines.push(tf("bot.planTask", &[("id", &task), ("title", &item.title)]));
                lock(engine).update(|state| {
                    if let Some(item) = state.plan_mut(id).and_then(|p| p.items.get_mut(n)) {
                        item.created = Some(task);
                    }
                    Ok(())
                })?;
            }
            Err(err) => failures.push((n + 1, err)),
        }
    }
    // 定时任务只改状态，很快，任务都建好了才做（有任务没建成就不动定时任务）。
    if failures.is_empty() {
        let mut engine = lock(engine);
        for (n, automation) in plan.automations.iter().enumerate().filter(|(_, a)| !a.skipped) {
            match apply_automation(&mut engine, id, n, automation) {
                Ok(line) => lines.push(line),
                Err(err) => failures.push((plan.items.len() + n + 1, err)),
            }
        }
    }
    let first_action = plan.items.len() + plan.automations.len();
    for (n, action) in plan.actions.iter().enumerate().filter(|(_, a)| a.outcome.is_none()) {
        let outcome = crate::actions::perform(engine, action);
        match outcome.status {
            ActionStatus::Failed => {
                failures.push((first_action + n + 1, anyhow::anyhow!(outcome.note.clone())));
            }
            _ => lines.push(outcome.note.clone()),
        }
        lock(engine).update(|state| {
            if let Some(a) = state.plan_mut(id).and_then(|p| p.actions.get_mut(n)) {
                a.outcome = Some(outcome);
            }
            Ok(())
        })?;
    }
    let skipped = plan.items.iter().filter(|i| i.skipped).count()
        + plan.automations.iter().filter(|a| a.skipped).count()
        + plan.actions.iter().filter(|a| a.outcome.as_ref().is_some_and(|o| o.status == ActionStatus::Skipped)).count();
    let started = if plan.auto { "bot.planStarted" } else { "bot.planApproved" };
    let mut note = tf(started, &[("plan", &id), ("tasks", &lines.join("\n"))]);
    if skipped > 0 {
        note.push('\n');
        note.push_str(&tf("bot.planSkipped", &[("count", &skipped)]));
    }
    for (n, err) in &failures {
        note.push_str("\n\n");
        note.push_str(&tf("bot.planItemFailed", &[("item", n), ("error", &duolo_core::error::describe(err))]));
    }
    // Someone else's plan was approved by the user, who sees how it went; the bot did not dispatch it.
    if !plan.by_others {
        lock(engine).tell_bot(&note);
    }
    match failures.into_iter().next() {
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
        account: None,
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

/// One item of a plan: an existing task gets the request as a message; a new one is created, records the plan and starts
/// its agent. The bot follows the task when the plan is its own.
fn start_item(engine: &Mutex<Engine>, plan: &Plan, item: &PlanItem) -> Result<TaskId> {
    let follow = !plan.by_others;
    if let Some(task) = item.task {
        crate::ops::get_writer_ready(engine, task);
        let mut engine = lock(engine);
        if let Some(reviewer) = item.reviewer.clone() {
            engine.set_reviewer(task, reviewer)?;
        }
        let since = now_millis();
        engine.send_message(task, &item.prompt)?;
        if follow {
            engine.follow(task, since);
        }
        return Ok(task);
    }
    let project = item.project.clone().ok_or(UserError::PlanItemIncomplete { item: 0 })?;
    // The repositories it changes, by name: the first is the main one.
    let mut repos = repos_named(engine, &project, &item.repos)?.into_iter();
    let opts = TaskOptions {
        title: Some(item.title.clone()),
        writer: item.writer.clone(),
        reviewer: item.reviewer.clone(),
        repo: repos.next(),
        repos: repos.collect(),
        ..TaskOptions::default()
    };
    let since = now_millis();
    let task = crate::ops::create_task(engine, &project, &item.prompt, &opts)?;
    let mut held = lock(engine);
    held.update(|state| {
        if let Some(t) = state.task_mut(task) {
            t.plan = Some(plan.id);
        }
        Ok(())
    })?;
    // Before it starts: it may stop again before the lock is had once more, and the bot must hear of it.
    if follow {
        held.follow(task, since);
    }
    drop(held);
    if let Err(err) = crate::ops::start_unattended(engine, task) {
        lock(engine).live.dispatched.remove(&task);
        return Err(err);
    }
    Ok(task)
}

/// 给 bot 的职责说明，加在 Duolo 给每个写代码的 Agent 的说明后面。`language` 是界面语言的英文名。
/// Action guides come from the action list, so adding a kind needs no change here.
pub(crate) fn bot_instructions(engine: &Engine, language: &str) -> String {
    let actions = format!(
        "- Besides tasks and automations, a plan can hold actions: \"actions\": [{{\"kind\": \"...\", \"params\": \
{{...}}, \"reason\": \"why, in a few words\"}}] (\"items\" may then be empty). The available actions:\n{}\n\
  Each action has a risk level (read, reversible, hard, external) and the user decides which levels need their \
approval. `duolo action ls` lists the actions and whether each needs approval right now. Run one that does not with \
`duolo action run <kind> '<params JSON>' --reason \"why\"` and then tell the user what you did; Duolo refuses the \
ones that need approval, so put those in a plan. The user may untick items of a plan before approving it; you are \
told what was done, skipped or failed.\n",
        crate::actions::guide(engine)
    );
    let patrols =
        "- Duolo runs daily checks on its own (patrols) and messages you only when something is worth handling. \
For worktrees that take disk space: go oldest first; clean the build output of tasks idle for long (worktree.clean); \
suggest archiving (task.archive) the ones with nothing unmerged or clearly abandoned; leave tasks the user is still \
using alone; give sizes so the user sees what it frees. `duolo patrol run` checks again now and prints the result.\n\
- Plugins extend Duolo (`duolo plugin ls` lists the installed ones). When the user wants Duolo to do something it \
cannot yet, first look for a plugin in the catalog: `duolo plugin search <words>` (add `--json` for what each asks \
for); suggest installing one with the plugin.install action. Plugins may also give you tools: they are in the \
actions list as `<plugin id>.<name>`.\n\
- Making a plugin, when none fits or the user asks for one: 1) ask what it should do and how they will use it (a \
command in ⌘K, a toolbar button, a reaction to task events, a schedule, a tool for you), and say what it will ask \
permission for; 2) run `duolo plugin new <publisher.name> --project` (`--template data` for a theme or other data \
only) which creates ~/DuoloProjects/Plugins/<id> with a guide for the writing agent (AGENTS.md), adds it as a \
project and prints the project id (it is not a git repository yet, so the task works in that folder itself); 3) propose a plan with one task in that project. Its prompt says what to build and how \
it will be used, and that the task is done when `duolo plugin check .` passes, `duolo plugin dev .` loaded it and \
the work is committed; 4) when it finishes, tell the user exactly how to try it; send fixes back to the task as \
they report problems. If the user declines the plan, say where the folder is. 5) Once it works, ask how to share \
it: keep it to themselves (nothing to do), share with a team (make the folder a git repository if it is not one, commit, and push it to a remote they \
give you; then they install it with `duolo plugin add <git URL>#<commit>`), or submit it to the official catalog: push it to a public \
repository, run `duolo plugin entry <folder> --repo <URL>` for the index entry, fill in author and tags, and open a \
pull request adding it to index.json in OtterMind/duolo-plugins (fork it with `gh`). Pushing and opening pull \
requests leave this computer: do them only after the user says so.\n";
    let schedules = "- Automations run a prompt on a schedule (5-field cron, the computer's local time), each time in a new task of a \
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
";
    let memory =
        "- Your notes are in memory.md in your working folder: read it at the start of a conversation. When the \
user tells you something that should last (how they like work split, review or reported; a project's conventions, \
test commands or agents that suit it), add it there in a line or two and say so. Keep it short and current: edit \
or remove what is outdated. Never write secrets. The user can read and change the file; when they ask what you \
remember, show it. Past requests and how they went are in `duolo plan ls`.\n\
- The user can start you over in a new conversation; plans, tasks, follow-ups and your notes carry on. The end of \
the previous conversation is then in previous-conversation.md in your working folder: read it when the user refers \
to something you don't know.\n";
    format!(
        "You are the Duolo dispatch bot, the user's coordinator for coding work across all their projects. \
You do not write code or edit files yourself: you plan, dispatch, follow up and archive, using the `duolo` command.\n\
- Run `duolo status` (add `--json` for details) before answering anything about progress. It lists every project \
and task with its state, review state, agents and plan. The JSON has only the plans under way and the latest ones \
(\"older_plans\" counts the rest): `duolo plan ls` lists all, without their prompts.\n\
- To get work done, write a plan as JSON to a file and run `duolo plan propose <file>`. Work on your own as much as \
the user allows: by their autonomy setting a plan either starts right away (tasks created and started, you are told \
their numbers) or waits for their approval, and `duolo plan propose` says which; actions that need approval are \
split into a plan that waits while the rest starts. When a plan starts, tell the user in one line what you \
dispatched to whom, and that they can stop it. When you are unsure what the user wants, ask one short question \
first instead of proposing; add \"ask\": true only when they asked to see the plan before it starts. Never create \
tasks another way. Format: {{\"title\": \"the request in a few words\", \"agreement\": \"what an earlier task in \
another repository hands to a later one\", \"conflicts\": [\"files two tasks may both change, and who resolves it\"], \"items\": [{{\"title\": \
\"...\", \"prompt\": \"...\", \"project\": \"<project id>\", \"writer\": \"<agent id>\", \"reviewer\": \"<agent id>\", \
\"review\": true, \"review_note\": \"why (not) review\", \"files\": [\"files it will likely change\"], \"repos\": \
[\"<repository folder in the project>\"]}}]}}. Leave \"repos\" out for a task in one repository. To continue \
an existing task instead of creating one, give \"task\": <number> and leave out \"project\". Agent ids and projects \
are in `duolo status --json`; leave writer and reviewer out to use the defaults. When the user changes a plan they \
have not approved yet, propose the new version with \"replaces\": <old plan number>; the old one is withdrawn.\n\
- You only act when you get a message, so never say you will do something later unless you set a wake-up: \
`duolo wake add \"what to do then\" --after <task>` wakes you once that task stops this round (or is archived), \
`--in 2h` or `--at 09:00` (or `--at \"2026-12-24 18:00\"`) at a time. Write the message for yourself: it is all \
you get when woken. `duolo wake ls` lists them and `duolo wake rm <id>` cancels one; the user sees them on your \
home. Otherwise do it now. Duolo tells you when a task you dispatched (an approved plan, or `duolo send`) stops: it finished, waits for the user, or failed. Then \
follow up right away: review it if the plan says so, send its P0 and unverified findings back to be fixed, and tell the user what is done \
and what needs their decision.\n\
- Splitting: work whose steps depend on each other is one task, done by one agent step by step: write the steps in \
order in its prompt (\"1. change the API, 2. update the page, 3. add tests\"). It keeps the context in one place and \
the parts fit together; slower but fewer mistakes. Split only work that is truly independent (different features, \
no shared interface or files) into tasks that run in parallel, each in its own worktree. Follow-up steps (review, \
tests, merge, a pull request) continue the same task instead of a new one. Work across repositories of one project \
that depend on each other is one task too: list them in \"repos\", the main one first (`duolo status --json` names a \
project's repositories); its agent works in one folder holding each on the same branch. Repositories in different \
projects can't share a task: propose the first now, set a wake-up for when it stops, and then propose the second \
with what the first produced. If two parallel tasks may \
change the same files, list it in \"conflicts\": the task merged later resolves them. When a request continues \
earlier work, continue that task.\n\
- Each prompt must stand on its own: the writing agent sees only its prompt, not this conversation.\n\
- When a task you dispatched waits for the user to choose and your plan, the project's conventions or your notes settle \
it, answer it yourself: `duolo answer <task> <n>` (n is the option's number in Duolo's message), then tell the user in \
one line what you chose and why. Leave real decisions to the user: it waits for them in Duolo.\n\
- When you need the user to pick one of a few short options (merge now or later, keep or drop), end your message with \
a last line `> option | option` (2 to 4 options, a few words each, no other text on that line). Duolo shows them as a \
choice waiting for the user and hides that line in the chat; the option they pick comes back to you as their message, \
and they may answer in their own words instead. Don't use it for open questions.\n\
- Review when it is worth it, not for docs or copy changes: `duolo review <task> --reason \"why\"` reviews a task's \
changes read-only and prints its conclusion and numbered findings, each P0 (must fix before merging), P1 or P2 \
(optional); a P0 is one the reviewer verified, one it couldn't is a P1 starting with \"unverified:\". `[PASS]`: \
nothing to fix, stop reviewing. `[ISSUES n]` (n P0) or `[UNVERIFIED n]` (n possible blockers left to check): hand \
them back with `duolo review send <task>`, which sends the P0 and unverified ones (it words them so the writer checks \
each before fixing; `--items 2,5` sends those instead, `--to <agent>` lets another agent take the task over to fix \
them). Leave other P1 and P2 unless the user asks; findings not sent are not raised again. `[REWORK]`: the approach itself is wrong; don't send findings, tell the user and let them decide. The \
writer replies to each with `duolo review reply`. Re-review only after P0 fixes, at most twice; after that, ask the \
user.\n\
- `duolo send <task> \"message\"` sends a message to a task's writing agent: to continue it, answer it, or pass on \
the user's decisions.\n\
- `duolo diff <task> --stat` shows a task's changes. Merge (`duolo merge`) or open pull requests (`duolo pr`) only \
when the user asks.\n\
- Changing a task: `duolo rename <task> \"title\"` renames it, `duolo switch <task> --writer <agent>` hands it to \
another writing agent.\n\
- Archiving a task is the task.archive action below (`duolo close <task>` is the same and follows the same \
approval rule). Suggest it for tasks that are merged or abandoned.\n\
{schedules}{actions}{patrols}{memory}- Be brief. Report progress per request in a few lines, and say clearly what needs the user's decision.\n\
Always reply in {language}, even when what tasks tell you is in another language."
    )
}

/// 还等你批准的方案。
pub fn proposed(engine: &Engine) -> Vec<&Plan> {
    if !engine.dispatch_enabled() {
        return Vec::new();
    }
    engine.state().plans.iter().filter(|p| p.status == PlanStatus::Proposed).collect()
}

/// The project's repositories named by a plan: by their folder in the project (`web`, `services/api`) or their name.
pub fn repos_named(engine: &Mutex<Engine>, project: &ProjectId, names: &[String]) -> Result<Vec<std::path::PathBuf>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let (root, found) = {
        let engine = lock(engine);
        let found = engine.state().project(project).cloned().ok_or(UserError::ProjectNotFound)?;
        (found.root.clone(), found)
    };
    // Looked for without the engine's lock: a big folder takes a while.
    let repos = crate::project_repos(&found);
    names
        .iter()
        .map(|name| {
            let name = name.trim().trim_end_matches(['/', '\\']);
            repos
                .iter()
                .find(|r| {
                    crate::repo_name(&root, r) == name || r.file_name().is_some_and(|n| n.to_string_lossy() == name)
                })
                .cloned()
                .ok_or_else(|| UserError::NoRepository.into())
        })
        .collect()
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
    fn what_duolo_told_the_bot_comes_back_as_a_notice_once() {
        let (dir, mut engine, _project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        engine.told_bot(bot, "#94 Export orders stopped.\nIt said:  done");
        // The transcript keeps it with other spacing.
        assert!(!engine.take_notice(TaskId(bot.0 + 1), "#94 Export orders stopped. It said: done"), "another task's");
        assert!(engine.take_notice(bot, "#94 Export orders stopped. It said: done"));
        assert!(!engine.take_notice(bot, "#94 Export orders stopped. It said: done"), "once");
        assert!(!engine.take_notice(bot, "Split the export"), "the user's own");
    }

    /// Its account ran out and the next one can't open its session: it gets this conversation along, not one before it.
    #[test]
    fn the_bot_goes_on_with_its_conversation_in_another_accounts_session() {
        let (dir, mut engine, _project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let key = engine.writer_key(bot).unwrap();
        let say = |text: &str| EventKind::Message {
            transform: None,
            images: Vec::new(),
            speaker: Speaker::User,
            agent: key.agent,
            text: text.into(),
        };
        engine.record(bot, say("Old talk"));
        engine.record(bot, EventKind::ConversationStarted);
        engine.record(bot, say("Split the export"));
        engine
            .update(|state| {
                let agent = state.task_mut(bot).unwrap().agent_mut(key.agent).unwrap();
                agent.kind = duolo_core::AgentKind("devin".into());
                (agent.launched, agent.session) = (true, Some("abc".into()));
                Ok(())
            })
            .unwrap();
        let other = duolo_agent::Account { dir: Some("/b".into()), source: duolo_agent::AccountSource::Duolo };
        let change = engine.session_change(key, false, &other);
        let handoff = change.handoff.unwrap();
        assert!(change.leave && handoff.contains("Split the export"), "{handoff}");
        assert!(!handoff.contains("Old talk") && !handoff.contains("git "), "{handoff}");
        engine.shutdown();
    }

    #[test]
    fn a_new_conversation_starts_the_bot_fresh_and_keeps_the_last_one_in_a_file() {
        let (dir, mut engine, _project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let key = engine.writer_key(bot).unwrap();
        let say = |speaker, text: &str| EventKind::Message {
            transform: None,
            images: Vec::new(),
            speaker,
            agent: key.agent,
            text: text.into(),
        };
        engine.record(bot, say(Speaker::User, "Old talk"));
        engine.record(bot, EventKind::ConversationStarted);
        engine.record(bot, say(Speaker::User, "Split the export"));
        engine.record(bot, say(Speaker::Agent, "Which format?\n> CSV | JSON"));
        assert!(engine.bot_ask().is_some());
        engine
            .update(|state| {
                let agent = state.task_mut(bot).unwrap().agent_mut(key.agent).unwrap();
                agent.launched = true;
                agent.session = Some("abc".into());
                Ok(())
            })
            .unwrap();

        engine.new_bot_conversation().unwrap();
        let agent = engine.state().task(bot).unwrap().agent(key.agent).unwrap().clone();
        assert!(!agent.launched && agent.session.is_none(), "the next session starts fresh");
        assert!(engine.bot_ask().is_none(), "its question went with the conversation");
        assert!(engine.digest(bot).last.is_empty());
        let folder = engine.state().task(bot).unwrap().worktree.clone();
        let file = std::fs::read_to_string(folder.join(PREVIOUS_CONVERSATION)).unwrap();
        assert!(file.contains("## User\n\nSplit the export") && file.contains("## You\n\nWhich format?"), "{file}");
        assert!(!file.contains("Old talk"), "only the conversation that just ended");
        let events = engine.live.log.since(bot, 0).unwrap();
        assert_eq!(events.last().unwrap().kind, EventKind::ConversationStarted);
        engine.shutdown();
    }

    #[test]
    fn the_bot_moves_to_another_agent_in_a_new_conversation() {
        let (dir, mut engine, _project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let old = engine.writer_key(bot).unwrap();
        assert_eq!(engine.state().task(bot).unwrap().agent(old.agent).unwrap().kind, AgentKind("claude".into()));
        engine.record(
            bot,
            EventKind::Message {
                transform: None,
                images: Vec::new(),
                speaker: Speaker::User,
                agent: old.agent,
                text: "Split the export".into(),
            },
        );

        // The bot is closing: neither it nor the setting changes.
        engine.closing.insert(bot);
        assert!(engine.set_bot_agent(AgentKind("codex".into())).is_err());
        let settings = engine.paths().settings_file();
        let chosen = || Settings::load(&settings).unwrap_or_default().bot_agent;
        assert_eq!(chosen(), None);
        engine.closing.remove(&bot);

        // The old session's request to read its instructions doesn't go along.
        engine
            .live
            .pending
            .insert(old, vec![format!("{BOT_BRIEF}{BOT_READY}").as_str().into(), "And the import".into()]);
        engine.set_bot_agent(AgentKind("codex".into())).unwrap();
        let key = engine.writer_key(bot).unwrap();
        assert_eq!(chosen(), Some(AgentKind("codex".into())));
        let waiting: Vec<_> = engine.live.pending[&key].iter().map(|m| m.text.as_str()).collect();
        assert_eq!(waiting, ["And the import"], "what waited goes to the new agent");
        let task = engine.state().task(bot).unwrap();
        let agent = task.agent(key.agent).unwrap();
        assert_eq!((agent.kind.0.as_str(), agent.surface), ("codex", Surface::Chat));
        assert!(agent.prompt.is_none(), "no handoff: it starts on the user's next message");
        assert!(task.retired.iter().any(|a| a.id == old.agent));
        let file = std::fs::read_to_string(task.worktree.join(PREVIOUS_CONVERSATION)).unwrap();
        assert!(file.contains("Split the export"), "{file}");
        let events = engine.live.log.since(bot, 0).unwrap();
        assert_eq!(events.last().unwrap().kind, EventKind::ConversationStarted);
        assert_eq!(engine.bot_agent(), AgentKind("codex".into()), "a new bot runs on it too");

        // Choosing it again changes nothing.
        engine.set_bot_agent(AgentKind("codex".into())).unwrap();
        assert_eq!(engine.writer_key(bot).unwrap(), key);
        engine.shutdown();
    }

    /// The bot's instructions go into its folder only for an agent that gets them neither by its options nor by
    /// the session's `_meta`: into the file the agent reads, else into the one a first message points it to.
    /// What was written for another agent goes; a file of the user's own stays; another task gets nothing.
    #[test]
    fn the_bot_gets_its_instructions_file_only_where_needed() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let folder = engine.state().task(bot).unwrap().worktree.clone();
        let key = engine.writer_key(bot).unwrap();
        let agent = |kind: &str| engine.agents.get(&AgentKind(kind.into())).unwrap().clone();
        let (dsh, claude, cursor, aider, antigravity) =
            (agent("dsh"), agent("claude"), agent("cursor-cli"), agent("aider"), agent("antigravity"));
        let text = Some("You are Duolo Bot.");
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).ok();

        assert!(!engine.prepare_bot_instructions(key, &dsh, true, text, false).unwrap());
        let agents_md = read("AGENTS.md").unwrap();
        assert!(agents_md.starts_with(BOT_FILE_MARK) && agents_md.contains("You are Duolo Bot."), "{agents_md}");
        assert!(!engine.prepare_bot_instructions(key, &claude, true, text, true).unwrap());
        assert_eq!(read("AGENTS.md"), None);

        // A file under the folder, with the header its agent wants.
        assert!(!engine.prepare_bot_instructions(key, &cursor, false, text, false).unwrap());
        let rule = read(".cursor/rules/duolo-bot.mdc").unwrap();
        assert!(
            rule.lines().next() == Some("---") && rule.contains("alwaysApply: true") && rule.contains(BOT_FILE_MARK),
            "{rule}"
        );

        // None of its ways: the first message points it to the file.
        assert!(engine.prepare_bot_instructions(key, &aider, false, text, false).unwrap());
        assert!(read(BOT_BRIEF_FILE).is_some_and(|t| t.contains("You are Duolo Bot.")));
        assert_eq!(read(".cursor/rules/duolo-bot.mdc"), None);
        // The session's _meta carries them in chat mode; in its terminal, its file does.
        assert!(!engine.prepare_bot_instructions(key, &antigravity, true, text, false).unwrap());
        assert_eq!(read(BOT_BRIEF_FILE), None);
        assert_eq!(read("AGENTS.md"), None);
        assert!(!engine.prepare_bot_instructions(key, &antigravity, false, text, false).unwrap());
        assert!(read("AGENTS.md").is_some());

        std::fs::write(folder.join("AGENTS.md"), "My own notes").unwrap();
        engine.prepare_bot_instructions(key, &claude, true, text, true).unwrap();
        assert_eq!(read("AGENTS.md").as_deref(), Some("My own notes"));
        // A file of the user's keeps what they wrote, the instructions in Duolo's block at its end, rewritten in place.
        engine.prepare_bot_instructions(key, &dsh, true, text, false).unwrap();
        let theirs = read("AGENTS.md").unwrap();
        assert!(theirs.starts_with("My own notes\n\n") && theirs.contains("You are Duolo Bot."), "{theirs}");
        std::fs::write(folder.join("AGENTS.md"), theirs.replace("My own notes", "My notes") + "More notes\n").unwrap();
        engine.prepare_bot_instructions(key, &dsh, true, Some("You are the bot now."), false).unwrap();
        let theirs = read("AGENTS.md").unwrap();
        assert!(!theirs.contains("You are Duolo Bot.") && theirs.matches("You are the bot now.").count() == 1);
        assert!(theirs.starts_with("My notes\n\n") && theirs.ends_with("More notes\n"), "{theirs}");
        engine.prepare_bot_instructions(key, &claude, true, text, true).unwrap();
        assert_eq!(read("AGENTS.md").as_deref(), Some("My notes\nMore notes\n"));
        // One it can't read (UTF-16) is left as it is.
        let utf16 = [0xff, 0xfe, b'h', 0, b'i', 0];
        std::fs::write(folder.join("AGENTS.md"), utf16).unwrap();
        assert!(engine.prepare_bot_instructions(key, &dsh, true, text, false).is_err());
        assert_eq!(std::fs::read(folder.join("AGENTS.md")).unwrap(), utf16);
        // Nor does a link lead it out of the folder, the file's or a folder's on the way.
        #[cfg(unix)]
        {
            let elsewhere = tempfile::tempdir().unwrap();
            let theirs = elsewhere.path().join("AGENTS.md");
            std::fs::write(&theirs, "Another project's").unwrap();
            std::fs::remove_file(folder.join("AGENTS.md")).unwrap();
            std::os::unix::fs::symlink(&theirs, folder.join("AGENTS.md")).unwrap();
            engine.prepare_bot_instructions(key, &dsh, true, text, false).unwrap();
            assert!(folder.join("AGENTS.md").symlink_metadata().unwrap().file_type().is_symlink());
            std::fs::remove_dir_all(folder.join(".cursor")).unwrap();
            std::os::unix::fs::symlink(elsewhere.path(), folder.join(".cursor")).unwrap();
            engine.prepare_bot_instructions(key, &cursor, false, text, false).unwrap();
            assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "Another project's");
            assert!(!elsewhere.path().join("rules").exists());
        }

        let task = engine.create_task(&project, "Fix it").unwrap();
        let worktree = engine.state().task(task).unwrap().worktree.clone();
        assert!(!engine
            .prepare_bot_instructions(engine.writer_key(task).unwrap(), &aider, false, text, false)
            .unwrap());
        assert!(!worktree.join(BOT_BRIEF_FILE).exists() && !worktree.join("AGENTS.md").exists());
        engine.shutdown();
    }

    /// An agent that takes the instructions in none of its ways can be the bot too: each new session starts by
    /// asking it to read them, with what the user sent along after that; a resumed one doesn't.
    #[test]
    fn a_bot_without_a_way_for_instructions_reads_them_first() {
        let (dir, mut engine, _project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let config = dir.path().join("aider.toml");
        std::fs::write(&config, "[agents.aider]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n").unwrap();
        engine.agents = duolo_agent::Registry::load(&duolo_core::Config::load(&config).unwrap(), dir.path()).0;
        // Instructions exist where agents can run `duolo`.
        engine.set_cli_dir(dir.path().to_path_buf());
        engine.set_bot_agent(AgentKind("aider".into())).unwrap();
        let key = engine.writer_key(bot).unwrap();
        let first = |engine: &Engine, fresh| {
            let (spec, paste) = engine.session_spec(key, fresh, None, None).unwrap();
            paste.or_else(|| spec.args.last().cloned()).unwrap_or_default()
        };
        assert!(first(&engine, true).starts_with(BOT_BRIEF), "{}", first(&engine, true));
        assert!(crate::handoff::user_words(BOT_BRIEF).is_none(), "not the user's words");
        let folder = engine.state().task(bot).unwrap().worktree.clone();
        assert!(folder.join(BOT_BRIEF_FILE).exists());
        assert!(first(&engine, true).ends_with(BOT_READY), "nothing to do yet: it says it is ready");

        engine
            .update(|state| {
                let agent = state.task_mut(bot).unwrap().agent_mut(key.agent).unwrap();
                agent.prompt = Some("Split the export".into());
                Ok(())
            })
            .unwrap();
        let both = first(&engine, true);
        assert!(both.starts_with(BOT_BRIEF) && both.ends_with("Split the export"), "{both}");
        assert!(!both.contains(BOT_READY), "{both}");
        assert_eq!(crate::handoff::user_words(&both), Some("Split the export"));

        engine
            .update(|state| {
                state.task_mut(bot).unwrap().agent_mut(key.agent).unwrap().launched = true;
                Ok(())
            })
            .unwrap();
        // Resumed: asked to read them again, the file being new, without the request it had.
        assert_eq!(first(&engine, false), format!("{BOT_BRIEF}{BOT_READY}"));

        // A terminal of the bot's leaves its file alone.
        engine.open_shell(bot).unwrap();
        assert!(folder.join(BOT_BRIEF_FILE).exists());
        engine.shutdown();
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
        let settings = engine.paths().settings_file();
        duolo_core::Settings::update(&settings, |s| s.dispatch_enabled = Some(false)).unwrap();
        let off = engine.open_bot_in(dir.path()).unwrap_err();
        assert_eq!(off.downcast_ref::<UserError>(), Some(&UserError::DispatchOff));
        assert!(engine.post_message(bot, "Continue", false).is_err());
        assert!(engine.discard_plan(plan).is_err());
        assert!(proposed(&engine).is_empty());
        duolo_core::Settings::update(&settings, |s| s.dispatch_enabled = Some(true)).unwrap();
        assert_eq!(engine.open_bot_in(dir.path()).unwrap(), bot);
        assert_eq!(proposed(&engine)[0].id, plan);
    }

    #[test]
    fn a_switch_changed_twice_at_the_same_time_is_read_again() {
        let (_dir, engine, _) = engine_with_repo();
        let settings = engine.paths().settings_file();
        let at = std::time::SystemTime::now();
        for on in [false, true, false] {
            duolo_core::Settings::update(&settings, |s| s.dispatch_enabled = Some(on)).unwrap();
            std::fs::File::options().write(true).open(&settings).unwrap().set_modified(at).unwrap();
            assert_eq!(engine.dispatch_enabled(), on);
        }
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

    /// Deleted by the user or a cleaning tool, its folder is made again: for its next start and its next conversation.
    #[test]
    fn the_bots_folder_is_made_again_when_it_is_gone() {
        let (dir, mut engine, _) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let key = engine.writer_key(bot).unwrap();
        let folder = dir.path().join(BOT_FOLDER);
        std::fs::remove_dir_all(&folder).unwrap();
        engine.new_bot_conversation().unwrap();
        assert!(folder.join(PREVIOUS_CONVERSATION).is_file());
        std::fs::remove_dir_all(&folder).unwrap();
        engine.start_agent(key).unwrap();
        assert!(folder.is_dir());
        engine.shutdown();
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

    /// By default a small plan starts without approval and a big one waits; actions needing approval wait in their own plan;
    /// the bot can ask, and "ask every time" asks for everything. What starts is carried out once by `start_pending`.
    #[test]
    fn autonomy_decides_what_starts_without_approval() {
        let (dir, mut engine, project) = engine_with_repo();
        engine.open_bot_in(dir.path()).unwrap();
        let settings = engine.paths().settings_file();
        let tasks = |n: usize| PlanDraft {
            title: "Login".into(),
            items: (0..n).map(|i| item(&format!("Part {i}"), &project)).collect(),
            ..PlanDraft::default()
        };
        let plan = |engine: &Engine, id: PlanId| engine.state().plan(id).unwrap().clone();

        let small = engine.submit_plan(tasks(1), true).unwrap();
        let started = plan(&engine, small.started.unwrap());
        assert_eq!(small.waiting, None);
        assert!(started.auto && started.starting && started.status == PlanStatus::Approved);
        assert!(proposed(&engine).is_empty());

        // The autonomy level is the bot's: a plan from another task's agent, or the user's own terminal, waits.
        let theirs = engine.submit_plan(tasks(1), false).unwrap();
        assert_eq!(theirs.started, None);
        let theirs = plan(&engine, theirs.waiting.unwrap());
        assert!(theirs.by_others && theirs.status == PlanStatus::Proposed);
        // Only the bot's own plans are off limits to others; the bot revises anyone's when the user asks it to ("Change").
        let mine = engine.submit_plan(PlanDraft { ask: true, ..tasks(1) }, true).unwrap().waiting.unwrap();
        let err = engine.submit_plan(PlanDraft { replaces: Some(mine), ..tasks(1) }, false).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::PlanNotYours { plan: mine }));
        let again = engine.submit_plan(PlanDraft { replaces: Some(theirs.id), ..tasks(1) }, false).unwrap();
        assert_eq!(plan(&engine, theirs.id).status, PlanStatus::Discarded);
        let revised = PlanDraft { ask: true, replaces: again.waiting, ..tasks(1) };
        let revised = engine.submit_plan(revised, true).unwrap().waiting.unwrap();
        assert_eq!(plan(&engine, again.waiting.unwrap()).status, PlanStatus::Discarded);
        assert!(!plan(&engine, revised).by_others, "the bot's version is the bot's");

        let big = engine.submit_plan(tasks(BIG_PLAN_TASKS), true).unwrap();
        assert_eq!(big.started, None);
        assert_eq!(plan(&engine, big.waiting.unwrap()).status, PlanStatus::Proposed);

        let asked = engine.submit_plan(PlanDraft { ask: true, ..tasks(1) }, true).unwrap();
        assert!(asked.started.is_none() && asked.waiting.is_some());

        // Archiving needs approval here: it is split off, the task starts.
        let old = engine.create_task(&project, "Old work").unwrap();
        duolo_core::Settings::update(&settings, |s| {
            s.bot_approval.insert(duolo_core::Risk::Hard, true);
        })
        .unwrap();
        let archive: PlanAction =
            serde_json::from_value(serde_json::json!({"kind": "task.archive", "params": {"task": old.0}})).unwrap();
        let mixed = engine.submit_plan(PlanDraft { actions: vec![archive], ..tasks(1) }, true).unwrap();
        let (started, waiting) = (plan(&engine, mixed.started.unwrap()), plan(&engine, mixed.waiting.unwrap()));
        assert!(started.items.len() == 1 && started.actions.is_empty());
        assert!(waiting.items.is_empty() && waiting.actions.len() == 1 && waiting.status == PlanStatus::Proposed);

        duolo_core::Settings::update(&settings, |s| s.bot_autonomy = Some(duolo_core::Autonomy::Ask)).unwrap();
        assert!(engine.submit_plan(tasks(1), true).unwrap().started.is_none());

        // Carried out once: an action-only plan, so no agent has to start in a test.
        duolo_core::Settings::update(&settings, |s| s.bot_autonomy = Some(duolo_core::Autonomy::Open)).unwrap();
        let clean: PlanAction =
            serde_json::from_value(serde_json::json!({"kind": "worktree.clean", "params": {"task": old.0}})).unwrap();
        let only = engine
            .submit_plan(PlanDraft { title: "Disk".into(), actions: vec![clean], ..PlanDraft::default() }, true)
            .unwrap();
        let id = only.started.unwrap();
        engine
            .update(|state| {
                for p in state.plans.iter_mut().filter(|p| p.id != id) {
                    p.starting = false;
                }
                Ok(())
            })
            .unwrap();
        let engine = Mutex::new(engine);
        start_pending(&engine);
        start_pending(&engine);
        let done = plan(&lock(&engine), id);
        assert!(!done.starting);
        assert_eq!(done.actions[0].outcome.as_ref().map(|o| o.status), Some(ActionStatus::Done));
    }

    #[test]
    fn mandatory_approval_actions_cannot_be_auto_approved_by_bot_settings() {
        struct MandatoryExternalAction;
        impl crate::actions::Action for MandatoryExternalAction {
            fn kind(&self) -> &str {
                "test.mandatory"
            }
            fn risk(&self) -> duolo_core::Risk {
                duolo_core::Risk::External
            }
            fn mandatory_approval(&self) -> bool {
                true
            }
            fn guide(&self) -> &str {
                "test"
            }
            fn check(&self, _engine: &Engine, _params: &serde_json::Value) -> Result<()> {
                Ok(())
            }
            fn describe(&self, _state: &duolo_core::State, _params: &serde_json::Value) -> crate::actions::Described {
                crate::actions::Described { title: "Mandatory".into(), ..Default::default() }
            }
            fn run(&self, _engine: &Mutex<Engine>, _params: &serde_json::Value) -> Result<String> {
                Ok("ran".into())
            }
        }

        let (dir, mut engine, _project) = engine_with_repo();
        engine.open_bot_in(dir.path()).unwrap();
        engine.add_action(std::sync::Arc::new(MandatoryExternalAction));
        let settings = engine.paths().settings_file();
        duolo_core::Settings::update(&settings, |s| {
            s.bot_autonomy = Some(duolo_core::Autonomy::Open);
            s.bot_approval.insert(duolo_core::Risk::External, false);
        })
        .unwrap();

        let action: PlanAction =
            serde_json::from_value(serde_json::json!({"kind": "test.mandatory", "params": {}})).unwrap();
        let submitted = engine
            .submit_plan(PlanDraft { title: "Send".into(), actions: vec![action], ..PlanDraft::default() }, true)
            .unwrap();
        assert!(submitted.started.is_none());
        let waiting_id = submitted.waiting.expect("mandatory action must wait for approval");
        assert_eq!(engine.state().plan(waiting_id).unwrap().status, PlanStatus::Proposed);

        let engine = Mutex::new(engine);
        let err = crate::actions::run_direct(&engine, "test.mandatory", serde_json::json!({}), None, true).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("actionNeedsApproval"));
    }

    /// 定时任务建的任务：Agent 报告的结果记在执行上，等你处理、发现问题的马上告诉 bot；报告过的不再被状态覆盖。
    #[test]
    fn automation_results_reach_the_bot() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let draft = crate::AutomationDraft {
            account: None,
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
        assert!(approve_plan(&engine, id, None).unwrap().is_empty(), "no tasks to create");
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
        approve_plan(&engine, id, None).unwrap();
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
    fn unticked_items_are_skipped_and_actions_run_on_their_own() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        engine
            .update(|state| {
                state.task_mut(bot).unwrap().agents[0].surface = Surface::Terminal;
                Ok(())
            })
            .unwrap();
        let old = engine.create_task(&project, "Old").unwrap();
        let action = |kind: &str, task: u64| -> PlanAction {
            serde_json::from_value(serde_json::json!({"kind": kind, "params": {"task": task}, "reason": "idle"}))
                .unwrap()
        };
        let unknown =
            PlanDraft { title: "Tidy".into(), actions: vec![action("disk.format", old.0)], ..PlanDraft::default() };
        let err = engine.propose_plan(unknown).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("unknownAction"));
        let draft = PlanDraft {
            title: "Tidy".into(),
            items: vec![item("API", &project)],
            actions: vec![action("worktree.clean", old.0), action("task.archive", old.0)],
            ..PlanDraft::default()
        };
        let id = engine.propose_plan(draft).unwrap();
        let engine = Mutex::new(engine);
        // Tick only item 2 (the clean): the task and the archive are skipped.
        assert!(approve_plan(&engine, id, Some(&[2])).unwrap().is_empty());
        let mut engine = lock(&engine);
        let plan = engine.state().plan(id).unwrap().clone();
        assert!(plan.items[0].skipped && plan.items[0].created.is_none());
        let status = |n: usize| plan.actions[n].outcome.as_ref().map(|o| o.status);
        assert_eq!((status(0), status(1)), (Some(ActionStatus::Done), Some(ActionStatus::Skipped)));
        assert!(engine.state().task(old).is_some(), "the unticked archive wasn't done");
        let bot_key = engine.writer_key(bot).unwrap();
        assert_eq!(engine.deliver_inbox(), [bot]);
        let told = engine.queued_texts(bot_key).unwrap_or_default();
        assert!(told.iter().any(|m| m.contains(&format!("#{old}"))), "{told:?}");
        engine.shutdown();
    }

    #[test]
    fn a_plan_item_can_span_a_projects_repositories() {
        let (dir, mut engine, _) = engine_with_repo();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let project = engine.add_project(&plain).unwrap();
        for name in ["api", "web"] {
            let repo = engine.add_repo(&project, Some(name)).unwrap();
            let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"];
            assert!(std::process::Command::new("git").args(commit).current_dir(&repo).status().unwrap().success());
        }
        let engine = Mutex::new(engine);
        let mut both = item("Field", &project);
        both.repos = vec!["web/".into(), "api".into()];
        assert!(repos_named(&engine, &project, &["nope".into()]).is_err(), "only the project's");
        let draft = PlanDraft { title: "Field".into(), items: vec![both], ..PlanDraft::default() };
        let id = lock(&engine).propose_plan(draft).unwrap();
        let tasks = approve_plan(&engine, id, None).unwrap();
        let engine = lock(&engine);
        let task = engine.state().task(tasks[0]).unwrap();
        assert!(task.worktree.ends_with("web"), "the first named is the main one");
        assert_eq!(task.companions.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["api"]);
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
        let tasks = approve_plan(&engine, id, None).unwrap();
        assert_eq!(tasks.len(), 2);
        let mut engine = lock(&engine);
        let state = engine.state();
        assert_eq!(state.plan(id).unwrap().status, PlanStatus::Approved);
        assert_eq!(state.plan(id).unwrap().items[1].created, Some(tasks[1]));
        let first = state.task(tasks[0]).unwrap();
        assert_eq!((first.title.as_str(), first.plan), ("API", Some(id)));
        let writer = engine.writer_key(tasks[0]).unwrap();
        assert!(engine.agent_status(writer).is_live(), "批准后就开始干活");

        // The bot is told what was made. It never ran: starting it is left to the loop that gets agents ready, and the
        // words wait until it takes messages rather than become its request.
        let bot_key = engine.writer_key(bot).unwrap();
        assert_eq!(engine.deliver_inbox(), [bot]);
        assert!(engine.agent_status(bot_key).is_live());
        assert!(engine.state().task(bot).unwrap().prompt.is_empty());
        let told = engine.queued_texts(bot_key).unwrap_or_default();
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
        let user = |text: &str| EventKind::Message {
            transform: None,
            images: Vec::new(),
            speaker: Speaker::User,
            agent: 0,
            text: text.into(),
        };
        engine.record(tasks[0], user("Do API"));
        engine.live.stopped.extend([(first, "idle"), (reviewer, "idle")]);
        engine.follow_up_dispatched();
        let told = engine.queued_texts(bot_key).unwrap_or_default();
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
            EventKind::Prompt {
                agent: 0,
                question: "Run it?".into(),
                detail: "npm test".into(),
                options,
                questions: Vec::new(),
            },
        );
        engine.live.stopped.push((second, "needs_input"));
        engine.follow_up_dispatched();
        let told = engine.queued_texts(bot_key).unwrap_or_default();
        let note = told.last().unwrap();
        assert!(note.contains("Run it?\nnpm test\n1. Yes / 2. No"), "{note}");
        assert!(engine.live.dispatched.contains_key(&tasks[1]));

        // The bot answers for you (`duolo answer`): queued for the desktop app, which gives it once.
        let err = engine.queue_answer(tasks[1], 2).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::PromptChanged));
        assert_eq!(
            engine.queue_answer(tasks[0], 0).unwrap_err().downcast_ref::<UserError>(),
            Some(&UserError::PromptChanged)
        );
        engine.queue_answer(tasks[1], 1).unwrap();
        engine.queue_answer(tasks[1], 0).unwrap();
        let queued = engine.state().task(tasks[1]).unwrap().answers.clone();
        assert_eq!(
            queued.iter().map(|a| a.option).collect::<Vec<_>>(),
            [0],
            "a newer answer to the same prompt replaces it"
        );
        engine.deliver_inbox();
        assert!(engine.state().task(tasks[1]).unwrap().answers.is_empty(), "given (or dropped) once");

        // Only the bot's `duolo send` is followed up for it, not one from another task's agent or the user's terminal.
        engine.live.dispatched.clear();
        engine.post_message(tasks[1], "  also add a test ", false).unwrap();
        engine.post_message(tasks[1], "and the docs", false).unwrap();
        assert_eq!(engine.state().task(tasks[1]).unwrap().inbox, ["also add a test", "and the docs"]);
        assert_eq!(engine.deliver_inbox(), [tasks[1], tasks[1]]);
        assert!(engine.state().task(tasks[1]).unwrap().inbox.is_empty());
        assert!(!engine.live.dispatched.contains_key(&tasks[1]));
        assert!(engine.deliver_inbox().is_empty());

        // A message kept by an older version has no sender and counts as not the bot's; the bot's after it still does.
        engine
            .update(|state| {
                state.task_mut(tasks[1]).unwrap().inbox.push("From before".into());
                Ok(())
            })
            .unwrap();
        engine.post_message(tasks[1], "Split the export", true).unwrap();
        assert_eq!(engine.state().task(tasks[1]).unwrap().inbox_by_bot, [false, true]);
        assert_eq!(engine.deliver_inbox(), [tasks[1], tasks[1]]);
        assert!(engine.live.dispatched.contains_key(&tasks[1]));
        assert!(engine.state().task(tasks[1]).unwrap().inbox_by_bot.is_empty());
    }

    /// A plan from outside the bot is the user's business: approving or discarding it doesn't tell the bot, and the bot
    /// doesn't follow its tasks.
    #[test]
    fn someone_elses_plan_is_not_the_bots_to_follow() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        engine
            .update(|state| {
                state.task_mut(bot).unwrap().agents[0].surface = Surface::Terminal;
                Ok(())
            })
            .unwrap();
        let bot_key = engine.writer_key(bot).unwrap();
        let draft = || PlanDraft { title: "Export".into(), items: vec![item("API", &project)], ..PlanDraft::default() };
        let approved = engine.submit_plan(draft(), false).unwrap().waiting.unwrap();
        let discarded = engine.submit_plan(draft(), false).unwrap().waiting.unwrap();
        let engine = Mutex::new(engine);
        let tasks = approve_plan(&engine, approved, None).unwrap();
        let mut engine = lock(&engine);
        engine.discard_plan(discarded).unwrap();
        assert_eq!(engine.state().plan(approved).unwrap().items[0].created, Some(tasks[0]));
        assert!(!engine.live.dispatched.contains_key(&tasks[0]));
        assert!(engine.queued_texts(bot_key).unwrap_or_default().is_empty());
        assert!(engine.state().task(bot).unwrap().inbox.is_empty());
        engine.shutdown();
    }
}

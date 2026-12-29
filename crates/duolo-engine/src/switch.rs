//! 任务中途换 Agent：换写代码的，或者换审阅的。
//!
//! 换写代码的 Agent 时，原来的停下，新的在同一个 worktree 里接着做：它拿到一份交接说明，
//! 里面有需求、最近的对话，并让它先看 git 里已经改了什么。原来那个记在 `Task::retired` 里，
//! 事件里它的编号还能对上，也记下它离开时代码的样子（[`Departure`]）。
//!
//! 换回一天之内换下来的同一种 Agent 时，接回它原来的那次会话（它记得自己做过的事），
//! 恢复后先告诉它这期间的对话和改动；接不回来（会话没了）就带着交接说明重新开始。
//!
//! 额度用完换账号时上下文太大，也在这里开新会话（[`Engine::fresh_session`]）：同一种 Agent 带着交接说明接着做，
//! 原来的会话换下来，用户可以改为接回它（[`Engine::resume_earlier_session`]），见 docs/agents.md「额度用完换账号」。
//!
//! 也可以分出一个新任务（[`Engine::fork_task`]）：照着原任务现在的代码新建分支和 worktree，
//! 另一个 Agent 带着同样的交接说明在里面接着做，原来的任务不停，两边并行。
//!
//! What goes into a handoff is decided in `crate::handoff`.

use std::path::PathBuf;

use anyhow::Result;
use duolo_agent::Context;
use duolo_core::text::{derive_title, now_secs, slug};
use duolo_core::{AgentKey, AgentKind, AgentRole, AgentSpec, Departure, EventKind, Task, TaskId, UserError};

use crate::engine::{Engine, NewTask};
use crate::handoff::{FRESH_INTRO, REQUEST_INTRO, TAKEOVER_INTRO};
/// 换下来多久以内换回来，接回它原来的会话（再久的话它记得的东西多半已经过时了）。
const REVIVE_WITHIN_SECS: u64 = 24 * 3600;
/// 记下离开时代码样子的提交说明。
pub(crate) const SNAPSHOT_MESSAGE: &str = "Duolo: work when the agent was switched";
/// 分出任务时记下原任务代码样子的提交说明。
pub(crate) const FORK_MESSAGE: &str = "Duolo: work when the task was forked";

impl Engine {
    /// 换写代码的 Agent：停下原来的，让 `kind` 在同一个 worktree 里接着做。返回接手的 Agent。
    /// 已经是它时什么也不做。会运行 git 记下现在代码的样子，大仓库要一会儿；
    /// 共用一个加锁的引擎时用 [`crate::ops::switch_writer`]，不拿着锁做这件事。
    ///
    /// 只是改状态：原来的 Agent 在哪个进程里跑，那个进程同步状态时停掉它（见 `adopt`），所以命令行也能换。
    /// 原来的在这个进程里跑时，接手的马上启动；否则等打开任务时启动。
    pub fn switch_writer(&mut self, id: TaskId, kind: AgentKind) -> Result<AgentKey> {
        self.switch_writer_with(id, kind, "")
    }

    /// 和 [`Engine::switch_writer`] 一样，再带上用户要接手的 Agent 做的事（`request`，可以为空）。
    pub fn switch_writer_with(&mut self, id: TaskId, kind: AgentKind, request: &str) -> Result<AgentKey> {
        let snapshot = match self.prepare_switch(id, &kind)? {
            Some(worktree) => duolo_git::snapshot_commit(&worktree, SNAPSHOT_MESSAGE).ok(),
            None => return self.writer_key(id),
        };
        match self.switch_writer_at(id, kind, snapshot, request)? {
            Some(key) => Ok(key),
            None => self.writer_key(id),
        }
    }

    /// 换人前的检查。返回要记下样子的 worktree；已经是它时为 None。
    pub(crate) fn prepare_switch(&self, id: TaskId, kind: &AgentKind) -> Result<Option<PathBuf>> {
        self.check_open(id)?;
        let plugin = self.available_agent(kind)?;
        if !plugin.known_installed() {
            return Err(UserError::CommandNotFound { program: plugin.command().into() }.into());
        }
        let old = self.writer_key(id)?;
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        let current = task.agent(old.agent).ok_or(UserError::AgentNotRunning)?;
        Ok((current.kind != *kind).then(|| task.worktree.clone()))
    }

    /// 换人。`snapshot` 是现在代码的样子（[`duolo_git::snapshot_commit`]），换回原来的 Agent 时告诉它改了什么。
    /// `request` 是用户要接手的 Agent 做的事，跟在交接说明后面。
    /// None when the writer already is `kind` (switched meanwhile): nothing was done, `request` not given.
    pub(crate) fn switch_writer_at(
        &mut self,
        id: TaskId,
        kind: AgentKind,
        snapshot: Option<String>,
        request: &str,
    ) -> Result<Option<AgentKey>> {
        if self.prepare_switch(id, &kind)?.is_none() {
            return Ok(None);
        }
        let old = self.writer_key(id)?;
        let was_running = self.sessions.contains_key(&old) || self.chats.contains_key(&old);
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        let current = task.agent(old.agent).ok_or(UserError::AgentNotRunning)?;
        let handoff = self.handoff(task, current).map(|text| self.deliver_handoff(id, text));
        let handoff = with_request(handoff, request);
        let revived = self.revivable(task, &kind);
        let note = revived.and_then(|r| r.left.as_ref()).map(|left| self.welcome_text(task, left));
        let note = with_request(note, request);
        let revived = revived.map(|r| r.id);
        // 接手的照旧在聊天模式下运行，它不支持时在终端里。
        let surface = self.surface_for(Some(id), &kind, current.surface);
        let departure = Departure { at: now_secs(), seq: self.live.log.last_seq(id), commit: snapshot };

        let new_id = self.replace_writer(id, old.agent, departure, |t| {
            let next = match revived.and_then(|r| t.retired.iter().position(|a| a.id == r)) {
                // 接回原来的会话；接不回来时带着交接说明重新开始。
                Some(i) => AgentSpec { prompt: handoff, left: None, resume_note: note, ..t.retired.remove(i) },
                None => {
                    AgentSpec { prompt: handoff, ..AgentSpec::new(t.next_agent_id(), kind.clone(), AgentRole::Writer) }
                }
            };
            Ok(AgentSpec { surface, ..next })
        })?;
        let key = AgentKey { task: id, agent: new_id };
        self.record(id, EventKind::WriterChanged { from: old.agent, to: new_id, kind: kind.0 });
        if was_running {
            self.start_agent(key)?;
        }
        Ok(Some(key))
    }

    /// 把写代码的 Agent `old` 换成 `next` 给的（可以从 `retired` 里取），`old` 记进 `retired`。返回接手的 Agent。
    pub(crate) fn replace_writer(
        &mut self,
        id: TaskId,
        old: u32,
        departure: Departure,
        next: impl FnOnce(&mut Task) -> Result<AgentSpec>,
    ) -> Result<u32> {
        self.update(|state| {
            let t = state.task_mut(id).ok_or(UserError::TaskNotFound)?;
            let next = next(t)?;
            let at = t.agents.iter().position(|a| a.id == old).ok_or(UserError::AgentNotRunning)?;
            let mut leaving = std::mem::replace(&mut t.agents[at], next);
            leaving.left = Some(departure);
            leaving.resume_note = None;
            t.retired.push(leaving);
            Ok(t.agents[at].id)
        })
    }

    /// 额度用完换了账号、原来的会话上下文太大（`context`）时：不接回它，同一种 Agent 带着交接说明开新会话接着做，
    /// 用现在选的账号马上启动。原来的会话换下来，之后可以接回（[`Engine::resume_earlier_session`]）。
    /// 换上以后就返回 Ok，启动失败也一样。
    /// 不记代码的样子（git 不拿着锁做），接回时让它自己看 git。
    pub(crate) fn fresh_session(
        &mut self,
        key: AgentKey,
        context: Context,
        account: &duolo_agent::Account,
    ) -> Result<AgentKey> {
        let task = self.state.task(key.task).ok_or(UserError::TaskNotFound)?;
        let current = task.agent(key.agent).ok_or(UserError::AgentNotRunning)?;
        let intro = format!(
            "{FRESH_INTRO}. An earlier session worked on it in this folder; its conversation got too long to \
carry over, so you get this handoff instead."
        );
        let handoff = self.handoff_text(task, &intro).map(|text| self.deliver_handoff(key.task, text));
        let (kind, surface) = (current.kind.clone(), current.surface);
        let departure = Departure { at: now_secs(), seq: self.live.log.last_seq(key.task), commit: None };
        let new_id = self.replace_writer(key.task, key.agent, departure, |t| {
            Ok(AgentSpec { prompt: handoff, surface, ..AgentSpec::new(t.next_agent_id(), kind, AgentRole::Writer) })
        })?;
        let window = context.window.unwrap_or_default();
        self.record(key.task, EventKind::FreshSession { from: key.agent, to: new_id, tokens: context.tokens, window });
        let next = AgentKey { task: key.task, agent: new_id };
        // It has taken over: when it can't start, the task shows starting it again rather than going back to the
        // earlier session.
        self.note_turn(next);
        if let Err(err) = self.spawn_as(next, false, Some(account)) {
            eprintln!("cannot start the fresh session: {err:#}");
            duolo_core::errors::failed("agent.fresh_session", &err);
        }
        Ok(next)
    }

    /// The agent [`Engine::resume_earlier_session`] goes back to.
    pub(crate) fn earlier_kind(&mut self, id: TaskId) -> Option<AgentKind> {
        let fresh = self.digest(id).fresh?;
        self.state.task(id)?.retired.iter().find(|a| a.id == fresh.from).map(|a| a.kind.clone())
    }

    /// 换账号时开了新会话后，改为接回原来的会话：停下新会话，原来的用现在选的账号接回来，
    /// 先告诉它这期间的对话、让它看 git。之后又换过写代码的 Agent、原来的会话接不回来时报
    /// [`UserError::EarlierSessionGone`]。返回接回的 Agent。
    pub fn resume_earlier_session(&mut self, id: TaskId) -> Result<AgentKey> {
        self.check_open(id)?;
        let current = self.writer_key(id)?;
        let fresh = self.digest(id).fresh.filter(|f| f.to == current.agent).ok_or(UserError::EarlierSessionGone)?;
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        let earlier = task.retired.iter().find(|a| a.id == fresh.from).ok_or(UserError::EarlierSessionGone)?;
        if !self.can_revive(earlier) {
            return Err(UserError::EarlierSessionGone.into());
        }
        let note = earlier.left.as_ref().map(|left| self.welcome_text(task, left));
        let kind = earlier.kind.clone();
        let departure = Departure { at: now_secs(), seq: self.live.log.last_seq(id), commit: None };
        let from = fresh.from;
        let back = self.replace_writer(id, current.agent, departure, |t| {
            let i = t.retired.iter().position(|a| a.id == from).ok_or(UserError::EarlierSessionGone)?;
            Ok(AgentSpec { left: None, resume_note: note, ..t.retired.remove(i) })
        })?;
        self.record(id, EventKind::WriterChanged { from: current.agent, to: back, kind: kind.0 });
        let key = AgentKey { task: id, agent: back };
        self.start_agent(key)?;
        Ok(key)
    }

    /// 现在换过去能接回原来会话的 Agent（界面据此说明换过去会怎样）。
    pub fn resumable_writers(&self, id: TaskId) -> Vec<AgentKind> {
        let Some(task) = self.state.task(id) else { return Vec::new() };
        let mut kinds: Vec<AgentKind> = Vec::new();
        for kind in task.retired.iter().map(|a| &a.kind) {
            if !kinds.contains(kind) && self.revivable(task, kind).is_some() {
                kinds.push(kind.clone());
            }
        }
        kinds
    }

    /// 可以接回原来会话的、换下来的同一种 Agent：最近一次换下来的，一天以内，记得会话编号，插件能按编号恢复。
    fn revivable<'a>(&self, task: &'a Task, kind: &AgentKind) -> Option<&'a AgentSpec> {
        let last = task.retired.iter().rev().find(|a| a.kind == *kind && a.role == AgentRole::Writer)?;
        self.can_revive(last).then_some(last)
    }

    /// 换下来的 Agent 能接回原来的会话：一天以内换下来的，记得会话编号，插件能按编号恢复。
    fn can_revive(&self, agent: &AgentSpec) -> bool {
        let Ok(plugin) = self.agents().get(&agent.kind) else { return false };
        let recent = agent.left.as_ref().is_some_and(|l| now_secs().saturating_sub(l.at) <= REVIVE_WITHIN_SECS);
        recent && agent.session.is_some() && agent.launched && plugin.resumes_session()
    }

    /// 分出新任务：照着任务 `id` 现在的代码（包括没提交的改动）新建分支和 worktree，让 `kind` 带着交接说明和
    /// `request`（可以为空）在里面接着做。原来的任务照旧运行。返回新任务；Agent 在打开它时才启动。
    /// 会运行 git，大仓库要一会儿；共用一个加锁的引擎时用 [`crate::ops::fork_task`]。
    pub fn fork_task(&mut self, id: TaskId, kind: AgentKind, request: &str) -> Result<TaskId> {
        let new = self.prepare_fork(id, kind, request)?;
        new.check_out()?;
        self.finish_task(new)
    }

    /// 分出新任务的第一步：检查、定好名字和交接说明、占住编号。之后和新建任务一样
    /// 用 [`NewTask::check_out`] 建 worktree，[`Engine::finish_task`] 登记。
    pub fn prepare_fork(&mut self, id: TaskId, kind: AgentKind, request: &str) -> Result<NewTask> {
        self.check_open(id)?;
        // 分出来的任务要照着现在的代码另开一份，没有 git 做不到。
        self.needs_git(id)?;
        let plugin = self.available_agent(&kind)?;
        if !plugin.is_installed() {
            return Err(UserError::CommandNotFound { program: plugin.command().into() }.into());
        }
        let parent = self.state.task(id).cloned().ok_or(UserError::TaskNotFound)?;
        let from = self.writer_key(id)?;
        let current = parent.agent(from.agent).ok_or(UserError::AgentNotRunning)?;
        let handoff = self.handoff(&parent, current).map(|text| format!("{text}\n\n{FORK_NOTE}"));
        let surface = self.surface_for(None, &kind, current.surface);
        let project_root = self.state.project(&parent.project).ok_or(UserError::ProjectNotFound)?.root.clone();
        let repo = parent.repo.clone().unwrap_or_else(|| project_root.clone());
        let request = request.trim();
        let title = if request.is_empty() { parent.title.clone() } else { derive_title(request) };
        let on_commit = parent.base_is_commit();
        let new_id = self.update(|state| Ok(state.allocate_task_id()))?;
        // A multi-repo task's fork has all its repositories, the branch name free in each.
        let repos: Vec<&std::path::Path> =
            std::iter::once(repo.as_path()).chain(parent.companions.iter().map(|c| c.repo.as_path())).collect();
        let branch = crate::engine::unique_branch_in(&repos, &parent.branch);
        let mut worktree =
            self.paths().new_worktrees().join(&parent.project.0).join(format!("{new_id}-{}", slug(&title)));
        let (root, companions, links) = match (&parent.root, parent.worktree.file_name()) {
            (Some(_), Some(main)) => {
                let root = worktree;
                worktree = root.join(main);
                let companions = parent
                    .companions
                    .iter()
                    .map(|c| duolo_core::Checkout { worktree: root.join(&c.name), branch: branch.clone(), ..c.clone() })
                    .collect();
                // The project's own files, as a new task's: never the parent's folder, which goes when it closes.
                let links = crate::engine::project_links(&project_root);
                (Some(root), companions, links)
            }
            _ => (None, Vec::new(), Vec::new()),
        };
        let prompt = with_request(handoff.map(|text| self.deliver_handoff(new_id, text)), request);
        let writer = AgentSpec { prompt, surface, ..AgentSpec::new(0, kind, AgentRole::Writer) };
        // The account chosen for the task goes with it, while the same kind of agent writes.
        let account = parent.account.clone().filter(|a| a.agent == writer.kind);
        let model = parent.model.clone().filter(|m| m.agent == writer.kind);
        let task = Task {
            id: new_id,
            project: parent.project,
            title,
            prompt: parent.prompt,
            branch,
            // A branch of its own now, it goes into the one its parent works right on.
            base: if on_commit { parent.branch } else { parent.base },
            worktree,
            created_at: now_secs(),
            agents: vec![writer],
            repo: Some(repo.clone()),
            reviewer: parent.reviewer,
            review: None,
            earlier_reviews: Vec::new(),
            retired: Vec::new(),
            forked_from: Some(id),
            automation: None,
            // 接着做同一件事，来源的 issue、权限也一样。
            issue: parent.issue,
            permission: parent.permission,
            in_place: false,
            existing_branch: false,
            databases: Default::default(),
            plugin_grants: Default::default(),
            origin: None,
            plan: None,
            images: parent.images,
            inbox: Vec::new(),
            inbox_by_bot: Vec::new(),
            answers: Vec::new(),
            account,
            model,
            root,
            companions,
            review_watches: Vec::new(),
        };
        Ok(NewTask {
            task,
            repo,
            like: Some(parent.worktree),
            make_dir: false,
            links,
            skip_setup: false,
            auto_branch: false,
        })
    }

    /// 换审阅的 Agent，下一次审阅起生效。正在进行的审阅不受影响。
    pub fn set_reviewer(&mut self, id: TaskId, kind: AgentKind) -> Result<()> {
        // A custom review command also works with agents that can't review themselves.
        if !self.available_agent(&kind)?.reviews() && self.config().review_command.is_empty() {
            return Err(UserError::ReviewNotConfigured.into());
        }
        if self.reviewer_of(id)? == kind {
            return Ok(());
        }
        self.update(|state| {
            state.task_mut(id).ok_or(UserError::TaskNotFound)?.reviewer = Some(kind.clone());
            Ok(())
        })?;
        self.record(id, EventKind::ReviewerChanged { reviewer: kind.0 });
        Ok(())
    }

    /// The handoff for another agent taking over from `from`. None while the task is blank: it just starts.
    fn handoff(&self, task: &Task, from: &AgentSpec) -> Option<String> {
        let folder = if task.in_place { "folder" } else { "git worktree" };
        let intro = format!(
            "{TAKEOVER_INTRO} from another agent ({}). Its work so far is in this {folder}.",
            self.name_of(task, from.id)
        );
        self.handoff_text(task, &intro)
    }
}

/// 分出的任务里，交接说明后面再说一句：这是一份副本，原来的 Agent 还在原任务里做。
const FORK_NOTE: &str = "This worktree is a separate copy on its own branch, made for you. The other agent keeps \
working on the original task, so do not wait for it or coordinate with it.";

/// 交接说明后面带上用户要它做的事。没有交接说明时，就是这句话本身。
pub(crate) fn with_request(text: Option<String>, request: &str) -> Option<String> {
    let request = request.trim();
    match (text, request.is_empty()) {
        (text, true) => text,
        (Some(text), false) => Some(format!("{text}{REQUEST_INTRO}{request}")),
        (None, false) => Some(request.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use duolo_core::{Paths, ProjectId, Speaker};

    use super::*;
    use crate::status::AgentStatus;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// Both agents are sh: they write the first message (the last argument) to a file in the worktree, then wait.
    /// And `toy`, only written in the config, without a review command.
    fn engine() -> (tempfile::TempDir, Engine, ProjectId) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let agent = |name: &str| {
            let script = format!("last=; for a; do last=$a; done; printf '%s' \"$last\" > started-{name}; cat");
            format!("[agents.{name}]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\n")
        };
        let config = format!("{}{}[agents.toy]\ncommand = \"sh\"\n", agent("claude"), agent("codex"));
        std::fs::write(home.join("config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let project = engine.add_project(&repo).unwrap();
        (dir, engine, project)
    }

    /// 等文件写完（有内容，而且一会儿不再变）。
    fn read_when_written(path: &Path) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut last = String::new();
        loop {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            if !text.is_empty() && text == last {
                return text;
            }
            last = text;
            assert!(Instant::now() < deadline, "{} was not written", path.display());
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    #[test]
    fn another_agent_takes_over_with_a_handoff() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let first = engine.writer_key(id).unwrap();
        engine.start_agent(first).unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        assert_eq!(read_when_written(&worktree.join("started-claude")), "Export orders as CSV");
        engine.record(
            id,
            EventKind::Message {
                transform: None,
                images: Vec::new(),
                speaker: Speaker::User,
                agent: 0,
                text: "Use semicolons".into(),
            },
        );

        let next = engine.switch_writer(id, AgentKind("codex".into())).unwrap();
        assert_ne!(next, first);
        assert_eq!(engine.agent_status(first), AgentStatus::NotStarted, "原来的停了");
        let handoff = read_when_written(&worktree.join("started-codex"));
        assert!(handoff.contains("from another agent (Claude)"), "{handoff}");
        assert!(handoff.contains("Export orders as CSV") && handoff.contains(" User] Use semicolons"), "{handoff}");
        assert!(handoff.contains("git diff "), "{handoff}");

        let task = engine.state().task(id).unwrap();
        assert_eq!((task.agents.len(), task.agents[0].kind.0.as_str()), (1, "codex"));
        assert_eq!(task.retired.len(), 1);
        assert_eq!(task.retired[0].id, first.agent, "事件里的编号还能对上");
        assert_eq!(engine.writer_key(id).unwrap(), next);
        assert_eq!(engine.switch_writer(id, AgentKind("codex".into())).unwrap(), next, "已经是它了");
        engine.shutdown();
    }

    /// Review findings handed to another agent: it takes the task over with them as its request, and they count as
    /// sent.
    #[test]
    fn findings_go_to_another_agent_that_takes_over() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        engine.start_agent(engine.writer_key(id).unwrap()).unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        read_when_written(&worktree.join("started-claude"));
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice\n2. [P1] a rare case";
        engine
            .update(|state| {
                state.task_mut(id).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        let engine = std::sync::Mutex::new(engine);
        crate::ops::send_findings(&engine, None, id, 1, None, Some(&AgentKind("codex".into()))).unwrap();
        let mut engine = engine.into_inner().unwrap();
        let handoff = read_when_written(&worktree.join("started-codex"));
        assert!(handoff.contains("1. [P0] a.rs:1 — charges twice") && !handoff.contains("a rare case"), "{handoff}");
        let task = engine.state().task(id).unwrap();
        assert_eq!(task.agents[0].kind.0, "codex");
        let sent: Vec<bool> = task.review.as_ref().unwrap().findings.iter().map(|f| f.sent_at.is_some()).collect();
        assert_eq!(sent, [true, false]);
        engine.shutdown();
    }

    /// Handing findings to another agent starts the fixer even when the previous writer was stopped.
    #[test]
    fn findings_start_the_new_fixer_when_the_previous_writer_is_stopped() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(id).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        let engine = std::sync::Mutex::new(engine);
        crate::ops::send_findings(&engine, None, id, 1, None, Some(&AgentKind("codex".into()))).unwrap();
        let mut engine = engine.into_inner().unwrap();
        let handoff = read_when_written(&worktree.join("started-codex"));
        assert!(handoff.contains("1. [P0] a.rs:1 — charges twice"), "{handoff}");
        let key = engine.writer_key(id).unwrap();
        assert!(engine.agent_status(key).is_live());
        engine.shutdown();
    }

    /// Handing findings to a `prompt = "paste"` fixer keeps them queued while the handoff waits in `live.pending`.
    /// The handoff is the fixer's request, Duolo's own: not shown as the user's waiting message, nor cancelled with
    /// theirs (the agent would start with nothing to do).
    #[test]
    fn paste_fixer_findings_stay_queued_until_delivered() {
        let (dir, engine, project) = engine();
        drop(engine);
        let plugin = dir.path().join("home/agents/paster");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = \"paster\"\nname = \"Paster\"\ncommand = \"sh\"\n\
                        [start]\nargs = [\"-c\", \"sleep 30\", \"paster\"]\nprompt = \"paste\"\n\
                        [screen]\napproval = []\nbusy = []\nchoosing = []\n";
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let id = engine.create_task(&project, "Export orders").unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(id).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        let engine = std::sync::Mutex::new(engine);
        crate::ops::send_findings(&engine, None, id, 1, None, Some(&AgentKind("paster".into()))).unwrap();
        let mut engine = engine.into_inner().unwrap();
        let key = engine.writer_key(id).unwrap();
        assert_eq!(engine.queued_messages(key), 0, "the handoff is not the user's to cancel");
        assert!(engine.is_finding_queued(id, 1, 1));
        assert!(
            engine.state().task(id).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_none(),
            "not marked sent while handoff is still queued"
        );
        engine.clear_queued(key).unwrap();
        assert_eq!(engine.queued_texts(key).map(|q| q.len()), Some(1), "the handoff stays");
        assert!(engine.is_finding_queued(id, 1, 1));
        engine.shutdown();
    }

    /// Nothing of an agent whose plugin is turned off runs, not even to ask its version: neither when its task is opened
    /// nor when a task is handed to it.
    #[cfg(unix)]
    #[test]
    fn a_disabled_agent_is_not_asked_anything() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, engine, project) = engine();
        drop(engine);
        let (home, ran) = (dir.path().join("home"), dir.path().join("ran"));
        let program = dir.path().join("disabled-agent");
        std::fs::write(&program, format!("#!/bin/sh\ntouch '{}'\necho 9.9.9\n", ran.display())).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config =
            format!("[agents.claude]\ncommand = {:?}\n[agents.toy]\ncommand = \"sh\"\n", program.display().to_string());
        std::fs::write(home.join("config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let claude = AgentKind("claude".into());
        let task = |engine: &mut Engine, writer: &str| {
            let opts = crate::TaskOptions { writer: Some(AgentKind(writer.into())), ..Default::default() };
            engine.create_task_with(&project, "Export orders", &opts).unwrap()
        };
        let (own, other) = (task(&mut engine, "claude"), task(&mut engine, "toy"));
        engine.set_agent_packages(|id| id != "duolo.agent-claude");
        let key = engine.writer_key(own).unwrap();
        let engine = std::sync::Mutex::new(engine);
        assert!(crate::ops::start_agent(&engine, key).is_err());
        assert!(crate::ops::switch_writer(&engine, other, claude, "").is_err());
        assert!(!ran.exists());
    }

    #[test]
    fn disabling_an_adapter_preserves_running_sessions_and_handoffs() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "Keep this context").unwrap();
        let first = engine.writer_key(id).unwrap();
        engine.post_message(id, "Queued before launch", false).unwrap();
        engine.set_agent_packages(|id| id != "duolo.agent-claude");
        assert!(engine.deliver_inbox().is_empty());
        assert_eq!(engine.state().task(id).unwrap().inbox, ["Queued before launch"]);
        engine.set_agent_packages(|_| true);
        engine.start_agent(first).unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        read_when_written(&worktree.join("started-claude"));
        let session = engine.session_id(first);
        engine.set_agent_packages(|id| id != "duolo.agent-claude");
        let original = AgentKind("claude".into());
        assert_ne!(engine.default_writer(), original);
        assert!(engine.available_agents().get(&original).is_err());
        assert_eq!(engine.agents().get(&original).unwrap().name(), "Claude");
        assert!(engine.available_agent(&AgentKind("toy".into())).is_ok());
        assert!(engine.start_agent(first).is_ok());
        assert!(engine.set_task_permission(id, None, true).is_err());
        assert!(engine.set_task_account(id, Some(""), true).is_err());
        assert_eq!(engine.chosen_task_account(id), None);
        assert_eq!(engine.session_id(first), session);
        let opts = crate::TaskOptions { writer: Some(original.clone()), ..Default::default() };
        assert!(engine.create_task_with(&project, "No new launch", &opts).is_err());
        let next = engine.switch_writer(id, AgentKind("codex".into())).unwrap();
        assert!(read_when_written(&worktree.join("started-codex")).contains("Keep this context"));
        assert!(engine.switch_writer(id, original.clone()).is_err());
        assert_eq!(engine.writer_key(id).unwrap(), next);
        assert_eq!(engine.state().task(id).unwrap().retired[0].kind, original);
        engine.set_agent_packages(|_| true);
        assert_eq!(engine.default_writer(), original);
        assert!(engine.switch_writer(id, original).is_ok());
        engine.shutdown();
    }

    /// The reviewer standing in for one whose plugin is off only reads, when one installed does; with the user's own
    /// review command, none counts as one that only reads.
    #[test]
    fn a_stand_in_reviewer_only_reads() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        // Listed first, one that may write: it reviews in a terminal. Then one with a read-only `[review]` (one of the
        // user's own `review_command` isn't taken to be).
        for (id, review) in [("a-writer", ""), ("b-reader", "[review]\nargs = [\"-c\"]\n")] {
            let plugin = home.join("agents").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            let manifest = format!("schema = 1\nid = \"{id}\"\nname = \"{id}\"\ncommand = \"sh\"\n{review}");
            std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        }
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let original = AgentKind("claude".into());
        engine.set_default_reviewer(original.clone()).unwrap();
        engine.set_agent_packages(|_| false);
        let kinds: Vec<_> = engine.available_agents().iter().map(|p| p.kind().0).collect();
        assert_eq!(kinds, ["a-writer", "b-reader"]);
        assert_eq!(engine.default_reviewer().0, "b-reader");
        assert_eq!(engine.default_writer().0, "a-writer");
        engine.set_agent_packages(|_| true);
        assert_eq!(engine.default_reviewer(), original);
        engine.shutdown();

        // With a review command of the user's own for every agent, none reviews read-only.
        std::fs::write(home.join("config.toml"), "review_command = [\"sh\"]\n").unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        assert!(!engine.reviews_read_only(&AgentKind("b-reader".into())));
        engine.shutdown();
    }

    /// 接力时带上一句话：跟在交接说明后面。
    #[test]
    fn a_request_follows_the_handoff() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let first = engine.writer_key(id).unwrap();
        engine.start_agent(first).unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        read_when_written(&worktree.join("started-claude"));

        engine.switch_writer_with(id, AgentKind("codex".into()), "  Add a total row ").unwrap();
        let handoff = read_when_written(&worktree.join("started-codex"));
        assert!(handoff.starts_with("You are taking over"), "{handoff}");
        assert!(handoff.ends_with("What the user wants you to do now:\nAdd a total row"), "{handoff}");
        engine.shutdown();
    }

    /// 分出新任务：新的 worktree 和原来的代码一样（没提交的改动照旧没提交），另一个 Agent 带着交接说明
    /// 在里面接着做；原来的任务不受影响。
    #[test]
    fn a_fork_continues_from_a_copy_of_the_work() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let first = engine.writer_key(id).unwrap();
        engine.start_agent(first).unwrap();
        let parent = engine.state().task(id).unwrap().clone();
        read_when_written(&parent.worktree.join("started-claude"));
        std::fs::write(parent.worktree.join("tracked.txt"), "v1\n").unwrap();
        git(&parent.worktree, &["add", "tracked.txt"]);
        git(&parent.worktree, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "v1"]);
        std::fs::write(parent.worktree.join("tracked.txt"), "v2\n").unwrap();
        std::fs::write(parent.worktree.join("new.txt"), "new\n").unwrap();

        let fork = engine.fork_task(id, AgentKind("codex".into()), "Use cursor paging").unwrap();
        let task = engine.state().task(fork).unwrap().clone();
        assert_eq!(task.forked_from, Some(id));
        assert_eq!(task.branch, format!("{}-2", parent.branch));
        assert_eq!((task.base.as_str(), task.prompt.as_str()), (parent.base.as_str(), "Export orders as CSV"));
        assert_eq!(task.title, "Use cursor paging");
        assert_ne!(task.worktree, parent.worktree);
        // Windows 上 git 签出时可能把换行换成 CRLF（core.autocrlf），只比内容。
        let read = |name: &str| std::fs::read_to_string(task.worktree.join(name)).unwrap().replace("\r\n", "\n");
        assert_eq!(read("tracked.txt"), "v2\n");
        assert_eq!(read("new.txt"), "new\n");
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&task.worktree)
            .args(["status", "--porcelain", "--", "tracked.txt", "new.txt"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&status.stdout), " M tracked.txt\n?? new.txt\n", "改动照旧没提交");
        // 分出来要一会儿（Windows 上复制得慢），这期间没输出就算空闲，只要没被结束就行。
        assert!(engine.agent_status(first).is_live(), "原来的任务照旧运行");

        engine.start_agent(engine.writer_key(fork).unwrap()).unwrap();
        let handoff = read_when_written(&task.worktree.join("started-codex"));
        assert!(handoff.contains("from another agent (Claude)") && handoff.contains("separate copy"), "{handoff}");
        assert!(handoff.ends_with("What the user wants you to do now:\nUse cursor paging"), "{handoff}");
        engine.shutdown();
    }

    /// 很快又换回原来的：接回它原来的会话，恢复后先告诉它这期间的对话和改动。
    #[test]
    fn switching_back_resumes_the_earlier_session() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let first = engine.writer_key(id).unwrap();
        engine.start_agent(first).unwrap();
        let session = engine.state().task(id).unwrap().agents[0].session.clone().unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        read_when_written(&worktree.join("started-claude"));
        std::fs::remove_file(worktree.join("started-claude")).unwrap();

        let codex = engine.switch_writer(id, AgentKind("codex".into())).unwrap();
        assert_eq!(engine.resumable_writers(id), [AgentKind("claude".into())], "界面据此说明会接回原来的会话");
        let left = engine.state().task(id).unwrap().retired[0].left.clone().unwrap();
        assert!(left.commit.is_some());
        engine.record(
            id,
            EventKind::Message {
                transform: None,
                images: Vec::new(),
                speaker: Speaker::User,
                agent: codex.agent,
                text: "Add a total row".into(),
            },
        );

        let back = engine.switch_writer(id, AgentKind("claude".into())).unwrap();
        assert_eq!(back, first, "还是原来那个");
        assert_eq!(read_when_written(&worktree.join("started-claude")), session, "--resume <它的会话>");
        let task = engine.state().task(id).unwrap();
        assert_eq!(task.retired.iter().map(|a| a.id).collect::<Vec<_>>(), [codex.agent]);
        assert!(task.agents[0].resume_note.is_none() && task.agents[0].left.is_none());
        let note = engine.queued_texts(back).and_then(|q| q.into_iter().next()).unwrap();
        assert!(note.starts_with("You are back on this task"), "{note}");
        assert!(note.contains(" User] Add a total row") && !note.contains("Export orders"), "只说它不知道的：{note}");
        assert!(note.contains(&format!("git diff {}", left.commit.as_deref().unwrap())), "{note}");
        assert!(note.contains("git status"), "新加的文件 git diff 看不到：{note}");
        engine.shutdown();
    }

    /// 换下来太久了，原来的会话多半已经过时：重新开始。
    #[test]
    fn switching_back_much_later_starts_fresh() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let first = engine.writer_key(id).unwrap();
        engine.start_agent(first).unwrap();
        engine.switch_writer(id, AgentKind("codex".into())).unwrap();
        engine
            .update(|state| {
                state.task_mut(id).unwrap().retired[0].left.as_mut().unwrap().at = 0;
                Ok(())
            })
            .unwrap();
        let back = engine.switch_writer(id, AgentKind("claude".into())).unwrap();
        assert!(back.agent > first.agent, "新开一个");
        engine.shutdown();
    }

    /// 命令行（另一个进程）换人：只改状态；跑着原来那个 Agent 的进程同步时停掉它，新的等打开任务时再启动。
    #[test]
    fn another_process_can_switch() {
        let (dir, mut app, project) = engine();
        let id = app.create_task(&project, "Export orders as CSV").unwrap();
        let first = app.writer_key(id).unwrap();
        app.start_agent(first).unwrap();
        app.queue_message(first, "also add a header");

        let mut cli = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let next = cli.switch_writer(id, AgentKind("codex".into())).unwrap();
        assert_eq!(cli.agent_status(next), AgentStatus::NotStarted, "命令行不替它启动");

        app.sync();
        assert_eq!(app.agent_status(first), AgentStatus::NotStarted, "原来的停了");
        assert_eq!(app.writer_key(id).unwrap(), next);
        assert_eq!(app.live.pending.get(&next).map(Vec::len), Some(1), "没发出去的消息交给接手的");
        app.start_agent(next).unwrap();
        let worktree = app.state().task(id).unwrap().worktree.clone();
        assert!(read_when_written(&worktree.join("started-codex")).contains("from another agent (Claude)"));
        app.shutdown();
    }

    #[test]
    fn blank_task_starts_the_new_agent_blank() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "").unwrap();
        let key = engine.switch_writer(id, AgentKind("codex".into())).unwrap();
        let spec = engine.state().task(id).unwrap().agent(key.agent).unwrap().clone();
        assert!(spec.prompt.is_none());
        engine.shutdown();
    }

    #[test]
    fn cannot_switch_to_an_agent_that_is_missing() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "x").unwrap();
        let err = engine.switch_writer(id, AgentKind("nope".into())).unwrap_err();
        assert!(matches!(err.downcast_ref::<UserError>(), Some(UserError::UnknownAgent { .. })), "{err:#}");
        assert_eq!(engine.state().task(id).unwrap().agents[0].kind.0, "claude", "没换");
    }

    #[test]
    fn reviewer_can_be_changed() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "x").unwrap();
        engine.set_reviewer(id, AgentKind("claude".into())).unwrap();
        assert_eq!(engine.reviewer_of(id).unwrap().0, "claude");
        engine.set_reviewer(id, AgentKind("toy".into())).unwrap();
        assert_eq!(engine.reviewer_of(id).unwrap().0, "toy", "any agent can review");
        let err = engine.set_reviewer(id, AgentKind("nope".into())).unwrap_err();
        assert!(matches!(err.downcast_ref::<UserError>(), Some(UserError::UnknownAgent { .. })), "{err:#}");
        assert_eq!(engine.reviewer_of(id).unwrap().0, "toy");
    }

    /// A long history: the newest turns go in, the rest is a `duolo log` away; too long for a command line, the
    /// handoff goes to a file that is removed with the task.
    #[test]
    fn a_long_history_is_chosen_and_delivered_in_a_file() {
        let (dir, mut engine, project) = engine();
        engine.set_cli_dir(dir.path().join("bin"));
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        engine.record(
            id,
            EventKind::Message {
                transform: None,
                images: Vec::new(),
                speaker: Speaker::User,
                agent: 0,
                text: "Export orders as CSV".into(),
            },
        );
        for n in 0..40 {
            let (speaker, text) =
                if n % 2 == 0 { (Speaker::User, format!("Step {n}")) } else { (Speaker::Agent, "z".repeat(2_000)) };
            engine.record(id, EventKind::Message { transform: None, images: Vec::new(), speaker, agent: 0, text });
        }
        engine.record(
            id,
            EventKind::Message {
                transform: None,
                images: Vec::new(),
                speaker: Speaker::User,
                agent: 0,
                text: "Last ask".into(),
            },
        );

        let task = engine.state().task(id).unwrap().clone();
        let text = engine.handoff_text(&task, TAKEOVER_INTRO).unwrap();
        assert_eq!(text.matches("Export orders as CSV").count(), 1, "the request once: {text}");
        assert!(text.contains("Export orders as CSV") && text.contains(" User] Last ask"), "{text}");
        assert!(!text.contains("Step 0"), "the oldest is left out: {text}");
        assert!(text.contains(&format!("duolo log {id} --before ")), "{text}");
        assert!(text.len() <= 8_000 * 4 + 2_000, "{}", text.len());
        assert!(text.contains("git merge-base HEAD main"), "{text}");
        // Run in the repository's own folder: git shows the work, with no branch to compare with.
        let in_place = Task { in_place: true, base: String::new(), ..task.clone() };
        let here = engine.handoff_text(&in_place, TAKEOVER_INTRO).unwrap();
        assert!(!here.contains("git merge-base") && here.contains("`git diff`") && !here.contains("not a git"));
        // Run in the project folder, not a git repository: nothing to run git on.
        let in_place = Task { worktree: std::path::PathBuf::from("/nowhere"), ..in_place };
        let plain = engine.handoff_text(&in_place, TAKEOVER_INTRO).unwrap();
        assert!(
            !plain.contains("git merge-base") && !plain.contains("git diff") && plain.contains("not a git"),
            "{plain}"
        );

        let pointer = engine.deliver_within(id, text.clone(), 12_000);
        let file = pointer.lines().next().unwrap().rsplit(": ").next().unwrap().to_string();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        assert_eq!(crate::handoff::user_words(&pointer), None, "not recorded as the user's words");
        let again = engine.deliver_within(id, text.clone(), 12_000);
        assert_ne!(again, pointer, "a file of its own");
        assert_eq!(engine.deliver_within(id, "short".into(), 12_000), "short");

        let (lines, older) = engine.log(id, None, 5, false).unwrap();
        assert_eq!(lines.len(), 5);
        assert!(lines[4].ends_with("User] Last ask") && older.is_some(), "{lines:?}");
        let (earlier, _) = engine.log(id, older, 5, false).unwrap();
        assert!(earlier.last().unwrap().contains("zzz"), "{earlier:?}");

        engine.close_task(id).unwrap();
        assert!(!Path::new(&file).exists(), "removed with the task");
    }

    /// What Duolo tells an agent, read back from its transcript, is not the user's message.
    #[test]
    fn duolos_own_notes_are_not_recorded_as_the_user() {
        let (_dir, mut engine, project) = engine();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let user = |text: &str| EventKind::Message {
            transform: None,
            images: Vec::new(),
            speaker: Speaker::User,
            agent: 0,
            text: text.into(),
        };
        assert!(engine.record(id, user(&format!("{TAKEOVER_INTRO} from another agent (Codex).\n…"))).is_none());
        assert!(engine.record(id, user(&duolo_core::t("account.continue"))).is_none());
        assert!(engine.record(id, user("Add a total row")).is_some());
        // A request passed on with a handoff is the user's.
        let handoff = with_request(Some(format!("{TAKEOVER_INTRO} …")), "Use cursor paging").unwrap();
        engine.record(id, user(&handoff)).unwrap();
        let last = engine.events_since(id, 0).unwrap().pop().unwrap();
        assert!(matches!(last.kind, EventKind::Message { text, .. } if text == "Use cursor paging"));
    }
}

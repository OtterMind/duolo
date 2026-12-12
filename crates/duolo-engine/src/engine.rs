use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use duolo_agent::{Account, Plugin, Registry, Start};
use duolo_chat::Chat;
use duolo_core::config::{
    CHANGES_IN_FILE, CHANGES_IN_GIT, DEFAULT_REVIEW_PROMPT, REVIEW_AFTER_SELF, REVIEW_FOCUS, REVIEW_FOLLOW_UP,
    REVIEW_PROGRESS, REVIEW_SETTLED,
};
use duolo_core::hook::HOOK_DIR_ENV;
use duolo_core::process::OneShot;
use duolo_core::text::{derive_title, now_secs, slug};
use duolo_core::tf;
use duolo_core::{
    AgentKey, AgentKind, AgentRole, AgentSpec, Config, Decision, EventKind, Finding, FindingReply, IssueRef, Paths,
    Permission, Project, ProjectId, Review, Settings, Stamp, State, Store, Surface, Task, TaskId, UserError,
};
use duolo_git::DiffStat;
use duolo_pty::{OutputHook, OutputSink, Rules, Session, SessionSpec, Size};

use crate::diffs::Diffs;
use crate::live::LiveState;
use crate::review::ReviewJob;
use crate::status::{AgentStatus, Summary};

/// 关闭任务时 worktree 改成的名字：`.closing-<Unix 秒>-<任务编号>`。
const CLOSING_PREFIX: &str = ".closing-";
/// 恢复会话后在这段时间内（或者还没画出输入框时）异常退出，就认为没有可以恢复的会话。
const RESUME_GRACE: Duration = Duration::from_secs(5);

/// 新建任务时的选择，没设置的按配置默认。
#[derive(Debug, Clone, Default)]
pub struct TaskOptions {
    /// 改项目里的哪个仓库，默认是项目本身（项目就是仓库时）或项目里的第一个仓库。
    pub repo: Option<PathBuf>,
    /// 基于哪个分支，默认是仓库的当前分支。
    pub base: Option<String>,
    /// 新分支的名字，默认是 `duolo/<编号>-<需求>`。
    pub branch: Option<String>,
    /// 任务的标题，默认取需求的第一行（调度 bot 的方案里每项有自己的标题）。
    pub title: Option<String>,
    /// 写代码的 Agent。
    pub writer: Option<AgentKind>,
    /// 审阅的 Agent。
    pub reviewer: Option<AgentKind>,
    /// 写代码的 Agent 在终端里还是聊天模式下运行，默认和上次一样。选了的记下来，下次照着用。
    pub surface: Option<Surface>,
    /// 从哪个 GitHub issue 建的：记在任务上，没自己定分支名时分支名带上 issue 编号（见 [`IssueRef::branch_label`]）。
    pub issue: Option<IssueRef>,
    /// 写代码的 Agent 不问你能做多少事，没选时按设置（见 `crate::permissions`）。
    pub permission: Option<Permission>,
    /// 别的设备发来的哪条命令（命令编号），记在任务上（见 [`Task::origin`]）。
    pub origin: Option<String>,
    /// Images that go with the request (files under `attachments/`), see [`Task::images`].
    pub images: Vec<duolo_core::Image>,
    /// The account the writer uses (`Account::id`), see [`Task::account`]; None: the one chosen for its kind.
    pub account: Option<String>,
}

/// `repo` is a repository's root inside the project folder `root`, or it is `NoRepository`. Compared by real path:
/// `<project>/../other` starts with the project too, as written.
pub(crate) fn check_repo_in(root: &Path, repo: &Path) -> Result<()> {
    let inside = match (repo.canonicalize(), root.canonicalize()) {
        (Ok(repo), Ok(root)) => repo.starts_with(root),
        _ => false,
    };
    if !inside || !duolo_git::is_repo_root(repo) {
        return Err(UserError::NoRepository.into());
    }
    Ok(())
}

/// 新任务的标题：选项里给了就用它，否则取需求的第一行。
fn title_of(prompt: &str, opts: &TaskOptions) -> String {
    match opts.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(title) => title.to_string(),
        None => derive_title(prompt),
    }
}

/// 关闭任务的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Closed {
    /// 没提交的改动保存到了哪个分支；没有要保存的为 None。
    pub saved_to: Option<String>,
    /// 工作目录已经不是 git worktree，没有删除，留在这里。
    pub left_at: Option<PathBuf>,
}

/// 准备好、还没建 worktree 的新任务，见 [`Engine::prepare_task`]。
#[derive(Debug, Clone)]
pub struct NewTask {
    pub(crate) task: Task,
    pub(crate) repo: PathBuf,
    /// 分出的任务：照着这个 worktree 现在的样子建（见 [`Engine::prepare_fork`]）。
    pub(crate) like: Option<PathBuf>,
}

impl NewTask {
    /// 建分支和 worktree，再把被 git 忽略、又要带过去的文件（`.env` 这些，见 [`duolo_git::copy_ignored`]）
    /// 从主仓库复制过去；分出的任务从原来那个任务的 worktree 复制。复制不了的不影响建任务。
    pub fn check_out(&self) -> Result<()> {
        // 直接在项目文件夹里运行：没有要建的。
        if self.task.in_place {
            return Ok(());
        }
        match &self.like {
            Some(from) => {
                let snapshot = duolo_git::snapshot_commit(from, crate::switch::FORK_MESSAGE)?;
                duolo_git::add_worktree_like(&self.repo, &self.task.worktree, &self.task.branch, &snapshot)?;
            }
            None => duolo_git::add_worktree(&self.repo, &self.task.worktree, &self.task.branch, &self.task.base)?,
        }
        let from = self.like.as_deref().unwrap_or(&self.repo);
        let _ = duolo_git::copy_ignored(from, &self.task.worktree);
        Ok(())
    }
}

/// 正在关闭的任务，见 [`Engine::begin_close`]。
#[derive(Debug)]
pub struct Closing {
    task: Task,
    repo: Option<PathBuf>,
    sessions: Vec<Session>,
    chats: Vec<Chat>,
    review: Option<ReviewJob>,
}

impl Closing {
    /// 停下 Agent，保存没提交的改动，删除 worktree。
    pub fn run(&mut self) -> Result<Closed> {
        // Agent 都停下来之后再保存，免得保存之后又写进来新的改动。
        stop_all(std::mem::take(&mut self.sessions), std::mem::take(&mut self.chats), self.review.take());
        let task = &self.task;
        let mut closed = Closed::default();
        // 直接在项目文件夹里运行的：那是用户自己的文件夹，什么都不动。
        if task.in_place {
            return Ok(closed);
        }
        if task.worktree.exists() {
            match &self.repo {
                Some(repo) if duolo_git::is_worktree(&task.worktree) => {
                    let fallback = format!("duolo/{}-saved", task.id);
                    let message = duolo_core::t("task.commitMessage");
                    let saved = duolo_git::save_worktree(&task.worktree, &task.base, &fallback, &message)
                        .map_err(save_error)?;
                    let late = remove_worktree(task, repo, &fallback, &message)?;
                    closed.saved_to = late.or(saved);
                }
                // 主仓库没了，或者 `.git` 被删了：没法保存里面的改动，目录留给用户自己处理。
                _ => closed.left_at = Some(task.worktree.clone()),
            }
        } else if let Some(repo) = &self.repo {
            // 目录已经不在（例如上次关到一半应用退出了）：登记还在的话一并删掉。
            let _ = duolo_git::remove_worktree(repo, &task.worktree, true);
        }
        Ok(closed)
    }
}

/// 同时停下这些 Agent 和审阅，等它们的进程都消失。
fn stop_all(sessions: Vec<Session>, chats: Vec<Chat>, reviews: impl IntoIterator<Item = ReviewJob>) {
    std::thread::scope(|scope| {
        for mut session in sessions {
            scope.spawn(move || session.stop());
        }
        for mut chat in chats {
            scope.spawn(move || chat.stop());
        }
        for review in reviews {
            scope.spawn(move || review.stop());
        }
    });
}

/// 把 worktree 改名让开，删掉它的登记，再在后台删除文件（`node_modules` 这类目录删起来很慢）。改名是一步完成的：
/// 文件被占用时（Windows）直接失败，不会出现删了一半的目录。
/// 改名的同时可能刚好又写进来一点，之后再保存一次，返回保存到了哪个分支。
fn remove_worktree(task: &Task, repo: &Path, fallback: &str, message: &str) -> Result<Option<String>> {
    let worktree = &task.worktree;
    // 放在同一层目录里：子模块记着到主仓库的相对路径，层数变了就打不开了。
    let moved = worktree.with_file_name(format!("{CLOSING_PREFIX}{}-{}", now_secs(), task.id));
    rename_when_free(worktree, &moved).map_err(|err| {
        if duolo_core::process::is_busy(&err) {
            return UserError::FolderInUse { path: worktree.display().to_string() }.into();
        }
        anyhow::Error::new(err).context(format!("cannot remove {}", worktree.display()))
    })?;
    let removed = duolo_git::save_moved_worktree(&moved, fallback, message)
        .map_err(save_error)
        .and_then(|late| duolo_git::remove_worktree(repo, worktree, true).map(|()| late));
    match removed {
        Ok(late) => {
            std::thread::spawn(move || std::fs::remove_dir_all(moved));
            Ok(late)
        }
        Err(err) => {
            // 又有没法保存的内容，或者登记删不掉（例如用 `git worktree lock` 锁住了）：改回原名，当作没关。
            rename_when_free(&moved, worktree)
                .with_context(|| format!("cannot move {} back to {}", moved.display(), worktree.display()))?;
            Err(err)
        }
    }
}

/// 改名。Windows 上刚结束的进程可能还占着目录里的文件，等一会儿再试。
fn rename_when_free(from: &Path, to: &Path) -> std::io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::rename(from, to) {
            Err(err) if duolo_core::process::is_busy(&err) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

pub struct Engine {
    pub(crate) tools: crate::tools::ToolAccess,
    pub(crate) paths: Paths,
    config: Config,
    pub(crate) agents: Registry,
    store: Store,
    /// 内存里的状态。只通过 [`Engine::update`] 修改，别的进程改了由 [`Engine::sync`] 读进来。
    pub(crate) state: State,
    /// 内存里的状态对应 `state.json` 的哪个版本。
    stamp: Option<Stamp>,
    /// 启动时发现、要告诉用户的问题（数据文件损坏、配置或插件写错了）。
    notices: Vec<UserError>,
    pub(crate) sessions: HashMap<AgentKey, Session>,
    /// 在聊天模式下运行的 Agent（见 `chat.rs`）。一个 Agent 只会在 `sessions`、`chats` 之一里。
    pub(crate) chats: HashMap<AgentKey, Chat>,
    /// 每次启动进程都分配一个新编号，界面据此判断要不要重新订阅输出。
    pub(crate) session_ids: HashMap<AgentKey, u64>,
    next_session_id: u64,
    /// 以"恢复会话"方式启动、还在观察期内的 Agent。
    pub(crate) resuming: HashSet<AgentKey>,
    /// Agents started with optional options (assigned session id, extra instructions) and still in the grace
    /// period: the options they were given.
    trying: HashMap<AgentKey, Vec<String>>,
    /// 钩子命令用的程序（Duolo 自己，见 `duolo_core::hook`）；没设置时不装钩子。
    pub(crate) hook_program: Option<PathBuf>,
    /// 放 `duolo` 命令的目录，排在 Agent 的 PATH 最前面（见 [`Engine::set_cli_dir`]）。
    cli_dir: Option<PathBuf>,
    /// The environment each agent was last started with (terminal or chat): where it keeps its data follows it
    /// (see `Engine::home_of`), not the settings as they are now.
    pub(crate) launch_env: HashMap<AgentKey, Vec<(String, String)>>,
    /// Optional options an agent refused in this run (too old, or renamed later): not given to that kind again.
    pub(crate) refused_options: HashMap<AgentKind, HashSet<String>>,
    reviews: HashMap<TaskId, ReviewJob>,
    /// 审阅结论使用的语言（英文名），跟随界面语言。
    reply_language: String,
    /// Actions registered from outside the engine (the plugin host's `plugin.install`, later plugins' `bot_tools`).
    pub(crate) extra_actions: Vec<std::sync::Arc<dyn crate::actions::Action>>,
    /// Actions that come and go (see [`Engine::add_action_source`]).
    pub(crate) action_sources: Vec<crate::actions::ActionSource>,
    /// 上次叫来审阅的 Agent（`settings.json` 的 `reviewer`）。
    last_reviewer: Option<AgentKind>,
    /// 上次选的运行方式（`settings.json` 的 `surface`），新任务照着用。
    pub(crate) last_surface: Option<Surface>,
    pane: Size,
    /// 每个 Agent 终端自己的尺寸：分屏时两格宽度不同，不能共用一个。没有时用 `pane`。
    sizes: HashMap<AgentKey, Size>,
    /// 多个账号，见 `accounts.rs`。
    pub(crate) accounts: crate::accounts::Accounts,
    agent_packages: Box<dyn Fn(&str) -> bool + Send + Sync>,
    /// Whether voice input is on, read from the settings file again only when the file changed (the terminal UI
    /// asks on every frame).
    voice: std::sync::Mutex<(Option<std::time::SystemTime>, bool)>,
    /// The dispatch bot's switch, cached like `voice`.
    dispatch: std::sync::Mutex<(Option<std::time::SystemTime>, bool)>,
    on_output: Option<OutputHook>,
    diffs: Diffs,
    /// 正在关闭的任务：不再启动它的 Agent。
    closing: HashSet<TaskId>,
    /// 事件流和远程命令用到的状态，见 `live.rs`。
    pub(crate) live: LiveState,
    /// Hooks that may change a new task's request or a message before it is used (see `hooks.rs`).
    prompt_hooks: Option<std::sync::Arc<dyn crate::hooks::PromptHooks>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("root", &self.paths.root())
            .field("projects", &self.state.projects.len())
            .field("tasks", &self.state.tasks.len())
            .field("live_sessions", &self.sessions.len())
            .finish_non_exhaustive()
    }
}

/// How the branches Duolo names for tasks begin (`duolo/12-export-orders`).
pub(crate) const AUTO_BRANCH_PREFIX: &str = "duolo/";

impl Engine {
    /// 读取配置和状态。
    pub fn open(paths: Paths) -> Result<Self> {
        paths.ensure()?;
        let mut notices = Vec::new();
        // 配置写错了不拦着启动：先用默认配置，告诉用户哪里错了。文件是用户手写的，不动它。
        let config = Config::load(&paths.config_file()).unwrap_or_else(|err| {
            let path = paths.config_file().display().to_string();
            notices.push(UserError::ConfigInvalid { path, detail: err.root_cause().to_string().trim().to_string() });
            Config::default()
        });
        let (agents, problems) = Registry::load(&config, &paths.agents());
        notices.extend(problems);
        let store = Store::new(paths.state_file());
        let mut live = LiveState::new(paths.events());
        let (state, stamp) = {
            let _lock = store.lock()?;
            let loaded = store.load()?;
            let mut state = loaded.state;
            if let Some(damaged) = &loaded.damaged {
                let path = damaged.display().to_string();
                if loaded.restored {
                    notices.push(UserError::StateRestored { path });
                } else {
                    // 从空的开始，但编号不能和磁盘上留着的 worktree 撞上。
                    state.next_task_id = state.next_task_id.max(highest_task_id(&paths) + 1);
                    store.save(&state)?;
                    notices.push(UserError::StateReset { path });
                }
            } else if !loaded.missing {
                store.ensure_backup(&state);
                live.log.prune(&state.tasks.iter().map(|t| t.id).collect::<Vec<_>>());
            }
            if let Some(off) = crate::automation::old_plugin_switch(&paths) {
                if off && state.automations.iter().any(|a| a.enabled) {
                    state.automations.iter_mut().for_each(|a| a.enabled = false);
                    store.save(&state)?;
                }
                crate::automation::forget_old_plugin(&paths)?;
            }
            (state, store.stamp())
        };
        remove_leftovers(&paths.worktrees());
        crate::review::remove_leftovers(&paths.reviews());
        // Voice input was a plugin once; whoever turned it off there keeps it off.
        let _ = Settings::migrate_voice_switch(&paths);
        let _ = Settings::migrate_account_switch(&paths);
        let _ = Settings::migrate_dispatch_switch(&paths);
        let _ = Settings::forget_panel_plugins(&paths);
        let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
        let last_reviewer = settings.reviewer.clone().map(AgentKind);
        let last_surface = settings.surface;
        Ok(Self {
            tools: Default::default(),
            paths,
            config,
            agents,
            store,
            state,
            stamp,
            notices,
            sessions: HashMap::new(),
            chats: HashMap::new(),
            session_ids: HashMap::new(),
            next_session_id: 1,
            resuming: HashSet::new(),
            trying: HashMap::new(),
            hook_program: None,
            cli_dir: None,
            refused_options: HashMap::new(),
            launch_env: HashMap::new(),
            reviews: HashMap::new(),
            reply_language: duolo_core::config::DEFAULT_REPLY_LANGUAGE.to_string(),
            extra_actions: Vec::new(),
            action_sources: Vec::new(),
            last_reviewer,
            last_surface,
            pane: Size::new(24, 80),
            sizes: HashMap::new(),
            accounts: crate::accounts::Accounts::new(&settings),
            agent_packages: Box::new(|_| true),
            voice: std::sync::Mutex::new((None, settings.voice_enabled())),
            dispatch: std::sync::Mutex::new((None, settings.dispatch_enabled())),
            on_output: None,
            diffs: Diffs::default(),
            closing: HashSet::new(),
            live,
            prompt_hooks: None,
        })
    }

    /// Which built-in plugins declaring agents are on, as the plugin host knows them.
    pub fn set_agent_packages(&mut self, enabled: impl Fn(&str) -> bool + Send + Sync + 'static) {
        self.agent_packages = Box::new(enabled);
    }

    /// Voice input is on (Settings → Voice). Cheap: the settings file is read again only after it changed.
    pub fn voice_enabled(&self) -> bool {
        self.switch(&self.voice, Settings::voice_enabled)
    }

    /// The dispatch bot is on (Settings → General). Cheap, like [`Engine::voice_enabled`].
    pub fn dispatch_enabled(&self) -> bool {
        self.switch(&self.dispatch, Settings::dispatch_enabled)
    }

    /// The dispatch bot's actions fail with `dispatchOff` while it is off.
    pub fn require_dispatch(&self) -> Result<()> {
        if !self.dispatch_enabled() {
            return Err(UserError::DispatchOff.into());
        }
        Ok(())
    }

    /// A switch in the settings file, read again only after the file changed (the terminal UI asks every frame).
    fn switch(
        &self,
        cache: &std::sync::Mutex<(Option<std::time::SystemTime>, bool)>,
        read: fn(&Settings) -> bool,
    ) -> bool {
        let file = self.paths.settings_file();
        let modified = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        let mut cached = cache.lock().unwrap_or_else(|p| p.into_inner());
        if cached.0 != modified {
            *cached = (modified, Settings::load(&file).as_ref().map(read).unwrap_or(true));
        }
        cached.1
    }

    /// Whether the built-in plugin that declares an agent (its `package`) is on. The id comes from the agent's
    /// declaration; the engine names no plugin.
    pub fn package_enabled(&self, package: &str) -> bool {
        (self.agent_packages)(package)
    }

    fn require_package(&self, package: &str) -> Result<()> {
        if !self.package_enabled(package) {
            return Err(UserError::PluginUnavailable { plugin: package.into() }.into());
        }
        Ok(())
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// 可用的 Agent 插件。
    pub fn agents(&self) -> &Registry {
        &self.agents
    }

    pub fn available_agents(&self) -> Registry {
        self.agents.selecting(|p| p.package().is_none_or(|id| self.package_enabled(id)))
    }

    pub fn available_agent(&self, kind: &AgentKind) -> Result<&Plugin> {
        let plugin = self.agents.get(kind)?;
        if let Some(id) = plugin.package() {
            self.require_package(id)?;
        }
        Ok(plugin)
    }

    /// Keep explicit preferences on disk, borrowing another adapter only while a package is disabled.
    fn preferred_agent(&self, preferred: &AgentKind, reviewing: bool) -> AgentKind {
        if self.agents.get(preferred).is_ok_and(|p| p.package().is_some_and(|id| !self.package_enabled(id))) {
            let available = self.available_agents();
            let choices: Vec<_> = available
                .iter()
                .filter(|p| !reviewing || !self.config.review_command.is_empty() || p.review().is_some())
                .collect();
            if let Some(plugin) = choices.iter().find(|p| p.is_installed()).or_else(|| choices.first()) {
                return plugin.kind();
            }
        }
        preferred.clone()
    }

    pub fn default_writer(&self) -> AgentKind {
        self.preferred_agent(&self.config.writer, false)
    }

    /// The quick agent for small one-off questions (plugins ask it through `agent/ask`, e.g. to name
    /// branches): `namer` in config.toml, else the quickest available agent. `None` when there is none.
    pub fn quick_agent(&self) -> Option<OneShot> {
        self.small_job(&self.config.namer)
    }

    fn small_job(&self, configured: &Option<Vec<String>>) -> Option<OneShot> {
        match configured {
            Some(argv) if argv.is_empty() => None,
            Some(argv) => Some(self.agents.clean(argv.clone().into())),
            None => self.available_agents().quick().map(|command| self.agents.clean(command)),
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// 启动时发现、要告诉用户的问题，取一次就清空。
    pub fn take_notices(&mut self) -> Vec<UserError> {
        std::mem::take(&mut self.notices)
    }

    /// 修改状态并保存。桌面应用、终端界面和 `duolo new` 可能同时在运行，所以独占 `state.json`，
    /// 在最新的内容上改；`change` 报错或保存失败时什么都不变。
    /// `change` 里只改状态，不做 git 操作之类费时间的事，也不再调用会修改状态的方法。
    pub(crate) fn update<R>(&mut self, change: impl FnOnce(&mut State) -> Result<R>) -> Result<R> {
        let lock = self.store.lock()?;
        let mut state = self.store.reload()?.unwrap_or_else(|| self.state.clone());
        let result = change(&mut state)?;
        self.store.save(&state)?;
        let stamp = self.store.stamp();
        drop(lock);
        self.adopt(state, stamp);
        Ok(result)
    }

    /// 读进别的进程做的修改。界面定期调用；没有变化时只看一眼文件时间。
    pub fn sync(&mut self) {
        let stamp = self.store.stamp();
        if stamp.is_none() || stamp == self.stamp {
            return;
        }
        if let Some(state) = self.store.peek() {
            self.adopt(state, stamp);
        }
    }

    /// 换成新的状态，已经不在的任务的进程和缓存一并清掉。
    /// 状态是准的：别的进程（命令行、手机）换下了这里正在跑的 Agent，就在这里停掉它，没发出去的消息交给接手的。
    fn adopt(&mut self, state: State, stamp: Option<Stamp>) {
        let old = std::mem::replace(&mut self.state, state);
        self.stamp = stamp;
        for id in old.tasks.iter().map(|t| t.id).filter(|id| self.state.task(*id).is_none()).collect::<Vec<_>>() {
            self.sessions.retain(|key, _| key.task != id);
            self.chats.retain(|key, _| key.task != id);
            self.sizes.retain(|key, _| key.task != id);
            self.reviews.remove(&id);
            self.diffs.remove(id);
            self.tools.forget(id);
            self.forget_task(id);
        }
        let gone: Vec<AgentKey> = self
            .sessions
            .keys()
            .chain(self.chats.keys())
            .filter(|key| self.state.task(key.task).is_some_and(|t| t.agent(key.agent).is_none()))
            .copied()
            .collect();
        for key in gone {
            self.sessions.remove(&key);
            self.chats.remove(&key);
            self.resuming.remove(&key);
            self.session_ids.remove(&key);
            let successor = self.writer_key(key.task).ok();
            self.hand_over(key, successor);
        }
    }

    /// 设置审阅结论使用的语言（英文名，例如 `Simplified Chinese`）。界面切换语言时调用。
    pub fn set_reply_language(&mut self, language: &str) {
        self.reply_language = language.to_string();
    }

    /// 回复用的语言（英文名），写给 Agent 的说明里用。
    pub(crate) fn reply_language(&self) -> &str {
        &self.reply_language
    }

    /// Agent 有新输出时调用，界面层用来触发重绘。
    pub fn set_output_hook(&mut self, hook: OutputHook) {
        self.on_output = Some(hook);
    }

    /// 设置 Agent 窗格的尺寸，并同步给所有运行中的会话（只有一个窗格的终端界面用）。
    pub fn set_pane_size(&mut self, size: Size) {
        self.pane = size;
        self.sizes.clear();
        for session in self.sessions.values_mut() {
            let _ = session.resize(size);
        }
    }

    /// 设置一个 Agent 终端的尺寸（桌面端每格各自调整，分屏时两格宽度不同）。也是之后新开的终端的默认尺寸。
    pub fn set_agent_size(&mut self, key: AgentKey, size: Size) {
        self.pane = size;
        self.sizes.insert(key, size);
        if let Some(session) = self.sessions.get_mut(&key) {
            let _ = session.resize(size);
        }
    }

    // ---- 项目 ----

    /// 把 `path` 加为项目；已添加过时直接返回已有项目。
    ///
    /// 项目就是一个工作文件夹：可以是一个 git 仓库（在仓库里的子目录时取仓库根目录），
    /// 也可以是装了好几个仓库的普通文件夹，甚至是空文件夹（之后在里面建仓库）。
    pub fn add_project(&mut self, path: &Path) -> Result<ProjectId> {
        if !path.is_dir() {
            return Err(UserError::NotAFolder { path: path.display().to_string() }.into());
        }
        let root = duolo_git::repo_root(path).unwrap_or_else(|_| path.to_path_buf());
        let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
        self.update(|state| {
            if let Some(existing) = state.projects.iter().find(|p| p.root == root) {
                return Ok(existing.id.clone());
            }
            let id = state.unique_project_id(&name);
            // 新加的项目排在最前面（侧边栏照这个顺序显示，可以拖动调整）。
            state.projects.insert(
                0,
                Project {
                    id: id.clone(),
                    name,
                    root,
                    setup: None,
                    databases: vec![],
                    plugin_grants: Default::default(),
                },
            );
            Ok(id)
        })
    }

    /// 调整项目的顺序：把 `id` 挪到 `before` 前面，`before` 为空时挪到最后。
    pub fn move_project(&mut self, id: &ProjectId, before: Option<&ProjectId>) -> Result<()> {
        self.update(|state| {
            let from = state.projects.iter().position(|p| &p.id == id).ok_or(UserError::ProjectNotFound)?;
            let project = state.projects.remove(from);
            let to =
                before.and_then(|b| state.projects.iter().position(|p| &p.id == b)).unwrap_or(state.projects.len());
            state.projects.insert(to, project);
            Ok(())
        })
    }

    /// 把项目从列表里去掉，不碰磁盘上的文件夹。项目里还有任务时报错：先关掉它们，
    /// 共用一个加锁的引擎时用 [`crate::ops::remove_project`]，它会逐个关闭任务再移除。
    pub fn remove_project(&mut self, id: &ProjectId) -> Result<()> {
        self.update(|state| {
            state.project(id).ok_or(UserError::ProjectNotFound)?;
            if state.tasks.iter().any(|t| &t.project == id) {
                return Err(UserError::ProjectHasTasks.into());
            }
            state.projects.retain(|p| &p.id != id);
            Ok(())
        })
    }

    /// 设置项目的初始化命令（新任务建好 worktree 后运行，见 [`Project::setup`]）。空的就是不运行。
    /// 只影响之后新建的任务。
    pub fn set_project_setup(&mut self, id: &ProjectId, command: Option<&str>) -> Result<()> {
        let command = command.map(str::trim).filter(|c| !c.is_empty()).map(String::from);
        self.update(|state| {
            state.project_mut(id).ok_or(UserError::ProjectNotFound)?.setup = command;
            Ok(())
        })
    }

    /// 任务里还没启动过的初始化终端（见 [`Engine::finish_task`]）：启动它们。没人在电脑前打开任务时
    /// （手机上建的、定时任务建的）和写代码的 Agent 一起启动。
    pub fn start_setup(&mut self, id: TaskId) -> Result<()> {
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        let keys: Vec<AgentKey> =
            task.agents.iter().filter(|a| a.setup && !a.launched).map(|a| task.key(a.id)).collect();
        for key in keys {
            if !self.agent_status(key).is_live() {
                self.start_agent(key)?;
            }
        }
        Ok(())
    }

    /// 在 `parent` 下新建文件夹 `name`，初始化为 git 仓库，并加为项目。
    pub fn create_project_folder(&mut self, parent: &Path, name: &str) -> Result<ProjectId> {
        let dir = new_folder(parent, name)?;
        if let Err(err) = duolo_git::init_repo(&dir) {
            // The folder was made just now and holds nothing of the user's: don't leave it behind.
            let _ = std::fs::remove_dir_all(&dir);
            return Err(err);
        }
        self.add_project(&dir)
    }

    /// 项目里的 git 仓库：项目本身是仓库时就是它自己，否则是项目文件夹里（往下两层）的仓库。
    pub fn repos_of(&self, project: &ProjectId) -> Result<Vec<PathBuf>> {
        Ok(repos_in(&self.state.project(project).ok_or(UserError::ProjectNotFound)?.root))
    }

    /// 在项目里建一个 git 仓库：`name` 为空时把项目文件夹本身初始化为仓库，否则新建子文件夹 `name`。
    /// 返回仓库路径。
    pub fn add_repo(&mut self, project: &ProjectId, name: Option<&str>) -> Result<PathBuf> {
        let dir = self.new_repo_dir(project, name)?;
        duolo_git::init_repo(&dir)?;
        Ok(dir)
    }

    /// [`Engine::add_repo`] 要初始化的文件夹。
    pub(crate) fn new_repo_dir(&self, project: &ProjectId, name: Option<&str>) -> Result<PathBuf> {
        let root = self.state.project(project).ok_or(UserError::ProjectNotFound)?.root.clone();
        match name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(name) => new_folder(&root, name),
            None => Ok(root),
        }
    }

    // ---- 任务 ----

    /// 新建任务：创建分支和 worktree，登记写代码的 Agent。Agent 在 [`Engine::start_agent`] 时才启动。
    ///
    /// `prompt` 可以为空：Agent 直接打开等用户在它的输入框里输入，第一次输入后用
    /// [`Engine::name_task`] 补上标题和分支名。
    pub fn create_task(&mut self, project: &ProjectId, prompt: &str) -> Result<TaskId> {
        self.create_task_with(project, prompt, &TaskOptions::default())
    }

    /// 和 [`Engine::create_task`] 一样，但可以指定基准分支、写代码和审阅的 Agent；没指定的按配置默认。
    pub fn create_task_with(&mut self, project: &ProjectId, prompt: &str, opts: &TaskOptions) -> Result<TaskId> {
        let new = self.prepare_task(project, prompt, opts)?;
        new.check_out()?;
        self.finish_task(new)
    }

    /// 新建任务的第一步：检查选择、定好名字、占住编号。之后用 [`NewTask::check_out`] 建 worktree（大仓库要好几秒，
    /// 不用拿着引擎），再用 [`Engine::finish_task`] 登记。
    /// What creating a task checks before anything is made, so a task that can't be made touches nothing (a remote
    /// base moves the local branch tracking it first, `ops::local_base`): its agents, its account, its repository and,
    /// when that has commits, the branch name the user chose and the base. The repository the task is made in; None
    /// when the project has none (git is optional: without a repository, or one without commits to branch from, the
    /// task runs in the folder itself).
    pub(crate) fn check_task(&self, project: &ProjectId, opts: &TaskOptions) -> Result<Option<PathBuf>> {
        let writer = opts.writer.clone().unwrap_or_else(|| self.default_writer());
        for kind in std::iter::once(&writer).chain(opts.reviewer.as_ref()) {
            self.available_agent(kind)?;
        }
        if let Some(id) = &opts.account {
            if !self.accounts_of(&writer)?.iter().any(|a| a.id() == *id) {
                return Err(UserError::AccountNotFound.into());
            }
        }
        let repo = match &opts.repo {
            Some(repo) => Some(repo.clone()),
            None => self.repos_of(project)?.into_iter().next(),
        };
        let root = &self.state.project(project).ok_or(UserError::ProjectNotFound)?.root;
        if let Some(repo) = &repo {
            check_repo_in(root, repo)?;
        }
        if let Some(repo) = repo.as_ref().filter(|r| duolo_git::has_commits(r)) {
            // The name the user chose: one git refuses, or that exists, is said at once.
            if let Some(name) = opts.branch.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
                if !duolo_git::is_valid_branch_name(repo, name) {
                    return Err(UserError::InvalidBranch { name: name.into() }.into());
                }
                if duolo_git::branch_exists(repo, name) {
                    return Err(UserError::BranchExists { name: name.into() }.into());
                }
            }
            // The base goes to git's command line as it is: one starting with `-` would be taken for an option.
            if let Some(base) = opts.base.as_deref().map(str::trim).filter(|b| b.starts_with('-')) {
                return Err(UserError::InvalidBranch { name: base.into() }.into());
            }
        }
        Ok(repo)
    }

    pub fn prepare_task(&mut self, project: &ProjectId, prompt: &str, opts: &TaskOptions) -> Result<NewTask> {
        let prompt = prompt.trim();
        let writer = opts.writer.clone().unwrap_or_else(|| self.default_writer());
        // The reviewer is kept on the task only when one was chosen; otherwise it is decided when needed (the one
        // called last time, the configured default), see `reviewer_of`.
        let reviewer = opts.reviewer.clone();
        let repo = self.check_task(project, opts)?;
        let project = self.state.project(project).cloned().ok_or(UserError::ProjectNotFound)?;
        let repo = match repo {
            Some(repo) if duolo_git::has_commits(&repo) => repo,
            folder => {
                return self.prepare_in_place(
                    folder.unwrap_or_else(|| project.root.clone()),
                    &project,
                    prompt,
                    writer,
                    reviewer,
                    opts,
                )
            }
        };
        let chosen = opts.branch.as_deref().map(str::trim).filter(|b| !b.is_empty());
        let base = match opts.base.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            Some(base) => base.to_string(),
            None => duolo_git::current_branch(&repo)?,
        };
        // 先占住编号再建 worktree，别的进程不会拿到同一个。
        let id = self.update(|state| Ok(state.allocate_task_id()))?;
        let title = title_of(prompt, opts);
        // 自动起的名字：从 issue 建的带上 issue 编号（`duolo/<编号>-issue-123-<标题>`），否则按需求。
        let auto = match &opts.issue {
            Some(issue) => issue.branch_label(),
            None => slug(&derive_title(prompt)),
        };
        let branch = match chosen {
            Some(name) => name.to_string(),
            None => duolo_git::unique_branch(&repo, &format!("{AUTO_BRANCH_PREFIX}{id}-{auto}")),
        };
        // 工作目录名：自己定了分支名时取分支名的最后一段，否则和自动起的分支名一样。
        let label = match chosen {
            Some(_) => slug(branch.rsplit('/').next().unwrap_or(&branch)),
            None => auto,
        };
        let worktree = self.paths.worktrees().join(&project.id.0).join(format!("{id}-{label}"));
        let writer_kind = writer.clone();
        let mut writer = AgentSpec::new(0, writer, AgentRole::Writer);
        if let Some(surface) = opts.surface {
            self.remember_surface(surface);
        }
        writer.surface = self.surface_for(&writer.kind, self.last_surface.unwrap_or_default());
        let task = Task {
            id,
            project: project.id,
            title,
            prompt: prompt.to_string(),
            branch,
            base,
            worktree,
            created_at: now_secs(),
            agents: vec![writer],
            repo: Some(repo.clone()),
            reviewer,
            review: None,
            earlier_reviews: Vec::new(),
            retired: Vec::new(),
            forked_from: None,
            automation: None,
            issue: opts.issue.clone(),
            permission: opts.permission,
            in_place: false,
            databases: Default::default(),
            plugin_grants: Default::default(),
            origin: opts.origin.clone(),
            plan: None,
            images: opts.images.clone(),
            inbox: Vec::new(),
            answers: Vec::new(),
            account: opts.account.clone().map(|id| duolo_core::TaskAccount { agent: writer_kind.clone(), id }),
        };
        Ok(NewTask { task, repo, like: None })
    }

    /// 新建一个直接在 `folder` 里运行的任务（项目不是 git 仓库，或者仓库还没有提交）：没有分支和工作目录。
    fn prepare_in_place(
        &mut self,
        folder: PathBuf,
        project: &Project,
        prompt: &str,
        writer: AgentKind,
        reviewer: Option<AgentKind>,
        opts: &TaskOptions,
    ) -> Result<NewTask> {
        let id = self.update(|state| Ok(state.allocate_task_id()))?;
        let writer_kind = writer.clone();
        let mut writer = AgentSpec::new(0, writer, AgentRole::Writer);
        if let Some(surface) = opts.surface {
            self.remember_surface(surface);
        }
        writer.surface = self.surface_for(&writer.kind, self.last_surface.unwrap_or_default());
        let task = Task {
            id,
            project: project.id.clone(),
            title: title_of(prompt, opts),
            prompt: prompt.to_string(),
            branch: String::new(),
            base: String::new(),
            worktree: folder.clone(),
            created_at: now_secs(),
            agents: vec![writer],
            repo: None,
            reviewer,
            review: None,
            earlier_reviews: Vec::new(),
            retired: Vec::new(),
            forked_from: None,
            automation: None,
            issue: opts.issue.clone(),
            permission: opts.permission,
            in_place: true,
            databases: Default::default(),
            plugin_grants: Default::default(),
            origin: opts.origin.clone(),
            plan: None,
            images: opts.images.clone(),
            inbox: Vec::new(),
            answers: Vec::new(),
            account: opts.account.clone().map(|id| duolo_core::TaskAccount { agent: writer_kind.clone(), id }),
        };
        Ok(NewTask { task, repo: folder, like: None })
    }

    /// 要用 git 的功能（审阅、看改动、合并、分出新任务）：直接在项目文件夹里运行的任务做不了。
    pub(crate) fn needs_git(&self, id: TaskId) -> Result<()> {
        match self.state.task(id) {
            Some(task) if task.in_place => Err(UserError::NeedsGit.into()),
            Some(_) => Ok(()),
            None => Err(UserError::TaskNotFound.into()),
        }
    }

    /// 新建任务的最后一步：登记。项目设了初始化命令的，任务里另开一个终端运行它（界面打开任务时启动，
    /// 见 [`Engine::start_setup`]），Agent 照常启动、不等它。
    pub fn finish_task(&mut self, new: NewTask) -> Result<TaskId> {
        let NewTask { mut task, .. } = new;
        let id = task.id;
        self.update(|state| {
            // The project may have been removed while the worktree was made.
            let setup = state.project(&task.project).ok_or(UserError::ProjectNotFound)?.setup.clone();
            if let Some(command) = setup.filter(|c| !c.trim().is_empty()) {
                let shell = AgentSpec::new(task.next_agent_id(), AgentKind::shell(), AgentRole::Shell);
                task.agents.push(AgentSpec { prompt: Some(command), setup: true, ..shell });
            }
            state.tasks.push(task);
            Ok(())
        })?;
        self.record_renamed(id, true);
        Ok(id)
    }

    /// 给还没有需求的任务补上需求：更新标题，并把自动起的分支名换成 `branch`（没给时按需求生成；
    /// 重名时加序号，失败时保留原分支名）。已经有需求的任务不变。
    pub fn name_task(&mut self, id: TaskId, prompt: &str, branch: Option<&str>) -> Result<()> {
        self.name_task_with_prompt(id, prompt, branch, None)
    }

    pub(crate) fn name_task_with_prompt(
        &mut self,
        id: TaskId,
        prompt: &str,
        branch: Option<&str>,
        initial: Option<(u32, &str)>,
    ) -> Result<()> {
        let prompt = prompt.trim();
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        // 调度 bot 的名字是固定的，说什么都不改。
        if prompt.is_empty() || !task.prompt.is_empty() || self.state.bot == Some(id) {
            return Ok(());
        }
        let title = derive_title(prompt);
        let in_place = task.in_place;
        let wanted = branch
            .map(str::trim)
            .filter(|b| duolo_git::is_valid_branch_name(&task.worktree, b))
            .map(String::from)
            .unwrap_or_else(|| format!("duolo/{}-{}", id, slug(&title)));
        let mut renamed = None;
        if !in_place && wanted != task.branch {
            let branch = duolo_git::unique_branch(&task.worktree, &wanted);
            if duolo_git::rename_branch(&task.worktree, &branch).is_ok() {
                renamed = Some(branch);
            }
        }
        self.update(|state| {
            let task = state.task_mut(id).ok_or(UserError::TaskNotFound)?;
            if let Some((id, sent)) = initial {
                if let Some(agent) = task.agent_mut(id) {
                    agent.prompt = Some(sent.to_string());
                }
            }
            task.prompt = prompt.to_string();
            task.title = title;
            task.branch = renamed.unwrap_or_else(|| task.branch.clone());
            Ok(())
        })?;
        self.record_renamed(id, false);
        Ok(())
    }

    /// 换掉任务自动起的分支名（`duolo/` 开头的）。用户自己定过的分支名不动；新名字不合法时忽略，重名时加序号。
    pub fn rename_branch(&mut self, id: TaskId, wanted: &str) -> Result<()> {
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        let wanted = wanted.trim();
        if !task.branch.starts_with("duolo/") || wanted == task.branch {
            return Ok(());
        }
        if !duolo_git::is_valid_branch_name(&task.worktree, wanted) {
            return Err(UserError::InvalidBranch { name: wanted.into() }.into());
        }
        let branch = duolo_git::unique_branch(&task.worktree, wanted);
        duolo_git::rename_branch(&task.worktree, &branch)?;
        self.update(|state| {
            state.task_mut(id).ok_or(UserError::TaskNotFound)?.branch = branch;
            Ok(())
        })?;
        self.record_renamed(id, false);
        Ok(())
    }

    /// Changes the branch the task is based on: its changes are counted against it, and review, merge and pull
    /// requests target it. [`crate::ops::set_base`] checks first, without the lock, that it is a local branch.
    pub(crate) fn set_base(&mut self, id: TaskId, base: &str) -> Result<()> {
        // Decided on the latest saved task: another Duolo may have changed the base and reviewed it since.
        self.update(|state| {
            let task = state.task_mut(id).ok_or(UserError::TaskNotFound)?;
            if base == task.base {
                return Ok(());
            }
            if task.in_place {
                return Err(UserError::NeedsGit.into());
            }
            if base == task.branch {
                return Err(UserError::BaseNotUsable { name: base.into() }.into());
            }
            // The review stays, marked as for the old base (see `Review::other_base`).
            task.mark_review_bases();
            task.base = base.to_string();
            Ok(())
        })
    }

    /// 修改任务标题。分支名不变，避免影响正在运行的 Agent。
    pub fn rename_task(&mut self, id: TaskId, title: &str) -> Result<()> {
        let title = title.trim();
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        if title.is_empty() || task.title == title {
            return Ok(());
        }
        self.update(|state| {
            state.task_mut(id).ok_or(UserError::TaskNotFound)?.title = title.to_string();
            Ok(())
        })?;
        self.record_renamed(id, false);
        Ok(())
    }

    /// 记一条"任务建好了 / 改名了"的事件，带上当前的标题和分支名。
    pub(crate) fn record_renamed(&mut self, id: TaskId, created: bool) {
        let Some(task) = self.state.task(id) else { return };
        let (title, branch) = (task.title.clone(), task.branch.clone());
        let kind =
            if created { EventKind::TaskCreated { title, branch } } else { EventKind::TaskRenamed { title, branch } };
        self.record(id, kind);
    }

    /// 结束任务的所有 Agent，删除 worktree，并从列表中移除。分支保留；没提交的改动先提交到分支上，
    /// 没法完整保存时报错，任务和 worktree 都留着。
    pub fn close_task(&mut self, id: TaskId) -> Result<Closed> {
        let mut closing = self.begin_close(id)?;
        let result = closing.run();
        self.finish_close(id, result)
    }

    /// 关闭任务的第一步：取走它的 Agent 和审阅。之后用 [`Closing::run`] 停止、保存、删除（要好几秒，不用拿着引擎），
    /// 再用 [`Engine::finish_close`] 登记。中间这段时间任务的 Agent 不会再启动。
    pub fn begin_close(&mut self, id: TaskId) -> Result<Closing> {
        let task = self.state.task(id).cloned().ok_or(UserError::TaskNotFound)?;
        if !self.closing.insert(id) {
            return Err(UserError::TaskClosing.into());
        }
        let repo = task.repo.clone().or_else(|| self.state.project(&task.project).map(|p| p.root.clone()));
        let sessions = self.sessions.extract_if(|key, _| key.task == id).map(|(_, session)| session).collect();
        let chats = self.chats.extract_if(|key, _| key.task == id).map(|(_, chat)| chat).collect();
        Ok(Closing { task, repo, sessions, chats, review: self.reviews.remove(&id) })
    }

    /// 关闭任务的最后一步：`result` 是 [`Closing::run`] 的结果，失败时任务照旧。
    pub fn finish_close(&mut self, id: TaskId, result: Result<Closed>) -> Result<Closed> {
        self.closing.remove(&id);
        let closed = result?;
        // The task's folder is gone: the agents' trust records for it go too (one still there, a task run in
        // the project folder, keeps them; see `Plugin::forget_trust`). Its hook events are not needed either.
        if let Some(task) = self.state.task(id) {
            for agent in task.agents.iter().chain(&task.retired) {
                if let Ok(plugin) = self.agents.get(&agent.kind) {
                    let _ = plugin.forget_trust(&self.home_of(task.key(agent.id)), &task.worktree);
                }
            }
            // The environments its agents were started with (they may hold an account's keys) are not needed now.
            self.launch_env.retain(|key, _| key.task != id);
            for agent in task.agents.iter().chain(&task.retired) {
                let dir = self.hook_dir(task.key(agent.id));
                let _ = std::fs::remove_dir_all(&dir);
                let _ = std::fs::remove_file(dir.with_extension("settings.json"));
            }
            self.forget_handoffs(id);
        }
        self.update(|state| {
            state.tasks.retain(|t| t.id != id);
            Ok(())
        })?;
        self.record(id, EventKind::TaskClosed);
        Ok(closed)
    }

    /// 任务正在关闭。
    pub fn is_closing(&self, id: TaskId) -> bool {
        self.closing.contains(&id)
    }

    /// 给任务加上审阅 Agent 并启动；已有审阅者时直接启动它。
    pub fn start_reviewer(&mut self, task: TaskId) -> Result<AgentKey> {
        let kind = self.reviewer_of(task)?;
        self.start_reviewer_with(task, kind)
    }

    /// Starts `kind` in the terminal to review the task, read-only (its `review_args` / `review_env`); an agent
    /// that has no read-only way to start is refused. It becomes the task's reviewer only when it can also
    /// review in the background, which the task's reviewer is used for as well.
    pub fn start_reviewer_with(&mut self, task: TaskId, kind: AgentKind) -> Result<AgentKey> {
        self.needs_git(task)?;
        if !self.available_agent(&kind)?.reviews_in_terminal() {
            return Err(UserError::ReviewNotConfigured.into());
        }
        if self.reviews_in_background(&kind) {
            self.set_reviewer(task, kind.clone())?;
        }
        let agent_id = self.update(|state| {
            let t = state.task_mut(task).ok_or(UserError::TaskNotFound)?;
            if let Some(existing) = t.agents.iter().find(|a| a.role == AgentRole::Reviewer && a.kind == kind) {
                return Ok(existing.id);
            }
            let id = t.next_agent_id();
            t.agents.push(AgentSpec::new(id, kind.clone(), AgentRole::Reviewer));
            Ok(id)
        })?;
        let key = AgentKey { task, agent: agent_id };
        self.start_agent(key)?;
        Ok(key)
    }

    /// `kind` can review in the background: its own review command, or the custom one from config.toml.
    pub fn reviews_in_background(&self, kind: &AgentKind) -> bool {
        !self.config.review_command.is_empty() || self.agents.get(kind).is_ok_and(|p| p.review().is_some())
    }

    // ---- 后台审阅 ----

    /// 在后台审阅任务相对基准分支的全部改动。已经在审阅时什么也不做。
    pub fn start_review(&mut self, id: TaskId) -> Result<()> {
        self.start_review_for(id, None)
    }

    /// 同 [`Engine::start_review`]，`reason` 是为什么审（调度或命令行发起时说明），记在结论上。
    /// 上一轮有逐条问题时，这一轮是复审：把那些问题和写代码的 Agent 的回应交给审阅者核对。
    pub fn start_review_for(&mut self, id: TaskId, reason: Option<String>) -> Result<()> {
        self.start_review_with(id, reason, None)
    }

    /// Like [`Engine::start_review_for`], and `focus` is what the user asks the reviewer to look at: added to its
    /// instructions as the user's words, and kept on the verdict.
    pub fn start_review_with(&mut self, id: TaskId, reason: Option<String>, focus: Option<String>) -> Result<()> {
        self.start_review_as(id, reason, focus, false, None)
    }

    /// Native review is opt-in per plugin. A configured command takes precedence over the plugin.
    pub fn can_self_review(&self, kind: &AgentKind) -> bool {
        self.config.review_command.is_empty() && self.available_agent(kind).is_ok_and(Plugin::supports_self_review)
    }

    /// Run the writer's native review in a copy without changing the preferred independent reviewer.
    pub fn start_self_review(&mut self, writer: AgentKey) -> Result<()> {
        if self.reviews.contains_key(&writer.task) {
            return Err(UserError::ReviewChanged.into());
        }
        if self.writer_key(writer.task)? != writer {
            return Err(UserError::TaskChanged.into());
        }
        let kind = self.plugin_of(writer)?.kind();
        if !self.can_self_review(&kind) {
            return Err(UserError::ReviewNotConfigured.into());
        }
        let account = self.task_account(writer).unwrap_or_else(|| self.account_of(writer, &kind));
        self.start_review_as(writer.task, None, None, true, Some((kind, account)))
    }

    /// Like [`Engine::start_review_with`], the reviewer running as its kind's chosen account, as a session of its kind
    /// would. An explicit identity keeps the writer's account or retries the original reviewer on the next account.
    fn start_review_as(
        &mut self,
        id: TaskId,
        reason: Option<String>,
        focus: Option<String>,
        self_review: bool,
        identity: Option<(AgentKind, Account)>,
    ) -> Result<()> {
        if self.reviews.contains_key(&id) {
            return Ok(());
        }
        self.check_open(id)?;
        self.needs_git(id)?;
        let (reviewer, account) = match identity {
            Some((kind, account)) => (kind, Some(account)),
            None => (self.reviewer_of(id)?, None),
        };
        self.available_agent(&reviewer)?;
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        let fork = self.fork_of(task);
        let mut prompt = self.config.review_prompt_for(&task.base, &fork, &self.reply_language, CHANGES_IN_FILE);
        if let Some(follow_up) = follow_up(task) {
            prompt = format!("{prompt}\n\n{follow_up}");
        }
        // What the previous round reviewed, to tell this one what changed since.
        let since = task
            .review
            .as_ref()
            .filter(|r| r.ok && !r.self_review && same_base(task, r))
            .and_then(|r| r.commit.clone());
        let focus = focus.map(|f| f.trim().to_string()).filter(|f| !f.is_empty());
        if let Some(focus) = &focus {
            prompt = format!("{prompt}\n\n{}", REVIEW_FOCUS.replace("{focus}", focus));
        }
        // config.toml 里写了 review_command 时用它，否则用审阅 Agent 自己的只读审阅命令。
        let (mut command, stream, account) = match &self.config.review_command {
            custom if !custom.is_empty() => (self.agents.clean(custom.clone().into()), None, None),
            _ => {
                let account = account.unwrap_or_else(|| self.chosen_account(&reviewer));
                let plugin = self.agents.get(&reviewer)?;
                let command = if self_review {
                    self.agents.clean(plugin.self_review().ok_or(UserError::ReviewNotConfigured)?)
                } else {
                    self.agents.review(&reviewer)?
                };
                (command, plugin.review_stream(), Some(account))
            }
        };
        if let Some(account) = &account {
            command.env.extend(self.vars_for(&reviewer, account));
        }
        if let Some(stream) = stream.filter(|_| self.config.review_prompt == DEFAULT_REVIEW_PROMPT) {
            let instructions = if self_review {
                stream.native_review_instructions().unwrap_or(REVIEW_PROGRESS)
            } else {
                REVIEW_PROGRESS
            };
            prompt = format!("{prompt}\n\n{instructions}");
        }
        let copy = crate::review::copy_dir(&self.paths.reviews(), id.0);
        let mut job = ReviewJob::spawn(&command, stream, &prompt, task.worktree.clone(), copy, fork, since)?;
        job.account = account.map(|a| a.id());
        job.reviewer = Some(reviewer.clone());
        job.self_review = self_review;
        job.reason = reason.map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
        job.focus = focus;
        job.base = Some(task.base.clone());
        self.reviews.insert(id, job);
        let run = self.record(id, EventKind::ReviewStarted { reviewer: reviewer.0 });
        if let Some(job) = self.reviews.get_mut(&id) {
            job.run = run;
        }
        Ok(())
    }

    /// 写代码的 Agent 回应最近一次审阅的第 `item` 条：改了，或者不改（`note` 说明怎么改的、为什么不改）。
    /// 再回应一次覆盖上一次；改了的话之前"还是要改"的决定也就办完了。
    pub fn reply_finding(&mut self, id: TaskId, item: u32, fixed: bool, note: &str) -> Result<()> {
        self.update(|state| {
            let finding = state.task_mut(id).ok_or(UserError::TaskNotFound)?.finding_mut(item)?;
            finding.revision += 1;
            finding.reply = Some(FindingReply { fixed, note: note.trim().to_string(), at: now_secs() });
            // A new reply answers the decision before it: fixed, it is done; declined again, it is the user's to
            // decide again.
            finding.decision = None;
            Ok(())
        })
    }

    /// 你对第 `item` 条的决定：同意不改，或者还是要改（交回写代码的 Agent 由界面发消息）。
    pub fn decide_finding(&mut self, id: TaskId, item: u32, decision: Decision) -> Result<()> {
        self.decide_finding_seen(id, item, decision, None)
    }

    /// Puts `finding` back on the latest review as it was (a decision whose message couldn't be sent).
    pub(crate) fn put_finding(&mut self, id: TaskId, finding: duolo_core::Finding) -> Result<()> {
        self.update(|state| {
            let task = state.task_mut(id).ok_or(UserError::TaskNotFound)?;
            *task.finding_mut(finding.id)? = finding.clone();
            Ok(())
        })
    }

    pub(crate) fn decide_finding_seen(
        &mut self,
        id: TaskId,
        item: u32,
        decision: Decision,
        seen: Option<(u32, u64)>,
    ) -> Result<()> {
        self.update(|state| {
            let task = state.task_mut(id).ok_or(UserError::TaskNotFound)?;
            let round = task.review.as_ref().ok_or(UserError::NoReview)?.round.max(1);
            let finding = task.finding_mut(item)?;
            if let Some((expected_round, revision)) = seen {
                if expected_round != round
                    || revision != finding.revision
                    || finding.reply.as_ref().is_none_or(|r| r.fixed)
                    // Declined again after "fix it anyway" (saved so before a new reply cleared it) is the user's
                    // to decide again.
                    || finding.decision == Some(Decision::Accepted)
                {
                    return Err(UserError::ReviewChanged.into());
                }
            }
            finding.revision += 1;
            finding.decision = Some(decision);
            if decision == Decision::MustFix {
                // 交回去重新改，等它再回应。
                finding.reply = None;
            }
            Ok(())
        })
    }

    /// The user looked at `items` of review round `round` (each at the revision they saw) and closed the review: they
    /// leave Duolo Bot's list of what waits for you until they change. One that changed since, or another round, is
    /// left as it is.
    pub fn findings_looked(&mut self, id: TaskId, round: u32, items: &[duolo_core::FindingRevision]) -> Result<()> {
        self.update(|state| {
            let task = state.task_mut(id).ok_or(UserError::TaskNotFound)?;
            let review = task.review.as_mut().ok_or(UserError::NoReview)?;
            if review.round.max(1) != round.max(1) {
                return Ok(());
            }
            for seen in items {
                if let Some(finding) =
                    review.findings.iter_mut().find(|f| f.id == seen.item && f.revision == seen.revision)
                {
                    finding.looked = Some(seen.revision);
                }
            }
            Ok(())
        })
    }

    /// 任务的审阅 Agent：这个任务上次叫的，没有就是上次在任何任务里叫的，再没有按配置默认。
    pub fn reviewer_of(&self, id: TaskId) -> Result<AgentKind> {
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        Ok(self.preferred_agent(
            task.reviewer.as_ref().or(self.last_reviewer.as_ref()).unwrap_or(&self.config.reviewer),
            true,
        ))
    }

    /// 叫 `kind` 来审阅任务的改动，并记下这次的选择（这个任务和以后的新任务都先用它）。
    pub fn review_with(&mut self, id: TaskId, kind: AgentKind) -> Result<()> {
        self.set_reviewer(id, kind.clone())?;
        self.set_default_reviewer(kind)?;
        self.start_review(id)
    }

    /// 没选过审阅 Agent 的任务用谁：上次叫的，没有就按配置。
    pub fn default_reviewer(&self) -> AgentKind {
        self.preferred_agent(self.last_reviewer.as_ref().unwrap_or(&self.config.reviewer), true)
    }

    /// 设置里选的默认审阅 Agent（和叫它审阅一次一样记下来）。
    pub fn set_default_reviewer(&mut self, kind: AgentKind) -> Result<()> {
        self.available_agent(&kind)?;
        if self.last_reviewer.as_ref() != Some(&kind) {
            let path = self.paths.settings_file();
            let mut settings = Settings::load(&path)?;
            settings.reviewer = Some(kind.0.clone());
            settings.save(&path)?;
            self.last_reviewer = Some(kind);
        }
        Ok(())
    }

    pub fn cancel_review(&mut self, id: TaskId) {
        self.reviews.remove(&id);
    }

    /// The running review, by the number of its `review_started` event; None when none runs.
    pub fn review_run(&self, id: TaskId) -> Option<u64> {
        self.reviews.get(&id).and_then(|job| job.run)
    }

    /// Stops the review `run` (see [`Engine::review_run`]); another one running now is left alone
    /// (`ReviewChanged`), and nothing happens when none runs.
    pub fn cancel_review_run(&mut self, id: TaskId, run: u64) -> Result<()> {
        match self.reviews.get(&id) {
            Some(job) if job.run != Some(run) => Err(UserError::ReviewChanged.into()),
            Some(_) => {
                self.cancel_review(id);
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// What to send the writer for review round `round`, worded by [`Engine::findings_to_send`].
    pub fn findings_message(&self, id: TaskId, round: u32, items: Option<&[u32]>) -> Result<String> {
        self.findings_to_send(id, round, items).map(|(text, _)| text)
    }

    /// What to send the writer for review round `round`, and which findings it hands back: `items` when given that
    /// weren't answered yet; otherwise its open P0 and unverified possible blockers ([`Finding::blocking`]) not sent
    /// yet (the rest are optional: the user picks them).
    /// The whole verdict when it has no findings. `ReviewChanged` when the last round isn't `round` any more;
    /// `NoReview` when there is nothing to send.
    pub fn findings_to_send(&self, id: TaskId, round: u32, items: Option<&[u32]>) -> Result<(String, Vec<u32>)> {
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        let review = task.review.as_ref().filter(|r| r.ok).ok_or(UserError::NoReview)?;
        // A newer round running replaces this one's findings.
        if review.round.max(1) != round.max(1) || self.reviews.contains_key(&id) {
            return Err(UserError::ReviewChanged.into());
        }
        let reviewer =
            review.reviewer.clone().or_else(|| task.reviewer.clone()).unwrap_or_else(|| self.default_reviewer());
        let agent = self.agents.name(&reviewer);
        if review.findings.is_empty() {
            return Ok((format!("{}\n\n{}", tf("review.handoff", &[("agent", &agent)]), review.output), Vec::new()));
        }
        if let Some(missing) =
            items.and_then(|items| items.iter().find(|i| !review.findings.iter().any(|f| f.id == **i)))
        {
            return Err(UserError::FindingNotFound { item: *missing }.into());
        }
        let picked: Vec<&Finding> = review
            .findings
            .iter()
            .filter(|f| f.open() && f.reply.is_none() && f.decision != Some(Decision::MustFix))
            .filter(|f| match items {
                Some(items) => items.contains(&f.id),
                None => f.blocking() && f.sent_at.is_none(),
            })
            .collect();
        if picked.is_empty() {
            return Err(UserError::NoReview.into());
        }
        let lines: Vec<String> = picked.iter().map(|f| finding_line(f)).collect();
        let text = format!("{}\n\n{}", tf("review.handoffItems", &[("agent", &agent)]), lines.join("\n"));
        Ok((text, picked.iter().map(|f| f.id).collect()))
    }

    /// Notes that review round `round`'s findings `items` were handed to an agent to fix: one never handed back is
    /// left as it is, and later rounds are told not to raise it again.
    pub fn mark_findings_sent(&mut self, id: TaskId, round: u32, items: &[u32]) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let at = now_secs();
        self.update(|state| {
            let review = state.task_mut(id).and_then(|t| t.review.as_mut()).filter(|r| r.round.max(1) == round.max(1));
            for f in review.into_iter().flat_map(|r| &mut r.findings).filter(|f| items.contains(&f.id)) {
                f.sent_at = Some(at);
            }
            Ok(())
        })
    }

    /// What the running review's reviewer did lately, oldest first; empty when none runs.
    pub fn review_progress(&self, id: TaskId) -> Vec<String> {
        self.reviews.get(&id).map(ReviewJob::progress).unwrap_or_default()
    }

    /// Tentative findings belong to this run only and cannot be sent for repair.
    pub fn review_preview(&self, id: TaskId) -> Vec<Finding> {
        self.reviews.get(&id).map(ReviewJob::preview).unwrap_or_default()
    }

    /// The running job can be a self-review or the preference may have changed after launch.
    pub fn running_reviewer(&self, id: TaskId) -> Option<&AgentKind> {
        self.reviews.get(&id)?.reviewer.as_ref()
    }

    /// 正在审阅时返回开始时间（Unix 秒）。
    pub fn review_started_at(&self, id: TaskId) -> Option<u64> {
        self.reviews.get(&id).map(ReviewJob::started_at)
    }

    /// 收集已经结束的审阅，保存结论。界面定期调用，返回有新结论的任务。
    pub fn poll_reviews(&mut self) -> Vec<TaskId> {
        let mut results = Vec::new();
        // Reviews whose account ran out, to run again on the next one.
        let mut ran_out = Vec::new();
        for (&id, job) in &self.reviews {
            if let Some(result) = job.take_result() {
                let (ok, output) = match result {
                    Ok(output) => (true, output),
                    Err(failed) => {
                        let limit = (job.reviewer.as_ref(), job.account.as_ref(), failed.error.as_deref());
                        if let (Some(kind), Some(account), Some(error)) = limit {
                            let reviewer = self.agents.get(kind).ok();
                            if reviewer.is_some_and(|p| p.is_limit_error(error)) {
                                ran_out.push((id, kind.clone(), account.clone(), failed.text.clone()));
                            }
                        }
                        (false, failed.text)
                    }
                };
                let mut review = Review::new(now_secs(), ok, output);
                if ok && job.self_review && review.findings.is_empty() {
                    if let Some(stream) =
                        job.reviewer.as_ref().and_then(|k| self.agents.get(k).ok()).and_then(Plugin::review_stream)
                    {
                        review.findings = stream.native_findings(&review.output);
                    }
                }
                review.commit = job.commit().filter(|_| ok);
                review.reviewer = job.reviewer.clone();
                review.self_review = job.self_review;
                review.reason = job.reason.clone();
                review.focus = job.focus.clone();
                review.base = job.base.clone();
                results.push((id, review));
            }
        }
        // Run again as the next account, the way a session moves on: what ran out isn't a conclusion. With every
        // account spent (or switching off), the failure stands and says why.
        // Not run again (it can't start), the failure stands.
        for (id, kind, used, _) in ran_out {
            let Some((next, _)) = self.ran_out(&kind, &used) else { continue };
            let Some(job) = self.reviews.remove(&id) else { continue };
            match self.start_review_as(id, job.reason.clone(), job.focus.clone(), job.self_review, Some((kind, next))) {
                Ok(()) => results.retain(|(task, _)| *task != id),
                Err(err) => eprintln!("cannot run review {id} again on the next account: {err:#}"),
            }
        }
        if results.is_empty() {
            return Vec::new();
        }
        let put = |state: &mut State| {
            for (id, review) in &results {
                if let Some(task) = state.task_mut(*id) {
                    task.push_review(review.clone());
                }
            }
        };
        let saved = self.update(|state| {
            put(state);
            Ok(())
        });
        if saved.is_err() {
            // 没存上（例如磁盘满了）：至少这次运行里能看到结论。
            put(&mut self.state);
        }
        let done: Vec<TaskId> = results.iter().map(|(id, _)| *id).collect();
        // From the round that just finished: when the base changed while it ran, it is not the current one.
        for (id, review) in &results {
            self.reviews.remove(id);
            let verdict = review.verdict();
            let kind = EventKind::ReviewFinished {
                ok: review.ok,
                verdict: verdict.code().into(),
                issues: verdict.issues(),
                summary: review.summary().to_string(),
            };
            self.record(*id, kind);
        }
        done
    }

    /// The base branch the running review compares with (the task's base when it started).
    pub fn review_base(&self, id: TaskId) -> Option<String> {
        self.reviews.get(&id).and_then(|job| job.base.clone())
    }

    // ---- Agent 进程 ----

    /// 启动 Agent。第一次启动会带上需求，之后用恢复会话的方式启动。已在运行时什么也不做。
    pub fn start_agent(&mut self, key: AgentKey) -> Result<()> {
        if self.is_running(key) {
            return Ok(());
        }
        self.note_turn(key);
        self.spawn(key, false)
    }

    /// 恢复会话很快就异常退出时（通常是上次还没产生对话就被关掉了），改为带着需求重新开始。
    /// 界面定期调用，返回重新开始的 Agent。
    pub fn retry_failed_resumes(&mut self) -> Vec<AgentKey> {
        // What to start again, and whether fresh: one decision per process.
        let mut retry: Vec<(AgentKey, bool)> = Vec::new();
        // Exited with an error right away, complaining about an optional option: it does not know that option.
        // Remember it for this kind of agent and start again without it, the same way as before (a resumed
        // session is resumed again, not replaced).
        let keys: Vec<AgentKey> = self.trying.keys().copied().collect();
        for key in keys {
            let Some(session) = self.sessions.get_mut(&key) else {
                self.trying.remove(&key);
                continue;
            };
            match session.poll_exit() {
                Some(exit) if !exit.success => {
                    let options = self.trying.remove(&key).unwrap_or_default();
                    let Ok(plugin) = self.plugin_of(key) else { continue };
                    let kind = plugin.kind();
                    let said =
                        self.sessions.get(&key).map(|s| s.with_screen(|screen| screen.contents())).unwrap_or_default();
                    let refused: Vec<String> = options.into_iter().filter(|o| refuses_option(&said, o)).collect();
                    if !refused.is_empty() {
                        self.refused_options.entry(kind).or_default().extend(refused);
                        let resumed = self.resuming.remove(&key);
                        retry.push((key, !resumed));
                    }
                }
                Some(_) => {
                    self.trying.remove(&key);
                }
                None if session.started().elapsed() >= RESUME_GRACE => {
                    self.trying.remove(&key);
                }
                None => {}
            }
        }
        let keys: Vec<AgentKey> = self.resuming.iter().copied().collect();
        for key in keys {
            let Some(session) = self.sessions.get_mut(&key) else {
                self.resuming.remove(&key);
                continue;
            };
            match session.poll_exit() {
                Some(exit) if !exit.success => {
                    self.resuming.remove(&key);
                    retry.push((key, true));
                }
                Some(_) => {
                    self.resuming.remove(&key);
                }
                // 停在启动时的对话框上（信任目录等）不算恢复成功：选完之后才会真的去恢复。
                None if session.started().elapsed() >= RESUME_GRACE && self.can_take_message(key) => {
                    self.resuming.remove(&key);
                }
                None => {}
            }
        }
        retry.retain(|&(key, fresh)| self.spawn(key, fresh).is_ok());
        retry.into_iter().map(|(key, _)| key).collect()
    }

    /// 当前进程的编号；没有进程时为 None。
    pub fn session_id(&self, key: AgentKey) -> Option<u64> {
        self.sessions.contains_key(&key).then(|| self.session_ids.get(&key).copied()).flatten()
    }

    /// This kind of agent refused `option` earlier in this run.
    pub(crate) fn refuses(&self, kind: Option<&AgentKind>, option: &str) -> bool {
        kind.and_then(|k| self.refused_options.get(k)).is_some_and(|set| set.contains(option))
    }

    /// 正在关闭的任务不能再启动东西。
    pub(crate) fn check_open(&self, id: TaskId) -> Result<()> {
        if self.closing.contains(&id) {
            return Err(UserError::TaskClosing.into());
        }
        Ok(())
    }

    /// 任务从基准分支分出来的提交（算不出来时用基准分支的名字）。
    pub(crate) fn fork_of(&self, task: &Task) -> String {
        duolo_git::fork_point(&task.worktree, &task.base).unwrap_or_else(|_| task.base.clone())
    }

    /// 启动进程。`fresh` 为真时不恢复会话，重新带上需求。
    pub(crate) fn spawn(&mut self, key: AgentKey, fresh: bool) -> Result<()> {
        self.require_task_plugin(key.task)?;
        self.check_open(key.task)?;
        let spec = self.state.task(key.task).and_then(|task| task.agent(key.agent)).cloned();
        if let Some(agent) = &spec {
            self.available_agent(&agent.kind)?;
        }
        if self.runs_in_chat(key) {
            return self.spawn_chat(key, fresh);
        }
        self.chats.remove(&key);
        // 启动过的接着上次的会话；恢复不了的（不知道会话编号，插件又不能"恢复最近一次"）带着需求重新开始。
        let resumable =
            spec.as_ref().is_some_and(|a| self.plugin_of(key).is_ok_and(|p| p.can_resume(a.session.as_deref())));
        let resumed = !fresh && resumable && spec.as_ref().is_some_and(|a| a.launched);
        let fresh = !resumed;
        // 新开会话时能定编号的，由 Duolo 定：一开始就知道它的会话记录是哪个，不用猜。
        let kind = self.state.task(key.task).and_then(|t| t.agent(key.agent)).map(|a| a.kind.clone());
        let plugin = self.plugin_of(key)?;
        let can_assign =
            plugin.assigns_session() && !plugin.session_id_option().is_some_and(|o| self.refuses(kind.as_ref(), o));
        let instructions = plugin.instructions_option().map(str::to_string);
        let assigned = (!resumed && can_assign).then(|| uuid::Uuid::new_v4().to_string());
        self.use_account(key);
        let (mut spec, paste_later) = self.session_spec(key, fresh, assigned.as_deref())?;
        spec.env.extend(self.tool_session(key));
        self.launch_env.insert(key, spec.env.clone());
        self.trust_folder(key);
        let session = Session::spawn(spec)?;
        self.sessions.insert(key, session);
        self.forget_sent_images(key);
        if !resumed {
            // 需求已经随启动交给 Agent 了，排队的消息里有同样的话就不再发一遍。
            let prompt = self.state.task(key.task).map(|t| t.prompt.clone()).unwrap_or_default();
            self.drop_queued(key, &prompt);
            self.took_request(key, paste_later.is_some());
        }
        if let Some(text) = paste_later {
            self.queue_message(key, text);
        }
        self.unsettle(key);
        self.session_ids.insert(key, self.next_session_id);
        self.next_session_id += 1;
        if resumed {
            self.resuming.insert(key);
        } else {
            self.resuming.remove(&key);
        }
        let plugin = self.plugin_of(key)?;
        let trying: Vec<String> = [assigned.as_ref().and(plugin.session_id_option()), instructions.as_deref()]
            .into_iter()
            .flatten()
            .filter(|o| !self.refuses(kind.as_ref(), o))
            .map(str::to_string)
            .collect();
        if trying.is_empty() {
            self.trying.remove(&key);
        } else {
            self.trying.insert(key, trying);
        }
        // 换回来的 Agent 接回了原来的会话：准备好之后先告诉它这期间发生了什么。重新开始的话交接说明里都有了。
        let spec = self.state.task(key.task).and_then(|t| t.agent(key.agent));
        if let Some(note) = spec.and_then(|a| a.resume_note.clone()).filter(|_| resumed) {
            self.queue_message(key, note);
        }
        // 重新开始的不再是以前那次会话：记下定好的编号，定不了的等读到新的会话记录再记。
        let stale = self
            .state
            .task(key.task)
            .and_then(|t| t.agent(key.agent))
            .is_some_and(|a| !a.launched || (!resumed && a.session != assigned) || a.resume_note.is_some());
        if stale {
            self.update(|state| {
                if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                    agent.launched = true;
                    agent.resume_note = None;
                    // 另开的终端只在第一次运行交给它的命令（初始化命令），重新打开时是一个空的 shell。
                    if agent.role == AgentRole::Shell {
                        agent.prompt = None;
                    }
                    if !resumed {
                        agent.session.clone_from(&assigned);
                    }
                }
                Ok(())
            })?;
        }
        // 定好编号的新会话要从头读，不能当成恢复的（恢复的会跳过已有的内容）。
        self.watch_transcript(key, resumed);
        if assigned.is_some() {
            self.share_sessions(key.task);
        }
        Ok(())
    }

    pub fn stop_agent(&mut self, key: AgentKey) {
        self.sessions.remove(&key);
        self.chats.remove(&key);
    }

    /// 有进程在跑（终端或者聊天模式）。
    pub(crate) fn is_running(&mut self, key: AgentKey) -> bool {
        match (self.sessions.get_mut(&key), self.chats.get_mut(&key)) {
            (Some(session), _) => session.poll_exit().is_none(),
            (_, Some(chat)) => !matches!(chat.status(), duolo_chat::Status::Exited { .. }),
            _ => false,
        }
    }

    /// 订阅 Agent 的原始输出，先重放已有输出。Agent 没有运行时报错。
    pub fn attach(&self, key: AgentKey, sink: OutputSink) -> Result<()> {
        self.sessions.get(&key).ok_or(UserError::AgentNotRunning)?.attach(sink);
        Ok(())
    }

    /// A delayed request for an old process must not replace the new process's output sink.
    /// Older desktop clients omit the session number and subscribe to the current process.
    pub fn attach_session(&self, key: AgentKey, session: Option<u64>, sink: OutputSink) -> Result<()> {
        if session.is_some() && self.session_id(key) != session {
            return Ok(());
        }
        self.attach(key, sink)
    }

    /// 把按键或文字原样写给 Agent。
    /// Typing there takes over from Duolo (see `Engine::user_typed`).
    pub fn write(&mut self, key: AgentKey, bytes: &[u8]) -> Result<()> {
        self.user_typed(key, bytes);
        self.sessions.get_mut(&key).ok_or(UserError::AgentNotRunning)?.write(bytes)?;
        if !bytes.is_empty() {
            self.note_turn(key);
        }
        Ok(())
    }

    /// 粘贴一段文字（Agent 开启括号粘贴时带上标记），`submit` 为真时再按一次回车。
    /// `submit` false is text put in the input box for the user (pasted, dictated, a command for them to run),
    /// which is their draft from then on (see `Engine::user_typed`).
    pub fn paste(&mut self, key: AgentKey, text: &str, submit: bool) -> Result<()> {
        if !submit {
            self.user_typed(key, text.trim_end_matches(['\r', '\n']).as_bytes());
        }
        let (retry, delay) =
            self.plugin_of(key).map(|p| (p.keys().submit_retry, p.keys().submit_delay_ms)).unwrap_or_default();
        let session = self.sessions.get_mut(&key).ok_or(UserError::AgentNotRunning)?;
        let working = session.working_reports();
        session.paste(text)?;
        if submit {
            // A delayed Enter is pressed by `poll_submits`.
            if delay == 0 {
                session.write(b"\r")?;
            }
            if retry.is_some() || delay > 0 {
                let (delay, process) = (Duration::from_millis(delay), self.session_id(key));
                self.live.submitting.insert(key, crate::live::Submitting::new(text, retry, delay, process, working));
            }
        }
        Ok(())
    }

    pub fn session(&self, key: AgentKey) -> Option<&Session> {
        self.sessions.get(&key)
    }

    pub fn session_mut(&mut self, key: AgentKey) -> Option<&mut Session> {
        self.sessions.get_mut(&key)
    }

    pub fn agent_status(&mut self, key: AgentKey) -> AgentStatus {
        if let Some(chat) = self.chats.get_mut(&key) {
            return chat.status().into();
        }
        match self.sessions.get_mut(&key) {
            Some(session) => session.state().into(),
            None => AgentStatus::NotStarted,
        }
    }

    pub fn summary(&mut self) -> Summary {
        let mut summary = Summary::default();
        let terminal = self.sessions.values_mut().map(|s| AgentStatus::from(s.state()));
        let chat = self.chats.values_mut().map(|c| AgentStatus::from(c.status()));
        for status in terminal.collect::<Vec<_>>().into_iter().chain(chat) {
            match status {
                AgentStatus::NeedsInput => summary.needs_input += 1,
                AgentStatus::Running => summary.running += 1,
                _ => {}
            }
        }
        summary
    }

    /// Sessions and reviews an explicit quit would interrupt, including reviews preparing their snapshot.
    pub fn live_agent_count(&mut self) -> usize {
        self.sessions.values_mut().map(|s| usize::from(s.poll_exit().is_none())).sum::<usize>()
            + self.chats.values_mut().map(|c| usize::from(c.poll_exit().is_none())).sum::<usize>()
            + self.reviews.values().filter(|job| job.is_running()).count()
    }

    pub fn has_live_sessions(&mut self) -> bool {
        self.sessions.values_mut().any(|s| s.poll_exit().is_none())
            || self.chats.values_mut().any(|c| c.poll_exit().is_none())
    }

    /// 任务相对基准分支的改动统计。在后台算，这里马上返回最近一次的结果；第一次还没算完时是 None，
    /// 见 [`Engine::diff_pending`]。
    pub fn diff_stat(&mut self, task: TaskId) -> Option<DiffStat> {
        let t = self.state.task(task).filter(|t| !t.in_place)?;
        self.diffs.get(task, &t.worktree, &t.base)
    }

    pub fn diff_pending(&self, task: TaskId) -> bool {
        self.diffs.pending(task)
    }

    /// Stop all agents and reviews and wait for their process trees.
    pub fn shutdown(&mut self) {
        self.take_shutdown()();
    }

    /// Detach the owned processes under the engine lock, then run the stop outside it. Reviews that already
    /// finished are saved first: their outcome may not have been collected yet.
    pub fn take_shutdown(&mut self) -> impl FnOnce() + Send + 'static + use<> {
        self.poll_reviews();
        let sessions = self.sessions.drain().map(|(_, session)| session).collect();
        let chats = self.chats.drain().map(|(_, chat)| chat).collect();
        let reviews = self.reviews.drain().map(|(_, review)| review).collect::<Vec<_>>();
        move || stop_all(sessions, chats, reviews)
    }

    /// 启动 Agent 的命令。第二项是要等 Agent 准备好后再粘贴过去的第一句话（见下面的说明），一般是 None。
    /// Agent 的钩子交给哪个程序：桌面应用、命令行启动时传自己（`std::env::current_exe`）。
    pub fn set_hook_program(&mut self, program: PathBuf) {
        self.hook_program = Some(program);
    }

    /// Sets the hooks `ops` runs (outside the lock) on new tasks and messages to agents.
    pub fn set_prompt_hooks(&mut self, hooks: std::sync::Arc<dyn crate::hooks::PromptHooks>) {
        self.prompt_hooks = Some(hooks);
    }

    /// The hooks, to call after letting go of the engine lock.
    pub fn prompt_hooks(&self) -> Option<std::sync::Arc<dyn crate::hooks::PromptHooks>> {
        self.prompt_hooks.clone()
    }

    /// 放 `duolo` 命令的目录：Agent 的 PATH 里排在最前面，它在对话里就能建定时任务、开新任务。
    pub fn set_cli_dir(&mut self, dir: PathBuf) {
        self.cli_dir = Some(dir);
    }

    /// Agents can run the `duolo` command.
    pub(crate) fn has_cli(&self) -> bool {
        self.cli_dir.is_some()
    }

    /// 写代码的 Agent 的补充说明：它在 Duolo 里、可以用 `duolo` 命令建定时任务。没有 `duolo` 命令时为 None。
    /// 写给模型看的，用英文。
    pub(crate) fn instructions(&self, task: TaskId) -> Option<String> {
        self.cli_dir.as_ref()?;
        let mut instructions = format!("You are running inside Duolo, as task #{task}.");
        instructions.push_str(" When the user asks for a scheduled or recurring job, create a Duolo automation: \
                `duolo automation add --cron \"<5-field cron, local time>\" \"<what to do each time>\"` starts a new task in \
                this project on each run; add `--here` to send it into this task or `--no-project` for a job outside \
                a project. Manage automations with `duolo automation ls|run|pause|resume|rm <id>`. They run while \
                the Duolo app is open. See `duolo automation add --help`.");
        if !self.tool_plugins().is_empty() {
            instructions.push_str(
                " Duolo plugins give you tools (also as MCP tools): `duolo tool ls` lists them and \
                `duolo tool call <tool> '<JSON arguments>'` runs one.",
            );
        }
        if self.state.bot == Some(task) && self.dispatch_enabled() {
            instructions.push_str("\n\n");
            instructions.push_str(&crate::dispatch::bot_instructions(self, &self.reply_language));
        } else if let Some(a) =
            self.state.task(task).and_then(|t| t.automation).and_then(|id| self.state.automation(id))
        {
            instructions.push_str("\n\n");
            instructions.push_str(&crate::automation::report_instructions(&a.name, &self.reply_language));
        }
        Some(instructions)
    }

    /// 交给 Agent 的 PATH：放 `duolo` 命令的目录在前，后面是 Duolo 自己找命令的目录（见 `process::search_path`）。
    /// 没设置目录时为 None（照常继承）。
    pub(crate) fn cli_path_var(&self) -> Option<(String, String)> {
        let dir = self.cli_dir.clone()?;
        let rest = duolo_core::process::search_path().or_else(|| std::env::var_os("PATH")).unwrap_or_default();
        let joined = std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&rest))).ok()?;
        Some(("PATH".to_string(), joined.into_string().ok()?))
    }

    /// Agent 的钩子事件写在哪个目录。
    pub(crate) fn hook_dir(&self, key: AgentKey) -> PathBuf {
        self.paths.hooks().join(format!("{}-{}", key.task, key.agent))
    }

    /// 准备好钩子：清掉上次留下的事件，写好设置文件，返回它的路径。不装钩子时为 None。
    fn prepare_hooks(&self, key: AgentKey, plugin: &Plugin) -> Option<String> {
        let program = self.hook_program.as_ref()?;
        let command = format!("\"{}\" {}", program.display(), duolo_core::hook::HOOK_ARG);
        let settings = plugin.hook_settings(&command, plugin.version().as_deref())?;
        let dir = self.hook_dir(key);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        let file = dir.with_extension("settings.json");
        std::fs::write(&file, settings).ok()?;
        Some(file.display().to_string())
    }

    /// `assigned` 是新开会话时 Duolo 给它定的会话编号。
    pub(crate) fn session_spec(
        &self,
        key: AgentKey,
        fresh: bool,
        assigned: Option<&str>,
    ) -> Result<(SessionSpec, Option<String>)> {
        let task = self.state.task(key.task).ok_or(UserError::TaskNotFound)?;
        let agent = task.agent(key.agent).context("agent not found")?;
        let plugin = self.agents.get(&agent.kind)?;
        let resume = agent.launched && !fresh;
        let prompt = match agent.role {
            _ if resume => None,
            _ if agent.prompt.is_some() => agent.prompt.clone(),
            AgentRole::Writer => Self::has_request(task).then(|| task.prompt.clone()),
            AgentRole::Shell => None,
            AgentRole::Reviewer => Some(self.config.review_prompt_for(
                &task.base,
                &self.fork_of(task),
                &self.reply_language,
                CHANGES_IN_GIT,
            )),
        };
        let images: Vec<PathBuf> = match prompt {
            Some(_) => self.request_images(key)?.into_iter().map(|a| a.path).collect(),
            None => Vec::new(),
        };
        let prompt = prompt.map(|p| if images.is_empty() { p } else { plugin.with_image_refs(&p, &images) });
        let session = if resume { agent.session.as_deref() } else { assigned };
        let hooks = self.prepare_hooks(key, plugin);
        let instructions = self.instructions(task.id).filter(|_| {
            agent.role == AgentRole::Writer
                && !plugin.instructions_option().is_some_and(|o| self.refuses(Some(&agent.kind), o))
        });
        let prefs = self.launch_prefs(key);
        let mut args = prefs.args.clone();
        args.extend(self.tool_args(key, plugin));
        let start = Start {
            role: agent.role,
            resume,
            session,
            hooks: hooks.as_deref(),
            prompt: prompt.as_deref(),
            instructions: instructions.as_deref(),
            permission: prefs.permission,
            args: &args,
        };
        let launch = plugin.launch(start);
        let screen = plugin.screen();
        let reviewer_env = if agent.role == AgentRole::Reviewer { plugin.review_env() } else { Vec::new() };
        let spec = SessionSpec {
            program: launch.program,
            args: launch.args,
            cwd: task.worktree.clone(),
            env: [("DUOLO_TASK_ID".to_string(), task.id.to_string())]
                .into_iter()
                .chain(self.cli_path_var())
                .chain(hooks.map(|_| (HOOK_DIR_ENV.to_string(), self.hook_dir(key).display().to_string())))
                .chain(launch.env)
                .chain(prefs.env)
                .chain(self.account_vars(key))
                // Last, so the user's own variables for this agent cannot lift a reviewer's read-only mode.
                .chain(reviewer_env)
                .collect(),
            env_remove: self.agents.env_remove(),
            size: self.sizes.get(&key).copied().unwrap_or(self.pane),
            rules: Rules { approval: screen.approval.clone(), busy: screen.busy.clone() },
            on_output: self.on_output.clone(),
        };
        Ok((spec, launch.paste))
    }

    /// 启动前替用户信任任务的目录，Agent 就不会先停在"信任这个文件夹吗"上。用户添加项目就是信任它。
    /// 记不下来时它照样会问，不影响启动。
    pub(crate) fn trust_folder(&mut self, key: AgentKey) {
        let (Some(task), Ok(plugin)) = (self.state.task(key.task), self.plugin_of(key)) else { return };
        let project = self.state.project(&task.project).map(|p| p.root.clone());
        let Some(repo) = task.repo.clone().or(project) else { return };
        let _ = plugin.trust(&self.home_of(key), &task.worktree, &repo);
    }

    /// The request's images when `key` is about to get the request in a new session: only the task's first writer
    /// gets them, the agents after it get a handoff instead. One gone meanwhile refuses the start: the request was more
    /// than its words.
    pub(crate) fn request_images(&self, key: AgentKey) -> Result<Vec<duolo_chat::Attachment>> {
        let Some(task) = self.state.task(key.task) else { return Ok(Vec::new()) };
        let first_writer = task.agent(key.agent).is_some_and(|a| a.id == 0 && a.role == AgentRole::Writer);
        if !first_writer {
            return Ok(Vec::new());
        }
        self.image_files(&task.images)
    }

    /// Whether the task's writer starts with a request: words, or images alone.
    pub(crate) fn has_request(task: &duolo_core::Task) -> bool {
        !task.prompt.is_empty() || !task.images.is_empty()
    }

    /// After starting `key` in a terminal with the request: its images go on the event the agent's record of it
    /// becomes. A writer whose record Duolo doesn't read has it recorded now when it went with the start (an argument,
    /// a flag), so the conversation keeps it, unless it is already the last thing said (started again without an
    /// option it didn't know); a `pasted` one is recorded as it is typed (`type_message`).
    pub(crate) fn took_request(&mut self, key: AgentKey, pasted: bool) {
        let images: Vec<_> = self.request_images(key).unwrap_or_default().into_iter().map(|a| a.image).collect();
        let Some(task) = self.state.task(key.task) else { return };
        let Some(agent) = task.agent(key.agent) else { return };
        let sent = agent.prompt.clone().unwrap_or_else(|| task.prompt.clone());
        let given = agent.role == AgentRole::Writer && (agent.prompt.is_some() || Self::has_request(task));
        let said = self.digest(key.task);
        let again = said.last_from_user && said.last == sent;
        if given && !pasted && !again && !self.plugin_of(key).is_ok_and(|p| p.reads_conversation()) {
            let kind = EventKind::Message {
                transform: None,
                images,
                speaker: duolo_core::Speaker::User,
                agent: key.agent,
                text: sent,
            };
            self.record(key.task, kind);
        } else {
            self.remember_images(key, &sent, &images);
        }
    }

    /// 任务里某个 Agent 的插件。
    pub(crate) fn plugin_of(&self, key: AgentKey) -> Result<&Plugin> {
        let task = self.state.task(key.task).ok_or(UserError::TaskNotFound)?;
        let agent = task.agent(key.agent).context("agent not found")?;
        Ok(self.agents.get(&agent.kind)?)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 项目文件夹 `root` 里的 git 仓库，见 [`Engine::repos_of`]。文件夹很大时要找一会儿。
pub fn repos_in(root: &Path) -> Vec<PathBuf> {
    if duolo_git::is_repo_root(root) {
        return vec![root.to_path_buf()];
    }
    let mut repos = duolo_git::find_repos(&[root.to_path_buf()], 200);
    repos.sort();
    repos
}

/// 在 `parent` 下新建文件夹 `name`（父目录不存在时一起建）。已存在时报错。
fn new_folder(parent: &Path, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    if !usable_folder_name(name, cfg!(windows)) {
        return Err(UserError::NotAFolder { path: name.to_string() }.into());
    }
    let dir = parent.join(name);
    if dir.exists() {
        return Err(UserError::PathExists { path: dir.display().to_string() }.into());
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A name a new folder can have. Windows also refuses `<>:"\|?*`, a trailing dot and device names such as
/// `CON` or `nul.txt` (Windows 11 makes some of them, then nothing can open them).
fn usable_folder_name(name: &str, windows: bool) -> bool {
    if name.is_empty() || name.contains('/') || name.starts_with('.') || name.chars().any(char::is_control) {
        return false;
    }
    if !windows {
        return true;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && (b'1'..=b'9').contains(&stem.as_bytes()[3]));
    !device && !name.ends_with('.') && !name.contains(['<', '>', ':', '"', '\\', '|', '?', '*'])
}

/// 保存不了没提交的改动：用户能处理的原因原样返回，其他的说明任务没有关闭。
fn save_error(err: anyhow::Error) -> anyhow::Error {
    match err.downcast_ref::<UserError>() {
        Some(UserError::NestedRepo { .. } | UserError::StillChanging { .. }) => err,
        _ => UserError::SaveChangesFailed { detail: format!("{err:#}") }.into(),
    }
}

/// 磁盘上的 worktree 和事件记录用过的最大任务编号。
fn highest_task_id(paths: &Paths) -> u64 {
    let names = |dir: PathBuf| {
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
    };
    // `wt/<项目>/<编号>-<需求>` 和 `events/<编号>.jsonl`。
    names(paths.worktrees())
        .flat_map(|project| names(paths.worktrees().join(project)))
        .chain(names(paths.events()))
        .filter_map(|name| name.split(['-', '.']).next()?.parse().ok())
        .max()
        .unwrap_or(0)
}

/// 删掉上次没删完的 worktree（在后台）。刚改名的不动：别的进程可能还要把它改回去。
fn remove_leftovers(worktrees: &Path) {
    let dirs = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let stale: Vec<PathBuf> = dirs(worktrees)
        .flat_map(|project| dirs(&project).collect::<Vec<_>>())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let closed_at = name.strip_prefix(CLOSING_PREFIX).and_then(|rest| rest.split('-').next()?.parse().ok());
            closed_at.is_some_and(|at: u64| now_secs().saturating_sub(at) > 60)
        })
        .collect();
    if !stale.is_empty() {
        std::thread::spawn(move || {
            for dir in stale {
                let _ = std::fs::remove_dir_all(dir);
            }
        });
    }
}

/// One finding as the writer gets it: `1. [P0] src/a.rs:3 — text`.
fn finding_line(f: &Finding) -> String {
    let place = f.location.as_deref().map(|l| format!("{l} — ")).unwrap_or_default();
    format!("{}. [{}] {place}{}", f.id, f.severity.priority(), f.text)
}

/// Whether a finding went to an agent to fix: sent, answered, or insisted on. Older data has no `sent_at`; a reply
/// says it was sent.
fn handed_back(f: &Finding) -> bool {
    f.sent_at.is_some() || f.reply.is_some() || f.decision == Some(Decision::MustFix)
}

/// Decided not to change: declined (unless the owner wants it fixed after all), or never handed back.
fn settled(f: &Finding) -> Option<&'static str> {
    match (&f.reply, f.decision) {
        (_, Some(Decision::MustFix)) | (Some(FindingReply { fixed: true, .. }), _) => None,
        (Some(FindingReply { fixed: false, .. }), Some(Decision::Accepted)) => Some("declined, and the owner agreed"),
        (Some(FindingReply { fixed: false, .. }), _) => Some("declined"),
        (None, _) if !handed_back(f) => Some("left as it is"),
        (None, _) => None,
    }
}

/// What a follow-up review is told ([`REVIEW_FOLLOW_UP`]): the previous round's findings that went back to be fixed,
/// with the replies, and what every round settled not to change. None for a first review.
/// Whether `review` compared with the task's base. Once the base changes, the change covers code no round has seen,
/// so the next round reviews all of it instead of following up.
fn same_base(task: &Task, review: &Review) -> bool {
    review.other_base(&task.base).is_none()
}

fn follow_up(task: &Task) -> Option<String> {
    let rounds: Vec<&Review> = task.earlier_reviews.iter().chain(&task.review).filter(|r| r.ok).collect();
    if rounds.last().is_some_and(|r| !same_base(task, r)) {
        return None;
    }
    if rounds.iter().all(|r| r.findings.is_empty()) {
        return None;
    }
    let previous = rounds.last().map(|r| r.findings.as_slice()).unwrap_or_default();
    let handed: Vec<String> = previous
        .iter()
        .filter(|f| handed_back(f) && settled(f).is_none())
        .map(|f| {
            let reply = match &f.reply {
                Some(FindingReply { fixed: true, note, .. }) => format!("fixed: {note}"),
                _ => "no reply".to_string(),
            };
            format!("{} → {reply}", finding_line(f))
        })
        .collect();
    let handed = if handed.is_empty() { "(none were handed back)".to_string() } else { handed.join("\n") };
    // Every round's, newest first, each once: a reviewer may have raised the same one again.
    let mut seen = std::collections::HashSet::new();
    let items: Vec<String> = rounds
        .iter()
        .rev()
        .flat_map(|r| &r.findings)
        .filter_map(|f| settled(f).map(|why| (f, why)))
        .filter(|(f, _)| seen.insert(f.text.trim().to_lowercase()))
        .map(|(f, why)| {
            let place = f.location.as_deref().map(|l| format!("{l} — ")).unwrap_or_default();
            let note = f.reply.as_ref().map(|r| r.note.trim()).filter(|n| !n.is_empty());
            let why = note.map_or(why.to_string(), |note| format!("{why}: {note}"));
            format!("- [{}] {place}{} ({why})", f.severity.priority(), f.text)
        })
        .collect();
    let settled = if items.is_empty() { String::new() } else { REVIEW_SETTLED.replace("{items}", &items.join("\n")) };
    let template = if rounds.last().is_some_and(|r| r.self_review) { REVIEW_AFTER_SELF } else { REVIEW_FOLLOW_UP };
    Some(template.replace("{findings}", &handed).replace("{settled}", &settled))
}

/// The screen of an agent that exited right away says it does not take `option`: a line names it next to an
/// "unknown option" kind of complaint (not a usage text that merely lists it).
pub(crate) fn refuses_option(screen: &str, option: &str) -> bool {
    const SIGNS: [&str; 5] = ["unknown", "unexpected", "unrecognized", "not recognized", "invalid"];
    screen.lines().any(|line| {
        let line = line.to_lowercase();
        line.contains(&option.to_lowercase()) && SIGNS.iter().any(|sign| line.contains(sign))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::process::Command;
    use std::thread;

    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn folder_names_windows_cannot_open_are_refused() {
        for good in ["shop", "my app", "笔记", "v1.2", "COM0", "console"] {
            assert!(usable_folder_name(good, true), "{good}");
        }
        for bad in ["a:b", "a\\b", "what?", "CON", "nul.txt", "Com1", "lpt9.log", "end.", ".hidden", "a/b", ""] {
            assert!(!usable_folder_name(bad, true), "{bad}");
        }
        // Elsewhere only `/` and a leading dot are out.
        assert!(usable_folder_name("a:b", false) && usable_folder_name("CON", false));
    }

    /// 用 `sh -c cat` 冒充 Agent，测试不依赖真实的 claude / codex。
    pub(crate) fn engine_with_repo() -> (tempfile::TempDir, Engine, ProjectId) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);

        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(
            home.join("config.toml"),
            // `sh -c cat agent <需求>`：多出的参数被 sh 当作位置参数忽略，cat 一直等待输入。
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n\
             [agents.codex]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n",
        )
        .unwrap();
        own_permissions(&home);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let project = engine.add_project(&repo).unwrap();
        (dir, engine, project)
    }

    /// git 是可选的：不是仓库的文件夹、还没有提交的仓库，任务都直接在那个文件夹里运行；关掉任务时什么都不动。
    #[test]
    fn tasks_run_right_in_a_folder_without_git() {
        let (dir, mut engine, _) = engine_with_repo();
        let folder = dir.path().join("notes");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("todo.md"), "buy milk").unwrap();
        let project = engine.add_project(&folder).unwrap();

        let id = engine.create_task(&project, "Tidy up the notes").unwrap();
        let task = engine.state().task(id).unwrap().clone();
        assert!(task.in_place);
        assert_eq!(task.worktree, engine.state().project(&project).unwrap().root, "就在项目文件夹里");
        assert!(task.branch.is_empty() && task.repo.is_none());
        assert!(!folder.join(".git").exists(), "不替用户建 git 仓库");

        let key = engine.writer_key(id).unwrap();
        engine.start_agent(key).unwrap();
        assert!(engine.agent_status(key).is_live());
        // 要用 git 的功能说清楚为什么不行。
        let needs_git = |err: anyhow::Error| matches!(err.downcast_ref::<UserError>(), Some(UserError::NeedsGit));
        assert!(needs_git(engine.start_review(id).unwrap_err()));
        assert!(needs_git(engine.fork_task(id, AgentKind("codex".into()), "").unwrap_err()));
        assert!(engine.diff_stat(id).is_none());

        // 同一个文件夹里可以再建一个。
        let second = engine.create_task(&project, "Another one").unwrap();
        assert_eq!(engine.state().task(second).unwrap().worktree, task.worktree);

        let closed = engine.close_task(id).unwrap();
        assert!(closed.saved_to.is_none() && closed.left_at.is_none());
        assert_eq!(std::fs::read_to_string(folder.join("todo.md")).unwrap(), "buy milk", "用户的文件夹不能动");
        assert!(engine.state().task(id).is_none());

        // 只 `git init` 过、还没有提交的仓库：建不了分支，也直接在里面运行。
        let fresh = dir.path().join("fresh");
        std::fs::create_dir(&fresh).unwrap();
        git(&fresh, &["init", "-q"]);
        let project = engine.add_project(&fresh).unwrap();
        let id = engine.create_task(&project, "First steps").unwrap();
        assert!(engine.state().task(id).unwrap().in_place);
        engine.shutdown();
    }

    /// 测试里的假 Agent 按位置看参数：不加权限参数（默认是都不问，会多一个参数）。
    pub(crate) fn own_permissions(home: &Path) {
        std::fs::write(home.join("settings.json"), r#"{"permission": "own"}"#).unwrap();
    }

    #[test]
    fn task_lifecycle() {
        let (_dir, mut engine, project) = engine_with_repo();
        let root = engine.state().projects[0].root.clone();
        assert_eq!(engine.add_project(&root).unwrap(), project);

        let id = engine.create_task(&project, "Add Stripe subscriptions\nmonthly and yearly").unwrap();
        let task = engine.state().task(id).unwrap().clone();
        assert_eq!(task.title, "Add Stripe subscriptions");
        assert_eq!(task.branch, "duolo/1-add-stripe-subscriptions");
        assert_eq!(task.base, "main");
        assert!(task.worktree.exists());

        let writer = task.key(0);
        assert_eq!(engine.agent_status(writer), AgentStatus::NotStarted);
        engine.start_agent(writer).unwrap();
        assert!(engine.agent_status(writer).is_live());
        assert!(engine.state().task(id).unwrap().agents[0].launched);

        let reviewer = engine.start_reviewer(id).unwrap();
        assert_eq!(reviewer.agent, 1);
        assert_eq!(engine.start_reviewer(id).unwrap(), reviewer, "reviewer is not added twice");

        // 等待 cat 进入空闲。
        thread::sleep(Duration::from_millis(1_700));
        assert_eq!(engine.agent_status(writer), AgentStatus::Idle);

        engine.close_task(id).unwrap();
        assert!(!task.worktree.exists());
        assert!(engine.state().tasks.is_empty());
        assert_eq!(engine.agent_status(writer), AgentStatus::NotStarted);
    }

    fn git_out(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn closing_keeps_uncommitted_work_on_the_branch() {
        let (_dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let task = engine.state().task(id).unwrap().clone();
        engine.start_agent(task.key(0)).unwrap();
        std::fs::write(task.worktree.join("export.rs"), "fn main() {}\n").unwrap();

        let closed = engine.close_task(id).unwrap();
        assert_eq!(closed, Closed { saved_to: Some(task.branch.clone()), left_at: None });
        assert!(!task.worktree.exists());
        let root = engine.state().project(&project).unwrap().root.clone();
        assert_eq!(git_out(&root, &["show", &format!("{}:export.rs", task.branch)]), "fn main() {}");
        assert_eq!(git_out(&root, &["worktree", "list", "--porcelain"]).matches("worktree ").count(), 1);
        // 文件在后台删除。
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::fs::read_dir(task.worktree.parent().unwrap()).unwrap().next().is_some() {
            assert!(Instant::now() < deadline, "files are not deleted");
            thread::sleep(Duration::from_millis(20));
        }

        // 没有改动的任务不产生提交。
        let id = engine.create_task(&project, "Nothing yet").unwrap();
        assert_eq!(engine.close_task(id).unwrap(), Closed::default());
    }

    #[test]
    fn closing_fails_when_work_cannot_be_saved() {
        let (_dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Vendor a library").unwrap();
        let task = engine.state().task(id).unwrap().clone();
        let nested = task.worktree.join("lib");
        std::fs::create_dir(&nested).unwrap();
        duolo_git::init_repo(&nested).unwrap();
        let err = engine.close_task(id).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::NestedRepo { .. })), "{err:#}");
        assert!(nested.exists() && engine.state().task(id).is_some(), "任务和目录都留着");

        // 锁住的 worktree 删不掉登记：目录要挪回原处。
        std::fs::remove_dir_all(&nested).unwrap();
        let root = engine.state().project(&project).unwrap().root.clone();
        git(&root, &["worktree", "lock", task.worktree.to_str().unwrap()]);
        engine.close_task(id).unwrap_err();
        assert!(task.worktree.join(".git").exists() && engine.state().task(id).is_some());

        // 主仓库没了：没法保存，目录留给用户。
        std::fs::rename(&root, root.with_file_name("moved")).unwrap();
        std::fs::write(task.worktree.join("a.txt"), "a").unwrap();
        let closed = engine.close_task(id).unwrap();
        assert_eq!(closed.left_at.as_deref(), Some(task.worktree.as_path()));
        assert!(task.worktree.join("a.txt").exists() && engine.state().task(id).is_none());
    }

    #[test]
    fn two_processes_do_not_overwrite_each_other() {
        let (dir, mut app, project) = engine_with_repo();
        let mut cli = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let from_cli = cli.create_task(&project, "From the CLI").unwrap();
        let from_app = app.create_task(&project, "From the app").unwrap();
        assert_ne!(from_cli, from_app);
        cli.sync();
        for engine in [&app, &cli] {
            let titles: Vec<&str> = engine.state().tasks.iter().map(|t| t.title.as_str()).collect();
            assert_eq!(titles, ["From the CLI", "From the app"]);
        }

        // 一边关掉的任务，另一边不能再写回来，进程也要结束。
        let key = app.state().task(from_app).unwrap().key(0);
        app.start_agent(key).unwrap();
        if cfg!(windows) {
            // Windows 上目录被另一个进程的 Agent 占着，关不掉：说明原因，任务留着。
            let err = cli.close_task(from_app).unwrap_err();
            assert!(matches!(err.downcast_ref(), Some(UserError::FolderInUse { .. })), "{err:#}");
            assert!(cli.state().task(from_app).is_some());
            stop_all(app.sessions.drain().map(|(_, session)| session).collect(), Vec::new(), None);
        }
        cli.close_task(from_app).unwrap();
        app.sync();
        assert!(app.state().task(from_app).is_none() && app.session(key).is_none());
        app.rename_task(from_cli, "Renamed").unwrap();
        cli.sync();
        assert_eq!(cli.state().tasks.len(), 1);
        assert_eq!(cli.state().tasks[0].title, "Renamed");
    }

    #[test]
    fn opens_with_damaged_files() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        assert!(engine.take_notices().is_empty());
        drop(engine);
        let home = dir.path().join("home");

        std::fs::write(home.join("state.json"), "").unwrap();
        std::fs::write(home.join("config.toml"), "writer = [").unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        assert_eq!(engine.state().task(id).unwrap().title, "Export orders as CSV");
        let codes: Vec<&str> = engine.take_notices().iter().map(UserError::code).collect();
        assert_eq!(codes, ["configInvalid", "stateRestored"]);
        assert!(engine.take_notices().is_empty(), "只提示一次");
        assert_eq!(std::fs::read_to_string(home.join("config.toml")).unwrap(), "writer = [", "用户的文件不动");
        drop(engine);

        // 连备份也坏了：从空的开始，但不动 worktree 和事件记录，编号也不撞上。
        std::fs::write(home.join("state.json"), "oops").unwrap();
        std::fs::write(home.join("state.json.bak"), "oops").unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        assert!(engine.state().tasks.is_empty());
        assert_eq!(engine.take_notices().last().unwrap().code(), "stateReset");
        assert!(home.join("events/1.jsonl").exists());
        let project = engine.add_project(&dir.path().join("shop")).unwrap();
        assert_eq!(engine.create_task(&project, "Next").unwrap(), TaskId(id.0 + 1));
    }

    #[test]
    fn a_stale_terminal_subscription_cannot_replace_the_current_sink() {
        let (_dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Stream task output").unwrap();
        let key = engine.state().task(id).unwrap().key(0);
        engine.start_agent(key).unwrap();
        let session = engine.session_id(key).unwrap();
        engine.attach_session(key, Some(session), Box::new(|_| {})).unwrap();
        engine.attach_session(key, Some(session - 1), Box::new(|_| panic!("replayed a stale session"))).unwrap();
    }

    #[test]
    fn failed_resume_starts_fresh() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let key = engine.state().task(id).unwrap().key(0);
        engine.start_agent(key).unwrap();
        drop(engine);

        // 恢复参数让进程立刻失败；重新开始时没有这个参数，进程正常运行。
        let home = dir.path().join("home");
        std::fs::write(
            home.join("config.toml"),
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"test \\\"$0\\\" = resume && exit 3; cat\"]\n\
             resume_args = [\"resume\"]\n",
        )
        .unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.start_agent(key).unwrap();
        let first = engine.session_id(key).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(engine.retry_failed_resumes(), vec![key]);
        assert!(engine.session_id(key).unwrap() > first);
        thread::sleep(Duration::from_millis(300));
        assert!(engine.agent_status(key).is_live());
        assert!(engine.retry_failed_resumes().is_empty());
    }

    #[test]
    fn failed_resume_after_a_startup_dialog_starts_fresh() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let key = engine.state().task(id).unwrap().key(0);
        engine.start_agent(key).unwrap();
        drop(engine);

        // 恢复时先问是否信任目录，用户过了一阵才选，选完才发现没有会话可恢复。
        let home = dir.path().join("home");
        std::fs::write(
            home.join("config.toml"),
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"test \\\"$0\\\" = resume && { \
             echo 'Enter to confirm'; read -r x; exit 1; }; cat\"]\nresume_args = [\"resume\"]\n",
        )
        .unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.start_agent(key).unwrap();
        let until = Instant::now() + RESUME_GRACE + Duration::from_millis(500);
        while Instant::now() < until {
            assert!(engine.retry_failed_resumes().is_empty());
            thread::sleep(Duration::from_millis(100));
        }
        engine.write(key, b"\r").unwrap();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(engine.retry_failed_resumes(), vec![key]);
        thread::sleep(Duration::from_millis(300));
        assert!(engine.agent_status(key).is_live());
    }

    #[test]
    fn small_jobs_follow_the_config() {
        let open = |config: &str| {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("config.toml"), config).unwrap();
            let engine = Engine::open(Paths::at(dir.path())).unwrap();
            engine.quick_agent().map(|c| c.argv)
        };
        // 别的内置 Agent 本机装没装都不影响结果：除了 claude（换成 git），都换成不存在的命令。
        let none = tempfile::tempdir().unwrap();
        let (builtin, _) = duolo_agent::Registry::load(&Default::default(), none.path());
        let fake: String = builtin
            .iter()
            .map(|p| {
                let command = if p.id() == "claude" { "git" } else { "duolo-no-such-command" };
                format!("[agents.{}]\ncommand = \"{command}\"\n", p.id())
            })
            .collect();
        assert_eq!(open(&fake).unwrap()[0], "git", "没写时用装了的 Agent");
        assert_eq!(open(&format!("namer = [\"x\", \"y\"]\n{fake}")).unwrap(), ["x", "y"]);
        assert_eq!(open(&format!("namer = []\n{fake}")), None, "写成空的就是不用");
        let none = fake.replace("\"git\"", "\"duolo-no-such-command\"");
        assert_eq!(open(&none), None);
    }

    #[cfg(unix)]
    #[test]
    fn quit_counts_a_review_from_preparation_until_its_outcome_is_stored() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Review changes").unwrap();
        let worktree = &engine.state().task(id).unwrap().worktree;
        // Hold git add inside snapshot preparation so the child cannot start before the first assertion.
        let hold_prepare = worktree.join(".hold-prepare");
        std::fs::create_dir(&hold_prepare).unwrap();
        git(worktree, &["config", "filter.review-gate.clean", "while test -d .hold-prepare; do sleep 0.05; done; cat"]);
        std::fs::write(worktree.join(".gitattributes"), "review-input filter=review-gate\n").unwrap();
        std::fs::write(worktree.join("review-input"), "changed\n").unwrap();
        drop(engine);
        let home = dir.path().join("home");
        let release = dir.path().join("finish-review");
        let started = release.with_extension("started");
        let script = r#"touch "$0.started"; while [ ! -f "$0" ]; do sleep 0.05; done; echo 'No issues found'"#;
        let command = serde_json::to_string(&["sh", "-c", script, release.to_str().unwrap()]).unwrap();
        std::fs::write(home.join("config.toml"), format!("review_command = {command}")).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.start_review(id).unwrap();
        assert_eq!(engine.live_agent_count(), 1, "preparing the review must protect it from quit");
        assert!(!started.exists());
        std::fs::remove_dir(hold_prepare).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !started.exists() {
            assert!(Instant::now() < deadline, "reviewer did not start");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(engine.live_agent_count(), 1, "reviewer process is running");
        std::fs::write(release, "").unwrap();
        while engine.live_agent_count() != 0 {
            assert!(Instant::now() < deadline, "finished review still counted");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(engine.review_started_at(id).is_some(), "the job has not been collected");
        // It stops counting only once its outcome is there to save.
        assert_eq!(engine.poll_reviews(), [id]);
        assert!(engine.state().task(id).unwrap().review.as_ref().unwrap().ok);
    }

    /// Quitting right after a review finished, before the snapshot loop collected it, keeps its conclusion.
    #[cfg(unix)]
    #[test]
    fn quitting_saves_a_review_that_just_finished() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Review changes").unwrap();
        drop(engine);
        let home = dir.path().join("home");
        let command = serde_json::to_string(&["sh", "-c", "echo 'No issues found'"]).unwrap();
        std::fs::write(home.join("config.toml"), format!("review_command = {command}")).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.start_review(id).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.live_agent_count() != 0 {
            assert!(Instant::now() < deadline, "review did not finish");
            thread::sleep(Duration::from_millis(10));
        }
        engine.take_shutdown()();
        drop(engine);
        let engine = Engine::open(Paths::at(&home)).unwrap();
        assert!(engine.state().task(id).unwrap().review.as_ref().is_some_and(|r| r.ok), "the conclusion was lost");
    }

    #[test]
    fn background_review_saves_conclusion() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        drop(engine);
        let home = dir.path().join("home");
        // 冒充审阅命令：输出结论，并确认收到了带基准分支的提示词。
        std::fs::write(
            home.join("config.toml"),
            "review_command = [\"sh\", \"-c\", \"echo No issues found; echo \\\"$0\\\" | grep -q main\"]\n",
        )
        .unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.start_review(id).unwrap();
        assert!(engine.review_started_at(id).is_some());
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.poll_reviews().is_empty() {
            assert!(Instant::now() < deadline, "review timed out");
            thread::sleep(Duration::from_millis(50));
        }
        let review = engine.state().task(id).unwrap().review.clone().unwrap();
        assert!(review.ok, "{}", review.output);
        assert_eq!(review.summary(), "No issues found");
        assert!(engine.review_started_at(id).is_none());
    }

    /// 审阅按轮次记下逐条问题；写代码的 Agent 逐条回应，你决定不改的那条；下一轮复审拿到这些。
    #[cfg(unix)]
    #[test]
    fn reviews_go_in_rounds_with_replies() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        drop(engine);
        let home = dir.path().join("home");
        // 第一轮提两条；复审时提示词里有上一轮的问题和回应，确认后通过。
        let script =
            "if echo \"$0\" | grep -q 'declined, and the owner agreed: not now'; then echo '[PASS] all good'; \
                      else printf '[ISSUES 1] one\\n1. [critical] a.rs:3 — bad\\n2. [suggestion] split it\\n'; fi";
        std::fs::write(home.join("config.toml"), format!("review_command = [\"sh\", \"-c\", {script:?}]\n")).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let finish = |engine: &mut Engine| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while engine.poll_reviews().is_empty() {
                assert!(Instant::now() < deadline, "review timed out");
                thread::sleep(Duration::from_millis(50));
            }
            engine.state().task(id).unwrap().review.clone().unwrap()
        };

        engine.start_review_for(id, Some(" touches payments ".into())).unwrap();
        let first = finish(&mut engine);
        assert_eq!((first.round, first.reason.as_deref()), (1, Some("touches payments")));
        assert_eq!(first.reviewer, Some(engine.reviewer_of(id).unwrap()));
        assert_eq!(first.findings.len(), 2);

        engine.reply_finding(id, 1, true, "fixed the check").unwrap();
        engine.reply_finding(id, 2, false, "not now").unwrap();
        let missing = engine.reply_finding(id, 9, true, "").unwrap_err();
        assert_eq!(missing.downcast_ref::<UserError>(), Some(&UserError::FindingNotFound { item: 9 }));
        // "Fix it anyway", and the writer declines again: the user decides again, on what they see now.
        let revision = |engine: &Engine| engine.state().task(id).unwrap().review.as_ref().unwrap().findings[1].revision;
        engine.decide_finding_seen(id, 2, Decision::MustFix, Some((1, revision(&engine)))).unwrap();
        engine.reply_finding(id, 2, false, "not now").unwrap();
        let finding = engine.state().task(id).unwrap().review.as_ref().unwrap().findings[1].clone();
        assert!(finding.decision.is_none() && finding.open(), "{finding:?}");
        // Looked at and closed: undecided, it waits no more until it changes; another round's look is ignored.
        let looked =
            |engine: &Engine| engine.state().task(id).unwrap().review.as_ref().unwrap().findings[1].looked_at();
        let seen = |revision| [duolo_core::FindingRevision { item: 2, revision }];
        engine.findings_looked(id, 2, &seen(revision(&engine))).unwrap();
        assert!(!looked(&engine));
        engine.findings_looked(id, 1, &seen(revision(&engine) - 1)).unwrap();
        assert!(!looked(&engine), "an older revision than the one there");
        engine.findings_looked(id, 1, &seen(revision(&engine))).unwrap();
        assert!(looked(&engine));
        engine.reply_finding(id, 2, false, "still not now").unwrap();
        assert!(!looked(&engine), "a new reply waits again");
        // Saved before a new reply cleared the decision: "fix it anyway" with a reply declining again.
        engine
            .update(|state| {
                let finding = state.task_mut(id).unwrap().finding_mut(2)?;
                finding.decision = Some(Decision::MustFix);
                finding.reply = Some(FindingReply { fixed: false, note: "not now".into(), at: 1 });
                Ok(())
            })
            .unwrap();
        engine.decide_finding_seen(id, 2, Decision::Accepted, Some((1, revision(&engine)))).unwrap();

        engine.start_review(id).unwrap();
        // Findings sent while the next round runs would be replaced by its own.
        let late = engine.findings_message(id, 1, None).unwrap_err();
        assert_eq!(late.downcast_ref::<UserError>(), Some(&UserError::ReviewChanged));
        let second = finish(&mut engine);
        assert_eq!(second.verdict(), duolo_core::Verdict::Pass, "{}", second.output);
        assert_eq!((second.round, second.reason.as_ref()), (2, None));
        let task = engine.state().task(id).unwrap();
        assert_eq!(task.earlier_reviews.len(), 1);
        assert!(task.earlier_reviews[0].findings.iter().all(|f| !f.open()), "上一轮的回应和决定都留着");
    }

    /// Only P0 goes back by default; what was never sent, in any round, the next rounds are told not to raise again;
    /// a follow-up sees what changed since the round before.
    #[cfg(unix)]
    #[test]
    fn reviews_converge_across_rounds() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        drop(engine);
        let home = dir.path().join("home");
        let script = r#"p="$0"
if echo "$p" | grep -q 'other thing'; then
  if echo "$p" | grep -q 'split it (left as it is)'; then echo '[PASS] round 3'; else echo '[ISSUES 1] round 1 forgotten'; fi
elif echo "$p" | grep -q 'This is a follow-up review'; then
  if echo "$p" | grep -q 'bad → fixed: done' && echo "$p" | grep -q 'split it (left as it is)' \
    && echo "$p" | grep -q 'rename x (left as it is)' && grep -q 'Changed since the previous review' DUOLO_REVIEW.md \
    && grep -q '+fixed' DUOLO_REVIEW.md; then
    printf '[PASS] round 2\n1. [P1] other thing\n'
  else echo '[ISSUES 1] round 2 missed something'; fi
else
  printf '[ISSUES 1] one\n1. [P0] a.rs:3 — bad\n2. [P1] split it\n3. [P2] rename x\n'
fi"#;
        std::fs::write(home.join("config.toml"), format!("review_command = [\"sh\", \"-c\", {script:?}]\n")).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let finish = |engine: &mut Engine| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while engine.poll_reviews().is_empty() {
                assert!(Instant::now() < deadline, "review timed out");
                thread::sleep(Duration::from_millis(50));
            }
            engine.state().task(id).unwrap().review.clone().unwrap()
        };

        engine.start_review(id).unwrap();
        let first = finish(&mut engine);
        assert!(first.commit.is_some(), "the snapshot it reviewed is kept");
        let (text, sent) = engine.findings_to_send(id, 1, None).unwrap();
        assert_eq!(sent, [1], "only P0 by default");
        assert!(text.contains("1. [P0] a.rs:3 — bad") && !text.contains("split it"), "{text}");
        engine.mark_findings_sent(id, 1, &sent).unwrap();
        let nothing = engine.findings_to_send(id, 1, None).unwrap_err();
        assert_eq!(nothing.downcast_ref::<UserError>(), Some(&UserError::NoReview), "sent once");
        assert_eq!(engine.findings_to_send(id, 1, Some(&[2])).unwrap().1, [2], "the rest when picked");
        engine.reply_finding(id, 1, true, "done").unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        std::fs::write(worktree.join("a.rs"), "fixed\n").unwrap();

        engine.start_review(id).unwrap();
        let second = finish(&mut engine);
        assert_eq!(second.verdict(), duolo_core::Verdict::Pass, "{}", second.output);
        engine.start_review(id).unwrap();
        let third = finish(&mut engine);
        assert_eq!(third.verdict(), duolo_core::Verdict::Pass, "{}", third.output);
    }

    #[cfg(unix)]
    #[test]
    fn native_first_pass_keeps_the_independent_reviewer_and_full_scope() {
        let (dir, engine, project) = engine_with_repo();
        drop(engine);
        let home = dir.path().join("home");
        for (kind, args, script) in [
            (
                "author",
                "self_review_args = [\"native\"]",
                r#"test "$1" = native && grep -q added.txt DUOLO_REVIEW.md && printf "[ISSUES 1] Missing check\n1. [P0] added.txt:1 — Missing check\n""#,
            ),
            (
                "other",
                "",
                r#"case "$1" in *"follow-up review"*) exit 1;; esac; grep -q repaired DUOLO_REVIEW.md && echo "[PASS] Checked everything""#,
            ),
        ] {
            let plugin = home.join("agents").join(kind);
            std::fs::create_dir_all(&plugin).unwrap();
            let manifest = format!(
                "schema = 1\nid = \"{kind}\"\nname = \"{kind}\"\ncommand = \"sh\"\n[review]\nargs = ['-c', '{script}', 'review']\n{args}\n"
            );
            std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        }
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let author = AgentKind("author".into());
        let other = AgentKind("other".into());
        assert!(engine.can_self_review(&author));
        assert!(!engine.can_self_review(&other));
        let opts = TaskOptions { writer: Some(author.clone()), reviewer: Some(other.clone()), ..Default::default() };
        let id = engine.create_task_with(&project, "Check input", &opts).unwrap();
        let key = engine.writer_key(id).unwrap();
        let file = engine.state.task(id).unwrap().worktree.join("added.txt");
        std::fs::write(&file, "unchecked").unwrap();
        let default = engine.default_reviewer();
        assert!(engine.start_self_review(AgentKey { agent: key.agent + 1, ..key }).is_err());
        engine.start_self_review(key).unwrap();
        assert!(engine.start_self_review(key).is_err());
        assert_eq!(engine.running_reviewer(id), Some(&author));
        let wait = |engine: &mut Engine| {
            let until = Instant::now() + Duration::from_secs(10);
            while engine.poll_reviews().is_empty() {
                assert!(Instant::now() < until, "review timed out");
                thread::sleep(Duration::from_millis(20));
            }
            let review = engine.state.task(id).unwrap().review.clone().unwrap();
            assert!(review.ok, "{}", review.output);
            review
        };
        let first = wait(&mut engine);
        assert!(first.self_review);
        assert_eq!(first.reviewer, Some(author));
        assert_eq!(engine.default_reviewer(), default);
        assert_eq!(engine.reviewer_of(id).unwrap(), other);
        let (_, items) = engine.findings_to_send(id, first.round, None).unwrap();
        assert_eq!(items, [1]);
        engine.mark_findings_sent(id, first.round, &items).unwrap();
        std::fs::write(&file, "repaired").unwrap();
        engine.reply_finding(id, 1, true, "Checked input").unwrap();
        let context = follow_up(engine.state.task(id).unwrap()).unwrap();
        assert!(context.contains("full task independently") && context.contains("fixed: Checked input"));
        drop(engine);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.start_review(id).unwrap();
        let independent = wait(&mut engine);
        assert!(!independent.self_review);
        assert_eq!(independent.reviewer, Some(other));
        assert_eq!(independent.round, 2);
        assert!(engine.state.task(id).unwrap().earlier_reviews[0].self_review);
    }

    /// An explicit reviewer becomes the task and app default across restarts.
    #[cfg(unix)]
    #[test]
    fn review_with_remembers_the_choice() {
        let (dir, mut engine, project) = engine_with_repo();
        let first = engine.create_task(&project, "Export orders as CSV").unwrap();
        drop(engine);
        let home = dir.path().join("home");
        // 换掉了审阅命令时谁都可以审；结论马上出来。
        std::fs::write(
            home.join("config.toml"),
            "reviewer = \"codex\"\nreview_command = [\"sh\", \"-c\", \"echo ok\"]\n",
        )
        .unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        assert_eq!(engine.reviewer_of(first).unwrap().0, "codex");
        engine.review_with(first, AgentKind("claude".into())).unwrap();
        assert!(engine.review_started_at(first).is_some());
        assert_eq!(engine.reviewer_of(first).unwrap().0, "claude");
        let second = engine.create_task(&project, "Import orders").unwrap();
        assert_eq!(engine.reviewer_of(second).unwrap().0, "claude", "新任务先用上次选的");
        engine.cancel_review(first);
        drop(engine);
        let engine = Engine::open(Paths::at(&home)).unwrap();
        assert_eq!(engine.reviewer_of(second).unwrap().0, "claude", "重开也记得");
    }

    /// 审阅在一份副本里：看得到没提交的改动，写了文件也不影响任务的 worktree，结束后副本删掉。
    #[cfg(unix)]
    #[test]
    fn review_runs_in_a_copy() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        std::fs::write(worktree.join("orders.csv"), "id;total\n").unwrap();
        drop(engine);
        let home = dir.path().join("home");
        // 改动写在 DUOLO_REVIEW.md 里，它不算副本里的改动。
        let script = "grep -q '+id;total' DUOLO_REVIEW.md && test -z \"$(git status --porcelain)\" && \
                      cat orders.csv && echo scribbled > orders.csv && touch junk && pwd";
        std::fs::write(home.join("config.toml"), format!("review_command = [\"sh\", \"-c\", {script:?}]\n")).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.start_review(id).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.poll_reviews().is_empty() {
            assert!(Instant::now() < deadline, "review timed out");
            thread::sleep(Duration::from_millis(50));
        }
        let review = engine.state().task(id).unwrap().review.clone().unwrap();
        assert!(review.ok, "{}", review.output);
        assert!(review.output.starts_with("id;total"), "{}", review.output);
        // 结论里的路径换回任务的 worktree。
        assert!(review.output.ends_with(&*worktree.to_string_lossy()), "{}", review.output);
        assert_eq!(std::fs::read_to_string(worktree.join("orders.csv")).unwrap(), "id;total\n");
        assert!(!worktree.join("junk").exists());
        let left: Vec<_> = std::fs::read_dir(home.join("review")).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn cancelled_review_leaves_no_copy() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        drop(engine);
        let home = dir.path().join("home");
        let script = "echo '2. [P0] From stderr' >&2; echo '1. [P1] Tentative'; sleep 30";
        std::fs::write(home.join("config.toml"), format!("review_command = [\"sh\", \"-c\", {script:?}]\n")).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.start_review(id).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.review_preview(id).is_empty() || engine.review_progress(id).is_empty() {
            assert!(Instant::now() < deadline, "expected a preview before the reviewer exited");
            thread::sleep(Duration::from_millis(20));
        }
        let preview = engine.review_preview(id);
        assert_eq!(preview.len(), 1);
        assert_eq!(preview[0].text, "Tentative");
        assert!(engine.poll_reviews().is_empty());
        engine.cancel_review(id);
        assert!(engine.review_preview(id).is_empty());
        assert!(engine.state.task(id).unwrap().review.is_none());
        let deadline = Instant::now() + Duration::from_secs(10);
        while std::fs::read_dir(home.join("review")).is_ok_and(|mut d| d.next().is_some()) {
            assert!(Instant::now() < deadline, "副本没有删掉");
            thread::sleep(Duration::from_millis(50));
        }
        let repo = engine.state().projects[0].root.clone();
        let list = std::process::Command::new("git").arg("-C").arg(&repo).args(["worktree", "list"]).output().unwrap();
        assert!(!String::from_utf8_lossy(&list.stdout).contains("review"), "登记也删了");
    }

    #[test]
    fn state_survives_reopen() {
        let (dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        drop(engine);
        let engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        assert_eq!(engine.state().task(id).unwrap().title, "Export orders as CSV");
        assert!(engine.state().task(id).unwrap().branch == "duolo/1-export-orders-as-csv");
    }

    #[test]
    fn untitled_task_gets_named_by_first_prompt() {
        let (_dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "   ").unwrap();
        let task = engine.state().task(id).unwrap().clone();
        assert_eq!(task.title, "New task");
        assert_eq!(task.branch, "duolo/1-new-task");

        engine.name_task(id, "Add Stripe subscriptions", None).unwrap();
        let task = engine.state().task(id).unwrap().clone();
        assert_eq!(task.title, "Add Stripe subscriptions");
        assert_eq!(task.branch, "duolo/1-add-stripe-subscriptions");
        assert_eq!(duolo_git::current_branch(&task.worktree).unwrap(), task.branch);

        engine.name_task(id, "Something else", None).unwrap();
        assert_eq!(
            engine.state().task(id).unwrap().title,
            "Add Stripe subscriptions",
            "only the first prompt names the task"
        );
    }

    #[test]
    fn task_uses_chosen_writer_and_reviewer() {
        let (dir, mut engine, project) = engine_with_repo();
        let opts = TaskOptions {
            writer: Some(AgentKind("codex".into())),
            reviewer: Some(AgentKind("claude".into())),
            ..TaskOptions::default()
        };
        let id = engine.create_task_with(&project, "Export orders as CSV", &opts).unwrap();
        assert_eq!(engine.state().task(id).unwrap().agents[0].kind.0, "codex");
        assert_eq!(engine.reviewer_of(id).unwrap().0, "claude");

        // 审阅用的是审阅 Agent 自己的审阅命令。
        let home = dir.path().join("home");
        std::fs::write(
            home.join("config.toml"),
            "[agents.claude]\ncommand = \"sh\"\nreview_command = [\"sh\", \"-c\", \"echo '[PASS] reviewed by claude'\"]\n",
        )
        .unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.start_review(id).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.poll_reviews().is_empty() {
            assert!(Instant::now() < deadline, "review timed out");
            thread::sleep(Duration::from_millis(50));
        }
        let review = engine.state().task(id).unwrap().review.clone().unwrap();
        assert_eq!(review.summary(), "reviewed by claude");

        let unknown = TaskOptions { writer: Some(AgentKind("aider".into())), ..TaskOptions::default() };
        assert!(engine.create_task_with(&project, "x", &unknown).is_err());
    }

    #[test]
    fn folder_project_with_several_repos() {
        let (dir, mut engine, _) = engine_with_repo();
        // 一个普通文件夹，里面有两个仓库。
        let folder = dir.path().join("work");
        let project = engine.create_project_folder(&folder, "shop").unwrap_or_else(|e| panic!("{e:#}"));
        let root = engine.state().project(&project).unwrap().root.clone();
        assert!(duolo_git::is_repo_root(&root), "新建的文件夹项目本身就是仓库");

        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let project = engine.add_project(&plain).unwrap();
        assert!(engine.repos_of(&project).unwrap().is_empty());
        // 没有仓库时直接在文件夹里运行（git 是可选的）；建了仓库以后的新任务各开分支。
        let loose = engine.create_task(&project, "x").unwrap();
        assert!(engine.state().task(loose).unwrap().in_place);
        let api = engine.add_repo(&project, Some("api")).unwrap();
        let web = engine.add_repo(&project, Some("web")).unwrap();
        assert_eq!(engine.repos_of(&project).unwrap(), vec![api.clone(), web.clone()]);

        let opts =
            TaskOptions { repo: Some(web.clone()), branch: Some("feat/csv-export".into()), ..TaskOptions::default() };
        let id = engine.create_task_with(&project, "Export orders as CSV", &opts).unwrap();
        let task = engine.state().task(id).unwrap().clone();
        assert_eq!(task.branch, "feat/csv-export");
        assert_eq!(task.repo.as_deref(), Some(web.as_path()));
        assert!(task.worktree.ends_with("plain/2-csv-export"), "{}", task.worktree.display());

        // 同名分支、非法分支名都直接报错。
        let err = engine.create_task_with(&project, "again", &opts).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::BranchExists { .. })));
        let bad = TaskOptions { branch: Some("bad name".into()), ..opts.clone() };
        let err = engine.create_task_with(&project, "again", &bad).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::InvalidBranch { .. })));
        let bad = TaskOptions { branch: None, base: Some("--orphan".into()), ..opts.clone() };
        let err = engine.create_task_with(&project, "again", &bad).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::InvalidBranch { .. })), "选项不能当基准分支");
        // 项目外的仓库（别的项目 `work/shop`），写成 `<项目>/../` 也不行。
        let outside =
            TaskOptions { repo: Some(plain.join("..").join("work").join("shop")), branch: None, ..opts.clone() };
        let err = engine.create_task_with(&project, "again", &outside).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::NoRepository)), "{err:#}");

        engine.close_task(id).unwrap();
        assert!(!task.worktree.exists());
        assert!(duolo_git::branch_exists(&web, "feat/csv-export"), "关闭任务保留分支");
    }

    #[test]
    fn task_from_issue_remembers_it() {
        let (_dir, mut engine, project) = engine_with_repo();
        let issue =
            IssueRef { number: 12, url: "https://github.com/acme/shop/issues/12".into(), title: "Login loops".into() };
        let opts = TaskOptions { issue: Some(issue.clone()), ..TaskOptions::default() };
        let id = engine.create_task_with(&project, "Login loops (#12)\n\nGitHub issue: …", &opts).unwrap();
        let task = engine.state().task(id).unwrap();
        assert_eq!(task.branch, format!("duolo/{id}-issue-12-login-loops"));
        assert_eq!(task.title, "Login loops (#12)");
        assert_eq!(task.issue.as_ref(), Some(&issue));
        assert!(task.worktree.ends_with(format!("{id}-issue-12-login-loops")));

        // 自己定了分支名就用自己的。
        let opts = TaskOptions { branch: Some("fix/login".into()), ..opts };
        let id = engine.create_task_with(&project, "Login loops (#12)", &opts).unwrap();
        assert_eq!(engine.state().task(id).unwrap().branch, "fix/login");

        assert_eq!(engine.state().task(id).unwrap().issue.as_ref(), Some(&issue));
        let manual = TaskOptions {
            branch: Some("docs/manual".into()),
            title: Some("Manual title".into()),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Write documentation", &manual).unwrap();
        assert_eq!(engine.state().task(task).unwrap().branch, "docs/manual");
        assert_eq!(engine.state().task(task).unwrap().title, "Manual title");
    }

    #[test]
    fn blank_task_takes_suggested_branch() {
        let (_dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "").unwrap();
        engine.name_task(id, "Export orders", Some("feat/order-export")).unwrap();
        assert_eq!(engine.state().task(id).unwrap().branch, "feat/order-export");

        // 后来才起好的名字：只换自动起的分支名，自己定过的不动。
        let id = engine.create_task(&project, "Import orders").unwrap();
        engine.rename_branch(id, "feat/order-import").unwrap();
        assert_eq!(engine.state().task(id).unwrap().branch, "feat/order-import");
        engine.rename_branch(id, "feat/other").unwrap();
        assert_eq!(engine.state().task(id).unwrap().branch, "feat/order-import");
    }

    #[test]
    fn task_from_other_branch_and_rename() {
        let (_dir, mut engine, project) = engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let out = std::process::Command::new("git").arg("-C").arg(&root).args(["branch", "dev"]).output().unwrap();
        assert!(out.status.success());
        let opts = TaskOptions { base: Some("dev".into()), ..TaskOptions::default() };
        let id = engine.create_task_with(&project, "Export orders as CSV", &opts).unwrap();
        assert_eq!(engine.state().task(id).unwrap().base, "dev");

        engine.rename_task(id, "  Export CSV and Excel ").unwrap();
        let task = engine.state().task(id).unwrap();
        assert_eq!(task.title, "Export CSV and Excel");
        assert_eq!(task.branch, "duolo/1-export-orders-as-csv", "renaming keeps the branch");
    }

    #[test]
    fn the_base_can_be_another_local_branch() {
        let (_dir, mut engine, project) = engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        git(&root, &["branch", "dev"]);
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        assert_eq!(engine.state().task(id).unwrap().base, "main");
        let own = engine.state().task(id).unwrap().branch.clone();
        let engine = std::sync::Mutex::new(engine);
        let base = || engine.lock().unwrap().state().task(id).unwrap().base.clone();

        crate::ops::set_base(&engine, id, " dev ").unwrap();
        assert_eq!(base(), "dev");
        for wrong in [own.as_str(), "gone"] {
            let err = crate::ops::set_base(&engine, id, wrong).unwrap_err();
            assert!(matches!(err.downcast_ref(), Some(UserError::BaseNotUsable { .. })), "{wrong}: {err}");
        }
        assert_eq!(base(), "dev");

        // A review from before the change (old data: no base recorded) stays, marked as for the old base, and is not
        // followed up.
        {
            let mut engine = engine.lock().unwrap();
            engine
                .update(|state| {
                    let task = state.task_mut(id).unwrap();
                    task.push_review(Review::new(0, true, "1. [P1] src/a.rs:3 — reads the wrong file".into()));
                    Ok(())
                })
                .unwrap();
        }
        crate::ops::set_base(&engine, id, "main").unwrap();
        {
            let engine = engine.lock().unwrap();
            let task = engine.state().task(id).unwrap();
            assert_eq!(task.review.as_ref().unwrap().other_base(&task.base), Some("dev"));
            assert!(follow_up(task).is_none());
        }
        crate::ops::set_base(&engine, id, "dev").unwrap();

        // A merge confirmed for the old base (in another window) merges nothing.
        let err = crate::ops::merge_task(&engine, id, "Export", false, Some("main")).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::BaseChanged { base }) if base == "dev"), "{err}");
    }

    /// Another Duolo changed the base and saved a review for it: setting the same base from a stale state keeps it.
    #[test]
    fn a_base_set_elsewhere_keeps_its_review() {
        let (dir, mut stale, project) = engine_with_repo();
        let root = stale.state().project(&project).unwrap().root.clone();
        git(&root, &["branch", "dev"]);
        let id = stale.create_task(&project, "Export orders as CSV").unwrap();
        let mut other = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        other.set_base(id, "dev").unwrap();
        other
            .update(|state| {
                let mut review = Review::new(0, true, "[PASS] fine".into());
                review.base = Some("dev".into());
                state.task_mut(id).unwrap().push_review(review);
                Ok(())
            })
            .unwrap();

        stale.set_base(id, "dev").unwrap();
        assert!(stale.state().task(id).unwrap().review.is_some(), "the review for dev stays current");
    }

    #[test]
    fn a_review_against_another_base_is_not_followed_up() {
        let (_dir, mut engine, project) = engine_with_repo();
        let id = engine.create_task(&project, "Export orders as CSV").unwrap();
        let mut task = engine.state().task(id).unwrap().clone();
        let mut review = Review::new(0, true, "1. [P1] src/a.rs:3 — reads the wrong file".into());
        review.base = Some("main".into());
        task.push_review(review);
        assert!(follow_up(&task).is_some());

        task.base = "dev".into();
        assert!(follow_up(&task).is_none(), "the change now covers code no round has seen");
    }
}

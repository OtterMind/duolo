//! The commands a host runs for the UI: projects, tasks, agents, reviews, changes. Each is a plain function the
//! desktop app calls for the local host, and [`dispatch`] runs the same function by name with the UI's arguments
//! for `duolo serve` (docs/design/wsl-host.md).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_core::{AgentKey, AgentKind, AutomationId, Command, CommandResult, ProjectId, TaskEvent, TaskId};
use duolo_core::{Permission, Surface, UserError};
use duolo_engine::{automation, ops, AutomationDraft, LineComment, Size};
use serde::{Deserialize, Serialize};

use crate::view::{self, DiffView};
use crate::HostState;

/// Declares the host's commands: each becomes `pub fn name(host: &HostState, args…) -> Result<T>`, and
/// [`dispatch`] runs it by name, reading the arguments from a JSON object with camelCase keys (as the UI passes them).
macro_rules! host_commands {
    ($(
        $(#[$meta:meta])*
        fn $name:ident($host:ident $(, $arg:ident: $ty:ty)* $(,)?) -> $ret:ty $body:block
    )*) => {
        $(
            $(#[$meta])*
            pub fn $name($host: &HostState $(, $arg: $ty)*) -> Result<$ret> $body
        )*

        /// Every command [`dispatch`] knows, by the name the UI invokes it with.
        pub const METHODS: &[&str] = &[$(stringify!($name)),*];

        /// Runs the command `method` with the UI's arguments; `None` when there is no such command.
        pub fn dispatch(host: &HostState, method: &str, params: serde_json::Value) -> Option<Result<serde_json::Value>> {
            let params = if params.is_null() { serde_json::Value::Object(Default::default()) } else { params };
            match method {
                $(stringify!($name) => Some((|| {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Args { $($arg: $ty),* }
                    let Args { $($arg),* } = serde_json::from_value(params)?;
                    Ok(serde_json::to_value($name(host $(, $arg)*)?)?)
                })()),)*
                _ => None,
            }
        }
    };
}

/// Before a command that may start an agent or a terminal: the login shell's first read, for the user's variables (API
/// keys, proxies); never while holding the engine's lock (see `duolo_core::process::await_shell_env`).
fn launches() {
    duolo_core::process::await_shell_env();
}

fn key(task: u64, agent: u32) -> AgentKey {
    AgentKey { task: TaskId(task), agent }
}

fn project_root(host: &HostState, project: &str) -> Result<PathBuf> {
    let engine = host.engine();
    Ok(engine
        .state()
        .project(&ProjectId(project.to_string()))
        .map(|p| p.root.clone())
        .ok_or(UserError::ProjectNotFound)?)
}

/// A task's words for voice input (`voice_source`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceSource {
    pub project: Option<String>,
    pub title: String,
    pub branch: String,
    pub events: Vec<TaskEvent>,
}

/// The largest file pasted to a remote host.
pub const PASTE_LIMIT: usize = 100 * 1024 * 1024;

/// How long pasted files are kept: long enough for the agent to read them.
const PASTE_KEPT: Duration = Duration::from_secs(7 * 24 * 3600);

fn write_paste(pastes: &Path, name: &str, data: &str) -> anyhow::Result<String> {
    use base64::Engine as _;
    let name = Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty());
    let name = name.unwrap_or_else(|| "pasted".into());
    if data.len() / 4 * 3 > PASTE_LIMIT {
        return Err(UserError::FileTooLarge { file: name, limit: format!("{} MB", PASTE_LIMIT / 1024 / 1024) }.into());
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    forget_old_pastes(pastes);
    // A folder per paste keeps the name as it was, and two pastes of the same name apart.
    let dir = pastes.join(format!("{millis}-{}", std::process::id()));
    let dir = (0..).map(|n| dir.with_extension(n.to_string())).find(|d| !d.exists()).unwrap_or(dir);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(name);
    std::fs::write(&path, bytes)?;
    Ok(path.display().to_string())
}

fn forget_old_pastes(pastes: &Path) {
    let Ok(entries) = std::fs::read_dir(pastes) else { return };
    for entry in entries.flatten() {
        let old =
            entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > PASTE_KEPT));
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Where new folders and clones go by default.
pub fn projects_dir() -> PathBuf {
    duolo_core::process::projects_dir()
}

host_commands! {
    fn wsl_mounted_folder(_host, path: String) -> String {
        Ok(crate::wsl::mounted_folder(&path)?)
    }

    fn wsl_drive_mounts(_host) -> Vec<String> {
        Ok(crate::wsl::drive_mounts(&std::fs::read_to_string("/proc/mounts")?))
    }

    fn add_project(host, path: String) -> String {
        Ok(host.engine().add_project(&PathBuf::from(path))?.0)
    }

    /// Dragging a project in the sidebar: moves `project` before `before`, or to the end when that is empty.
    fn move_project(host, project: String, before: Option<String>) -> () {
        host.engine().move_project(&ProjectId(project), before.map(ProjectId).as_ref())
    }

    /// The task's events after number `after` (all of them when `after` is 0). New ones are pushed as `task-events`.
    fn task_events(host, task: u64, after: u64) -> Vec<TaskEvent> {
        host.engine().events_since(TaskId(task), after)
    }

    /// Runs a command (the same format the phone sends).
    fn execute(host, command: Command) -> CommandResult {
        launches();
        Ok(ops::execute(&host.engine, command))
    }

    /// Replaces the branch name the task got automatically with the one the AI suggested.
    fn rename_branch(host, task: u64, branch: String) -> () {
        host.engine().rename_branch(TaskId(task), &branch)
    }

    /// Bases the task on another local branch of its repository.
    fn set_base(host, task: u64, base: String) -> () {
        ops::set_base(&host.engine, TaskId(task), &base)
    }

    /// The local branches the task can be based on.
    fn task_branches(host, task: u64) -> Vec<String> {
        ops::task_branches(&host.engine, TaskId(task))
    }

    fn rename_task(host, task: u64, title: String) -> () {
        host.engine().rename_task(TaskId(task), &title)
    }

    /// The project's git repositories. `name` is the path relative to the project folder, empty when the project
    /// itself is the repository.
    fn project_repos(host, project: String) -> Vec<RepoView> {
        let root = project_root(host, &project)?;
        Ok(duolo_engine::repos_in(&root)
            .into_iter()
            .map(|path| RepoView {
                name: path.strip_prefix(&root).map(|p| p.display().to_string()).unwrap_or_default(),
                path: path.display().to_string(),
            })
            .collect())
    }

    /// Creates a git repository in the project: the project folder itself when `name` is empty, otherwise a new
    /// subfolder. Returns the repository's path.
    fn add_repo(host, project: String, name: Option<String>) -> String {
        Ok(ops::add_repo(&host.engine, &ProjectId(project), name.as_deref())?.display().to_string())
    }

    /// The project's setup command (run in a terminal of its own in each new task). Empty means none.
    fn set_project_setup(host, project: String, command: Option<String>) -> () {
        host.engine().set_project_setup(&ProjectId(project), command.as_deref())
    }

    /// Which git-ignored files a new task copies from the project: whether its repositories have a
    /// `.worktreeinclude`, and the files copied now (relative to the project folder). Runs git.
    fn setup_preview(host, project: String) -> SetupPreview {
        let root = project_root(host, &project)?;
        let mut preview = SetupPreview { include_file: false, files: Vec::new() };
        for repo in duolo_engine::repos_in(&root) {
            preview.include_file |= repo.join(duolo_git::INCLUDE_FILE).is_file();
            let files = duolo_git::ignored_to_copy(&repo).unwrap_or_default();
            let prefix = repo.strip_prefix(&root).unwrap_or(&repo).to_path_buf();
            preview.files.extend(files.into_iter().map(|f| prefix.join(f).display().to_string()));
        }
        Ok(preview)
    }

    /// The branches a task can start from: the local ones (the current one first), then the remote ones with no
    /// local branch of the same name.
    fn branches(_host, repo: String) -> Vec<BranchView> {
        Ok(duolo_git::base_branches(&PathBuf::from(repo))?.into_iter().map(BranchView::from).collect())
    }

    /// [`branches`] after fetching the remotes' branches, which takes seconds and the network; when that fails, the
    /// ones fetched before.
    fn fetch_branches(_host, repo: String) -> Vec<BranchView> {
        let repo = PathBuf::from(repo);
        if let Err(err) = duolo_git::fetch_branches(&repo) {
            eprintln!("fetching branches: {err:#}");
        }
        Ok(duolo_git::base_branches(&repo)?.into_iter().map(BranchView::from).collect())
    }

    /// Git repositories in the usual code folders on this computer that aren't projects yet.
    fn discover_repos(host) -> Vec<RepoView> {
        let added: Vec<_> = host.engine().state().projects.iter().filter_map(|p| duolo_git::file_id(&p.root)).collect();
        Ok(duolo_git::find_repos(&code_dirs(), 40)
            .into_iter()
            .filter(|path| duolo_git::file_id(path).is_none_or(|id| !added.contains(&id)))
            .map(|path| RepoView {
                name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                path: path.display().to_string(),
            })
            .collect())
    }

    /// Where new folders and clones go by default (shown to the user).
    fn projects_home(_host) -> String {
        Ok(projects_dir().display().to_string())
    }

    /// An agent's accounts on this host and whether each is signed in (asked of each at once: it reads the keychain).
    fn agent_accounts(host, agent: String) -> Vec<view::AccountView> {
        crate::accounts::agent_accounts(host, &AgentKind(agent))
    }

    /// The account agents started from now on use.
    fn choose_account(host, agent: String, id: String) -> () {
        host.engine().choose_account(&AgentKind(agent), &id)
    }

    /// Spends one of the account's usage-limit resets (Codex's): `reset`, `nothingToReset` or `noCredit`.
    fn reset_usage_limit(host, agent: String, id: String) -> String {
        Ok(crate::accounts::reset_usage_limit(host, &AgentKind(agent), &id, false)?.to_string())
    }

    /// Removes an account added in Duolo.
    fn remove_account(host, agent: String, id: String) -> () {
        host.engine().remove_account(&AgentKind(agent), &id)
    }

    /// The quota of the writer's account. Explicit refreshes bypass the cache and join any pending fetch.
    fn account_usage(host, task: u64, force: Option<bool>) -> Option<view::UsageView> {
        let target = host.engine().usage_target(TaskId(task));
        Ok(target.map(|target| {
            view::UsageView::new(if force == Some(true) {
                host.usage.force(&target)
            } else {
                host.usage.get_background(&target)
            })
        }))
    }

    /// Every account of an agent with its quota, in the order of `agent_accounts`.
    fn agent_usage(host, agent: String, force: Option<bool>) -> Vec<view::UsageView> {
        let targets = host.engine().usage_targets(&AgentKind(agent));
        Ok(host.usage.all(&targets, force == Some(true)).into_iter().map(view::UsageView::new).collect())
    }

    /// What voice input needs of a task here to hear its words right (the desktop records and builds the hotwords):
    /// its project's name, title, branch and conversation.
    fn voice_source(host, task: u64) -> Option<VoiceSource> {
        let engine = host.engine();
        let Some(task) = engine.state().task(TaskId(task)).cloned() else { return Ok(None) };
        let project = engine.state().project(&task.project).map(|p| p.name.clone());
        let events = engine.events_since(task.id, 0).unwrap_or_default();
        Ok(Some(VoiceSource { project, title: task.title, branch: task.branch, events }))
    }

    /// What phones see of this host, for the desktop to merge with its own (docs/design/wsl-host.md, section 9).
    fn phone_overview(host) -> duolo_core::wire::Overview {
        let mut engine = host.engine();
        let snapshot = view::snapshot(&mut engine, false);
        Ok(host.phone.overview(&mut engine, &snapshot))
    }

    /// A task's events after `after`, for a phone.
    fn phone_events(host, task: u64, after: u64) -> Vec<TaskEvent> {
        Ok(host.engine().events_since(TaskId(task), after).unwrap_or_default())
    }

    /// The task's last review, finished when (Unix milliseconds) and in full, for a phone.
    fn phone_review(host, task: u64) -> Option<(u64, String)> {
        let engine = host.engine();
        Ok(engine.state().task(TaskId(task)).and_then(|t| t.review.clone()).map(|r| (r.finished_at * 1000, r.output)))
    }

    /// Round `round` of the task's review, as a phone shows it, with its full text.
    fn phone_review_round(host, task: u64, round: u32) -> Option<(duolo_core::wire::ReviewOverview, String)> {
        Ok(crate::phone::review_round(&host.engine(), TaskId(task), round))
    }

    /// A phone's command `id` (a task it creates remembers the id, so a retry doesn't create two).
    fn phone_execute(host, id: String, command: Command) -> CommandResult {
        launches();
        if matches!(command, Command::CreateTask { .. } | Command::Handoff { mode: duolo_core::HandoffMode::Fork, .. }) {
            return Ok(ops::execute_creation_once(&host.engine, &id, command));
        }
        Ok(ops::execute_from(&host.engine, Some(&id), command))
    }

    /// The task a phone's command `id` created, when it ran before (the desktop quit half-way).
    fn phone_created_by(host, id: String) -> Option<u64> {
        Ok(ops::created_by(&host.engine, &id).and_then(|r| r.task.map(|t| t.0)))
    }

    fn phone_creation_result(host, id: String) -> Option<CommandResult> {
        Ok(ops::created_by(&host.engine, &id))
    }

    /// A file pasted for an agent on this host from another computer (the desktop's clipboard): saved under its
    /// own name in this user's Duolo folder (`/tmp` may hold another user's folder of the same name), and its path
    /// is what the agent gets.
    fn save_paste(host, name: String, data: String) -> String {
        let dir = host.engine().paths().root().join("pastes");
        write_paste(&dir, &name, &data)
    }

    /// An image going with a message to a task on this host, from the desktop that has it (picked there, or
    /// received from a phone): kept under its id once checked to be the image named.
    fn put_image(host, image: duolo_core::Image, data: String) -> () {
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| UserError::ImageUnavailable)?;
        let paths = host.engine().paths().clone();
        duolo_engine::attachments::keep_image(&paths, &image, &data)
    }

    /// Creates a folder as a project (a new git repository), in `~/DuoloProjects` when `parent` is empty.
    fn create_project_folder(host, name: String, parent: Option<String>) -> String {
        let parent = parent.map(PathBuf::from).unwrap_or_else(projects_dir);
        Ok(host.engine().create_project_folder(&parent, &name)?.0)
    }

    /// The request the user first typed in the CLI becomes the task's request and title; `branch` is the name the
    /// AI suggested (may be empty).
    fn name_task(host, task: u64, prompt: String, branch: Option<String>) -> () {
        host.engine().name_task(TaskId(task), &prompt, branch.as_deref())
    }

    /// Closes the task; says where its uncommitted changes were saved.
    fn close_task(host, task: u64) -> ClosedView {
        Ok(ops::close_task(&host.engine, TaskId(task))?.into())
    }

    /// Removes the project: closes its tasks first (uncommitted changes committed to their branches), then takes it
    /// off the list; the folder stays on disk. Says where each closed task saved its changes.
    fn remove_project(host, project: String) -> Vec<ClosedView> {
        Ok(ops::remove_project(&host.engine, &ProjectId(project))?.into_iter().map(Into::into).collect())
    }

    /// Adds an automation (`id` empty) or changes one; returns its id.
    fn save_automation(host, id: Option<u64>, input: AutomationInput) -> u64 {
        let mut engine = host.engine();
        match id {
            Some(id) => engine.update_automation(AutomationId(id), input.into()).map(|()| id),
            None => engine.add_automation(input.into()).map(|id| id.0),
        }
    }

    fn remove_automation(host, id: u64) -> () {
        host.engine().remove_automation(AutomationId(id))
    }

    fn set_automation_enabled(host, id: u64, enabled: bool) -> () {
        host.engine().set_automation_enabled(AutomationId(id), enabled)
    }

    /// Runs an automation now: records the request and checks right away (creating tasks takes seconds).
    /// Returns the tasks it created.
    fn run_automation(host, id: u64) -> Vec<u64> {
        launches();
        host.engine().request_automation_run(AutomationId(id))?;
        Ok(automation::run_due(&host.engine).into_iter().map(|t| t.0).collect())
    }

    /// The schedule's next time (Unix seconds), previewed while editing; an error when the schedule is invalid.
    fn preview_schedule(_host, cron: String) -> Option<u64> {
        automation::parse_cron(&cron)?;
        Ok(automation::next_run(&cron, duolo_core::text::now_secs()))
    }

    /// When the command isn't found, reads the login shell's PATH again and tries once more: it may not have been
    /// read at startup, or the agent was just installed.
    fn start_agent(host, task: u64, agent: u32) -> () {
        launches();
        let result = host.engine().start_agent(key(task, agent));
        #[cfg(unix)]
        if let Err(err) = &result {
            let not_found = err.chain().any(|e| matches!(e.downcast_ref(), Some(UserError::CommandNotFound { .. })));
            if not_found && crate::shell_env::refresh_path() {
                return host.engine().start_agent(key(task, agent));
            }
        }
        result
    }

    /// Runs the writing agent another way, `terminal` or `chat`, continuing the same session.
    fn set_surface(host, task: u64, surface: String) -> () {
        launches();
        let surface = if surface == "chat" { Surface::Chat } else { Surface::Terminal };
        host.engine().set_surface(TaskId(task), surface)
    }

    /// Changes the task's permission (`null` goes back to the setting): right away in chat; a terminal agent gets it
    /// on its next start, or now with `restart`.
    fn set_task_permission(host, task: u64, permission: Option<Permission>, restart: bool) -> () {
        host.engine().set_task_permission(TaskId(task), permission, restart)
    }

    fn start_reviewer(host, task: u64) -> u32 {
        launches();
        Ok(host.engine().start_reviewer(TaskId(task))?.agent)
    }

    /// Switches the writing agent: the current one stops and `kind` continues in the same worktree, with `request`
    /// after the handoff notes. Returns the agent that took over.
    fn switch_writer(host, task: u64, kind: String, request: Option<String>) -> u32 {
        launches();
        let request = request.unwrap_or_default();
        Ok(ops::switch_writer(&host.engine, TaskId(task), AgentKind(kind), &request)?.agent)
    }

    /// Before the desktop restarts to update: marks the agents running here to resume when this host serves again.
    /// Returns how many.
    fn prepare_restart(host) -> usize {
        host.engine().prepare_restart()
    }

    /// After an account switch started a new session, goes back to the earlier one. Returns the agent resumed.
    fn resume_earlier_session(host, task: u64) -> u32 {
        launches();
        Ok(host.engine().resume_earlier_session(TaskId(task))?.agent)
    }

    /// The task's agent waiting for usage to come back, or that failed to start after switching accounts, goes on
    /// now (docs/design/task-accounts.md).
    fn restart_agent(host, task: u64) -> () {
        launches();
        host.engine().restart_agent(TaskId(task))
    }

    /// The account the task's writer uses (an account's folder; none: the one chosen for the agent), from its next
    /// start, or now when `restart` (docs/design/task-accounts.md).
    fn set_task_account(host, task: u64, account: Option<String>, restart: bool) -> () {
        launches();
        host.engine().set_task_account(TaskId(task), account.as_deref(), restart)
    }

    /// Forks a new task: a new worktree from the current code, where `kind` continues with the handoff notes and
    /// `request`; the original task keeps going. Returns the new task.
    /// A new task as the desktop's new-task panel asks for it (on a remote host too). Returns its number.
    #[allow(clippy::too_many_arguments)]
    fn create_task(
        host,
        project: String,
        prompt: String,
        repo: Option<String>,
        base: Option<String>,
        branch: Option<String>,
        writer: Option<String>,
        reviewer: Option<String>,
        surface: Option<String>,
        issue: Option<view::IssueView>,
        permission: Option<Permission>,
        images: Option<Vec<duolo_core::Image>>,
        account: Option<String>,
    ) -> u64 {
        launches();
        let opts = duolo_engine::TaskOptions {
            account,
            repo: repo.map(PathBuf::from),
            base,
            branch,
            title: None,
            writer: writer.map(AgentKind),
            reviewer: reviewer.map(AgentKind),
            surface: surface.map(|s| if s == "chat" { Surface::Chat } else { Surface::Terminal }),
            issue: issue.map(Into::into),
            permission,
            origin: None,
            images: images.unwrap_or_default(),
        };
        Ok(ops::create_task(&host.engine, &ProjectId(project), &prompt, &opts)?.0)
    }

    fn fork_task(host, task: u64, kind: String, request: String) -> u64 {
        launches();
        Ok(ops::fork_task(&host.engine, TaskId(task), AgentKind(kind), &request)?.0)
    }

    /// Opens a terminal in the task (the user's own shell, in the task's folder). Returns its number.
    fn open_shell(host, task: u64) -> u32 {
        launches();
        Ok(host.engine().open_shell(TaskId(task))?.agent)
    }

    /// Opens a shell in the task with the agent's start command typed, not run, to see why it quit right away.
    fn open_launch_shell(host, task: u64, agent: u32) -> u32 {
        launches();
        Ok(host.engine().open_launch_shell(key(task, agent))?.agent)
    }

    /// Closes a terminal opened in the task.
    fn close_shell(host, task: u64, agent: u32) -> () {
        host.engine().close_shell(key(task, agent))
    }

    /// Changes the reviewing agent, from the next review on.
    fn set_reviewer(host, task: u64, kind: String) -> () {
        host.engine().set_reviewer(TaskId(task), AgentKind(kind))
    }

    /// Reviews the task's changes in the background. `reviewer` is who reviews this time (remembered); without it,
    /// the last one asked.
    fn start_review(host, task: u64, reviewer: Option<String>) -> () {
        launches();
        ops::review_with(&host.engine, TaskId(task), reviewer, None, None)
    }

    fn start_self_review(host, task: u64, agent: u32) -> () {
        launches();
        host.engine().start_self_review(key(task, agent))
    }

    fn cancel_review(host, task: u64) -> () {
        host.engine().cancel_review(TaskId(task));
        Ok(())
    }

    /// Sends the writer review round `round`'s open findings (or only `items`), worded the same as for phones.
    fn send_findings(host, task: u64, round: u32, items: Option<Vec<u32>>, fixer: Option<String>) -> () {
        launches();
        let fixer = fixer.map(duolo_core::AgentKind);
        ops::send_findings(&host.engine, None, TaskId(task), round, items.as_deref(), fixer.as_ref())
    }

    /// Your decision on a review finding the writer declined: `accepted` leaves it, `must_fix` has it fixed anyway.
    fn decide_finding(host, task: u64, item: u32, decision: String) -> () {
        let decision = match decision.as_str() {
            "accepted" => duolo_core::Decision::Accepted,
            _ => duolo_core::Decision::MustFix,
        };
        host.engine().decide_finding(TaskId(task), item, decision)
    }

    fn write(host, task: u64, agent: u32, data: String) -> () {
        host.engine().write(key(task, agent), data.as_bytes())
    }

    /// A new line in the agent's input (⇧↵).
    fn newline(host, task: u64, agent: u32) -> () {
        host.engine().newline(key(task, agent))
    }

    fn send_text(host, task: u64, agent: u32, text: String, submit: bool) -> () {
        let key = key(task, agent);
        if submit {
            ops::submit(&host.engine, key, &text)
        } else {
            host.engine().paste(key, &text, false)
        }
    }

    /// The size of one agent's terminal: in a split, each pane has its own.
    fn resize(host, task: u64, agent: u32, rows: u16, cols: u16) -> () {
        host.engine().set_agent_size(key(task, agent), Size::new(rows, cols));
        Ok(())
    }

    fn diff_stat(host, task: u64) -> Option<DiffView> {
        // The first time waits for the background count; if it takes too long, nothing is shown yet and the UI
        // asks again in a few seconds.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let (stat, pending) = {
                let mut engine = host.engine();
                (engine.diff_stat(TaskId(task)), engine.diff_pending(TaskId(task)))
            };
            if !pending || Instant::now() >= deadline {
                return Ok(stat.map(Into::into));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The files the task changed (uncommitted changes and new files included).
    fn task_changes(host, task: u64) -> view::ChangesView {
        Ok(ops::task_changes(&host.engine, TaskId(task))?.into())
    }

    /// One file's diff; `from` and `to` come from `task_changes`.
    fn file_diff(host, task: u64, from: String, to: String, path: String, old_path: Option<String>) -> view::FileDiffView {
        Ok(ops::task_file_diff(&host.engine, TaskId(task), &from, &to, &path, old_path.as_deref())?.into())
    }

    /// Sends the comments on the diff to the writing agent.
    fn send_comments(host, task: u64, comments: Vec<LineComment>) -> () {
        ops::send_comments(&host.engine, TaskId(task), &comments)
    }

    /// Commits uncommitted changes and merges the task's branch into its base. When it can't fast-forward, creates
    /// a merge commit only with `merge_commit`. `base` is the branch the user confirmed merging into.
    fn merge_task(host, task: u64, message: String, merge_commit: bool, base: Option<String>) -> view::MergedView {
        let result = ops::merge_task(&host.engine, TaskId(task), &message, merge_commit, base.as_deref())?;
        Ok(view::MergedView {
            base: result.merged.base,
            commit: result.merged.commit,
            fast_forward: result.merged.fast_forward,
            committed: result.committed,
            worktree: result.merged.worktree.map(|p| p.display().to_string()),
        })
    }

    /// Which remote branches a pull request can go to, and the default.
    fn pr_target(host, task: u64) -> view::PrTargetView {
        let target = ops::pr_target(&host.engine, TaskId(task))?;
        Ok(view::PrTargetView { remote: target.remote, head: target.head, branches: target.branches, base: target.base })
    }

    /// Commits uncommitted changes, pushes the task's branch and opens a pull request into the remote's `base`
    /// with `gh`.
    fn create_pr(host, task: u64, message: String, title: String, body: String, base: String) -> view::PullRequestView {
        let pr = ops::pull_request(&host.engine, TaskId(task), &message, &title, &body, Some(&base))?;
        Ok(view::PullRequestView { url: pr.url, existed: pr.existed })
    }
}

/// A branch to start a task from: `remote` for a remote one (`origin/topic`) with no local branch of that name.
#[derive(Debug, Serialize)]
pub struct BranchView {
    name: String,
    remote: bool,
}

impl From<duolo_git::BaseBranch> for BranchView {
    fn from(branch: duolo_git::BaseBranch) -> Self {
        Self { name: branch.name, remote: branch.remote }
    }
}

#[derive(Debug, Serialize)]
pub struct RepoView {
    name: String,
    path: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupPreview {
    include_file: bool,
    files: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosedView {
    saved_to: Option<String>,
    left_at: Option<String>,
}

impl From<duolo_engine::Closed> for ClosedView {
    fn from(closed: duolo_engine::Closed) -> Self {
        Self { saved_to: closed.saved_to, left_at: closed.left_at.map(|p| p.display().to_string()) }
    }
}

/// What the user fills in to add or change an automation.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationInput {
    name: String,
    /// Creates a task in this project each time; empty for no project.
    project: Option<String>,
    /// Sends into this task, continuing its conversation.
    task: Option<u64>,
    prompt: String,
    agent: Option<String>,
    base: Option<String>,
    cron: String,
    /// The account its tasks' writers use ([`view::AccountView::id`]); none: the one chosen for the agent.
    #[serde(default)]
    account: Option<String>,
}

impl From<AutomationInput> for AutomationDraft {
    fn from(input: AutomationInput) -> Self {
        Self {
            account: input.account,
            name: input.name,
            project: input.project.map(ProjectId),
            task: input.task.map(TaskId),
            prompt: input.prompt,
            agent: input.agent.map(AgentKind),
            base: input.base,
            cron: input.cron,
        }
    }
}

/// The usual code folders that exist, Duolo's own first.
fn code_dirs() -> Vec<PathBuf> {
    let home = duolo_core::process::home_dir();
    if home.as_os_str().is_empty() {
        return Vec::new();
    }
    CODE_DIRS.iter().map(|d| home.join(d)).filter(|d| d.is_dir()).collect()
}

const CODE_DIRS: &[&str] = &[
    // Duolo's own (see duolo_core::process::projects_dir).
    "DuoloProjects",
    "projects",
    "Projects",
    "code",
    "Code",
    "src",
    "dev",
    "Developer",
    "workspace",
    "work",
    "repos",
    "github",
    "git",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn host() -> (tempfile::TempDir, HostState) {
        let dir = tempfile::tempdir().unwrap();
        let engine = duolo_engine::Engine::open(duolo_core::Paths::at(dir.path().join(".duolo"))).unwrap();
        (dir, HostState::new(engine))
    }

    /// A pasted file keeps its name (never a path that leaves the folder), and two of the same name don't meet.
    #[test]
    fn pasted_files_keep_their_name() {
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(b"png bytes");
        let home = tempfile::tempdir().unwrap();
        let pastes = home.path().join("pastes");
        let first = write_paste(&pastes, "../../etc/shot 1.png", &data).unwrap();
        let second = write_paste(&pastes, "shot 1.png", &data).unwrap();
        assert_ne!(first, second);
        for path in [&first, &second] {
            assert!(path.ends_with("shot 1.png"), "{path}");
            assert!(Path::new(path).starts_with(&pastes), "{path}");
            assert_eq!(std::fs::read(path).unwrap(), b"png bytes");
        }
        let too_big = "A".repeat(PASTE_LIMIT / 3 * 4 + 8);
        assert_eq!(
            write_paste(&pastes, "big.bin", &too_big).unwrap_err().downcast::<UserError>().unwrap().code(),
            "fileTooLarge"
        );
    }

    #[test]
    fn dispatch_reads_the_ui_arguments_by_name() {
        let (_dir, host) = host();
        let next = dispatch(&host, "preview_schedule", json!({ "cron": "0 9 * * *" })).unwrap().unwrap();
        assert!(next.as_u64().is_some());
        // No arguments may come as null.
        let home = dispatch(&host, "projects_home", serde_json::Value::Null).unwrap().unwrap();
        assert_eq!(home, json!(projects_dir().display().to_string()));
        // camelCase keys, as the UI sends them; a missing Option is None.
        let err = dispatch(&host, "file_diff", json!({ "task": 9, "from": "a", "to": "b", "path": "x" })).unwrap();
        assert!(err.unwrap_err().chain().any(|e| e.downcast_ref::<UserError>().is_some()));
    }

    #[test]
    fn dispatch_says_when_it_does_not_know_a_command_or_its_arguments() {
        let (_dir, host) = host();
        assert!(dispatch(&host, "no_such_command", json!({})).is_none());
        assert!(dispatch(&host, "rename_task", json!({ "task": "seven" })).unwrap().is_err());
    }

    #[test]
    fn command_names_are_unique() {
        let mut names = METHODS.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), METHODS.len());
    }
}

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

use crate::view::{self, ChatCommandView, DiffView, RewindPointView};
use crate::HostState;

/// Declares the host's commands: each becomes `pub fn name(host: &HostState, args…) -> Result<T>`, and
/// [`dispatch`] runs it by name, reading the arguments from a JSON object with camelCase keys (as the UI passes them).
macro_rules! host_commands {
    ($(
        $(#[$meta:meta])*
        fn $name:ident($host:ident $(, $(#[$arg_meta:meta])* $arg:ident: $ty:ty)* $(,)?) -> $ret:ty $body:block
    )*) => {
        $(
            $(#[$meta])*
            #[allow(clippy::too_many_arguments)]
            pub fn $name($host: &HostState $(, $arg: $ty)*) -> Result<$ret> $body
        )*

        /// Every command [`dispatch`] knows, by the name the UI invokes it with.
        pub const METHODS: &[&str] = &[$(stringify!($name)),*];

        /// Runs the command `method` with the UI's arguments; `None` when there is no such command.
        pub fn dispatch(host: &HostState, method: &str, params: serde_json::Value) -> Option<Result<serde_json::Value>> {
            host.refresh_packages();
            let params = if params.is_null() { serde_json::Value::Object(Default::default()) } else { params };
            match method {
                $(stringify!($name) => Some((|| {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Args { $($(#[$arg_meta])* $arg: $ty),* }
                    let Args { $($arg),* } = serde_json::from_value(params)?;
                    Ok(serde_json::to_value($name(host $(, $arg)*)?)?)
                })()),)*
                _ => None,
            }
        }
    };
}
pub(crate) use host_commands;

/// Before a command that may start an agent or a terminal: refreshes enabled packages outside the lock, then reads
/// the login shell's first pass for the user's variables (API keys, proxies); never while holding the engine's lock
/// (see `duolo_core::process::await_shell_env`).
fn launches(host: &HostState) {
    host.refresh_packages();
    duolo_core::process::await_shell_env();
}

/// Starts an agent; while its command isn't found, looks for it in each of these ways (whether there is something new
/// to find it in) and tries again. The read of the login shell still going comes before another one: two at once slow
/// each other down, and the new one waits less.
fn start_looking_again(start: impl Fn() -> Result<()>, ways: [&dyn Fn() -> bool; 2]) -> Result<()> {
    let mut result = start();
    for look in ways {
        let Err(err) = &result else { break };
        let not_found = err.chain().any(|e| matches!(e.downcast_ref(), Some(UserError::CommandNotFound { .. })));
        if !not_found {
            break;
        }
        if look() {
            result = start();
        }
    }
    result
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

/// Only check the project the user is opening. A denied listing can otherwise
/// look like an empty repository list. Other failures keep their existing errors.
fn check_project_access(path: &Path) -> Result<()> {
    if std::fs::read_dir(path).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied) {
        return Err(UserError::ProjectAccessDenied { path: path.display().to_string() }.into());
    }
    Ok(())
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

    /// The error records of a remote host, which the desktop sends with its own (`reports`).
    fn take_error_reports(host) -> Vec<duolo_core::reports::Report> {
        let paths = host.engine().paths().clone();
        Ok(crate::reports::take(&paths))
    }

    /// The desktop's language, for a remote host: what it says for the user and the language its agents reply in
    /// follow the desktop, not the host's own settings or system.
    fn set_locale(host, locale: String) -> () {
        duolo_core::i18n::set_locale(&locale);
        host.engine().set_reply_language(duolo_core::i18n::language_name(duolo_core::i18n::locale()));
        Ok(())
    }

    /// The project of quick tasks (made on first use): a new task in it needs no project and no git.
    fn scratch_project(host) -> String {
        Ok(host.engine().scratch_project()?.0)
    }

    /// Keeps a quick task as a project of its own (its folder stays where it is); the project's id.
    fn keep_as_project(host, task: u64, name: Option<String>) -> String {
        Ok(host.engine().keep_as_project(TaskId(task), name.as_deref())?.0)
    }

    fn add_project(host, path: String) -> String {
        check_project_access(Path::new(&path))?;
        Ok(host.engine().add_project(Path::new(&path))?.0)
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
        launches(host);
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
        let found =
            host.engine().state().project(&ProjectId(project)).cloned().ok_or(UserError::ProjectNotFound)?;
        check_project_access(&found.root)?;
        // Looked for without the engine's lock: a big folder takes a while.
        Ok(duolo_engine::project_repos(&found)
            .into_iter()
            .map(|path| {
                let inside = path.strip_prefix(&found.root).ok().map(|p| p.display().to_string());
                let base = found
                    .repo_bases
                    .iter()
                    .find(|(repo, _)| duolo_core::paths::same_folder(repo, &path))
                    .map(|(_, base)| base.clone());
                RepoView {
                    base,
                    extra: inside.is_none(),
                    // One from elsewhere is called by its folder's name.
                    name: inside.unwrap_or_else(|| {
                        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                    }),
                    path: path.display().to_string(),
                }
            })
            .collect())
    }

    /// Adds a repository from elsewhere to the project; its root.
    fn add_existing_repo(host, project: String, path: String) -> String {
        Ok(host.engine().add_existing_repo(&ProjectId(project), Path::new(&path))?.display().to_string())
    }

    /// The branch new tasks start from in `repo`, one of the project's repositories; none: the one checked out in it.
    fn set_repo_base(host, project: String, repo: String, base: Option<String>) -> () {
        host.engine().set_repo_base(&ProjectId(project), Path::new(&repo), base.as_deref())
    }

    /// Takes a repository added from elsewhere off the project; its folder stays.
    fn remove_project_repo(host, project: String, path: String) -> () {
        host.engine().remove_extra_repo(&ProjectId(project), Path::new(&path))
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

    /// What a new task working right on `base` (none: the branch checked out) would work on, and where.
    fn direct_branch(_host, repo: String, base: Option<String>) -> DirectBranchView {
        Ok(match duolo_git::direct_branch(Path::new(&repo), base.as_deref())? {
            None => DirectBranchView::default(),
            Some(branch) => DirectBranchView {
                name: Some(branch.name),
                here: branch.place == duolo_git::BranchPlace::Here,
                folder: match branch.place {
                    duolo_git::BranchPlace::Elsewhere(at) => Some(at.display().to_string()),
                    _ => None,
                },
            },
        })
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

    fn review_bases(_host, repo: String) -> Vec<view::ReviewBase> {
        Ok(duolo_git::review_bases(Path::new(&repo))?.into_iter().map(|r| view::ReviewBase {
            branch: format!("origin/{}",r.branch), title:r.title, forge:r.forge, number:r.number,
        }).collect())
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
                extra: false,
                base: None,
            })
            .collect())
    }

    /// The git repositories in `path`, a folder about to be added as a project: the folder itself when it is one,
    /// otherwise those a project there would find in it, named by their path in it. Looks through the folder.
    fn folder_repos(_host, path: String) -> Vec<RepoView> {
        let root = PathBuf::from(&path);
        Ok(duolo_engine::repos_in(&root)
            .into_iter()
            .map(|repo| RepoView {
                name: repo
                    .strip_prefix(&root)
                    .ok()
                    .filter(|inside| !inside.as_os_str().is_empty())
                    .map(|inside| inside.display().to_string())
                    .or_else(|| repo.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_default(),
                path: repo.display().to_string(),
                extra: false,
                base: None,
            })
            .collect())
    }

    /// Where new folders and clones go by default (shown to the user).
    fn projects_home(_host) -> String {
        Ok(projects_dir().display().to_string())
    }

    /// The agents on this host: names, icons and what each can do.
    fn agent_plugins(host) -> Vec<view::PluginView> {
        host.refresh_packages();
        let (agents, custom_review) = {
            let engine = host.engine();
            (engine.agents().clone(), engine.custom_review())
        };
        Ok(agents.iter().map(|plugin| view::PluginView::new(plugin, custom_review)).collect())
    }

    /// Whether each agent on this host is installed, signed in and new enough (runs their `--version` at once).
    fn agent_checks(host) -> Vec<view::CheckView> {
        host.refresh_packages();
        let (config, agents, accounts) = {
            let engine = host.engine();
            (engine.config().clone(), engine.available_agents(), engine.chosen_accounts())
        };
        crate::agent_path::refresh_quick();
        let checks = duolo_engine::check_environment(&config, &agents, &accounts.read());
        Ok(checks.into_iter().filter(|c| c.kind == duolo_engine::CheckKind::Agent).map(Into::into).collect())
    }

    /// An agent's icon for phones (`Plugin::phone_icon`): asked of the host the agent was added on.
    fn agent_icon(host, kind: String) -> Option<duolo_core::wire::AgentIconOverview> {
        Ok(host.engine().agents().get(&AgentKind(kind)).ok().and_then(|p| p.phone_icon().cloned()))
    }

    /// Settings → Agents: adds an agent of the user's own on this host; returns its id.
    fn add_agent(host, agent: duolo_engine::CustomAgent) -> String {
        Ok(host.engine().add_agent(&agent)?.0)
    }

    /// Settings → Agents: the agents in the ACP Registry, those for this host's system marked. Reads the network.
    fn acp_registry(host) -> Vec<duolo_engine::acp_registry::Listing> {
        ops::acp_registry(&host.engine)
    }

    /// Settings → Agents: adds an agent from the ACP Registry, downloading its build for this host; returns its id.
    fn add_acp_agent(host, id: String) -> String {
        Ok(ops::add_acp_agent(&host.engine, &id)?.0)
    }

    /// Settings → Agents: removes an agent added there.
    fn remove_agent(host, agent: String) -> () {
        host.engine().remove_agent(&AgentKind(agent))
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

    /// Names an account; an empty name goes back to who is signed in.
    fn rename_account(host, agent: String, id: String, name: String) -> () {
        let kind = AgentKind(agent);
        ops::change_accounts(&host.engine, &kind, |engine, all| engine.rename_account(&kind, &id, &name, all))
    }

    /// Leaves an account out when switching automatically, or no longer.
    fn pause_account(host, agent: String, id: String, paused: bool) -> () {
        let kind = AgentKind(agent);
        ops::change_accounts(&host.engine, &kind, |engine, all| engine.pause_account(&kind, &id, paused, all))
    }

    /// Puts an agent's accounts in this order, which is also the one they are switched in.
    fn order_accounts(host, agent: String, ids: Vec<String>) -> () {
        let kind = AgentKind(agent);
        ops::change_accounts(&host.engine, &kind, |engine, all| engine.order_accounts(&kind, ids, all))
    }

    /// How many of an agent's accounts were taken off the list and can be brought back.
    fn removed_accounts(host, agent: String) -> usize {
        let reader = host.engine().account_reader(&AgentKind(agent))?;
        Ok(reader.removed_count())
    }

    /// Lists the accounts taken off the list again.
    fn restore_accounts(host, agent: String) -> () {
        ops::restore_accounts(&host.engine, &AgentKind(agent))
    }

    /// The user signed account `id` in: switching may use it again.
    fn account_signed_in(host, agent: String, id: String) -> () {
        host.engine().signed_in(&AgentKind(agent), &id);
        Ok(())
    }

    /// A usage-limit reset may have been used in the agent itself: what waits for the account goes on if so.
    fn limit_reset_used(host, agent: String, id: String) -> bool {
        crate::accounts::limit_reset_used(host, &AgentKind(agent), &id)
    }

    /// Removes an account, preserving private sessions and leaving external sign-ins in place.
    fn remove_account(host, agent: String, id: String) -> () {
        crate::accounts::remove_account(host, &AgentKind(agent), &id)
    }

    /// Saves values for reading an account's usage in the system's credential store; one without a value is deleted.
    fn set_usage_keys(host, agent: String, id: String, keys: std::collections::BTreeMap<String, Option<String>>) -> () {
        crate::accounts::set_usage_keys(host, &AgentKind(agent), &id, keys)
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

    /// The tokens the agents used in the last `days` days, the days starting `offset` minutes from UTC (the token page).
    /// Reads what the agents wrote since it was last asked: the first time can take a while.
    fn token_usage(host, days: u32, offset: i32) -> duolo_core::tokens::TokenReport {
        Ok(crate::tokens::report(host, days, offset))
    }

    /// Every account of an agent with its quota, in the order of `agent_accounts`.
    fn agent_usage(host, agent: String, force: Option<bool>) -> Vec<view::UsageView> {
        let reader = host.engine().account_reader(&AgentKind(agent))?;
        let targets = reader.usage_targets(&reader.read());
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
        crate::phone::look_up_agents(host);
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
        launches(host);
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

    /// The branches of one repository of a project of this host, for a phone's new task.
    fn phone_repo_branches(host, project: String, repo: String) -> Option<(String, Vec<String>)> {
        Ok(crate::phone::repo_branches(&host.engine, &project, &repo))
    }

    /// A file pasted for an agent on this host from another computer (the desktop's clipboard): saved under its
    /// own name in this user's Duolo folder (`/tmp` may hold another user's folder of the same name), and its path
    /// is what the agent gets.
    fn save_paste(host, name: String, data: String) -> String {
        let dir = host.paths().root().join("pastes");
        write_paste(&dir, &name, &data)
    }

    /// The version of a file `view_document` showed as it is now, null when it is gone. `path` is that view's.
    fn document_version(_host, path: String, worktree: String) -> Option<String> {
        let meta = Path::new(&worktree).join(path).metadata().ok().filter(|m| m.is_file());
        Ok(meta.map(|m| crate::viewer::version_of(&m)))
    }

    /// A file for the side panel, read only: a browser's, or the desktop's when the file is on this host. `path` is
    /// taken as an agent wrote it from `cwd`, else from where the terminal it was printed in is, else from the task's
    /// folder; or, with `exact`, as a file's own in that.
    fn view_document(
        host,
        path: String,
        worktree: String,
        cwd: Option<String>,
        task: Option<u64>,
        agent: Option<u32>,
        line: Option<usize>,
        exact: Option<bool>,
    ) -> view::DocumentView {
        let terminal = || {
            let key = AgentKey { task: TaskId(task?), agent: agent? };
            let pid = host.engine().session(key)?.pid()?;
            duolo_engine::terminal_directory(pid)
        };
        let base = match exact {
            Some(true) => None,
            _ => cwd.map(PathBuf::from).or_else(terminal),
        };
        let base = base.unwrap_or_else(|| PathBuf::from(&worktree));
        let file = match path.strip_prefix("~/") {
            Some(rest) if exact != Some(true) => duolo_core::process::home_dir().join(rest),
            _ => base.join(&path),
        };
        crate::viewer::document(&file, Path::new(&worktree), line).map_err(|err| match err.kind() {
            std::io::ErrorKind::PermissionDenied => {
                UserError::ProjectAccessDenied { path: file.display().to_string() }.into()
            }
            _ => UserError::CannotOpenFile { path }.into(),
        })
    }

    /// A file on this host an agent's text names, for the desktop to open its own copy: its name and content.
    /// `path` is taken from `folder` unless it is a whole one.
    fn fetch_document(_host, folder: String, path: String) -> (String, String) {
        use base64::Engine as _;
        let wanted = match path.strip_prefix("~/") {
            Some(rest) => duolo_core::process::home_dir().join(rest),
            None => PathBuf::from(folder).join(&path),
        };
        let cannot = || UserError::CannotOpenFile { path: path.clone() };
        // Where a link leads is what gets opened, by its own name.
        let file = wanted.canonicalize().map_err(|_| cannot())?;
        let meta = file.metadata().map_err(|_| cannot())?;
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !meta.is_file() {
            return Err(cannot().into());
        }
        if meta.len() > PASTE_LIMIT as u64 {
            return Err(UserError::FileTooLarge { file: name, limit: format!("{} MB", PASTE_LIMIT / 1024 / 1024) }.into());
        }
        let data = std::fs::read(&file).map_err(|_| cannot())?;
        Ok((name, base64::engine::general_purpose::STANDARD.encode(data)))
    }

    /// An image going with a message to a task on this host, from the desktop that has it (picked there, or
    /// received from a phone): kept under its id once checked to be the image named.
    fn put_image(host, image: duolo_core::Image, data: String) -> () {
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| UserError::ImageUnavailable)?;
        let paths = host.paths().clone();
        duolo_engine::attachments::keep_image(&paths, &image, &data)
    }

    /// Creates a folder as a project (a new git repository), in `~/DuoloProjects` when `parent` is empty.
    fn create_project_folder(host, name: String, parent: Option<String>) -> String {
        let parent = match parent {
            Some(parent) => PathBuf::from(parent),
            None => {
                let dir = projects_dir();
                duolo_core::storage::make_dir(&dir)?;
                dir
            }
        };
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
        launches(host);
        host.engine().request_automation_run(AutomationId(id))?;
        Ok(automation::run_due(&host.engine).into_iter().map(|t| t.0).collect())
    }

    /// The schedule's next time (Unix seconds), previewed while editing; an error when the schedule is invalid.
    fn preview_schedule(_host, cron: String) -> Option<u64> {
        automation::parse_cron(&cron)?;
        Ok(automation::next_run(&cron, duolo_core::text::now_secs()))
    }

    /// When the command isn't found, reads the PATH again (the login shell's, Windows's registry) and tries once more:
    /// it may not have been read at startup, or the agent was just installed.
    fn start_agent(host, task: u64, agent: u32) -> () {
        // The task on screen starts its agent by itself: one to resume after a restart waits as the others do.
        if ops::is_to_resume(&host.engine, key(task, agent)) {
            host.refresh_packages();
            duolo_core::process::await_shell_env_to_resume();
        } else {
            launches(host);
        }
        let still_read = || {
            duolo_core::process::is_shell_env_being_read() && duolo_core::process::await_shell_env_to_resume()
        };
        start_looking_again(
            || ops::start_agent(&host.engine, key(task, agent)),
            [&still_read, &crate::agent_path::refresh_path],
        )
        // For the log: the window shows it, but it isn't there any more when someone looks into it later.
        .inspect_err(|err| eprintln!("task {task} agent {agent}: cannot start: {err:#}"))
    }

    /// Runs the writing agent another way, `terminal` or `chat`, continuing the same session.
    fn set_surface(host, task: u64, surface: String) -> () {
        launches(host);
        ops::find_writer(&host.engine, TaskId(task));
        let surface = if surface == "chat" { Surface::Chat } else { Surface::Terminal };
        host.engine().set_surface(TaskId(task), surface)
    }

    /// Changes the task's permission (`null` goes back to the setting): right away in chat; a terminal agent gets it
    /// on its next start, or now with `restart`.
    fn set_task_permission(host, task: u64, permission: Option<Permission>, restart: bool) -> () {
        if restart {
            ops::find_writer(&host.engine, TaskId(task));
        }
        host.engine().set_task_permission(TaskId(task), permission, restart)
    }

    /// Updates the model and reasoning effort together, with at most one confirmed restart.
    fn set_task_model(host, task: u64, agent: u32, model: Option<String>, effort: Option<String>, restart: bool) -> () {
        if restart {
            launches(host);
            ops::find_writer(&host.engine, TaskId(task));
        }
        host.engine().set_task_model(key(task, agent), model, effort, restart)
    }

    /// Opens the terminal agent's own menu of models, or of reasoning levels.
    fn open_model_menu(host, task: u64, agent: u32, effort: bool) -> () {
        host.engine().open_model_menu(key(task, agent), effort)
    }

    fn start_reviewer(host, task: u64) -> u32 {
        launches(host);
        Ok(ops::start_reviewer(&host.engine, TaskId(task))?.agent)
    }

    /// Switches the writing agent: the current one stops and `kind` continues in the same worktree, with `request`
    /// after the handoff notes. Returns the agent that took over.
    fn switch_writer(host, task: u64, kind: String, request: Option<String>) -> u32 {
        launches(host);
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
        launches(host);
        Ok(ops::resume_earlier_session(&host.engine, TaskId(task))?.agent)
    }

    /// The task's agent waiting for usage to come back, or that failed to start after switching accounts, goes on
    /// now (docs/design/task-accounts.md).
    fn restart_agent(host, task: u64) -> () {
        launches(host);
        ops::find_writer(&host.engine, TaskId(task));
        host.engine().restart_agent(TaskId(task))
    }

    /// Signs the task's chat-mode writer in with a method it carries out itself (ACP's `authenticate`), then opens its
    /// session again.
    fn chat_sign_in(host, task: u64, method: String) -> () {
        launches(host);
        ops::find_writer(&host.engine, TaskId(task));
        host.engine().chat_sign_in(TaskId(task), &method)
    }

    /// The task's chat-mode writer could not pick its earlier session up: starts a new one, told the task and the
    /// conversation so far.
    fn chat_new_session(host, task: u64) -> () {
        launches(host);
        ops::find_writer(&host.engine, TaskId(task));
        host.engine().chat_new_session(TaskId(task))
    }

    /// The account the task's writer uses (an account's folder; none: the one chosen for the agent), from its next
    /// start, or now when `restart` (docs/design/task-accounts.md).
    fn set_task_account(host, task: u64, account: Option<String>, restart: bool) -> () {
        launches(host);
        if restart {
            ops::find_writer(&host.engine, TaskId(task));
        }
        host.engine().set_task_account(TaskId(task), account.as_deref(), restart)
    }

    /// The task's running writer `agent` goes on with `account`, just chosen for its kind. `drop_draft`: the user knows that what is
    /// typed in its terminal and not sent is lost.
    fn follow_chosen_account(host, task: u64, agent: u32, account: String, drop_draft: bool) -> () {
        launches(host);
        ops::follow_chosen_account(&host.engine, key(task, agent), &account, drop_draft)
    }

    /// The models `agent` offers with `account` (an account's folder; none: the one chosen for the agent). `refresh`:
    /// `never` answers at once from the cache, `stale` lists them again first when the cache may be out of date,
    /// `now` lists them again first (seconds, outside the engine's lock).
    fn agent_models(host, agent: String, account: Option<String>, refresh: String) -> view::ModelsView {
        let refresh = match refresh.as_str() {
            "now" => duolo_engine::models::Refresh::Now,
            "stale" => duolo_engine::models::Refresh::IfStale,
            _ => duolo_engine::models::Refresh::Never,
        };
        let kind = AgentKind(agent);
        let (cache, target) = {
            let engine = host.engine();
            (engine.model_cache().clone(), engine.model_target(&kind, account.as_deref())?)
        };
        if refresh != duolo_engine::models::Refresh::Never {
            launches(host);
        }
        let list = cache.list(&target, refresh);
        let can_list = target.can_list();
        let stale = can_list && list.as_ref().is_none_or(|l| target.stale(l));
        Ok(view::ModelsView {
            account: target.account_id(),
            model_overridden: target.model_overridden,
            effort_overridden: target.effort_overridden,
            terminal: list.as_ref().is_some_and(|l| l.terminal),
            checked_at: list.as_ref().map(|l| l.checked_at),
            models: list.map(|l| l.models).unwrap_or_default(),
            can_list,
            stale,
        })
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
        model: Option<String>,
        dir: Option<String>,
        repos: Option<Vec<String>>,
        bases: Option<std::collections::BTreeMap<String, String>>,
        on_base: Option<bool>,
    ) -> u64 {
        check_project_access(&project_root(host, &project)?)?;
        launches(host);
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
            model,
            dir: dir.map(PathBuf::from),
            repos: repos.unwrap_or_default().into_iter().map(PathBuf::from).collect(),
            bases: bases.unwrap_or_default().into_iter().map(|(repo, base)| (PathBuf::from(repo), base)).collect(),
            on_base: on_base.unwrap_or_default(),
        };
        Ok(ops::create_task(&host.engine, &ProjectId(project), &prompt, &opts)?.0)
    }

    /// Installed agents that can list and resume their sessions: id and name.
    fn history_agents(host) -> Vec<(String, String)> {
        launches(host);
        Ok(ops::history_agents(&host.engine))
    }

    /// Agent `kind`'s sessions to resume: in the project, or in every folder when None; the newest ones unless `all`.
    fn session_history(host, project: Option<String>, kind: String, all: Option<bool>) -> view::SessionHistoryView {
        if let Some(project) = &project {
            check_project_access(&project_root(host, project)?)?;
        }
        launches(host);
        let kind = AgentKind(kind);
        let history = ops::session_history(&host.engine, project.map(ProjectId).as_ref(), &kind, all.unwrap_or(false))?;
        let sessions = history
            .rows
            .into_iter()
            .map(|row| view::SessionView {
                id: row.session.id,
                title: row.session.title,
                updated: row.session.updated,
                created: row.session.created,
                empty: row.session.empty,
                log: row.session.log.map(|log| log.display().to_string()),
                kind: row.kind.0,
                folder: row.folder.display().to_string(),
                project: row.project.map(|p| p.0),
                inside: row.inside.display().to_string(),
                repo: row.repo.map(|repo| repo.display().to_string()),
                task: row.task.map(|task| task.0),
            })
            .collect();
        Ok(view::SessionHistoryView { sessions, more: history.more })
    }

    /// Resumes a session in place in its folder: in `project`, the one the folder is in, or a project added for it.
    fn import_session(host, project: Option<String>, folder: String, kind: String, session: String) -> u64 {
        if let Some(project) = &project {
            check_project_access(&project_root(host, project)?)?;
        }
        check_project_access(Path::new(&folder))?;
        launches(host);
        let task =
            ops::import_session(&host.engine, project.map(ProjectId).as_ref(), Path::new(&folder), &AgentKind(kind), &session)?;
        Ok(task.0)
    }

    /// Whether Orca was used on this host: only then is moving over from it offered.
    fn orca_found(host) -> bool {
        Ok(ops::orca_found(&host.engine))
    }

    /// The projects, conversations and accounts that can be moved over from Orca.
    fn orca_scan(host) -> view::OrcaScanView {
        launches(host);
        let scan = ops::orca_scan(&host.engine)?;
        let session = |s: ops::OrcaScanSession| view::OrcaSessionView {
            id: s.session.id,
            title: s.session.title,
            updated: s.session.updated,
            kind: s.kind.0,
            folder: s.folder.display().to_string(),
            task: s.task.map(|task| task.0),
        };
        let project = |p: ops::OrcaScanProject| view::OrcaProjectView {
            path: p.path.display().to_string(),
            root: p.root.display().to_string(),
            name: p.name,
            project: p.project.map(|id| id.0),
            problem: p.problem.map(Into::into),
            base: p.base,
            setup: p.setup,
            setup_left: p.setup_left,
            sessions: p.sessions.into_iter().map(session).collect(),
        };
        Ok(view::OrcaScanView {
            projects: scan.projects.into_iter().map(project).collect(),
            remote: scan.remote,
            accounts: scan.accounts,
            switches: scan.switches,
            failed: scan.failed,
        })
    }

    /// Moves `projects`, as `orca_scan` showed them, and `sessions` over; what fails is in the answer.
    fn orca_import(host, projects: Vec<view::OrcaProjectArg>, sessions: Vec<view::OrcaPickArg>) -> view::OrcaImportedView {
        launches(host);
        let project = |p: view::OrcaProjectArg| ops::OrcaProjectPick {
            path: PathBuf::from(p.path),
            root: PathBuf::from(p.root),
            setup: p.setup,
        };
        let projects: Vec<ops::OrcaProjectPick> = projects.into_iter().map(project).collect();
        let pick = |s: view::OrcaPickArg| ops::OrcaPick {
            project: PathBuf::from(s.project),
            folder: PathBuf::from(s.folder),
            kind: AgentKind(s.kind),
            session: s.session,
        };
        let sessions: Vec<ops::OrcaPick> = sessions.into_iter().map(pick).collect();
        let done = ops::orca_import(&host.engine, &projects, &sessions)?;
        let failed = done.failed.into_iter().map(|(path, err)| (path.display().to_string(), err.into()));
        Ok(view::OrcaImportedView { projects: done.projects.len(), tasks: done.tasks.len(), failed: failed.collect() })
    }

    /// A session's latest turns, to look at before resuming it.
    fn session_preview(host, folder: String, kind: String, session: String) -> Vec<view::TurnView> {
        check_project_access(Path::new(&folder))?;
        launches(host);
        let turns = ops::session_preview(&host.engine, Path::new(&folder), &AgentKind(kind), &session)?;
        Ok(turns.into_iter().map(|(user, text)| view::TurnView { user, text }).collect())
    }

    /// A terminal agent's latest turns when the task's events don't have them, for a terminal that is still empty.
    fn unrecorded_turns(host, task: u64, agent: u32) -> Option<Vec<view::TurnView>> {
        let turns = ops::unrecorded_turns(&host.engine, key(task, agent))?;
        Ok(turns.map(|turns| turns.into_iter().map(|(user, text)| view::TurnView { user, text }).collect()))
    }

    /// A command line that resumes a session in its folder, to run in a terminal of the user's own.
    fn resume_command(host, folder: String, kind: String, session: String) -> String {
        check_project_access(Path::new(&folder))?;
        launches(host);
        ops::resume_command(&host.engine, Path::new(&folder), &AgentKind(kind), &session)
    }

    fn fork_task(host, task: u64, kind: String, request: String) -> u64 {
        launches(host);
        Ok(ops::fork_task(&host.engine, TaskId(task), AgentKind(kind), &request)?.0)
    }

    /// Opens a terminal in the task (the user's own shell, in the task's folder). Returns its number.
    fn open_shell(host, task: u64) -> u32 {
        launches(host);
        Ok(host.engine().open_shell(TaskId(task))?.agent)
    }

    /// Opens a shell in the task with the agent's start command typed, not run, to see why it quit right away.
    fn open_launch_shell(host, task: u64, agent: u32) -> u32 {
        launches(host);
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
        launches(host);
        ops::review_with(&host.engine, TaskId(task), reviewer, None, None)
    }

    fn start_self_review(host, task: u64, agent: u32) -> () {
        launches(host);
        ops::start_self_review(&host.engine, key(task, agent))
    }

    fn cancel_review(host, task: u64) -> () {
        host.engine().cancel_review(TaskId(task));
        Ok(())
    }

    /// Sends the writer review round `round`'s open findings (or only `items`), worded the same as for phones.
    fn send_findings(host, task: u64, round: u32, items: Option<Vec<u32>>, fixer: Option<String>) -> () {
        launches(host);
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

    fn write(host, task: u64, agent: u32, data: String, scroll: Option<bool>) -> () {
        if scroll.unwrap_or(false) {
            host.engine().write_scroll(key(task, agent), data.as_bytes())
        } else {
            let mut engine = host.engine();
            engine.typed_on_desktop(key(task, agent), data.as_bytes());
            engine.write(key(task, agent), data.as_bytes())
        }
    }

    /// A new line in the agent's input (⇧↵).
    fn newline(host, task: u64, agent: u32) -> () {
        host.engine().newline(key(task, agent))
    }

    /// Releases an input-box hold and delivers queued messages now when the agent can take them.
    fn flush_queued(host, task: u64, agent: u32) -> () {
        host.engine().flush_queued(key(task, agent))
    }

    /// Discards queued messages waiting to be delivered to this agent.
    fn clear_queued(host, task: u64, agent: u32) -> () {
        host.engine().clear_queued(key(task, agent))
    }

    /// Takes a message waiting in the agent's chat back (`AgentView::waiting`); false when the agent had read it.
    fn withdraw_waiting(host, task: u64, agent: u32, message: u64) -> bool {
        Ok(ops::withdraw_message(&host.engine, key(task, agent), message))
    }

    /// Moves a message waiting in the agent's chat before `before`, or behind all; false when it was read meanwhile.
    fn move_waiting(host, task: u64, agent: u32, message: u64, before: Option<u64>) -> bool {
        Ok(host.engine().move_waiting(key(task, agent), message, before))
    }

    /// Whether the agent still downloads what it needs on its first start, for a terminal that stays empty.
    fn first_start_pending(host, task: u64, agent: u32) -> bool {
        ops::first_start_pending(&host.engine, key(task, agent))
    }

    /// The commands and skills the agent takes in chat mode; may wait for it to tell.
    fn chat_commands(host, task: u64, agent: u32) -> Vec<ChatCommandView> {
        let commands = ops::chat_commands(&host.engine, key(task, agent)).into_iter();
        Ok(commands
            .map(|c| ChatCommandView { name: c.name, description: c.description, hint: c.hint })
            .collect())
    }

    /// What a tool call was given and gave back; none when it isn't kept any more.
    fn tool_detail(host, task: u64, agent: u32, call: String) -> Option<duolo_engine::ToolDetail> {
        Ok(ops::tool_detail(&host.engine, key(task, agent), &call))
    }

    /// Stops a subagent or a command the agent runs in the background; false when it had ended.
    fn stop_background(host, task: u64, agent: u32, id: String) -> bool {
        Ok(host.engine().stop_background(key(task, agent), &id))
    }

    /// The messages the chat can go back to before.
    fn rewind_points(host, task: u64, agent: u32) -> Vec<RewindPointView> {
        let points = ops::rewind_points(&host.engine, key(task, agent)).into_iter();
        Ok(points.map(|p| RewindPointView { seq: p.seq, files: p.files }).collect())
    }

    /// Takes the chat back to before the message `seq`, with the task's files when `files`. Says why when the
    /// conversation went back and the files did not.
    fn rewind_chat(host, task: u64, agent: u32, seq: u64, files: bool) -> Option<crate::Error> {
        Ok(ops::rewind_chat(&host.engine, key(task, agent), seq, files)?.err().map(Into::into))
    }

    /// Stops what the agent does so that it reads this waiting message now.
    fn send_waiting_now(host, task: u64, agent: u32, message: u64) -> () {
        host.engine().send_waiting_now(key(task, agent), message)
    }

    fn send_chat_context(host, task:u64, agent:u32, text:String, refs:Vec<serde_json::Value>,images:Vec<duolo_core::Image>) -> () {
        ops::send_chat_context(&host.engine,key(task,agent),&text,refs,&images)
    }

    fn insert_context(host, task: u64, agent: u32, session: u64, refs: Vec<serde_json::Value>) -> () {
        host.engine().insert_context(key(task, agent), session, refs)
    }

    fn send_text(host, task: u64, agent: u32, text: String, submit: bool) -> () {
        let key = key(task, agent);
        if submit {
            ops::submit(&host.engine, key, &text)
        } else {
            host.engine().paste(key, &text, false)
        }
    }

    /// Dictated words sent with ↵ at this computer: typed into the input box and Enter pressed, as if the user typed
    /// them (see `Engine::type_for_user`). False when a dialog is on screen: the words stay unsent in the box.
    fn send_dictated(host, task: u64, agent: u32, text: String) -> bool {
        ops::send_dictated(&host.engine, key(task, agent), &text)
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

    /// Lists files and directories in the task's workspace.
    fn task_files(host, task: u64) -> view::TaskFilesView {
        Ok(ops::task_files(&host.engine, TaskId(task))?.into())
    }

    /// Sends the comments on the diff to the writing agent.
    fn send_comments(host, task: u64, comments: Vec<LineComment>) -> () {
        ops::send_comments(&host.engine, TaskId(task), &comments)
    }

    /// Commits uncommitted changes and merges the task's branch into its base. When it can't fast-forward, creates
    /// a merge commit only with `merge_commit`. `base` is the task's base the user confirmed; `into`, a local branch
    /// they picked to merge into instead, this once. `push` then pushes the task's branch and the merge (an older
    /// window doesn't send it: no push).
    fn merge_task(
        host,
        task: u64,
        message: String,
        merge_commit: bool,
        base: Option<String>,
        into: Option<String>,
        push: Option<bool>,
    ) -> view::MergedView {
        let (base, into, push) = (base.as_deref(), into.as_deref(), push.unwrap_or(false));
        let result = ops::merge_task(&host.engine, TaskId(task), &message, merge_commit, base, into, push)?;
        Ok(view::MergedView {
            base: result.merged.base,
            commit: result.merged.commit,
            fast_forward: result.merged.fast_forward,
            committed: result.committed,
            worktree: result.merged.worktree.map(|p| p.display().to_string()),
            pushed: result.pushed,
        })
    }

    /// Pushes a merge whose push failed: the task's branch, then `into` (the task's base when absent). Returns the
    /// remote.
    fn push_merge(host, task: u64, into: Option<String>) -> String {
        ops::push_merge(&host.engine, TaskId(task), into.as_deref())
    }

    /// What merging the task into its base would do now: anything to merge, and the files that would conflict.
    fn merge_check(host, task: u64) -> view::MergeCheckView {
        let (base, check) = ops::merge_check(&host.engine, TaskId(task))?;
        Ok(view::MergeCheckView {
            base,
            ahead: check.ahead,
            uncommitted: check.uncommitted,
            conflicts: check.conflicts,
            has_remote: check.has_remote,
        })
    }

    /// Each of the task's repositories with its branch's pull request and how its checks went. Called
    /// when the user looks, not polled.
    fn task_pull_requests(host, task: u64) -> Vec<view::RepoPrView> {
        let repos = duolo_engine::changes::task_pull_requests(&host.engine, TaskId(task))?;
        for (repo, pr) in repos.iter().filter_map(|r| Some((r, r.pr.as_ref()?))) {
            if pr.state == duolo_git::ReviewState::Merged {
                let review = duolo_engine::hosted::Target::of(&repo.name, pr);
                duolo_engine::changes::merged(&host.engine, TaskId(task), &review);
            }
        }
        Ok(repos
            .into_iter()
            .map(|r| view::RepoPrView {
                name: r.name,
                branch: r.branch,
                pr: r.pr.map(|p| view::PrStatusView {
                    number: p.number,
                    url: p.url,
                    title: p.title,
                    forge: p.forge,
                    head: p.head,
                    base: p.base,
                    mergeable: p.mergeable.code(),
                    state: p.state.code().into(),
                    draft: p.draft,
                    checks: p.checks.code(),
                }),
                error: r.error,
                unhosted: r.unhosted,
            })
            .collect())
    }

    /// What stands between the task's repositories and their code host (see `duolo_git::diagnose`). Asked for by
    /// the user.
    fn hosting_check(host, task: u64) -> Vec<view::HostingCheckView> {
        Ok(duolo_engine::hosted::diagnose(&host.engine, TaskId(task))?
            .into_iter()
            .map(|(name, diagnosis)| view::HostingCheckView { name, diagnosis })
            .collect())
    }

    fn hosted_review(host, task: u64, target: duolo_engine::hosted::Target, action: duolo_engine::hosted::Action) -> view::HostedResult {
        let outcome = duolo_engine::hosted::run(&host.engine, TaskId(task), &target, action)?;
        if outcome.merged == Some(true) {
            duolo_engine::changes::merged(&host.engine, TaskId(task), &target);
        }
        Ok(view::HostedResult::from(outcome))
    }

    /// Which remote branches a pull request can go to, and the default.
    fn pr_target(host, task: u64) -> view::PrTargetView {
        let target = ops::pr_target(&host.engine, TaskId(task))?;
        Ok(view::PrTargetView {
            remote: target.remote,
            forge: target.forge,
            template: target.template,
            head: target.head,
            branches: target.branches,
            base: target.base,
            pushed_only: target.pushed_only,
        })
    }

    /// Commits uncommitted changes, pushes the task's branch and opens a pull request into the remote's `base`
    /// with `gh`.
    fn create_pr(
        host,
        task: u64,
        message: String,
        title: String,
        body: String,
        base: String,
        draft: Option<bool>,
    ) -> view::PullRequestView {
        let prs =
            ops::pull_request(&host.engine, TaskId(task), &message, &title, &body, Some(&base), draft.unwrap_or(false))?;
        // The main repository's: the others show in the task's pull requests.
        let pr = prs.into_iter().next().ok_or(duolo_core::UserError::TaskNotFound)?;
        Ok(view::PullRequestView { forge: pr.forge, url: pr.url, existed: pr.existed, pushed_only: pr.pushed_only })
    }

    fn lan_status(host) -> crate::lan::LanSnapshotView {
        crate::lan::status(host)
    }

    fn lan_set_enabled(host, enabled: bool) -> crate::lan::LanSnapshotView {
        crate::lan::set_enabled(host, enabled)
    }

    fn lan_update_profile(
        host,
        display_name: String,
        bio: String,
        allowed_projects: Vec<String>,
        #[serde(default)] bots: Option<Vec<crate::lan::LocalBotCard>>,
    ) -> crate::lan::LanSnapshotView {
        crate::lan::update_profile(host, display_name, bio, allowed_projects, bots)
    }

    fn lan_create_invite(host) -> crate::lan::LanSnapshotView {
        crate::lan::create_invite(host)
    }

    fn lan_redeem_invite(host, payload: String, code: Option<String>) -> crate::lan::LanSnapshotView {
        crate::lan::redeem_invite(host, payload, code)
    }

    fn lan_request_pair(host, peer_id: String, addr: String) -> crate::lan::LanPairingChallenge {
        crate::lan::request_pair(host, peer_id, addr)
    }

    fn lan_respond_pair(host, request_id: String, accept: bool) -> crate::lan::LanSnapshotView {
        crate::lan::respond_pair(host, request_id, accept)
    }

    fn lan_update_peer_addr(host, peer_id: String, addr: String) -> crate::lan::LanSnapshotView {
        crate::lan::update_peer_addr(host, peer_id, addr)
    }

    fn lan_unpair(host, peer_id: String) -> crate::lan::LanSnapshotView {
        crate::lan::unpair(host, peer_id)
    }

    fn lan_send_message(
        host,
        peer_id: String,
        kind: String,
        text: String,
        #[serde(default)] project_id: Option<String>,
        #[serde(default)] reply_to_id: Option<String>,
        #[serde(default)] target_bot_id: Option<String>,
        #[serde(default)] target_bot_name: Option<String>,
    ) -> crate::lan::LanMutationReceipt {
        crate::lan::send_message(host, peer_id, kind, text, project_id, reply_to_id, target_bot_id, target_bot_name)
    }

    fn lan_send_file(host, peer_id: String, path: String) -> crate::lan::LanMutationReceipt {
        crate::lan::send_file(host, peer_id, path)
    }

    fn lan_investigate_exchange(host, exchange_id: String) -> crate::lan::LanSnapshotView {
        crate::lan::investigate_exchange(host, exchange_id)
    }

    fn lan_send_draft_reply(
        host,
        exchange_id: String,
        text: String,
        expected_generation: Option<u64>,
    ) -> crate::lan::LanMutationReceipt {
        crate::lan::send_draft_reply(host, exchange_id, text, expected_generation)
    }

    fn lan_dismiss_exchange(
        host,
        exchange_id: String,
        expected_generation: Option<u64>,
    ) -> crate::lan::LanMutationReceipt {
        crate::lan::dismiss_exchange(host, exchange_id, expected_generation)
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

/// What working right on a branch picked for a new task means, see `duolo_git::direct_branch`.
#[derive(Debug, Default, Serialize)]
pub struct DirectBranchView {
    /// The local branch; none when what was picked can't be worked on directly.
    name: Option<String>,
    /// Checked out in the repository's own folder: the task runs there.
    here: bool,
    /// The other folder that has it checked out: a task can't work on it meanwhile.
    folder: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RepoView {
    name: String,
    path: String,
    /// Added to the project from elsewhere (it can be taken off again); otherwise found in the project's folder.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    extra: bool,
    /// The branch new tasks start from in it (project settings); none: the one checked out in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<String>,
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
    let own = projects_dir();
    std::iter::once(own).chain(CODE_DIRS.iter().map(|d| home.join(d))).filter(|d| d.is_dir()).collect()
}

const CODE_DIRS: &[&str] = &[
    // Duolo's own, unless another storage folder was chosen (see duolo_core::process::projects_dir).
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

    /// The read still going is waited for first; another one only when the command isn't found after it either.
    #[test]
    fn a_missing_command_is_looked_for_in_the_read_still_going_first() {
        use std::cell::RefCell;
        let run = |found_after: &str, reading: bool| {
            let log = RefCell::new(vec!["start"]);
            let start = || {
                let looked = *log.borrow().last().unwrap();
                if looked == found_after {
                    return Ok(());
                }
                Err(UserError::CommandNotFound { program: "toy".into() }.into())
            };
            let still_read = || {
                reading && {
                    log.borrow_mut().push("waited");
                    true
                }
            };
            let read_again = || {
                log.borrow_mut().push("read again");
                true
            };
            let started = start_looking_again(start, [&still_read, &read_again]).is_ok();
            (started, log.into_inner())
        };
        assert_eq!(run("start", true), (true, vec!["start"]));
        assert_eq!(run("waited", true), (true, vec!["start", "waited"]));
        assert_eq!(run("read again", true), (true, vec!["start", "waited", "read again"]));
        assert_eq!(run("read again", false), (true, vec!["start", "read again"]));
        assert_eq!(run("never", false), (false, vec!["start", "read again"]));
        // Another failure isn't looked for again.
        let looked = || panic!("looked again");
        assert!(start_looking_again(|| Err(UserError::Quitting.into()), [&looked, &looked]).is_err());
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

    /// Settings → Agents works on a remote host as on this computer: added there, listed with its checks, removed.
    #[test]
    fn agents_are_added_and_removed_on_the_host() {
        let (dir, host) = host();
        let agent =
            json!({ "agent": { "name": "Toy", "command": "toy-agent-not-installed --tui", "prompt": "paste" } });
        let id = dispatch(&host, "add_agent", agent).unwrap().unwrap();
        assert_eq!(id, json!("toy"));
        assert!(dir.path().join(".duolo/agents/toy/agent.toml").is_file());
        let plugins = dispatch(&host, "agent_plugins", json!(null)).unwrap().unwrap();
        let toy = plugins.as_array().unwrap().iter().find(|p| p["id"] == "toy").expect("listed");
        assert_eq!(toy["custom"], json!(true));
        let checks = dispatch(&host, "agent_checks", json!(null)).unwrap().unwrap();
        let checks = checks.as_array().unwrap();
        assert!(checks.iter().all(|c| c["kind"] == "agent"), "only agents: {checks:?}");
        assert!(checks.iter().any(|c| c["agent"] == "toy" && c["ok"] == false));
        dispatch(&host, "remove_agent", json!({ "agent": "toy" })).unwrap().unwrap();
        let plugins = dispatch(&host, "agent_plugins", json!(null)).unwrap().unwrap();
        assert!(!plugins.as_array().unwrap().iter().any(|p| p["id"] == "toy"));
    }

    /// Listing the agents and the phones' overview tell what is installed from what is known already: under the
    /// engine's lock, a look through the PATH for each of them froze the window for 20 seconds.
    #[test]
    fn listing_agents_does_not_look_through_the_path_again() {
        let (_dir, host) = host();
        // As after the first environment check: before it no version is known, and nothing is looked for.
        duolo_core::process::remember("duolo-test-checked", &["--version".into()], "1.0.0");
        let searches = |ask: &dyn Fn()| {
            // Other tests adding places to look in forget what is known: the best of a few tries.
            (0..20)
                .map(|_| {
                    crate::phone::look_up_agents(&host);
                    let before = duolo_core::process::searches();
                    ask();
                    duolo_core::process::searches() - before
                })
                .min()
                .unwrap()
        };
        assert_eq!(searches(&|| drop(dispatch(&host, "agent_plugins", json!(null)).unwrap().unwrap())), 0);
        let overview = || {
            let mut engine = host.engine();
            let snapshot = view::snapshot(&mut engine, false);
            host.phone.overview(&mut engine, &snapshot);
        };
        assert_eq!(searches(&overview), 0);
        // The default writer's package is off: another is chosen among all the installed ones, each time.
        {
            let mut engine = host.engine();
            let writer = engine.config().writer.clone();
            let off = engine.agents().get(&writer).unwrap().package().expect("a built-in agent").to_string();
            engine.set_agent_packages(move |package| package != off);
            assert_ne!(engine.default_writer(), writer, "another agent stands in");
        }
        assert_eq!(searches(&overview), 0);
    }

    /// An agent added with an icon (from the ACP Registry) has it sent to phones: its hash in the overview, the shapes
    /// when asked. A built-in agent's icon is in the phone apps already.
    #[test]
    fn phones_get_the_icon_of_an_agent_added_in_settings() {
        let (_dir, host) = host();
        let svg = r#"<svg viewBox="0 0 16 16"><path d="M0 0h16v16z"/></svg>"#;
        let agent = duolo_engine::NewAgent {
            name: "Toy".into(),
            acp: Some(vec!["toy-acp".into()]),
            icon: Some(svg.into()),
            ..Default::default()
        };
        let kind = host.engine().add_new_agent(&agent, None).unwrap();
        let hash = crate::phone::agent_option(&host.engine(), &kind).icon.expect("a hash");
        let icon = dispatch(&host, "agent_icon", json!({ "kind": kind.0 })).unwrap().unwrap();
        assert_eq!((icon["icon"].as_str(), icon["kind"].as_str()), (Some(hash.as_str()), Some("toy")));
        assert_eq!(icon["paths"], json!([{ "d": "M0 0h16v16z" }]));
        assert_eq!(crate::phone::agent_option(&host.engine(), &AgentKind("claude".into())).icon, None);
        assert_eq!(dispatch(&host, "agent_icon", json!({ "kind": "claude" })).unwrap().unwrap(), json!(null));
    }

    /// A phone's new task in a project of this host (the desktop asks for it): one repository's branches.
    #[test]
    fn a_host_gives_the_branches_of_one_repository_of_its_project() {
        let (dir, host) = host();
        let plain = dir.path().join("shop");
        std::fs::create_dir(&plain).unwrap();
        let project = host.engine().add_project(&plain).unwrap();
        for name in ["api", "web"] {
            duolo_engine::ops::add_repo(&host.engine, &project, Some(name)).unwrap();
        }
        let params = json!({ "project": project.0, "repo": "web" });
        let found = dispatch(&host, "phone_repo_branches", params).unwrap().unwrap();
        let (branch, branches): (String, Vec<String>) = serde_json::from_value(found).unwrap();
        assert!(!branch.is_empty() && branches.contains(&branch), "{branch} {branches:?}");
        let params = json!({ "project": project.0, "repo": "nope" });
        assert_eq!(dispatch(&host, "phone_repo_branches", params).unwrap().unwrap(), json!(null));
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

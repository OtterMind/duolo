//! Resume an existing conversation in its own folder. No checkout, setup shell or new-task prompt hooks.
//!
//! Like Orca's Agent Session History: every agent's sessions in every folder, newest first. One in a project is
//! resumed in place in its folder; one elsewhere adds its folder (its repository) as a project first. A worktree made
//! by another app or by hand belongs to the project of the repository it was made from, wherever it is.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{ensure, Result};
use duolo_agent::{Account, Entry, HistoricalSession, Home, Plugin};
use duolo_core::{
    paths::{is_within, same_folder},
    AgentKey, AgentKind, EventKind, ProjectId, Speaker, State, Surface, Task, TaskId, UserError,
};

use super::belongs::{self, both, check_not_broad, Projects, Walks};
use super::{lock, Engine, TaskOptions};

/// How many of an agent's newest sessions a listing reads unless all are asked for (Orca's default depth).
pub const HISTORY_LIMIT: usize = 1000;

fn folder_tasks<'a>(state: &'a State, folder: &'a Path) -> impl Iterator<Item = &'a Task> {
    state.tasks.iter().filter(move |t| same_folder(t.folder(), folder))
}

pub(super) fn owner(state: &State, folder: &Path, kind: &AgentKind, id: &str) -> Option<TaskId> {
    folder_tasks(state, folder)
        .find(|t| t.agents.iter().chain(&t.retired).any(|a| &a.kind == kind && a.session.as_deref() == Some(id)))
        .map(|t| t.id)
}

/// The account, its history folder and the command that will resume it must all come from the same choice.
pub(super) struct Reader {
    plugin: Plugin,
    account: Account,
    /// The variables the user gave the agent in Settings.
    set: duolo_core::UserEnv,
    home: Home,
    remove: Vec<String>,
}

/// The agent `kind` with each of its accounts that may have conversations the others don't: the one chosen for new
/// tasks first, which stands for all that share theirs, then those that keep them apart ([`Plugin::keeps_apart`]).
/// Never empty.
pub(super) fn readers(engine: &Mutex<Engine>, kind: &AgentKind) -> Result<Vec<Reader>> {
    let (plugin, accounts, chosen, home, remove) = {
        let engine = lock(engine);
        let plugin = engine.available_agent(kind)?;
        ensure!(plugin.supports_history(), UserError::SessionUnavailable);
        (
            plugin.clone(),
            engine.account_reader(kind)?,
            engine.chosen_account_id(kind),
            engine.live.home.clone(),
            engine.agents().env_remove(),
        )
    };
    // Which conversations the account can open depends on its version.
    plugin.probe_account_version();
    let (account, set) = accounts.selected(chosen);
    let shares = |a: &Account| !plugin.keeps_apart(a, &set);
    let (first, mut shared) = (account.id(), shares(&account));
    let others = accounts.folders().into_iter().filter(|a| {
        // Of those that share theirs, one is enough.
        a.id() != first && (!shares(a) || !std::mem::replace(&mut shared, true))
    });
    let all = std::iter::once(account).chain(others);
    let reader = |account: Account| Reader {
        home: plugin.home_for(&home, &account, &set),
        plugin: plugin.clone(),
        account,
        set: set.clone(),
        remove: remove.clone(),
    };
    Ok(all.map(reader).collect())
}

/// [`Plugin::history_everywhere`] over all of `readers`. A session copied from one account to another is there once, as
/// it went on last; [`find_session`] finds the same one. An account besides the first that can't be read is left out.
pub(super) fn everywhere(
    readers: &[Reader],
    folders: &dyn Fn() -> Vec<PathBuf>,
    keep: &dyn Fn(&Path) -> bool,
    limit: usize,
) -> Result<(Vec<(PathBuf, HistoricalSession)>, bool)> {
    let (mut found, mut more) = (Vec::new(), false);
    for (i, reader) in readers.iter().enumerate() {
        match reader.plugin.history_everywhere(folders, keep, limit, &reader.home, reader.remove.clone()) {
            Ok((rows, cut)) => {
                found.extend(rows);
                more |= cut;
            }
            Err(err) if i == 0 => return Err(err),
            Err(err) => {
                eprintln!("cannot read the conversations of an account of {}: {err:#}", reader.plugin.id());
                duolo_core::errors::failed("history.read", &err);
            }
        }
    }
    // Stable: of two that are as new, the first account's.
    found.sort_by_key(|(_, session)| std::cmp::Reverse(session.updated));
    let mut seen = std::collections::HashSet::new();
    found.retain(|(folder, session)| seen.insert((folder.clone(), session.id.clone())));
    more |= found.len() > limit;
    found.truncate(limit);
    Ok((found, more))
}

/// [`readers`] for a session in `folder`: the folder is there and the agent's version can resume sessions. Not under
/// the engine's lock: it may run the agent for its version.
fn usable_readers(engine: &Mutex<Engine>, folder: &Path, kind: &AgentKind) -> Result<Vec<Reader>> {
    let readers = readers(engine, kind)?;
    ensure!(folder.is_dir() && crate::env::agent_usable(&readers[0].plugin), UserError::SessionUnavailable);
    Ok(readers)
}

/// Session `id` in `folder` and which of `readers` has it: the one where it went on last, as in [`everywhere`].
fn find_session(readers: &[Reader], folder: &Path, id: &str) -> Result<(usize, HistoricalSession)> {
    let mut found: Option<(usize, HistoricalSession)> = None;
    let mut failed = None;
    for (i, reader) in readers.iter().enumerate() {
        match reader.plugin.history(folder, &reader.home, reader.remove.clone(), Some(id)) {
            Ok(mut rows) => {
                let row = rows.pop().filter(|row| found.as_ref().is_none_or(|(_, had)| had.updated < row.updated));
                found = row.map(|row| (i, row)).or(found);
            }
            Err(err) => failed = failed.or(Some(err)),
        }
    }
    found.ok_or_else(|| failed.unwrap_or_else(|| UserError::SessionUnavailable.into()))
}

/// Folders Duolo keeps (task worktrees, review copies, the bot's project): what runs there is Duolo's own.
pub(super) fn own_folders(engine: &Engine) -> Vec<PathBuf> {
    let state = engine.state();
    let mut own = vec![engine.paths().worktrees(), engine.paths().reviews()];
    own.extend(engine.paths().moved_worktrees());
    own.extend(state.bot_project.as_ref().and_then(|id| state.project(id)).map(|p| p.root.clone()));
    own
}

/// The user's projects, all but the bot's: each with its folder and the repositories added from elsewhere.
fn grounds(engine: &Mutex<Engine>) -> Vec<(ProjectId, PathBuf, Vec<PathBuf>)> {
    let engine = lock(engine);
    let state = engine.state();
    let user = state.projects.iter().filter(|p| state.bot_project.as_ref() != Some(&p.id));
    user.map(|p| (p.id.clone(), p.root.clone(), p.extra_repos.clone())).collect()
}

pub(super) fn user_projects(engine: &Mutex<Engine>) -> Projects<ProjectId> {
    Projects::new(grounds(engine))
}

/// Installed agents that can list and resume their sessions: id and name.
pub fn history_agents(engine: &Mutex<Engine>) -> Vec<(String, String)> {
    let agents = lock(engine).available_agents();
    let candidates: Vec<_> = agents.iter().filter(|p| p.supports_history() && p.is_installed()).collect();
    std::thread::scope(|scope| {
        let checks: Vec<_> = candidates
            .into_iter()
            .map(|plugin| {
                scope
                    .spawn(move || crate::env::agent_usable(plugin).then(|| (plugin.id().into(), plugin.name().into())))
            })
            .collect();
        checks.into_iter().filter_map(|handle| handle.join().ok().flatten()).collect()
    })
}

/// A session [`session_history`] found.
#[derive(Debug)]
pub struct HistoryRow {
    pub session: HistoricalSession,
    pub kind: AgentKind,
    /// The folder it works in.
    pub folder: PathBuf,
    /// The project that folder is in; None: none is, resuming adds one.
    pub project: Option<ProjectId>,
    /// The folder inside that project's root; empty at the root or in no project. The whole path in a worktree of the
    /// project's repository that is elsewhere.
    pub inside: PathBuf,
    /// The nested repository it works in.
    pub repo: Option<PathBuf>,
    /// The task already resuming it: opening that one is all resuming does.
    pub task: Option<TaskId>,
}

#[derive(Debug, Default)]
pub struct History {
    /// Newest first.
    pub rows: Vec<HistoryRow>,
    /// Only the newest [`HISTORY_LIMIT`] were read: there are more.
    pub more: bool,
}

/// The agent `kind`'s sessions in a project (`Some`, in any folder inside it or in a worktree of its repository), or in
/// every folder (`None`), newest first; the newest [`HISTORY_LIMIT`] unless `all`. Duolo's own folders (task worktrees,
/// review copies, its scratch folders, the bot's project) are left out.
pub fn session_history(
    engine: &Mutex<Engine>,
    project: Option<&ProjectId>,
    kind: &AgentKind,
    all: bool,
) -> Result<History> {
    let readers = readers(engine, kind)?;
    let (own, taken) = {
        let engine = lock(engine);
        let state = engine.state();
        if let Some(id) = project {
            state.project(id).ok_or(UserError::ProjectNotFound)?;
        }
        let own = own_folders(&engine);
        // The sessions tasks already have: id -> the tasks' folders.
        let mut taken: HashMap<String, Vec<(PathBuf, TaskId)>> = HashMap::new();
        for task in &state.tasks {
            for agent in task.agents.iter().chain(&task.retired).filter(|a| &a.kind == kind) {
                if let Some(id) = &agent.session {
                    taken.entry(id.clone()).or_default().push((task.folder().to_path_buf(), task.id));
                }
            }
        }
        (own, taken)
    };
    ensure!(crate::env::agent_usable(&readers[0].plugin), UserError::SessionUnavailable);

    // Folders are told apart by their text, each project folder resolved once (see `both`).
    let all_projects = grounds(engine);
    let projects = Projects::new(all_projects.iter().cloned());
    let own: Vec<PathBuf> = own.iter().flat_map(|dir| both(dir)).collect();
    // The repositories of the project, or of every project, and their worktrees that are elsewhere. The folders are
    // looked through only when that tells something: it can ask for access to protected ones or wait on a network drive.
    let looked: Vec<(PathBuf, Vec<PathBuf>)> = all_projects
        .into_iter()
        .filter(|(id, _, _)| project.is_none_or(|only| only == id))
        .map(|(_, root, extra)| (root, extra))
        .collect();
    let walked = std::cell::LazyCell::new(|| {
        static WALKS: std::sync::LazyLock<Walks<belongs::Walked>> = std::sync::LazyLock::new(Walks::default);
        let mut walked = WALKS.look(&looked);
        for project in &mut walked {
            project.trees.retain(|tree| !own.iter().any(|o| is_within(&tree.path, o)));
        }
        walked
    });
    let trees = || walked.iter().flat_map(|project| &project.trees);
    let scope: Option<Vec<PathBuf>> = project.map(|id| {
        let elsewhere = trees().flat_map(|tree| tree.paths.iter());
        projects.grounds(id).chain(elsewhere).cloned().collect()
    });
    let temp = both(&std::env::temp_dir());
    let keep = |dir: &Path| {
        let duolo_scratch = temp.iter().any(|t| {
            dir.strip_prefix(t)
                .ok()
                .and_then(|rest| rest.components().next())
                .is_some_and(|first| first.as_os_str().to_string_lossy().starts_with("duolo"))
        });
        match &scope {
            Some(scope) => scope.iter().any(|root| is_within(dir, root)),
            None => !duolo_scratch && !own.iter().any(|o| is_within(dir, o)),
        }
    };
    // Where agents that don't record the folder are looked for: the projects, their repositories and the worktrees.
    let folders = || {
        let inside = walked.iter().flat_map(|project| project.folders.iter().cloned());
        let elsewhere = trees().map(|tree| tree.path.clone()).filter(|tree| tree.is_dir());
        let mut folders: Vec<PathBuf> = Vec::new();
        for folder in inside.chain(elsewhere) {
            if !folders.iter().any(|had| same_folder(had, &folder)) {
                folders.push(folder);
            }
        }
        folders
    };
    let limit = if all { usize::MAX } else { HISTORY_LIMIT };
    let (found, more) = everywhere(&readers, &folders, &keep, limit)?;

    let mut repo_of: HashMap<PathBuf, bool> = HashMap::new();
    let rows = found
        .into_iter()
        .map(|(folder, session)| {
            let home_project = projects.holding(std::slice::from_ref(&folder));
            // In no project's folder: in a repository of one from elsewhere, or in a worktree, perhaps.
            let tree_project = || {
                let tree = trees().filter(|tree| tree.paths.iter().any(|p| is_within(&folder, p)));
                projects.of_tree(tree.max_by_key(|tree| tree.path.components().count())?)
            };
            let elsewhere = || projects.containing(std::slice::from_ref(&folder)).or_else(tree_project);
            let project = home_project.map(|(id, _)| id).or_else(elsewhere).cloned();
            // Counted from the path it matched by: the session may name the real one of a linked project folder.
            let inside: PathBuf = match (home_project, &project) {
                (Some((_, matched)), _) => folder.components().skip(matched.components().count()).collect(),
                (None, Some(_)) => folder.clone(),
                (None, None) => PathBuf::new(),
            };
            // Only folders in a project that answered are looked at on disk: they are the user's own and reachable.
            let repo = (!inside.as_os_str().is_empty()
                && project.as_ref().is_some_and(|id| projects.reached(id))
                && *repo_of.entry(folder.clone()).or_insert_with(|| duolo_git::is_repo_root(&folder)))
            .then(|| folder.clone());
            let tasks = taken.get(&session.id).into_iter().flatten();
            let task = tasks.into_iter().find(|(dir, _)| same_folder(dir, &folder)).map(|(_, task)| *task);
            HistoryRow { session, kind: kind.clone(), folder, project, inside, repo, task }
        })
        .collect();
    Ok(History { rows, more })
}

/// Resumes session `id` of agent `kind` in place in `folder`, in a new task of its project (`project`, or the one
/// the folder is in, or the one with the repository it is a worktree of). A folder in no project adds its repository
/// (or the folder) as one first, unless that is the home folder or a drive's top. A session a task already resumes
/// returns that task.
pub fn import_session(
    engine: &Mutex<Engine>,
    project: Option<&ProjectId>,
    folder: &Path,
    kind: &AgentKind,
    id: &str,
) -> Result<TaskId> {
    let mut readers = usable_readers(engine, folder, kind)?;
    let (at, row) = find_session(&readers, folder, id)?;
    let Reader { plugin, account, set, .. } = readers.swap_remove(at);
    // Also of the default one where others may not share with it: noted, it is left when switching to one of those.
    let apart = plugin.sessions_apart() || plugin.keeps_apart(&account, &set);
    // Folders are resolved and git asked before taking the engine: either can take a while.
    let projects = user_projects(engine);
    let chosen = match project {
        Some(id) => {
            ensure!(lock(engine).state().project(id).is_some(), UserError::ProjectNotFound);
            ensure!(projects.holds(id, folder), UserError::SessionUnavailable);
            Some(id.clone())
        }
        None => projects.of(folder).cloned(),
    };
    let new_root = belongs::project_root(folder);
    let addable = check_not_broad(&new_root);
    // The repository it changes, for the task to name when that isn't the project itself.
    let own = |repo: &PathBuf| match &chosen {
        Some(id) => projects.is_root(id, repo),
        None => same_folder(repo, &new_root),
    };
    let repo = belongs::repo_changed(folder).filter(|repo| !own(repo));

    let mut engine = lock(engine);
    if let Some(task) = owner(engine.state(), folder, kind, id) {
        return Ok(task);
    }
    let project = match chosen {
        Some(project) => project,
        None => {
            addable?;
            engine.add_project_as(&new_root, false)?.0
        }
    };
    let project = engine.state().project(&project).ok_or(UserError::ProjectNotFound)?.clone();
    let opts = TaskOptions { title: Some(duolo_core::text::derive_title(&row.title)), ..Default::default() };
    let mut task = engine.prepare_in_place(folder.to_path_buf(), &project, "", kind.clone(), None, &opts)?.task;
    task.repo = repo;
    // Kept with an account new tasks don't use, which couldn't open it: the task goes on with that one.
    task.account = (at > 0).then(|| duolo_core::TaskAccount { agent: kind.clone(), id: account.id() });
    let writer = &mut task.agents[0];
    writer.launched = true;
    writer.imported = true;
    writer.session = Some(row.id);
    writer.session_account = apart.then(|| account.id());
    writer.surface = Surface::Terminal;
    let task_id = task.id;
    let added = engine.update(|state| {
        ensure!(state.project(&project.id).is_some_and(|p| p.root == project.root), UserError::ProjectNotFound);
        if let Some(existing) = owner(state, folder, kind, id) {
            return Ok(existing);
        }
        state.tasks.push(task);
        Ok(task_id)
    })?;
    if added == task_id {
        engine.share_sessions(task_id);
        engine.record_renamed(task_id, true);
        for entry in row.messages {
            let (speaker, text) = match entry {
                Entry::User(text) => (Speaker::User, text),
                Entry::Agent(text) => (Speaker::Agent, text),
                Entry::Tool { .. } => continue,
            };
            engine.record(task_id, EventKind::Message { agent: 0, speaker, text, transform: None, images: Vec::new() });
        }
    }
    Ok(added)
}

/// The latest turns of session `id` (at most 20) as (said by the user, text), for a look before resuming it. Empty
/// when the agent's records can't be read.
pub fn session_preview(
    engine: &Mutex<Engine>,
    folder: &Path,
    kind: &AgentKind,
    id: &str,
) -> Result<Vec<(bool, String)>> {
    Ok(said(find_session(&usable_readers(engine, folder, kind)?, folder, id)?.1))
}

/// What `row` has of the conversation, as (said by the user, text).
fn said(row: HistoricalSession) -> Vec<(bool, String)> {
    let messages = row.messages.into_iter().filter_map(|entry| match entry {
        Entry::User(text) => Some((true, text)),
        Entry::Agent(text) => Some((false, text)),
        Entry::Tool { .. } => None,
    });
    messages.collect()
}

/// The latest turns of an agent's current session, as [`session_preview`], when the task's own record lacks what was
/// said in its terminal ([`Plugin::keeps_conversation`]). None when the record has it, or no session is known yet.
pub fn unrecorded_turns(engine: &Mutex<Engine>, key: AgentKey) -> Result<Option<Vec<(bool, String)>>> {
    let (plugin, home, remove, folder, session) = {
        let engine = lock(engine);
        let plugin = engine.plugin_of(key)?.clone();
        let task = engine.state().task(key.task).ok_or(UserError::TaskNotFound)?;
        let session = task.agent(key.agent).and_then(|a| a.session.clone());
        let Some(session) = session.filter(|_| plugin.keeps_conversation()) else { return Ok(None) };
        (plugin, engine.home_of(key), engine.agents().env_remove(), task.folder().to_path_buf(), session)
    };
    let row = plugin.history(&folder, &home, remove, Some(&session))?.pop().ok_or(UserError::SessionUnavailable)?;
    Ok(Some(said(row)))
}

/// Whether the agent still has to download what it needs on its first start (`[first_start]`): why its terminal may
/// stay empty for minutes. The disk is looked at without the lock.
pub fn first_start_pending(engine: &Mutex<Engine>, key: AgentKey) -> Result<bool> {
    let (plugin, home, folder) = {
        let engine = lock(engine);
        let folder = engine.state().task(key.task).ok_or(UserError::TaskNotFound)?.folder().to_path_buf();
        (engine.plugin_of(key)?.clone(), engine.home_of(key), folder)
    };
    Ok(plugin.first_start_pending(plugin.version().as_deref(), &home, &folder))
}

/// A command line that resumes session `id` in `folder`, for the user's own terminal.
pub fn resume_command(engine: &Mutex<Engine>, folder: &Path, kind: &AgentKind, id: &str) -> Result<String> {
    let mut readers = usable_readers(engine, folder, kind)?;
    // Not found, the agent says so itself.
    let at = if readers.len() > 1 { find_session(&readers, folder, id).map_or(0, |(at, _)| at) } else { 0 };
    let Reader { plugin, account, set, .. } = readers.swap_remove(at);
    let mut argv = plugin.resume_command(id).ok_or(UserError::SessionUnavailable)?;
    if let Some(program) = argv.first_mut() {
        duolo_core::process::resolve(&*program);
        *program = duolo_core::process::name_in_shell(program);
    }
    // The account and the place it was found in: another may not have it.
    let command = plugin.run_as(&account, &plugin.data_vars(&set)).command(argv.into());
    Ok(command_line(&folder.display().to_string(), &command.env, &command.argv, cfg!(windows)))
}

/// `argv` run in `folder` with the variables `env`, as a line to paste into a terminal: PowerShell's on Windows (the
/// shell its terminals open by default; Windows PowerShell 5.1 has no `&&`), a POSIX shell's elsewhere. The agent is not
/// started when the folder can't be entered.
fn command_line(folder: &str, env: &[(String, String)], argv: &[String], powershell: bool) -> String {
    let quote = |arg: &str| {
        let plain = if powershell { "-_./=:\\" } else { "-_./=:@%+," };
        if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || plain.contains(c)) {
            arg.to_string()
        } else if powershell {
            format!("'{}'", arg.replace('\'', "''"))
        } else {
            format!("'{}'", arg.replace('\'', r"'\''"))
        }
    };
    let command: Vec<String> = argv.iter().map(|a| quote(a)).collect();
    if powershell {
        // A failing `cd` with `Stop` ends the whole pasted line; `&` runs a command whose name may be quoted.
        let cd = format!("cd -LiteralPath {} -ErrorAction Stop", quote(folder));
        let run = format!("& {}", command.join(" "));
        if env.is_empty() {
            return format!("{cd}; {run}");
        }
        // A script block scopes the saved values, but environment variables are process-wide. Restore absent
        // variables as well, including after a failing command or Ctrl+C.
        let mut save = String::new();
        let mut set = String::new();
        let mut restore = String::new();
        for (i, (k, v)) in env.iter().enumerate() {
            save.push_str(&format!("$old{i}=$env:{k}; "));
            set.push_str(&format!("$env:{k}='{}'; ", v.replace('\'', "''")));
            restore.push_str(&format!("$env:{k}=$old{i}; "));
        }
        format!("{cd}; & {{ {save}try {{ {set}{run} }} finally {{ {restore}}} }}")
    } else {
        // `env` works the same in bash, zsh and fish.
        let sets: String = env.iter().map(|(k, v)| format!("{k}={} ", quote(v))).collect();
        let sets = if env.is_empty() { sets } else { format!("env {sets}") };
        format!("cd {} && {sets}{}", quote(folder), command.join(" "))
    }
}

#[cfg(test)]
mod command_line_tests {
    use super::command_line;

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn a_posix_shell_line_enters_the_folder_first() {
        let line = command_line("/work/it's here", &[], &argv(&["claude", "--resume", "s-1"]), false);
        assert_eq!(line, r"cd '/work/it'\''s here' && claude --resume s-1");
    }

    #[test]
    fn the_account_a_session_is_in_goes_with_the_line() {
        let env = [("X_HOME".to_string(), "/my accounts/2".to_string())];
        let args = argv(&["x", "--resume", "s-1"]);
        assert_eq!(command_line("/w", &env, &args, false), "cd /w && env X_HOME='/my accounts/2' x --resume s-1");
        assert_eq!(
            command_line("/w", &env, &args, true),
            "cd -LiteralPath /w -ErrorAction Stop; & { $old0=$env:X_HOME; try { $env:X_HOME='/my accounts/2'; & x --resume s-1 } finally { $env:X_HOME=$old0; } }"
        );
    }

    #[cfg(windows)]
    #[test]
    fn powershell_restores_both_set_and_unset_variables_after_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let env = [("XDG_DATA_HOME".into(), "other's data".into()), ("OPENCODE_DB".into(), "other.db".into())];
        let line = command_line(&dir.path().display().to_string(), &env, &argv(&["Test-Account"]), true);
        let script = format!(
            r#"
            function Test-Account {{
                if ($env:XDG_DATA_HOME -ne "other's data" -or $env:OPENCODE_DB -ne 'other.db') {{ exit 1 }}
                throw 'interrupted'
            }}
            try {{ {line} }} catch {{ if ($_.Exception.Message -ne 'interrupted') {{ exit 2 }} }}
            if ($env:XDG_DATA_HOME -ne 'original' -or (Test-Path Env:OPENCODE_DB)) {{ exit 3 }}
            exit 0
        "#
        );
        let status = duolo_core::process::command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env("XDG_DATA_HOME", "original")
            .env_remove("OPENCODE_DB")
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn a_powershell_line_works_without_and_and() {
        let line =
            command_line(r"C:\Users\o'neil\shop", &[], &argv(&[r"C:\bin\goose.exe", "session", "--resume"]), true);
        assert_eq!(
            line,
            r"cd -LiteralPath 'C:\Users\o''neil\shop' -ErrorAction Stop; & C:\bin\goose.exe session --resume"
        );
        let spaced = command_line(r"D:\my work", &[], &argv(&["codex", "-c", "a b"]), true);
        assert_eq!(spaced, r"cd -LiteralPath 'D:\my work' -ErrorAction Stop; & codex -c 'a b'");
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::{
        fs,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::engine::tests::engine_with_repo;

    /// The `kind` sessions listed for `project` (all projects when None): id and the task resuming it.
    fn listed(engine: &Mutex<Engine>, project: Option<&ProjectId>, kind: &str) -> Vec<(String, Option<TaskId>)> {
        let history = session_history(engine, project, &AgentKind(kind.into()), false).unwrap();
        history.rows.into_iter().map(|row| (row.session.id, row.task)).collect()
    }

    #[test]
    fn an_empty_terminal_is_explained_and_has_the_conversation_to_read() {
        let (dir, mut engine, project) = engine_with_repo();
        engine.set_agent_home(dir.path().to_owned());
        let root = engine.state().project(&project).unwrap().root.clone();
        let project = engine.state().project(&project).unwrap().clone();
        let mut made = |kind: &str| {
            let opts = TaskOptions::default();
            let kind = AgentKind(kind.into());
            let mut task = engine.prepare_in_place(root.clone(), &project, "", kind, None, &opts).unwrap().task;
            task.agents[0].session = Some("ses_1".into());
            let key = AgentKey { task: task.id, agent: 0 };
            engine
                .update(|state| {
                    state.tasks.push(task);
                    Ok(())
                })
                .unwrap();
            key
        };
        let (opencode, codex) = (made("opencode"), made("codex"));
        let data = dir.path().join(".local/share/opencode");
        fs::create_dir_all(&data).unwrap();
        let db = rusqlite::Connection::open(data.join("opencode.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE session(id, parent_id, directory, title, time_created INTEGER, time_updated INTEGER);
             CREATE TABLE message(id, session_id, time_created INTEGER, data);
             CREATE TABLE part(id, message_id, data);
             INSERT INTO message VALUES('m1','ses_1',1,'{\"role\":\"user\"}'),('m2','ses_1',2,'{\"role\":\"assistant\"}');
             INSERT INTO part VALUES('p1','m1','{\"type\":\"text\",\"text\":\"Fix tax\"}'),
               ('p2','m2','{\"type\":\"text\",\"text\":\"Fixed\"}');",
        )
        .unwrap();
        let folder = root.to_str().unwrap();
        db.execute("INSERT INTO session VALUES('ses_1', NULL, ?1, 'Tax', 1000, 2000)", [folder]).unwrap();

        let engine = Mutex::new(engine);
        let before = crate::held::slow_calls();
        let turns = unrecorded_turns(&engine, opencode).unwrap().unwrap();
        assert_eq!(turns, [(true, "Fix tax".to_string()), (false, "Fixed".to_string())]);
        assert_eq!(unrecorded_turns(&engine, codex).unwrap(), None, "the task's own events have it");
        assert!(first_start_pending(&engine, opencode).unwrap());
        assert!(!first_start_pending(&engine, codex).unwrap(), "downloads nothing");
        assert_eq!(crate::held::slow_calls(), before);
        let config = dir.path().join(".config/opencode");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("package-lock.json"), r#"{"packages":{"node_modules/@opencode-ai/plugin":{}}}"#).unwrap();
        assert!(!first_start_pending(&engine, opencode).unwrap());
    }

    #[test]
    fn review_imported_pi() {
        let (dir, engine, project) = engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let paths = engine.paths().clone();
        drop(engine);
        fs::write(
            paths.root().join("config.toml"),
            "[agents.pi]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n",
        )
        .unwrap();
        let other = paths.root().join("accounts/pi/2");
        let folder = root.display().to_string();
        let name = format!("--{}--", folder.trim_start_matches(['/', '\\']).replace(['/', '\\', ':'], "-"));
        let records = other.join("sessions").join(name);
        fs::create_dir_all(&records).unwrap();
        let head = serde_json::json!({"type":"session","id":"billing","cwd":root});
        let msg = serde_json::json!({"type":"message","message":{"role":"user","content":"Billing"}});
        fs::write(records.join("1700_billing.jsonl"), format!("{head}\n{msg}\n")).unwrap();
        let open = || {
            let mut engine = Engine::open(paths.clone()).unwrap();
            engine.live.home = Home::With(vec![("PI_CODING_AGENT_DIR".into(), dir.path().join("empty").into())]);
            engine
        };
        let pi = AgentKind("pi".into());
        let mut engine = open();
        engine.choose_account(&pi, &other.display().to_string()).unwrap();
        let id = import_session(&Mutex::new(engine), Some(&project), &root, &pi, "billing").unwrap();
        let mut engine = open();
        let key = engine.writer_key(id).unwrap();
        engine.start_agent(key).unwrap();
        assert_eq!(engine.started_account(key), Some(other.display().to_string()));
        engine.stop_agent(key);
    }

    #[test]
    fn upgrade_v1_v2() {
        // Every way of starting the agent, the command line's too, which has the engine to itself.
        for shared_engine in [true, false] {
            upgrade_with_legacy_session(false, shared_engine);
            upgrade_with_legacy_session(true, shared_engine);
        }
    }

    /// A session from before accounts were noted is in the default one: resumed there, left behind in another.
    fn upgrade_with_legacy_session(another_account: bool, shared_engine: bool) {
        let (dir, engine, project) = engine_with_repo();
        let paths = engine.paths().clone();
        drop(engine);
        let program = dir.path().join("opencode");
        crate::engine::tests::write_script(&program, "#!/bin/sh\necho \"$*\" > args; cat\n");
        let command = program.display().to_string();
        fs::write(paths.root().join("config.toml"), format!("[agents.opencode]\ncommand = {command:?}\n")).unwrap();
        let kind = AgentKind("opencode".into());
        let other = paths.root().join("accounts/opencode/2");
        fs::create_dir_all(&other).unwrap();
        let open = |version: &str| {
            duolo_core::process::remember(&command, &["--version".into()], version);
            let mut engine = Engine::open(paths.clone()).unwrap();
            engine.live.home = Home::With(vec![("HOME".into(), dir.path().join("user-home").into())]);
            engine
        };
        let mut engine = open("1.19.6");
        let opts = TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        engine.set_session(key, "ses_old".into());
        engine.stop_agent(key);
        assert!(engine.state().task(task).unwrap().agents[0].session_account.is_none());
        drop(engine);
        let mut engine = open("2.0.0");
        if another_account {
            engine.choose_account(&kind, &other.display().to_string()).unwrap();
        }
        if shared_engine {
            let shared = Mutex::new(engine);
            let before = crate::held::slow_calls();
            super::super::start_agent(&shared, key).unwrap();
            assert_eq!(crate::held::slow_calls(), before);
            engine = shared.into_inner().unwrap();
        } else {
            engine.start_agent(key).unwrap();
        }
        let agent = &engine.state().task(task).unwrap().agents[0];
        if another_account {
            assert_ne!(agent.session.as_deref(), Some("ses_old"));
            assert!(agent.prompt.as_deref().unwrap().contains("new session"));
        } else {
            assert_eq!(agent.session.as_deref(), Some("ses_old"));
            assert_eq!(agent.session_account.as_deref(), Some(""));
        }
        engine.stop_agent(key);
    }

    /// Found where the user's own variable says, so resumed there too; their key is not in the line.
    #[test]
    fn a_copied_command_line_resumes_where_the_user_keeps_the_sessions() {
        let (dir, engine, _) = engine_with_repo();
        let paths = engine.paths().clone();
        drop(engine);
        let program = dir.path().join("opencode");
        std::os::unix::fs::symlink("/bin/cat", &program).unwrap();
        let command = program.display().to_string();
        fs::write(paths.root().join("config.toml"), format!("[agents.opencode]\ncommand = {command:?}\n")).unwrap();
        duolo_core::process::remember(&command, &["--version".into()], "1.19.6");
        let kind = AgentKind("opencode".into());
        let other = paths.root().join("accounts/opencode/2");
        fs::create_dir_all(&other).unwrap();
        duolo_core::Settings::update(&paths.settings_file(), |settings| {
            let set = [("OPENCODE_DB", "/data/oc.db"), ("OPENAI_API_KEY", "sk-secret")];
            settings.agent_env.insert(kind.0.clone(), set.map(|(k, v)| (k.into(), v.into())).into());
        })
        .unwrap();
        let mut engine = Engine::open(paths).unwrap();
        engine.live.home = Home::With(vec![("HOME".into(), dir.path().join("user-home").into())]);
        engine.choose_account(&kind, &other.display().to_string()).unwrap();
        let line = resume_command(&Mutex::new(engine), dir.path(), &kind, "ses_1").unwrap();
        assert!(line.contains("OPENCODE_DB=/data/oc.db") && line.matches("OPENCODE_DB").count() == 1, "{line}");
        assert!(line.contains(&other.display().to_string()) && !line.contains("sk-secret"), "{line}");
    }

    /// Updated while Duolo runs: the account the agent last ran as had its conversations with the default one's.
    #[test]
    fn an_update_under_a_running_duolo_leaves_the_shared_session_behind() {
        let (dir, engine, project) = engine_with_repo();
        let paths = engine.paths().clone();
        drop(engine);
        let command = "cat".to_string();
        fs::write(paths.root().join("config.toml"), format!("[agents.opencode]\ncommand = {command:?}\n")).unwrap();
        let kind = AgentKind("opencode".into());
        let other = paths.root().join("accounts/opencode/2");
        fs::create_dir_all(&other).unwrap();
        let version = |version: &str| duolo_core::process::remember(&command, &["--version".into()], version);
        version("1.19.6");
        let mut engine = Engine::open(paths).unwrap();
        engine.live.home = Home::With(vec![("HOME".into(), dir.path().join("user-home").into())]);
        engine.choose_account(&kind, &other.display().to_string()).unwrap();
        let opts = TaskOptions { writer: Some(kind), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        engine.set_session(key, "ses_old".into());
        engine.stop_agent(key);
        assert!(!engine.leaves_session(key), "1.x: the same database");
        version("2.0.0");
        assert!(engine.leaves_session(key), "in a database of its own now");
    }

    /// A task from before Duolo noted the account of a session: the record says which one it is in, whichever is chosen
    /// by now. Looked for without the engine's lock.
    #[test]
    fn a_session_of_an_account_not_noted_is_found_by_its_record() {
        let (dir, engine, project) = engine_with_repo();
        let paths = engine.paths().clone();
        drop(engine);
        let plugin = paths.agents().join("toy");
        fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = 'toy'\nname = 'Toy'\ncommand = 'cat'\n[account]\nhome_env = 'TOY_HOME'\n\
                        home = '~/.toy'\nown_sessions_since = '0.0.0'\n[transcript]\nformat = 'codex'\nhome = '.toy'\n\
                        home_env = 'TOY_HOME'\n";
        fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let kind = AgentKind("toy".into());
        let mut engine = Engine::open(paths).unwrap();
        engine.live.home = Home::With(vec![("HOME".into(), dir.path().join("user-home").into())]);
        let other = engine.new_account_dir(&kind).unwrap();
        let opts = TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine
            .update(|state| {
                let agent = state.task_mut(task).and_then(|t| t.agent_mut(key.agent)).unwrap();
                (agent.launched, agent.session) = (true, Some("ses-old".into()));
                Ok(())
            })
            .unwrap();
        let cwd = engine.state().task(task).unwrap().folder().to_path_buf();
        let engine = Mutex::new(engine);
        let noted = || lock(&engine).state().task(task).unwrap().agents[0].session_account.clone();
        let look = || {
            let before = crate::held::slow_calls();
            crate::ops::find_to_restart(&engine, key);
            assert_eq!(crate::held::slow_calls(), before, "looked for under the engine's lock");
        };
        look();
        assert_eq!(noted(), None, "no record anywhere: nothing is made up");

        let day = other.join("sessions/2020/01/01");
        fs::create_dir_all(&day).unwrap();
        let meta =
            serde_json::json!({"type": "session_meta", "payload": {"id": "ses-old", "cwd": cwd, "source": "cli"}});
        fs::write(day.join("rollout-2020-ses-old.jsonl"), format!("{meta}\n")).unwrap();
        look();
        assert_eq!(noted(), Some(other.display().to_string()));
        assert!(lock(&engine).leaves_session(key), "the default account can't open it");
        lock(&engine).choose_account(&kind, &other.display().to_string()).unwrap();
        assert!(!lock(&engine).leaves_session(key));
        // One it went on in since is not touched.
        lock(&engine).place_session(key, "ses-old", "").unwrap();
        assert_eq!(noted(), Some(other.display().to_string()));
    }

    /// The session is in the account it was read as: with another chosen since, it isn't resumed there.
    #[test]
    fn an_imported_session_belongs_to_the_account_it_was_read_as_even_after_a_start_failure() {
        let (dir, engine, project) = engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let paths = engine.paths().clone();
        drop(engine);
        let opencode = dir.path().join("opencode");
        let list = serde_json::json!([{"id": "ses_old", "directory": root, "title": "Fix tax", "created": 1000}]);
        let script = format!("#!/bin/sh\ncase \"$*\" in *list*) echo '{list}';; *) echo \"args:$*\"; cat;; esac\n");
        crate::engine::tests::write_script(&opencode, script);
        let command = opencode.display().to_string();
        fs::write(dir.path().join("home/config.toml"), format!("[agents.opencode]\ncommand = {command:?}\n")).unwrap();
        duolo_core::process::remember(&command, &["--version".to_string()], "2.0.0");
        let mut engine = Engine::open(paths).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let kind = AgentKind("opencode".into());
        let second = dir.path().join("home/accounts/opencode/1");
        fs::create_dir_all(&second).unwrap();
        engine.choose_account(&kind, &second.display().to_string()).unwrap();
        let engine = Mutex::new(engine);
        let id = import_session(&engine, Some(&project), &root, &kind, "ses_old").unwrap();
        let mut engine = lock(&engine);
        let agent = |engine: &Engine| engine.state().task(id).unwrap().agents[0].clone();
        assert_eq!(agent(&engine).session_account, Some(second.display().to_string()));
        let key = engine.writer_key(id).unwrap();
        assert!(!engine.leaves_session(key));
        engine.choose_account(&kind, "").unwrap();
        assert!(engine.leaves_session(key));
        // A failed start in the new account must leave the imported session intact, including after reopening.
        fs::rename(&opencode, dir.path().join("offline")).unwrap();
        assert!(engine.start_agent(key).is_err());
        let old = agent(&engine);
        assert_eq!((old.session.as_deref(), old.imported, old.launched), (Some("ses_old"), true, true));
        assert_eq!(old.session_account, Some(second.display().to_string()));
        fs::rename(dir.path().join("offline"), &opencode).unwrap();
        engine.start_agent(key).unwrap();
        let now = agent(&engine);
        assert!(!now.imported && now.session.as_deref() != Some("ses_old"), "a new session: {now:?}");
        assert_eq!(now.session_account.as_deref(), Some(""));
        engine.stop_agent(key);
    }

    #[test]
    fn import_resumes_exactly_once_in_place_and_keeps_the_original_files() {
        let (dir, engine, project) = engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let paths = engine.paths().clone();
        drop(engine);
        fs::write(
            dir.path().join("home/config.toml"),
            r#"
[agents.codex]
command = "sh"
args = ["-c", "echo \"$@\" >> started; exit 2", "agent"]
"#,
        )
        .unwrap();
        let mut engine = Engine::open(paths).unwrap();
        engine.set_project_setup(&project, Some("echo unwanted")).unwrap();
        engine.set_agent_home(dir.path().to_owned());
        let day = dir.path().join(".codex/sessions/2020/01/01");
        fs::create_dir_all(&day).unwrap();
        let file = day.join("rollout-2020-original.jsonl");
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"original","cwd":root,"source":"cli"}});
        let log = format!("{meta}\n")
            + r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"Fix invoices"}]}}
{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"text":"Added tests"}]}}
"#;
        fs::write(&file, &log).unwrap();
        let kind = AgentKind("codex".into());
        let engine = Mutex::new(engine);
        let import = |id| import_session(&engine, Some(&project), &root, &kind, id);
        assert!(import("--last").is_err());
        assert!(import("not-found").is_err());
        assert!(import_session(&engine, Some(&project), dir.path(), &kind, "original").is_err());
        assert_eq!(listed(&engine, Some(&project), "codex"), [("original".to_string(), None)]);
        let id = import("original").unwrap();
        assert_eq!(import("original").unwrap(), id);
        // Still listed, with the task that resumes it: picking it opens that task.
        assert_eq!(listed(&engine, Some(&project), "codex"), [("original".to_string(), Some(id))]);
        let mut engine = lock(&engine);
        let t = engine.state().task(id).unwrap();
        assert!(t.in_place && t.branch.is_empty() && t.prompt.is_empty());
        assert_eq!(t.worktree, root);
        assert_eq!(t.title, "Fix invoices");
        assert_eq!(t.agents.len(), 1);
        assert!(engine.handoff_text(t, "Transfer").unwrap().contains("Added tests"));
        let key = engine.writer_key(id).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session_mut(key).unwrap().poll_exit().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(engine.retry_failed_resumes().is_empty());
        let args = fs::read_to_string(root.join("started")).unwrap();
        assert!(args.contains("resume original") && !args.contains("Fix invoices"), "{args}");
        assert_eq!(engine.state().task(id).unwrap().agents[0].session.as_deref(), Some("original"));
        engine.close_task(id).unwrap();
        assert_eq!(fs::read_to_string(file).unwrap(), log);
        assert!(root.join("started").exists());
    }

    #[test]
    fn imported_task_queues_first_message_after_cli_handoff() {
        let (dir, engine, project) = engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let paths = engine.paths().clone();
        drop(engine);
        fs::write(
            dir.path().join("home/config.toml"),
            r#"
[agents.codex]
command = "sh"
args = ["-c", "cat", "agent"]

[agents.claude]
command = "sh"
args = ["-c", "printf '\\033[?2004h> \\033]7501;state=idle\\033\\\\'; while IFS= read -r line; do printf '%s\\n' \"$line\" >> received; done", "agent"]
session_id_args = []
"#,
        )
        .unwrap();
        let mut engine = Engine::open(paths).unwrap();
        engine.set_agent_home(dir.path().to_owned());
        let day = dir.path().join(".codex/sessions/2020/01/01");
        fs::create_dir_all(&day).unwrap();
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"imp1","cwd":root,"source":"cli"}});
        let log = format!(
            "{meta}\n{{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"text\":\"Fix tax\"}}]}}}}\n"
        );
        fs::write(day.join("rollout-2020-imp1.jsonl"), log).unwrap();

        let engine = Mutex::new(engine);
        let id = import_session(&engine, Some(&project), &root, &AgentKind("codex".into()), "imp1").unwrap();
        let mut engine = lock(&engine);
        // Switching while the imported agent is not running leaves the new writer unlaunched (CLI handoff).
        let next = engine.switch_writer(id, AgentKind("claude".into())).unwrap();
        assert!(!engine.state().task(id).unwrap().agent(next.agent).unwrap().launched);
        engine.send_message(id, "Check edge case").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            engine.poll_events();
            if fs::read_to_string(root.join("received")).is_ok_and(|s| s.contains("Check edge case")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let received = fs::read_to_string(root.join("received")).unwrap_or_default();
        assert!(received.contains("Check edge case"), "queued message was lost: {received:?}");
        assert!(engine.state().task(id).unwrap().prompt.is_empty());
        engine.close_task(id).unwrap();
    }

    #[test]
    fn pinned_watcher_rebinds_after_session_start_clear_hook() {
        let (dir, engine, project) = engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let paths = engine.paths().clone();
        drop(engine);

        let hook = dir.path().join("hook.sh");
        fs::write(&hook, "f=\"$DUOLO_HOOK_DIR/$(date +%s)$$-$1.json\"; cat > \"$f.tmp\" && mv \"$f.tmp\" \"$f\"\n")
            .unwrap();
        let script = format!(
            "printf '%s' '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"new-2\",\"source\":\"clear\"}}' | sh {} 1; cat",
            hook.display()
        );
        fs::write(
            dir.path().join("home/config.toml"),
            format!(
                "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\nsession_id_args = []\n"
            ),
        )
        .unwrap();
        duolo_core::process::remember("sh", &["--version".to_string()], "2.1.300 (Claude Code)");

        let mut engine = Engine::open(paths).unwrap();
        engine.set_agent_home(dir.path().to_owned());
        engine.set_hook_program(hook);

        let folder_name = root.display().to_string().replace(['/', '\\', '_', '.'], "-");
        let sessions_dir = dir.path().join(".claude/projects").join(&folder_name);
        fs::create_dir_all(&sessions_dir).unwrap();
        let old_file = sessions_dir.join("old-1.jsonl");
        let old_line = serde_json::json!({"cwd": root, "type": "user", "message": {"content": "Old task"}});
        fs::write(&old_file, format!("{old_line}\n")).unwrap();

        let engine = Mutex::new(engine);
        let id = import_session(&engine, Some(&project), &root, &AgentKind("claude".into()), "old-1").unwrap();
        let mut engine = lock(&engine);
        let key = engine.writer_key(id).unwrap();
        engine.start_agent(key).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            engine.poll_events();
            if engine.state().task(id).unwrap().agents[0].session.as_deref() == Some("new-2") {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(engine.state().task(id).unwrap().agents[0].session.as_deref(), Some("new-2"));

        // Polling again must not write the old pinned id back over the cleared session id.
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(30));
            engine.poll_events();
            assert_eq!(engine.state().task(id).unwrap().agents[0].session.as_deref(), Some("new-2"));
        }

        // Writing a new entry to the cleared session file must be picked up by the rebound watcher.
        let new_line = serde_json::json!({
            "cwd": root,
            "timestamp": "2099-01-01T00:00:00Z",
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": "Fresh after clear"}]}
        });
        fs::write(sessions_dir.join("new-2.jsonl"), format!("{new_line}\n")).unwrap();

        let mut saw_fresh = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if engine.poll_events().iter().any(|e| {
                matches!(&e.kind, EventKind::Message { speaker: Speaker::Agent, text, .. } if text == "Fresh after clear")
            }) {
                saw_fresh = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(saw_fresh, "rebound watcher should read messages from the cleared session");
        assert_eq!(engine.state().task(id).unwrap().agents[0].session.as_deref(), Some("new-2"));
        engine.close_task(id).unwrap();
    }

    #[test]
    fn import_in_sub_repo_keeps_repo_and_trusts_that_folder() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("shop");
        let api = workspace.join("api");
        let web = workspace.join("web");
        for repo in [&api, &web] {
            fs::create_dir_all(repo).unwrap();
            let status = std::process::Command::new("git")
                .args(["init", "-q", "--template="])
                .current_dir(repo)
                .status()
                .unwrap();
            assert!(status.success());
        }
        fs::create_dir_all(dir.path().join("home")).unwrap();
        fs::write(
            dir.path().join("home/config.toml"),
            "[agents.codex]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n",
        )
        .unwrap();
        let mut engine = Engine::open(duolo_core::Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().to_owned());
        let project = engine.add_project(&workspace).unwrap();

        let day = dir.path().join(".codex/sessions/2021/02/03");
        fs::create_dir_all(&day).unwrap();
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"sub-1","cwd":api,"source":"cli"}});
        let log = format!(
            "{meta}\n{{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"text\":\"Fix api\"}}]}}}}\n"
        );
        fs::write(day.join("rollout-2021-sub-1.jsonl"), log).unwrap();
        // A session in a folder that isn't a project.
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"out-1","cwd":elsewhere,"source":"cli"}});
        fs::write(day.join("rollout-2021-out-1.jsonl"), format!("{meta}\n")).unwrap();
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"top-1","cwd":"/","source":"cli"}});
        fs::write(day.join("rollout-2021-top-1.jsonl"), format!("{meta}\n")).unwrap();

        let engine = Mutex::new(engine);
        let codex = AgentKind("codex".into());
        let history = session_history(&engine, None, &codex, false).unwrap();
        let rows: Vec<_> =
            history.rows.iter().map(|r| (r.session.id.as_str(), r.project.as_ref(), r.repo.as_deref())).collect();
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(rows.contains(&("sub-1", Some(&project), Some(api.as_path()))));
        // A session in a folder that isn't a project is listed too: resuming it adds the folder as a project.
        assert!(rows.contains(&("out-1", None, None)));
        assert!(history.rows.iter().find(|r| r.session.id == "out-1").unwrap().session.empty);
        assert_eq!(session_history(&engine, Some(&project), &codex, false).unwrap().rows.len(), 1);
        let only_one = session_history(&engine, None, &codex, false).unwrap();
        assert!(!only_one.more);

        let out = import_session(&engine, None, &elsewhere, &codex, "out-1").unwrap();
        {
            let engine = lock(&engine);
            let task = engine.state().task(out).unwrap();
            let added = engine.state().project(&task.project).unwrap();
            assert!(same_folder(&added.root, &elsewhere) && same_folder(&task.worktree, &elsewhere));
        }
        assert_eq!(import_session(&engine, None, &elsewhere, &codex, "out-1").unwrap(), out);
        let listed = session_history(&engine, None, &codex, false).unwrap();
        let row = listed.rows.iter().find(|r| r.session.id == "out-1").unwrap();
        assert!(row.project.is_some() && row.task == Some(out));
        // The top of the drive is too much to add as a project.
        let err = import_session(&engine, None, Path::new("/"), &codex, "top-1").unwrap_err();
        assert!(matches!(err.downcast_ref::<UserError>(), Some(UserError::ProjectTooBroad { .. })), "{err}");
        // A session's details and resume command need its folder to be there.
        assert!(session_preview(&engine, &api, &codex, "sub-1").unwrap().contains(&(true, "Fix api".to_string())));
        assert!(resume_command(&engine, &api, &codex, "sub-1").unwrap().ends_with("resume sub-1"));
        let gone = dir.path().join("gone");
        assert!(session_preview(&engine, &gone, &codex, "sub-1").is_err());
        assert!(resume_command(&engine, &gone, &codex, "sub-1").is_err());
        let id = import_session(&engine, None, &api, &codex, "sub-1").unwrap();
        let mut engine = lock(&engine);
        let task = engine.state().task(id).unwrap().clone();
        assert!(task.in_place);
        assert_eq!(task.worktree, api);
        assert_eq!(task.repo.as_deref(), Some(api.as_path()));

        let key = engine.writer_key(id).unwrap();
        engine.start_agent(key).unwrap();
        let trust_cfg = fs::read_to_string(dir.path().join(".codex/config.toml")).unwrap();
        assert!(trust_cfg.contains(&api.display().to_string()), "should trust sub-repo: {trust_cfg}");
        assert!(
            !trust_cfg.contains(&format!("[projects.{:?}]", workspace.display().to_string())),
            "should not trust parent root instead of sub-repo: {trust_cfg}"
        );
        fs::write(api.join("keep.txt"), "keep").unwrap();
        engine.close_task(id).unwrap();
        assert!(api.join("keep.txt").exists());
    }

    /// Git names the repository by its real path, the project may be named by a link to it: the same all the same.
    #[test]
    fn a_task_in_a_worktree_of_a_linked_project_names_no_other_repository() {
        let (dir, mut engine, _) = engine_with_repo();
        engine.set_agent_home(dir.path().to_owned());
        let real = dir.path().canonicalize().unwrap();
        let (shop, link, tree) = (real.join("data/shop"), real.join("work"), real.join("trees/tax"));
        fs::create_dir_all(&shop).unwrap();
        duolo_git::init_repo(&shop).unwrap();
        duolo_git::add_worktree(&shop, &tree, "tax", &duolo_git::current_branch(&shop).unwrap()).unwrap();
        std::os::unix::fs::symlink(&shop, &link).unwrap();
        let project = engine.add_project(&link).unwrap();
        engine
            .update(|state| {
                // As one added before links were resolved, or opened by its link.
                state.project_mut(&project).unwrap().root = link.clone();
                Ok(())
            })
            .unwrap();
        let day = real.join(".codex/sessions/2021/02/03");
        fs::create_dir_all(&day).unwrap();
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"tax-1","cwd":tree,"source":"cli"}});
        fs::write(day.join("rollout-2021-tax-1.jsonl"), format!("{meta}\n")).unwrap();
        let engine = Mutex::new(engine);
        let task = import_session(&engine, None, &tree, &AgentKind("codex".into()), "tax-1").unwrap();
        let engine = lock(&engine);
        let task = engine.state().task(task).unwrap();
        assert_eq!((&task.project, task.repo.as_ref()), (&project, None));
    }

    /// Worktrees another app or the user made, somewhere else, are the project's: no project of their own.
    #[test]
    fn a_session_in_a_worktree_belongs_to_its_repositorys_project() {
        let (dir, engine, project) = engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let paths = engine.paths().clone();
        drop(engine);
        let config = "[agents.codex]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n";
        fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(paths.clone()).unwrap();
        engine.set_agent_home(dir.path().to_owned());
        let base = duolo_git::current_branch(&root).unwrap();
        let real = dir.path().canonicalize().unwrap();
        let (tree, own) = (real.join("trees/fix"), paths.worktrees().join("shop/7-own"));
        duolo_git::add_worktree(&root, &tree, "fix", &base).unwrap();
        duolo_git::add_worktree(&root, &own, "own", &base).unwrap();
        // One of a repository that is no project yet.
        let docs = real.join("docs");
        fs::create_dir_all(&docs).unwrap();
        duolo_git::init_repo(&docs).unwrap();
        let loose = real.join("trees/loose");
        duolo_git::add_worktree(&docs, &loose, "loose", &duolo_git::current_branch(&docs).unwrap()).unwrap();
        let day = dir.path().join(".codex/sessions/2021/02/03");
        fs::create_dir_all(&day).unwrap();
        for (id, cwd) in [("fix-1", &tree), ("own-1", &own), ("loose-1", &loose)] {
            let meta = serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":cwd,"source":"cli"}});
            fs::write(day.join(format!("rollout-2021-{id}.jsonl")), format!("{meta}\n")).unwrap();
        }

        let engine = Mutex::new(engine);
        let codex = AgentKind("codex".into());
        // Listed with the project, and Duolo's own worktree is not.
        assert_eq!(listed(&engine, Some(&project), "codex"), [("fix-1".to_string(), None)]);
        let all = session_history(&engine, None, &codex, false).unwrap();
        let mut rows: Vec<_> =
            all.rows.iter().map(|r| (r.session.id.as_str(), r.project.as_ref(), r.inside.as_path())).collect();
        rows.sort();
        assert_eq!(rows, [("fix-1", Some(&project), tree.as_path()), ("loose-1", None, Path::new(""))]);

        let id = import_session(&engine, Some(&project), &tree, &codex, "fix-1").unwrap();
        assert_eq!(import_session(&engine, None, &tree, &codex, "fix-1").unwrap(), id);
        let other = import_session(&engine, None, &loose, &codex, "loose-1").unwrap();
        let mut engine = lock(&engine);
        let task = engine.state().task(id).unwrap();
        assert_eq!((&task.project, task.repo.as_ref()), (&project, None));
        assert!(task.in_place && task.worktree == tree);
        let added = engine.state().project(&engine.state().task(other).unwrap().project).unwrap();
        assert!(same_folder(&added.root, &docs), "the repository, not the worktree: {}", added.root.display());
        // Closing leaves the worktree, which isn't Duolo's.
        engine.close_task(id).unwrap();
        assert!(tree.join(".git").exists());
    }

    #[test]
    fn a_session_in_a_worktree_of_a_nested_repository_is_listed_and_resumed_in_the_same_project() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        let (work, shop, tree) = (real.join("work"), real.join("work/shop"), real.join("trees/fix"));
        fs::create_dir_all(&shop).unwrap();
        duolo_git::init_repo(&shop).unwrap();
        duolo_git::add_worktree(&shop, &tree, "fix", &duolo_git::current_branch(&shop).unwrap()).unwrap();
        let paths = duolo_core::Paths::at(real.join("home"));
        fs::create_dir_all(real.join("home")).unwrap();
        let config = "[agents.codex]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n";
        fs::write(real.join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(paths).unwrap();
        engine.set_agent_home(real.clone());
        let project = engine.add_project(&work).unwrap();
        let day = real.join(".codex/sessions/2021/02/03");
        fs::create_dir_all(&day).unwrap();
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"fix-1","cwd":tree,"source":"cli"}});
        fs::write(day.join("rollout-2021-fix-1.jsonl"), format!("{meta}\n")).unwrap();

        let engine = Mutex::new(engine);
        let codex = AgentKind("codex".into());
        let before = crate::held::slow_calls();
        assert_eq!(listed(&engine, Some(&project), "codex"), [("fix-1".to_string(), None)]);
        let all = session_history(&engine, None, &codex, false).unwrap();
        assert_eq!(all.rows[0].project.as_ref(), Some(&project));
        let id = import_session(&engine, Some(&project), &tree, &codex, "fix-1").unwrap();
        assert_eq!(import_session(&engine, None, &tree, &codex, "fix-1").unwrap(), id);
        assert_eq!(crate::held::slow_calls(), before);
        let engine = lock(&engine);
        assert_eq!(engine.state().projects.len(), 1);
        let task = engine.state().task(id).unwrap();
        assert_eq!((&task.project, task.repo.as_deref()), (&project, Some(shop.as_path())));
    }

    #[test]
    fn a_repository_added_from_elsewhere_and_its_worktrees_belong_to_the_project() {
        let (dir, mut engine, project) = engine_with_repo();
        engine.set_agent_home(dir.path().to_owned());
        let real = dir.path().canonicalize().unwrap();
        let (api, tree) = (real.join("far/api"), real.join("trees/api"));
        fs::create_dir_all(&api).unwrap();
        duolo_git::init_repo(&api).unwrap();
        duolo_git::add_worktree(&api, &tree, "fix", &duolo_git::current_branch(&api).unwrap()).unwrap();
        engine
            .update(|state| {
                state.project_mut(&project).unwrap().extra_repos.push(api.clone());
                Ok(())
            })
            .unwrap();
        let day = real.join(".codex/sessions/2021/02/03");
        fs::create_dir_all(&day).unwrap();
        for (id, cwd) in [("api-1", &api), ("tree-1", &tree)] {
            let meta = serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":cwd,"source":"cli"}});
            fs::write(day.join(format!("rollout-2021-{id}.jsonl")), format!("{meta}\n")).unwrap();
        }
        let engine = Mutex::new(engine);
        let codex = AgentKind("codex".into());
        for scope in [Some(&project), None] {
            let found = session_history(&engine, scope, &codex, false).unwrap();
            let mut rows: Vec<_> = found.rows.iter().map(|r| (r.session.id.as_str(), r.project.as_ref())).collect();
            rows.sort();
            assert_eq!(rows, [("api-1", Some(&project)), ("tree-1", Some(&project))]);
        }
        for (id, folder) in [("api-1", &api), ("tree-1", &tree)] {
            let task = import_session(&engine, None, folder, &codex, id).unwrap();
            let engine = lock(&engine);
            let task = engine.state().task(task).unwrap();
            assert_eq!((&task.project, task.repo.as_deref()), (&project, Some(api.as_path())));
        }
        assert_eq!(lock(&engine).state().projects.len(), 1);
    }

    #[test]
    fn a_linked_project_folder_says_where_in_it_and_review_copies_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap().join("shop");
        let api = real.join("api");
        // Not a repository itself (a repository is added by its real path); one is nested in it.
        fs::create_dir_all(&api).unwrap();
        let status =
            std::process::Command::new("git").args(["init", "-q", "--template="]).current_dir(&api).status().unwrap();
        assert!(status.success());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        fs::create_dir_all(dir.path().join("home")).unwrap();
        fs::write(dir.path().join("home/config.toml"), "[agents.codex]\ncommand = \"sh\"\n").unwrap();
        let paths = duolo_core::Paths::at(dir.path().join("home"));
        let review = paths.reviews().join("1-copy");
        fs::create_dir_all(&review).unwrap();
        let mut engine = Engine::open(paths).unwrap();
        engine.set_agent_home(dir.path().to_owned());
        let project = engine.add_project(&link).unwrap();
        assert!(same_folder(&engine.state().project(&project).unwrap().root, &link), "kept as linked");

        // Recorded by the real path, as an agent that resolves its folder does.
        let day = dir.path().join(".codex/sessions/2021/02/03");
        fs::create_dir_all(&day).unwrap();
        for (id, cwd) in [("root-1", &real), ("api-1", &api), ("review-1", &review)] {
            let meta = serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":cwd,"source":"cli"}});
            fs::write(day.join(format!("rollout-2021-{id}.jsonl")), format!("{meta}\n")).unwrap();
        }

        let engine = Mutex::new(engine);
        let history = session_history(&engine, None, &AgentKind("codex".into()), false).unwrap();
        let mut rows: Vec<_> = history
            .rows
            .iter()
            .map(|r| (r.session.id.as_str(), r.project.as_ref(), r.inside.to_str().unwrap(), r.repo.is_some()))
            .collect();
        rows.sort();
        // Where in the project is counted from the real path; Duolo's review copies aren't listed.
        assert_eq!(rows, [("api-1", Some(&project), "api", true), ("root-1", Some(&project), "", false)]);
    }

    #[test]
    fn same_session_id_in_different_folders_imports_independently_and_missing_pi_record_refuses_start() {
        let dir = tempfile::tempdir().unwrap();
        let shop_a = dir.path().join("shop-a");
        let shop_b = dir.path().join("shop-b");
        fs::create_dir_all(&shop_a).unwrap();
        fs::create_dir_all(&shop_b).unwrap();
        fs::create_dir_all(dir.path().join("home")).unwrap();
        fs::write(
            dir.path().join("home/config.toml"),
            "[agents.pi]\ncommand = \"sh\"\nargs = [\"-c\", \"echo spawned >> spawned; cat\", \"agent\"]\n",
        )
        .unwrap();
        let mut engine = Engine::open(duolo_core::Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().to_owned());
        let proj_a = engine.add_project(&shop_a).unwrap();
        let proj_b = engine.add_project(&shop_b).unwrap();

        let write_pi = |folder: &Path, title: &str| -> PathBuf {
            let trimmed = folder.display().to_string();
            let dir_name = format!("--{}--", trimmed.trim_start_matches(['/', '\\']).replace(['/', '\\', ':'], "-"));
            let file = dir.path().join(".pi/agent/sessions").join(dir_name).join("1700_billing.jsonl");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let head = serde_json::json!({"type":"session","id":"billing","cwd":folder});
            let msg = serde_json::json!({"type":"message","message":{"role":"user","content":title}});
            fs::write(&file, format!("{head}\n{msg}\n")).unwrap();
            file
        };
        let file_a = write_pi(&shop_a, "Billing A");
        let _file_b = write_pi(&shop_b, "Billing B");

        let pi = AgentKind("pi".into());
        let engine = Mutex::new(engine);
        let task_a = import_session(&engine, Some(&proj_a), &shop_a, &pi, "billing").unwrap();
        // Same session id in another folder must still be listed and import into its own task.
        assert_eq!(listed(&engine, Some(&proj_b), "pi"), [("billing".to_string(), None)]);
        let all = session_history(&engine, None, &pi, false).unwrap();
        let mut found: Vec<_> = all.rows.iter().map(|r| (r.project.as_ref(), r.task)).collect();
        found.sort();
        let mut want = vec![(Some(&proj_a), Some(task_a)), (Some(&proj_b), None)];
        want.sort();
        assert_eq!(found, want);
        let task_b = import_session(&engine, None, &shop_b, &pi, "billing").unwrap();
        assert_ne!(task_a, task_b);

        // Removing Pi's record must refuse starting instead of silently creating a fresh session via `--session-id`.
        fs::remove_file(&file_a).unwrap();
        let mut engine = lock(&engine);
        let key_a = engine.writer_key(task_a).unwrap();
        let err = engine.start_agent(key_a).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::SessionUnavailable));
        assert!(!shop_a.join("spawned").exists());
    }

    #[test]
    fn history_and_import_enforce_minimum_version() {
        use std::os::unix::fs::PermissionsExt;

        let (dir, engine, project) = engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let paths = engine.paths().clone();
        drop(engine);

        let old_cli = dir.path().join("old-codex");
        fs::write(&old_cli, "#!/bin/sh\necho 'codex-cli 0.10.0'\n").unwrap();
        let mut perms = fs::metadata(&old_cli).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&old_cli, perms).unwrap();

        let config = format!("[agents.codex]\ncommand = {:?}\n", old_cli.display().to_string());
        fs::write(dir.path().join("home/config.toml"), crate::engine::tests::only_these_agents(&config)).unwrap();
        let mut engine = Engine::open(paths).unwrap();
        engine.set_agent_home(dir.path().to_owned());

        let day = dir.path().join(".codex/sessions/2020/01/01");
        fs::create_dir_all(&day).unwrap();
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"v1","cwd":root,"source":"cli"}});
        fs::write(day.join("rollout-2020-v1.jsonl"), format!("{meta}\n")).unwrap();

        let checks = crate::check_environment(engine.config(), engine.agents(), &engine.chosen_accounts().read());
        assert!(!checks.iter().find(|c| c.agent == "codex").unwrap().ok);

        let engine = Mutex::new(engine);
        assert!(!history_agents(&engine).iter().any(|(id, _)| id == "codex"));
        let codex = AgentKind("codex".into());
        let err = session_history(&engine, Some(&project), &codex, false).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::SessionUnavailable));
        let err = import_session(&engine, Some(&project), &root, &codex, "v1").unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::SessionUnavailable));
        // Its details and resume command are checked the same way.
        let err = session_preview(&engine, &root, &codex, "v1").unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::SessionUnavailable));
        let err = resume_command(&engine, &root, &codex, "v1").unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::SessionUnavailable));
    }
}

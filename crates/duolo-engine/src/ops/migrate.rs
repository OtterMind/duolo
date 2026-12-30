//! Moving over from Orca: its projects, the last conversation in each of their checkouts, and the accounts it uses.
//!
//! Nothing is copied or moved. Conversations and memory are the agents' own files, resumed where they are
//! ([`super::import_session`]); accounts are used from Orca's folders (`[account].import`), each task with the one its
//! conversation was kept with, so that nothing changes for the tasks already here. Orca's data is only read
//! ([`crate::orca`]), and doing it again adds only what is new and changes nothing the user set since.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use duolo_agent::{Account, AccountSource, HistoricalSession, Plugin};
use duolo_core::{
    paths::{is_within, same_folder},
    AgentKind, ProjectId, TaskId, UserError,
};

use super::belongs::{self, both, check_not_broad, Projects};
use super::history::{everywhere, own_folders, readers, user_projects};
use super::{history_agents, import_session, lock, Engine, HISTORY_LIMIT};
use crate::orca::{self, OrcaData, OrcaProject};

/// What can be moved over ([`orca_scan`]).
#[derive(Debug, Default)]
pub struct OrcaScan {
    pub projects: Vec<OrcaScanProject>,
    /// How many of its projects are on other computers, which are left out.
    pub remote: usize,
    /// Agents with accounts signed in to in Orca: the name and how many.
    pub accounts: Vec<(String, usize)>,
    /// An agent goes on with the account Orca uses ([`choose_accounts`]): there is something to do without any project.
    pub switches: bool,
    /// Agents whose sessions could not be read, by name.
    pub failed: Vec<String>,
}

#[derive(Debug)]
pub struct OrcaScanProject {
    /// As Orca has it, which [`orca_import`] takes.
    pub path: PathBuf,
    /// The folder it is, or would be, a project of: its repository's own checkout, when it isn't a plain folder. As
    /// `path` when it can't be added.
    pub root: PathBuf,
    pub name: String,
    /// The Duolo project it already is.
    pub project: Option<ProjectId>,
    /// Why it can't be added: its folder is gone, or too much for a project.
    pub problem: Option<UserError>,
    pub base: Option<String>,
    pub setup: Option<String>,
    /// The setup command that isn't taken over ([`OrcaProject::setup_left`]).
    pub setup_left: Option<String>,
    /// The last session in each of its checkouts, newest first.
    pub sessions: Vec<OrcaScanSession>,
}

#[derive(Debug)]
pub struct OrcaScanSession {
    pub session: HistoricalSession,
    pub kind: AgentKind,
    /// The folder it works in.
    pub folder: PathBuf,
    /// The task already resuming it.
    pub task: Option<TaskId>,
}

/// A project chosen to be added.
#[derive(Debug, Clone)]
pub struct OrcaProjectPick {
    /// [`OrcaScanProject::path`].
    pub path: PathBuf,
    /// The project's folder the user was shown ([`OrcaScanProject::root`]), where the setup command runs.
    pub root: PathBuf,
    /// The setup command the user was shown: only that one is taken over, as it runs in every new task.
    pub setup: Option<String>,
}

/// A session chosen to be moved over.
#[derive(Debug, Clone)]
pub struct OrcaPick {
    /// The folder of the project it was listed in ([`OrcaScanProject::root`]), whose task it becomes.
    pub project: PathBuf,
    pub folder: PathBuf,
    pub kind: AgentKind,
    pub session: String,
}

/// What [`orca_import`] did.
#[derive(Debug, Default)]
pub struct OrcaImported {
    /// The projects asked for, added now or there already.
    pub projects: Vec<ProjectId>,
    pub tasks: Vec<TaskId>,
    /// What could not be moved (a project's path or a session's folder) and why.
    pub failed: Vec<(PathBuf, anyhow::Error)>,
}

fn data_dir(engine: &Mutex<Engine>) -> PathBuf {
    lock(engine).live.home.app_data(orca::FOLDER)
}

/// Whether Orca was used on this computer: only then is moving over offered.
pub fn orca_found(engine: &Mutex<Engine>) -> bool {
    let dir = data_dir(engine);
    orca::is_there(&dir)
}

/// A project's folder as Duolo adds it: the repository's own checkout, or the folder itself.
fn root_of(project: &OrcaProject) -> Result<PathBuf> {
    let path = || project.path.display().to_string();
    if !project.path.is_dir() {
        return Err(UserError::FolderGone { path: path() }.into());
    }
    if std::fs::read_dir(&project.path).is_err_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied) {
        return Err(UserError::ProjectAccessDenied { path: path() }.into());
    }
    let root = match project.plain {
        true => project.path.clone(),
        false => belongs::project_root(&project.path),
    };
    check_not_broad(&root)?;
    Ok(root)
}

/// Orca's projects with their folders here, in its order. A repository and one of its worktrees added on their own are
/// one project here: the repository's entry, whose name and settings are meant for it.
fn distinct(projects: &[OrcaProject]) -> Vec<(&OrcaProject, Result<PathBuf>)> {
    let at = |path: &Path, root: &Path| both(path).iter().any(|a| both(root).iter().any(|b| same_folder(a, b)));
    let mut kept: Vec<(&OrcaProject, Result<PathBuf>)> = Vec::new();
    for found in projects {
        let root = root_of(found);
        let same = |had: &&mut (&OrcaProject, Result<PathBuf>)| match (&had.1, &root) {
            (Ok(had), Ok(root)) => at(had, root),
            _ => false,
        };
        match kept.iter_mut().find(same) {
            Some(had) => {
                if root.as_ref().is_ok_and(|root| at(&found.path, root) && !at(&had.0.path, root)) {
                    *had = (found, root);
                }
            }
            None => kept.push((found, root)),
        }
    }
    kept
}

/// A checkout of one of the projects: the repository's own, or a worktree.
struct Place {
    /// Which project, by its number in the scan.
    project: usize,
    paths: Vec<PathBuf>,
}

/// The checkouts of the projects at `roots`, less Duolo's own (`own`).
fn places(roots: &[(usize, PathBuf)], own: &[PathBuf]) -> Vec<Place> {
    let projects = Projects::new(roots.iter().map(|(i, root)| (*i, root.clone(), Vec::new())));
    let mut places: Vec<Place> =
        roots.iter().map(|(project, root)| Place { project: *project, paths: both(root) }).collect();
    for tree in roots.iter().flat_map(|(_, root)| belongs::trees(&crate::repos_in(root))) {
        let known = places.iter().any(|place| place.paths.iter().any(|path| same_folder(path, &tree.path)));
        let duolos = tree.paths.iter().any(|path| own.iter().any(|o| is_within(path, o)));
        if known || duolos || !tree.path.is_dir() {
            continue;
        }
        if let Some(project) = projects.of_tree(&tree) {
            places.push(Place { project: *project, paths: tree.paths });
        }
    }
    places
}

/// What Orca has on this computer. Reads every agent's sessions: takes a moment.
pub fn orca_scan(engine: &Mutex<Engine>) -> Result<OrcaScan> {
    let Some(data) = orca::read(&data_dir(engine))? else { return Ok(OrcaScan::default()) };
    let known = user_projects(engine);
    let own: Vec<PathBuf> = {
        let own = own_folders(&lock(engine));
        own.iter().flat_map(|dir| both(dir)).collect()
    };
    let used = accounts_used(engine, &data);
    let switches = used.iter().any(|(kind, _)| starts_with_orcas(&lock(engine), kind));
    let accounts = account_counts(engine);
    let mut scan = OrcaScan { remote: data.remote, accounts, switches, ..Default::default() };
    let found = distinct(&data.projects);
    let roots: Vec<(usize, PathBuf)> =
        found.iter().enumerate().filter_map(|(i, (_, root))| Some((i, root.as_ref().ok()?.clone()))).collect();
    let places = places(&roots, &own);
    for (found, root) in found {
        let folder = root.as_deref().unwrap_or(&found.path);
        let folder_name = || folder.file_name().map(|n| n.to_string_lossy().into_owned());
        scan.projects.push(OrcaScanProject {
            path: found.path.clone(),
            root: folder.to_path_buf(),
            name: found.name.clone().or_else(folder_name).unwrap_or_else(|| found.path.display().to_string()),
            project: root.as_ref().ok().and_then(|root| known.at(root)).cloned(),
            problem: root.err().map(|err| match err.downcast::<UserError>() {
                Ok(problem) => problem,
                Err(_) => UserError::NotAFolder { path: found.path.display().to_string() },
            }),
            base: found.base.clone(),
            setup: found.setup.clone(),
            setup_left: found.setup_left.clone(),
            sessions: Vec::new(),
        });
    }
    let (sessions, failed) = last_sessions(engine, &places, &own);
    scan.failed = failed;
    for (place, session) in sessions {
        scan.projects[places[place].project].sessions.push(session);
    }
    for project in &mut scan.projects {
        project.sessions.sort_by_key(|s| std::cmp::Reverse(s.session.updated));
    }
    // What can be moved first; otherwise in Orca's order.
    scan.projects.sort_by_key(|project| project.problem.is_some());
    Ok(scan)
}

/// The last session the user said something in and whose folder is still there (or it can't be resumed), of any agent,
/// in each of `places` (by its number), and the names of the agents that could not be read. In every account: Orca may
/// have used another one before.
fn last_sessions(
    engine: &Mutex<Engine>,
    places: &[Place],
    own: &[PathBuf],
) -> (Vec<(usize, OrcaScanSession)>, Vec<String>) {
    if places.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // The deepest one: a worktree may be inside the repository's folder.
    let place_of = |folder: &Path| {
        let holding = places.iter().enumerate().flat_map(|(i, place)| place.paths.iter().map(move |path| (i, path)));
        let holding = holding.filter(|(_, path)| is_within(folder, path));
        holding.max_by_key(|(_, path)| path.components().count()).map(|(i, _)| i)
    };
    let folders = || places.iter().map(|place| place.paths[0].clone()).collect();
    let agents = history_agents(engine);
    // One agent's. Its newest sessions tell for most places; those they say nothing of are asked about by themselves, so
    // that a busy project doesn't push out the only conversation of another.
    let read = |kind: &AgentKind| -> Result<HashMap<usize, (PathBuf, HistoricalSession)>> {
        let readers = readers(engine, kind)?;
        let mut last = HashMap::new();
        for limit in [HISTORY_LIMIT, usize::MAX] {
            let open = |folder: &Path| place_of(folder).filter(|place| !last.contains_key(place));
            let keep = |folder: &Path| open(folder).is_some() && !own.iter().any(|o| is_within(folder, o));
            let (rows, more) = everywhere(&readers, &folders, &keep, limit)?;
            // The newest first.
            for (folder, session) in rows.into_iter().filter(|(_, session)| !session.empty) {
                let Some(place) = place_of(&folder).filter(|place| !last.contains_key(place)) else { continue };
                if folder.is_dir() {
                    last.insert(place, (folder, session));
                }
            }
            if !more {
                break;
            }
        }
        Ok(last)
    };
    let found: Vec<_> = std::thread::scope(|scope| {
        let reads: Vec<_> = agents
            .iter()
            .map(|(id, name)| (AgentKind(id.clone()), name))
            .map(|(kind, name)| (name, kind.clone(), scope.spawn(move || read(&kind))))
            .collect();
        reads.into_iter().map(|(name, kind, handle)| (name, kind, handle.join().ok().and_then(Result::ok))).collect()
    });
    let mut last: HashMap<usize, OrcaScanSession> = HashMap::new();
    let mut failed = Vec::new();
    for (name, kind, rows) in found {
        let Some(rows) = rows else {
            failed.push(name.clone());
            continue;
        };
        for (place, (folder, session)) in rows {
            if last.get(&place).is_none_or(|had| had.session.updated < session.updated) {
                last.insert(place, OrcaScanSession { session, kind: kind.clone(), folder, task: None });
            }
        }
    }
    let engine = lock(engine);
    for found in last.values_mut() {
        found.task = super::history::owner(engine.state(), &found.folder, &found.kind, &found.session.id);
    }
    (last.into_iter().collect(), failed)
}

/// Each installed agent's accounts signed in to in Orca, with the agent's plugin. Every folder, also one whose login
/// Duolo has from elsewhere: Orca's conversations with it are in that folder.
fn orca_accounts(engine: &Mutex<Engine>) -> Vec<(Plugin, Vec<Account>)> {
    let (agents, home) = {
        let engine = lock(engine);
        let agents = engine.available_agents();
        let own = |plugin: &Plugin| engine.own_accounts(&AgentKind(plugin.id().into()));
        let agents: Vec<(Plugin, PathBuf)> = agents.iter().map(|plugin| (plugin.clone(), own(plugin))).collect();
        (agents, engine.live.home.clone())
    };
    let from_orca = |account: &Account| matches!(&account.source, AccountSource::App(name) if name == orca::NAME);
    agents
        .into_iter()
        .filter(|(plugin, _)| plugin.import_choice(orca::NAME).is_some())
        .map(|(plugin, own)| {
            let accounts = plugin.account_folders(&own, &home).into_iter().filter(from_orca).collect();
            (plugin, accounts)
        })
        .filter(|(_, accounts): &(Plugin, Vec<Account>)| !accounts.is_empty())
        .collect()
}

fn account_counts(engine: &Mutex<Engine>) -> Vec<(String, usize)> {
    orca_accounts(engine).into_iter().map(|(plugin, accounts)| (plugin.name().into(), accounts.len())).collect()
}

/// The one Orca calls `id`: its folder has the id in it, where the plugin's path has the `*`.
fn account_named<'a>(accounts: &'a [Account], id: &str) -> Option<&'a Account> {
    let named = |dir: &PathBuf| dir.components().any(|part| part.as_os_str() == id);
    accounts.iter().find(|account| account.dir.as_ref().is_some_and(named))
}

/// The account Orca uses for each agent, of those signed in to there.
fn accounts_used(engine: &Mutex<Engine>, data: &OrcaData) -> Vec<(AgentKind, Account)> {
    let used = orca_accounts(engine).into_iter().filter_map(|(plugin, accounts)| {
        let chosen = data.chosen_account(plugin.import_choice(orca::NAME)?)?;
        Some((AgentKind(plugin.id().into()), account_named(&accounts, chosen)?.clone()))
    });
    used.collect()
}

/// Whether new tasks of `kind` go on with the account Orca uses: only an agent Duolo has no task of, and whose account
/// was never chosen. The conversations of tasks already here may be kept with the account they have.
fn starts_with_orcas(engine: &Engine, kind: &AgentKind) -> bool {
    let has = |task: &duolo_core::Task| task.agents.iter().chain(&task.retired).any(|agent| &agent.kind == kind);
    !engine.account_was_chosen(kind) && !engine.state().tasks.iter().any(has)
}

fn choose_accounts(engine: &Mutex<Engine>, used: &[(AgentKind, Account)]) {
    for (kind, account) in used {
        let mut engine = lock(engine);
        if starts_with_orcas(&engine, kind) {
            if let Err(err) = engine.choose_account(kind, &account.id()) {
                eprintln!("cannot go on with Orca's account of {}: {err:#}", kind.0);
                duolo_core::errors::failed("orca.account", &err);
            }
        }
    }
}

/// Adds `projects`, as [`orca_scan`] showed them, with their settings, and resumes `sessions` in tasks of their own, each
/// in its project and with the account it is in. What fails is reported and the rest goes on.
pub fn orca_import(
    engine: &Mutex<Engine>,
    projects: &[OrcaProjectPick],
    sessions: &[OrcaPick],
) -> Result<OrcaImported> {
    let data = orca::read(&data_dir(engine))?.unwrap_or_default();
    let known = user_projects(engine);
    let mut done = OrcaImported::default();
    // Those added, by their folder.
    let mut added: HashMap<&Path, ProjectId> = HashMap::new();
    let mut asked: Vec<&OrcaProjectPick> = projects.iter().collect();
    // A project added goes to the top of the list: from the last to the first, they end up in Orca's order.
    for (found, root) in distinct(&data.projects).into_iter().rev() {
        let Some(at) = asked.iter().position(|pick| pick.path == found.path) else { continue };
        let pick = asked.remove(at);
        match root.and_then(|root| add_project(engine, found, &root, known.at(&root).cloned(), pick)) {
            Ok(id) => {
                added.insert(&pick.root, id.clone());
                done.projects.insert(0, id);
            }
            Err(err) => done.failed.push((found.path.clone(), err)),
        }
    }
    // Not listed any more.
    done.failed.extend(asked.into_iter().map(|pick| (pick.path.clone(), changed(&pick.path))));
    // Before the sessions: afterwards their agents have tasks here.
    choose_accounts(engine, &accounts_used(engine, &data));
    // The newest last, so that it is on top.
    for pick in sessions.iter().rev() {
        let project = added.get(pick.project.as_path()).or_else(|| known.at(&pick.project));
        let project = project.ok_or_else(|| UserError::ProjectNotFound.into());
        match project.and_then(|id| import_session(engine, Some(id), &pick.folder, &pick.kind, &pick.session)) {
            Ok(task) => done.tasks.push(task),
            Err(err) => done.failed.push((pick.folder.clone(), err)),
        }
    }
    Ok(done)
}

/// The project at `path` isn't in Orca any more as it was shown.
fn changed(path: &Path) -> anyhow::Error {
    UserError::OrcaChanged { path: path.display().to_string() }.into()
}

/// Adds the project at `root` with its settings; one Duolo already has (`known`) stays as it is.
fn add_project(
    engine: &Mutex<Engine>,
    found: &OrcaProject,
    root: &Path,
    known: Option<ProjectId>,
    pick: &OrcaProjectPick,
) -> Result<ProjectId> {
    if root != pick.root {
        return Err(changed(&found.path));
    }
    // Only a branch that is there, as in the project settings.
    let there = |base: &&str| duolo_git::branch_exists(root, base) || duolo_git::tracking_name(root, base).is_some();
    let base = found.base.as_deref().filter(there).map(String::from);
    let mut engine = lock(engine);
    if let Some(id) = known.filter(|id| engine.state().project(id).is_some()) {
        return Ok(id);
    }
    if found.setup != pick.setup {
        return Err(changed(&found.path));
    }
    let (id, new) = engine.add_project_as(root, false)?;
    if new {
        engine.update(|state| {
            let project = state.project_mut(&id).ok_or(UserError::ProjectNotFound)?;
            if let Some(name) = found.name.clone() {
                project.name = name;
            }
            project.setup = found.setup.clone();
            project.repo_bases.extend(base.map(|base| (project.root.clone(), base)));
            Ok(())
        })?;
    }
    Ok(id)
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::fs;

    use duolo_agent::Home;
    use duolo_core::Paths;
    use serde_json::json;

    use super::*;

    struct Desk {
        dir: tempfile::TempDir,
        engine: Mutex<Engine>,
    }

    impl Desk {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(dir.path().join("home")).unwrap();
            let config = "[agents.codex]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n";
            let config = crate::engine::tests::only_these_agents(config);
            fs::write(dir.path().join("home/config.toml"), config).unwrap();
            let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
            engine.set_agent_home(dir.path().to_owned());
            Self { dir, engine: Mutex::new(engine) }
        }

        fn at(&self, name: &str) -> PathBuf {
            self.dir.path().canonicalize().unwrap().join(name)
        }

        fn repo(&self, name: &str) -> PathBuf {
            let repo = self.at(name);
            fs::create_dir_all(&repo).unwrap();
            duolo_git::init_repo(&repo).unwrap();
            repo
        }

        fn tree(&self, repo: &Path, name: &str) -> PathBuf {
            let tree = self.at("orca/workspaces").join(name);
            duolo_git::add_worktree(repo, &tree, name, &duolo_git::current_branch(repo).unwrap()).unwrap();
            tree
        }

        /// A Codex session in `folder`, last written at `at`; `said` is what the user said in it.
        fn session(&self, id: &str, folder: &Path, at: u64, said: Option<&str>) {
            let day = self.at(".codex/sessions/2021/02/03");
            fs::create_dir_all(&day).unwrap();
            let mut log = json!({"type":"session_meta","payload":{"id":id,"cwd":folder,"source":"cli"}}).to_string();
            if let Some(said) = said {
                let content = json!([{"text": said}]);
                let line = json!({"type":"response_item","payload":{"type":"message","role":"user","content":content}});
                log = format!("{log}\n{line}");
            }
            let file = day.join(format!("rollout-2021-{id}.jsonl"));
            fs::write(&file, log + "\n").unwrap();
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(at);
            fs::File::options().write(true).open(file).unwrap().set_modified(at).unwrap();
        }

        fn orca(&self, repos: serde_json::Value) {
            // Again: as Orca has it now.
            let _ = fs::remove_dir_all(data_dir(&self.engine));
            crate::orca::tests::write_database(&data_dir(&self.engine), &repos, &json!({}));
        }

        fn scan(&self) -> OrcaScan {
            orca_scan(&self.engine).unwrap()
        }
    }

    fn picks(scan: &OrcaScan) -> (Vec<OrcaProjectPick>, Vec<OrcaPick>) {
        let projects = scan.projects.iter().filter(|p| p.problem.is_none());
        let sessions = projects.clone().flat_map(|p| p.sessions.iter().map(move |s| (p, s))).map(|(p, s)| OrcaPick {
            project: p.root.clone(),
            folder: s.folder.clone(),
            kind: s.kind.clone(),
            session: s.session.id.clone(),
        });
        let pick = |p: &OrcaScanProject| OrcaProjectPick {
            path: p.path.clone(),
            root: p.root.clone(),
            setup: p.setup.clone(),
        };
        (projects.clone().map(pick).collect(), sessions.collect())
    }

    fn paths(projects: &[OrcaProjectPick]) -> Vec<&Path> {
        projects.iter().map(|p| p.path.as_path()).collect()
    }

    #[test]
    fn moves_projects_and_the_last_conversation_of_each_checkout() {
        let desk = Desk::new();
        assert!(!orca_found(&desk.engine) && desk.scan().projects.is_empty());
        let (shop, docs) = (desk.repo("shop"), desk.repo("docs"));
        let (tax, quiet) = (desk.tree(&shop, "tax"), desk.tree(&shop, "quiet"));
        desk.session("old", &shop, 1000, Some("Old question"));
        desk.session("last", &shop, 2000, Some("Export orders"));
        desk.session("tax-1", &tax.join("src"), 3000, Some("Fix tax"));
        desk.session("quiet-1", &quiet, 4000, None);
        desk.session("elsewhere", &desk.at("other"), 5000, Some("Not Orca's"));
        fs::create_dir_all(tax.join("src")).unwrap();
        let branch = duolo_git::current_branch(&docs).unwrap();
        desk.orca(json!([
            {"path": shop, "displayName": "Web shop", "worktreeBaseRef": "origin/gone",
             "hookSettings": {"scripts": {"setup": "pnpm install"}}},
            {"path": docs, "worktreeBaseRef": branch},
            {"path": tax, "displayName": "One of its worktrees"},
            {"path": desk.at("deleted")},
            {"path": "/"},
            {"path": "/srv/api", "connectionId": "ssh-1"},
        ]));

        assert!(orca_found(&desk.engine));
        let scan = desk.scan();
        let names: Vec<_> = scan.projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!((names.as_slice(), scan.remote), (["Web shop", "docs", "deleted", "/"].as_slice(), 1));
        let ids = |p: &OrcaScanProject| p.sessions.iter().map(|s| s.session.id.clone()).collect::<Vec<_>>();
        // One a checkout, newest first; none where the user said nothing.
        assert_eq!(ids(&scan.projects[0]), ["tax-1", "last"]);
        // Other agents installed on this computer may not list theirs in a test's folder.
        assert!(scan.projects[1].sessions.is_empty() && !scan.failed.iter().any(|name| name == "Codex"));
        assert!(matches!(scan.projects[2].problem, Some(UserError::FolderGone { .. })));
        assert!(matches!(scan.projects[3].problem, Some(UserError::ProjectTooBroad { .. })));

        let (projects, sessions) = picks(&scan);
        let done = orca_import(&desk.engine, &projects, &sessions).unwrap();
        assert!(done.failed.is_empty(), "{:?}", done.failed);
        {
            let engine = lock(&desk.engine);
            let state = engine.state();
            let added: Vec<_> = state.projects.iter().map(|p| (&p.id, p.name.as_str())).collect();
            assert_eq!(added, [(&done.projects[0], "Web shop"), (&done.projects[1], "docs")]);
            let (first, second) = (&state.projects[0], &state.projects[1]);
            assert_eq!(first.setup.as_deref(), Some("pnpm install"));
            assert!(first.repo_bases.is_empty(), "a branch that is gone isn't taken");
            assert_eq!(second.repo_bases.values().collect::<Vec<_>>(), [&branch]);
            assert_eq!(state.tasks.len(), 2);
            assert!(state.tasks.iter().all(|t| t.project == first.id && t.in_place));
        }
        // Orca's own files and worktrees stay.
        assert!(tax.join(".git").exists() && orca_found(&desk.engine));
    }

    /// The last session of a checkout is the last one that can be resumed: one whose folder was deleted can't.
    #[test]
    fn a_conversation_whose_folder_is_gone_does_not_hide_the_one_before() {
        let desk = Desk::new();
        let shop = desk.repo("shop");
        desk.session("usable", &shop, 1000, Some("Export orders"));
        desk.session("gone", &shop.join("tmp/deleted"), 2000, Some("Try something"));
        desk.orca(json!([{"path": shop}]));
        let scan = desk.scan();
        let found: Vec<_> = scan.projects[0].sessions.iter().map(|s| s.session.id.as_str()).collect();
        assert_eq!(found, ["usable"]);
        let (projects, sessions) = picks(&scan);
        assert!(orca_import(&desk.engine, &projects, &sessions).unwrap().failed.is_empty());
    }

    #[test]
    fn a_repository_listed_after_its_worktree_keeps_its_own_settings() {
        let desk = Desk::new();
        let shop = desk.repo("shop");
        let tax = desk.tree(&shop, "tax");
        let branch = duolo_git::current_branch(&shop).unwrap();
        desk.orca(json!([
            {"path": tax, "displayName": "tax"},
            {"path": shop, "displayName": "Web shop", "worktreeBaseRef": branch,
             "hookSettings": {"scripts": {"setup": "pnpm install"}}},
        ]));
        let (projects, sessions) = picks(&desk.scan());
        assert_eq!(paths(&projects), [shop]);
        orca_import(&desk.engine, &projects, &sessions).unwrap();
        let engine = lock(&desk.engine);
        let [project] = engine.state().projects.as_slice() else { panic!("one project") };
        assert_eq!((project.name.as_str(), project.setup.as_deref()), ("Web shop", Some("pnpm install")));
        assert_eq!(project.repo_bases.values().collect::<Vec<_>>(), [&branch]);
    }

    #[test]
    fn a_plain_folder_stays_one_inside_a_repository() {
        let desk = Desk::new();
        // As with dotfiles kept in the home folder.
        let around = desk.repo("around");
        let notes = around.join("notes");
        fs::create_dir_all(&notes).unwrap();
        desk.session("n-1", &notes, 1000, Some("Tidy up"));
        desk.orca(json!([{"path": notes, "displayName": "My notes", "kind": "folder"}]));
        let (projects, sessions) = picks(&desk.scan());
        assert_eq!((paths(&projects), sessions.len()), (vec![notes.as_path()], 1));
        let done = orca_import(&desk.engine, &projects, &sessions).unwrap();
        assert!(done.failed.is_empty(), "{:?}", done.failed);
        let engine = lock(&desk.engine);
        let [project] = engine.state().projects.as_slice() else { panic!("one project") };
        assert!(same_folder(&project.root, &notes));
        assert_eq!(engine.state().tasks[0].project, project.id);
    }

    #[test]
    fn doing_it_again_changes_nothing_the_user_set() {
        let desk = Desk::new();
        let shop = desk.repo("shop");
        desk.session("last", &shop, 2000, Some("Export orders"));
        let setup = json!({"scripts": {"setup": "pnpm install"}});
        desk.orca(json!([{"path": shop, "displayName": "Web shop", "hookSettings": setup}]));
        let mine = lock(&desk.engine).add_project(&shop).unwrap();
        lock(&desk.engine).set_project_setup(&mine, Some("make deps")).unwrap();

        assert_eq!(desk.scan().projects[0].project.as_ref(), Some(&mine));
        for _ in 0..2 {
            let (projects, sessions) = picks(&desk.scan());
            let done = orca_import(&desk.engine, &projects, &sessions).unwrap();
            assert_eq!(done.projects.iter().collect::<Vec<_>>(), [&mine]);
            assert_eq!(desk.scan().projects[0].sessions[0].task, Some(done.tasks[0]));
        }
        let engine = lock(&desk.engine);
        assert_eq!((engine.state().projects.len(), engine.state().tasks.len()), (1, 1));
        let project = &engine.state().projects[0];
        assert_eq!((project.name.as_str(), project.setup.as_deref()), ("shop", Some("make deps")));
    }

    #[test]
    fn one_that_fails_does_not_stop_the_others() {
        let desk = Desk::new();
        let shop = desk.repo("shop");
        desk.session("last", &shop, 2000, Some("Export orders"));
        desk.orca(json!([{"path": desk.at("deleted")}, {"path": shop}]));
        let pick = |project: &Path, id: &str| OrcaPick {
            project: project.to_owned(),
            folder: shop.clone(),
            kind: AgentKind("codex".into()),
            session: id.into(),
        };
        // A path Orca doesn't have is not added on anyone's word, nor a conversation in a project that wasn't.
        let asked = [desk.at("deleted"), shop.clone(), desk.at("unknown")];
        let asked = asked.map(|path| OrcaProjectPick { root: path.clone(), path, setup: None });
        let sessions = [pick(&desk.at("deleted"), "last"), pick(&shop, "gone"), pick(&shop, "last")];
        let done = orca_import(&desk.engine, &asked, &sessions).unwrap();
        assert_eq!((done.projects.len(), done.tasks.len()), (1, 1));
        let failed: Vec<_> = done.failed.iter().map(|(path, _)| path.clone()).collect();
        assert_eq!(failed, [desk.at("deleted"), desk.at("unknown"), shop.clone(), shop.clone()]);
        assert_eq!(lock(&desk.engine).state().projects.len(), 1);
    }

    /// The setup command runs in every new task: only the one that was shown is taken over.
    #[test]
    fn only_the_setup_command_that_was_shown_is_taken_over() {
        let desk = Desk::new();
        let shop = desk.repo("shop");
        let entry = |setup: &str| json!({"path": shop, "hookSettings": {"scripts": {"setup": setup}}});
        desk.orca(json!([entry("echo seen"), entry("echo unseen")]));
        let (projects, _) = picks(&desk.scan());
        assert_eq!(projects[0].setup.as_deref(), Some("echo seen"));

        desk.orca(json!([entry("echo changed")]));
        let done = orca_import(&desk.engine, &projects, &[]).unwrap();
        let [(path, err)] = done.failed.as_slice() else { panic!("{:?}", done.failed) };
        assert_eq!(path, &shop);
        assert!(matches!(err.downcast_ref(), Some(UserError::OrcaChanged { .. })), "{err}");
        assert!(lock(&desk.engine).state().projects.is_empty());

        // The same folder twice in Orca: as in the preview, the first one.
        desk.orca(json!([entry("echo seen"), entry("echo unseen")]));
        assert_eq!(orca_import(&desk.engine, &projects, &[]).unwrap().projects.len(), 1);
        assert_eq!(lock(&desk.engine).state().projects[0].setup.as_deref(), Some("echo seen"));
    }

    /// The same command in another folder may be another script.
    #[test]
    fn a_setup_command_is_not_taken_over_into_another_folder() {
        let desk = Desk::new();
        let docs = desk.repo("shop").join("docs");
        fs::create_dir_all(&docs).unwrap();
        let entry =
            |kind: &str| json!([{"path": docs, "kind": kind, "hookSettings": {"scripts": {"setup": "./setup.sh"}}}]);
        desk.session("s-1", &docs, 1000, Some("Tidy up"));
        desk.orca(entry("folder"));
        let (projects, sessions) = picks(&desk.scan());
        assert_eq!((&projects[0].root, sessions.len()), (&docs, 1));
        desk.orca(entry("git"));
        assert_eq!(desk.scan().projects[0].root, desk.at("shop"), "shown before it is added");
        let done = orca_import(&desk.engine, &projects, &sessions).unwrap();
        assert!(matches!(done.failed[0].1.downcast_ref(), Some(UserError::OrcaChanged { .. })), "{:?}", done.failed);
        assert_eq!((done.failed.len(), done.tasks.len()), (2, 0));
        assert!(lock(&desk.engine).state().projects.is_empty());
    }

    /// Listed by the worktree's folder, a conversation in a repository cloned inside it is resumed there too.
    #[test]
    fn a_conversation_in_a_repository_inside_a_worktree_is_moved() {
        let desk = Desk::new();
        let shop = desk.repo("shop");
        desk.tree(&shop, "tax");
        let inner = desk.repo("orca/workspaces/tax/vendor/lib");
        desk.session("inner", &inner, 1000, Some("Fix the library"));
        desk.orca(json!([{"path": shop}]));
        let (projects, sessions) = picks(&desk.scan());
        assert_eq!(sessions.len(), 1);
        let done = orca_import(&desk.engine, &projects, &sessions).unwrap();
        assert!(done.failed.is_empty(), "{:?}", done.failed);
        assert_eq!((done.projects.len(), done.tasks.len()), (1, 1));
    }

    #[test]
    fn a_busy_project_does_not_push_out_the_conversation_of_another() {
        let desk = Desk::new();
        let (shop, docs) = (desk.repo("shop"), desk.repo("docs"));
        for i in 0..HISTORY_LIMIT {
            desk.session(&format!("busy-{i}"), &shop, 2000 + i as u64, Some("Export orders"));
        }
        desk.session("only", &docs, 1000, Some("Tidy up"));
        desk.orca(json!([{"path": shop}, {"path": docs}]));
        let scan = desk.scan();
        let ids = |p: &OrcaScanProject| p.sessions.iter().map(|s| s.session.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&scan.projects[0]), [format!("busy-{}", HISTORY_LIMIT - 1)]);
        assert_eq!(ids(&scan.projects[1]), ["only"]);
    }

    /// A worktree moved away without telling git, and another repository where it was.
    #[test]
    fn another_repository_in_a_worktrees_place_is_not_its_projects() {
        let desk = Desk::new();
        let shop = desk.repo("shop");
        let tax = desk.tree(&shop, "tax");
        fs::rename(&tax, desk.at("tax-moved")).unwrap();
        desk.repo("orca/workspaces/tax");
        desk.session("other", &tax, 1000, Some("Something else"));
        desk.orca(json!([{"path": shop}]));
        let (projects, mut sessions) = picks(&desk.scan());
        assert!(sessions.is_empty(), "{sessions:?}");

        // Changed after it was listed: not in a project of its own either, which nobody chose.
        let kind = AgentKind("codex".into());
        sessions.push(OrcaPick { project: shop.clone(), folder: tax, kind, session: "other".into() });
        let done = orca_import(&desk.engine, &projects, &sessions).unwrap();
        assert_eq!((done.projects.len(), done.tasks.len(), done.failed.len()), (1, 0, 1));
        assert_eq!(lock(&desk.engine).state().projects.len(), 1);
    }

    /// Orca opens a project through a link, too: one to the whole drive is as much as the drive.
    #[test]
    fn a_link_to_the_whole_drive_is_not_added() {
        let desk = Desk::new();
        let link = desk.at("everything");
        std::os::unix::fs::symlink("/", &link).unwrap();
        desk.orca(json!([{"path": link, "kind": "folder"}]));
        assert!(matches!(desk.scan().projects[0].problem, Some(UserError::ProjectTooBroad { .. })));
    }

    #[test]
    fn moving_over_runs_nothing_slow_under_the_lock() {
        let desk = Desk::new();
        let shop = desk.repo("shop");
        let tax = desk.tree(&shop, "tax");
        desk.session("last", &shop, 2000, Some("Export orders"));
        desk.session("tax-1", &tax, 3000, Some("Fix tax"));
        desk.orca(json!([{"path": shop, "worktreeBaseRef": duolo_git::current_branch(&shop).unwrap()}]));
        let before = crate::held::slow_calls();
        let (projects, sessions) = picks(&desk.scan());
        let done = orca_import(&desk.engine, &projects, &sessions).unwrap();
        assert_eq!((done.projects.len(), done.tasks.len()), (1, 2));
        assert_eq!(crate::held::slow_calls() - before, 0);
    }

    #[test]
    fn goes_on_with_the_account_orca_uses() {
        let account = |dir: &str| Account { dir: Some(dir.into()), source: AccountSource::App(orca::NAME.into()) };
        let accounts = [account("/data/orca/profiles/a-1/home"), account("/data/orca/profiles/a-10/home")];
        assert_eq!(account_named(&accounts, "a-10"), Some(&accounts[1]));
        assert_eq!(account_named(&accounts, "a-2"), None);
        // Every agent whose accounts in Orca Duolo knows says which one is in use.
        let desk = Desk::new();
        let agents = lock(&desk.engine).available_agents();
        let named: Vec<_> = agents.iter().filter_map(|p| p.import_choice(orca::NAME)).collect();
        assert_eq!(named.len(), 2, "{named:?}");
    }

    /// Orca's Codex accounts told not to share have conversations of their own: the last one of a checkout may be in any
    /// of them, or in the default account's. One Orca linked to the default folder, as it does otherwise, shares them.
    #[test]
    fn a_conversation_goes_on_with_the_account_it_is_in() {
        let desk = Desk::new();
        let (shop, docs, api) = (desk.repo("shop"), desk.repo("docs"), desk.repo("api"));
        // Codex with Orca's folder, and its own, in the test's.
        let manifest = include_str!("../../../duolo-agent/agents/codex/agent.toml");
        let orca_data = desk.at("orca").display().to_string();
        let manifest = ["~/Library/Application Support/orca", "~/.config/orca"]
            .iter()
            .fold(manifest.to_string(), |text, dir| text.replace(dir, &orca_data));
        let agent = desk.at("home/agents/codex");
        fs::create_dir_all(&agent).unwrap();
        fs::write(agent.join("agent.toml"), manifest).unwrap();
        let into = |account: &str, id: &str| {
            let day = desk.at("orca/codex-accounts").join(account).join("home/sessions/2021/02/03");
            fs::create_dir_all(&day).unwrap();
            let name = format!("rollout-2021-{id}.jsonl");
            fs::rename(desk.at(".codex/sessions/2021/02/03").join(&name), day.join(&name)).unwrap();
        };
        desk.session("before-orca", &shop, 200, Some("Said in Codex itself"));
        desk.session("then-a", &docs, 300, Some("Said with the account used before"));
        desk.session("then-b", &docs, 250, Some("Older, with the one in use"));
        desk.session("now-b", &api, 100, Some("Said with the one in use"));
        into("a", "then-a");
        into("b", "then-b");
        into("b", "now-b");
        let settings = json!({"agent_env": {"codex": {"CODEX_HOME": desk.at(".codex")}}});
        fs::write(desk.at("home/settings.json"), settings.to_string()).unwrap();
        // Only the user's own home has other apps' accounts: this test asks about Codex alone, whose folders are its own.
        let mut engine = Engine::open(Paths::at(desk.at("home"))).unwrap();
        engine.live.home = Home::User;
        *lock(&desk.engine) = engine;
        let codex = AgentKind("codex".into());
        let account = |name: &str| desk.at("orca/codex-accounts").join(name).join("home").display().to_string();
        let linked = desk.at("orca/codex-accounts/c/home");
        fs::create_dir_all(&linked).unwrap();
        for name in ["sessions", "archived_sessions"] {
            fs::create_dir_all(desk.at(".codex").join(name)).unwrap();
            std::os::unix::fs::symlink(desk.at(".codex").join(name), linked.join(name)).unwrap();
        }
        let known: Vec<_> = readers(&desk.engine, &codex).unwrap();
        assert_eq!(known.len(), 3, "the default one, for the linked one too, and Orca's two others");

        let (found, _) = everywhere(&known, &Vec::new, &|_| true, HISTORY_LIMIT).unwrap();
        let ids: Vec<_> = found.iter().map(|(_, session)| session.id.as_str()).collect();
        assert_eq!(ids, ["then-a", "then-b", "before-orca", "now-b"], "newest first, whichever account");

        // New to Duolo, Codex starts with the account Orca uses; once it has tasks here, it stays as it is.
        let b = lock(&desk.engine).account_at(&codex, &account("b")).unwrap();
        assert!(starts_with_orcas(&lock(&desk.engine), &codex));
        choose_accounts(&desk.engine, &[(codex.clone(), b)]);
        let import = |folder: &Path, id: &str| import_session(&desk.engine, None, folder, &codex, id).unwrap();
        let tasks = [import(&shop, "before-orca"), import(&docs, "then-a"), import(&api, "now-b")];
        assert!(!starts_with_orcas(&lock(&desk.engine), &codex));
        let mut engine = lock(&desk.engine);
        let next = tasks.map(|task| engine.next_writer_account(task).unwrap());
        assert_eq!(next, [String::new(), account("a"), account("b")]);
        // Only where new tasks use another one is it the task's own: that one is waited for when it runs out.
        let own = tasks.map(|task| engine.state().task(task).unwrap().account.is_some());
        assert_eq!(own, [true, true, false]);
        // Switched all the same, it can't open the conversation: a new one, told what was done.
        let key = engine.writer_key(tasks[2]).unwrap();
        assert!(engine.leaves_for(key, &Account::default_account()));
        assert!(!engine.leaves_for(key, &engine.account_at(&codex, &account("b")).unwrap()));
        // One in the default account, where nothing is noted, neither: only its own folder has it. Nor the other way.
        let key = engine.writer_key(tasks[0]).unwrap();
        let (default, b) = (Account::default_account(), engine.account_at(&codex, &account("b")).unwrap());
        assert_eq!(engine.state().task(tasks[0]).unwrap().agents[0].session_account, None);
        assert!(engine.leaves_for(key, &b) && !engine.leaves_for(key, &default));
        let change = engine.session_change(key, false, &b);
        assert!(change.leave && change.handoff.is_some() && change.account == Some(account("b")));
        // The linked one goes on with it, and back.
        let c = engine.account_at(&codex, &account("c")).unwrap();
        for (from, to) in [(&default, &c), (&c, &default)] {
            engine.use_account(key, from.clone());
            assert!(!engine.leaves_for(key, to));
            let change = engine.session_change(key, false, to);
            assert!(!change.leave && change.account.is_none() && change.handoff.is_none());
        }
        // Run by one that keeps its own, with nothing noted (from before Duolo did): told what was done there.
        engine.use_account(key, b.clone());
        assert!(engine.leaves_for(key, &default) && !engine.leaves_for(key, &b));
        let change = engine.session_change(key, false, &default);
        assert!(change.leave && change.handoff.is_some() && change.account == Some(String::new()));
        drop(engine);
        // The earlier ones are where the dialog says: in the history.
        let listed = crate::ops::session_history(&desk.engine, None, &codex, false).unwrap();
        assert!(listed.rows.iter().any(|row| row.session.id == "then-b"));
    }
}

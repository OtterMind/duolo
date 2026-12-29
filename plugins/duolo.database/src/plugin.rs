//! The plugin's code: commands for its panel (the SQL editor) and tools for agents (docs/plugin-database.md).
//!
//! Connections live in the plugin's storage, in one library for the whole app; each names the projects it is
//! linked to, and only their tasks may be granted it. Passwords are secrets, keyed by the
//! connection and a hash of its target, so a hand-edited connection never sends a saved password to another
//! server. Which tasks may use a connection are grants: `read`, `ask` or `write`, the project's default and each
//! task's own setting, kept by Duolo.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use duolo_plugin_api::protocol::{
    method, CommandRunParams, ErrorCode, GrantInheritParams, GrantSetParams, GrantsGetParams, InitializeResult,
    LogLevel::{Info, Warn},
    ProjectGrants, SecretSetParams, SecretValue, StorageKey, StorageKeys, StorageSetParams, StorageValue,
    ToolCallParams,
};
use duolo_plugin_api::{HostApi, HostApiExt, Job, NativeEntry, NativePlugin, PluginError, TaskId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::detect::detect;
use crate::model::{Access, Action, Connection, Operation, Protocol, Secrets, Target, DRIVERS};

pub const PLUGIN_ID: &str = "duolo.database";

/// Storage keys: the library of connections, and a project's connections from before the library (read until the
/// library is first saved, and left for older versions).
const LIBRARY: &str = "library";
const CONNECTIONS: &str = "connections/";
/// Statements kept in the history, across connections.
const HISTORY: usize = 100;
/// How many of them keep what an agent read, for the analysis page and the chat.
const SNAPSHOTS: usize = 32;

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry {
        id: PLUGIN_ID.into(),
        manifest: None,
        make: Arc::new(|| Box::new(Database::default())),
        own_process: true,
    }
}

/// One statement run on a connection, for the history tab.
#[derive(Debug, Clone, Serialize)]
pub struct Record {
    id: String,
    task: Option<TaskId>,
    #[serde(skip)]
    target: String,
    #[serde(skip)]
    result: Option<Arc<crate::Output>>,
    complete: bool,
    parameterized: bool,
    action: Action,
    sql: String,
    success: bool,
    time: u64,
    /// The same moment in milliseconds, as Duolo's events tell theirs: it places the result in the conversation.
    at: u64,
    #[serde(flatten)]
    about: About,
}

/// What an agent says its query is for, shown with the result.
#[derive(Debug, Clone, Default, Serialize)]
struct About {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    /// The column of a chart's values.
    #[serde(skip_serializing_if = "Option::is_none")]
    measure: Option<String>,
}

impl About {
    fn of(args: &Value) -> Self {
        let text = |key: &str| {
            let short: String = args[key].as_str()?.trim().chars().take(120).collect();
            (!short.is_empty()).then_some(short)
        };
        Self { title: text("title"), measure: text("measure") }
    }
}

/// A connection as the panel shows it: with the project's default for its tasks.
#[derive(Debug, Serialize)]
struct ConnectionView {
    #[serde(flatten)]
    connection: Connection,
    default_access: Option<Access>,
    /// Whether it connected the last time it was tried in this run of Duolo; `None` before that.
    ok: Option<bool>,
}

/// A connection in the library, as the app-wide window shows it: with each linked project's default for its
/// tasks.
#[derive(Debug, Serialize)]
struct LibraryView {
    #[serde(flatten)]
    connection: Connection,
    ok: Option<bool>,
    defaults: BTreeMap<String, Option<Access>>,
}

/// A task of the project and what it may do with one connection; `overridden` when set on the task.
#[derive(Debug, Serialize)]
struct GrantView {
    task: TaskId,
    access: Option<Access>,
    overridden: bool,
    /// Statements the task's agent ran on the connection since Duolo started, and when the last one ran.
    used: usize,
    last: Option<u64>,
}

mod activity;
mod proposals;
use activity::Requests;
use proposals::Proposals;

#[derive(Default)]
struct Database {
    requests: Requests,
    proposals: Proposals,
    host: Option<Arc<dyn HostApi>>,
    /// Shared with the statements running as jobs.
    history: Arc<Mutex<VecDeque<(String, Record)>>>,
    /// Connection id → whether it connected the last time; shared with the jobs.
    status: Arc<Mutex<HashMap<String, bool>>>,
}

/// As Duolo's events tell the time.
fn now_ms() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn failed(err: impl std::fmt::Display) -> PluginError {
    PluginError::new(ErrorCode::CommandFailed, err.to_string())
}

/// A refusal in the user's language: it reaches the panel or the agent as it is.
fn refused(why: crate::Refusal) -> PluginError {
    PluginError::new(ErrorCode::CommandFailed, why.0)
}

fn to_value(value: impl Serialize) -> Result<Value, PluginError> {
    serde_json::to_value(value).map_err(failed)
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, PluginError> {
    serde_json::from_value(value).map_err(|e| PluginError::new(ErrorCode::InvalidParams, e.to_string()))
}

fn level(access: Option<Access>) -> Option<String> {
    access.map(|a| serde_json::to_value(a).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default())
}

fn access(level: Option<&String>) -> Option<Access> {
    level.and_then(|l| serde_json::from_value(Value::String(l.clone())).ok())
}

/// The password's entry in the credential store: the connection and a hash of its target, so a hand-edited
/// connection never sends a saved password to another server.
fn secret_key(c: &Connection) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(serde_json::to_vec(&c.target).unwrap_or_default());
    format!("{}-{hash:x}", c.id)
}

/// The entry of what signs in to its SSH server.
fn ssh_key(c: &Connection) -> String {
    format!("{}-ssh", secret_key(c))
}

/// Not the project's default: no grant set on a task means "as the project".
fn task_access(grants: &ProjectGrants, task: TaskId, id: &str) -> (Option<Access>, bool) {
    let own = grants.tasks.iter().find(|t| t.task == task).and_then(|t| t.grants.get(id));
    match own {
        Some(level) => (access(level.as_ref()), true),
        None => (access(grants.defaults.get(id)), false),
    }
}

#[derive(Deserialize)]
struct ConnectionArgs {
    project: String,
    id: String,
}

/// A connection in the library, for the user's own window: linked to a project or not.
#[derive(Deserialize)]
struct IdArgs {
    id: String,
}

impl Database {
    fn host(&self) -> Result<&Arc<dyn HostApi>, PluginError> {
        self.host.as_ref().ok_or_else(|| failed("not started"))
    }

    /// A missing key reads as empty. A value that can't be read is an error, not empty: saving over it would lose
    /// what it holds (every connection, for the library).
    fn storage_get<T: DeserializeOwned + Default>(&self, key: &str) -> Result<T, PluginError> {
        let value: StorageValue = self.host()?.call_as(method::STORAGE_GET, StorageKey { key: key.into() })?;
        if value.value.is_null() {
            return Ok(T::default());
        }
        serde_json::from_value(value.value).map_err(|e| failed(format!("reading {key}: {e}")))
    }

    fn storage_set(&self, key: &str, value: impl Serialize) -> Result<(), PluginError> {
        let value = serde_json::to_value(value).map_err(failed)?;
        self.host()?.call(method::STORAGE_SET, json!(StorageSetParams { key: key.into(), value })).map(|_| ())
    }

    /// Every connection the user saved, linked to projects or not.
    ///
    /// Before the library, each project's connections were under a key of its own. Until the library is first
    /// saved, it is read from those, each linked to its project: the first save holds them all, so nothing is
    /// moved in steps that could stop halfway, and a connection deleted after that never comes back from them.
    /// A connection keeps its id, so its password, saved queries and grants stay its own.
    fn library(&self) -> Result<Vec<Connection>, PluginError> {
        match self.stored_library()? {
            Some(library) => Ok(library),
            None => self.old_library(),
        }
    }

    /// The library as saved; `None` before its first save.
    fn stored_library(&self) -> Result<Option<Vec<Connection>>, PluginError> {
        let stored: StorageValue = self.host()?.call_as(method::STORAGE_GET, StorageKey { key: LIBRARY.into() })?;
        if stored.value.is_null() {
            return Ok(None);
        }
        serde_json::from_value(stored.value).map(Some).map_err(|e| failed(format!("reading {LIBRARY}: {e}")))
    }

    /// The connections kept per project before the library, each linked to its project. A project's key that
    /// can't be read is left as it is and skipped (logged), not keeping the other projects' from the library.
    fn old_library(&self) -> Result<Vec<Connection>, PluginError> {
        let keys: StorageKeys = self.host()?.call_as(method::STORAGE_KEYS, Value::Null)?;
        let mut projects: Vec<&str> = keys.keys.iter().filter_map(|k| k.strip_prefix(CONNECTIONS)).collect();
        projects.sort();
        let mut library: Vec<Connection> = Vec::new();
        for project in projects {
            let old = match self.storage_get::<Vec<Connection>>(&format!("{CONNECTIONS}{project}")) {
                Ok(old) => old,
                Err(err) => {
                    let message = format!("skipping the connections of {project}: {}", err.message);
                    self.host()?.log(Warn, &message);
                    continue;
                }
            };
            for mut c in old {
                match library.iter_mut().find(|saved| saved.id == c.id) {
                    Some(saved) if saved.projects.iter().any(|p| p == project) => {}
                    Some(saved) => saved.projects.push(project.into()),
                    None => {
                        c.projects = vec![project.into()];
                        library.push(c);
                    }
                }
            }
        }
        Ok(library)
    }

    fn save_library(&self, connections: &[Connection]) -> Result<(), PluginError> {
        self.storage_set(LIBRARY, connections)
    }

    /// The connections linked to a project: those its tasks may be granted.
    fn connections(&self, project: &str) -> Result<Vec<Connection>, PluginError> {
        Ok(self.library()?.into_iter().filter(|c| c.projects.iter().any(|p| p == project)).collect())
    }

    fn connection(&self, project: &str, id: &str) -> Result<Connection, PluginError> {
        let found = self.connections(project)?.into_iter().find(|c| c.id == id);
        found.ok_or_else(|| refused(crate::Refusal::access()))
    }

    /// A connection in the library, linked or not: for the user's own window, never for an agent.
    fn saved(&self, id: &str) -> Result<Connection, PluginError> {
        let found = self.library()?.into_iter().find(|c| c.id == id);
        found.ok_or_else(|| refused(crate::Refusal::access()))
    }

    /// The project's tasks: a connection linked to several projects has requests from the tasks of each.
    fn project_tasks(&self, project: &str) -> Result<Vec<TaskId>, PluginError> {
        let overview = self.host()?.overview()?;
        Ok(overview.tasks.iter().filter(|t| t.project == project).map(|t| t.id).collect())
    }

    /// Takes every grant of one project on a connection back: its default and its tasks' own settings.
    fn revoke(&self, project: &str, id: &str) -> Result<(), PluginError> {
        let grants = self.grants(project)?;
        if grants.defaults.contains_key(id) {
            self.set_grant(project, None, id, None)?;
        }
        for task in grants.tasks.iter().filter(|t| t.grants.contains_key(id)) {
            let params = GrantInheritParams { task: task.task, resource: id.into() };
            self.host()?.call(method::GRANTS_INHERIT, json!(params))?;
        }
        Ok(())
    }

    fn grants(&self, project: &str) -> Result<ProjectGrants, PluginError> {
        self.host()?.call_as(method::GRANTS_GET, GrantsGetParams { project: project.into() })
    }

    fn set_grant(
        &self,
        project: &str,
        task: Option<TaskId>,
        id: &str,
        access: Option<Access>,
    ) -> Result<(), PluginError> {
        let params = GrantSetParams { project: project.into(), task, resource: id.into(), level: level(access) };
        self.host()?.call(method::GRANTS_SET, json!(params)).map(|_| ())
    }

    #[cfg(test)]
    fn password(&self, c: &Connection) -> Result<String, PluginError> {
        secrets(self.host()?.as_ref(), c).map(|s| s.password)
    }

    // Process one membership change on the plugin dispatcher, never a whole list from the UI.
    fn set_saved_query(&self, args: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Change {
            id: String,
            sql: String,
            saved: bool,
        }
        let Change { id, sql, saved } = parse(args)?;
        self.saved(&id)?;
        let key = format!("saved/{id}");
        let mut queries: Vec<String> = self.storage_get(&key)?;
        if queries.contains(&sql) != saved {
            if saved {
                queries.insert(0, sql);
            } else {
                queries.retain(|s| s != &sql);
            }
            self.storage_set(&key, queries)?;
        }
        Ok(Value::Null)
    }

    fn forget_queries(&self, c: &Connection) -> Result<(), PluginError> {
        let key = format!("saved/{}", c.id);
        self.host()?.call(method::STORAGE_DELETE, json!(StorageKey { key })).map(|_| ())
    }

    /// Deletes the saved password.
    fn forget_password(&self, c: &Connection) -> Result<(), PluginError> {
        if c.target.needs_password() {
            self.host()?.call(method::SECRETS_DELETE, json!(StorageKey { key: secret_key(c) }))?;
        }
        if c.target.ssh().is_some() {
            self.host()?.call(method::SECRETS_DELETE, json!(StorageKey { key: ssh_key(c) }))?;
        }
        Ok(())
    }

    fn save_secrets(&self, c: &Connection, secrets: Secrets) -> Result<(), PluginError> {
        if c.target.needs_password() {
            let params = SecretSetParams { key: secret_key(c), value: secrets.password };
            self.host()?.call(method::SECRETS_SET, json!(params))?;
        }
        if c.target.ssh().is_some() && !secrets.ssh.is_empty() {
            let params = SecretSetParams { key: ssh_key(c), value: secrets.ssh };
            self.host()?.call(method::SECRETS_SET, json!(params))?;
        }
        Ok(())
    }

    /// Runs one statement and keeps it in the history, as a job: a statement may take seconds, and the
    /// panel and other agents' statements don't wait behind it.
    fn execute(
        &self,
        c: Connection,
        task: Option<TaskId>,
        op: Operation,
        access: Access,
        record_id: Option<String>,
        about: About,
    ) -> Result<Job, PluginError> {
        let (host, history, status) = (self.host()?.clone(), self.history.clone(), self.status.clone());
        // Duolo has been waiting since then, also while the password is read.
        let asked = duolo_plugin_api::native::asked();
        Ok(Box::new(move || {
            let who = if task.is_some() { "an agent's" } else { "the user's" };
            let what = match op.action {
                Action::Schema => "table list",
                Action::Query => "query",
                Action::Execute => "change",
            };
            let result = secrets(host.as_ref(), &c)
                .inspect_err(|err| {
                    host.log(Warn, &format!("reading the password of {}: {}", about_target(&c), err.message));
                })
                .and_then(|secrets| {
                    let ran = crate::traced(&c, &secrets, &op, access, asked);
                    let steps = &ran.steps;
                    // Its kind only: the server's words may quote the statement or the data.
                    if let Some(cause) = &ran.cause {
                        let text = format!("{who} {what} on {} failed: {cause} [{steps}]", about_target(&c));
                        host.log(Warn, &text);
                        // A slow or refused statement is the user's own; an answer the driver can't read isn't.
                        if matches!(kind_of(cause), Kind::Ours(kind) if kind != TIMED_OUT) {
                            record("statement", &c, cause);
                        }
                    }
                    ran.result.map_err(told)
                });
            let result = result.map(Arc::new);
            let Some(record_id) = record_id else {
                return to_value(result?.as_ref());
            };
            let sql: String = op.sql.chars().take(2048).collect();
            let record = Record {
                id: record_id,
                target: secret_key(&c),
                complete: sql.len() == op.sql.len(),
                parameterized: !op.params.is_empty(),
                result: if task.is_some() && op.action != Action::Schema {
                    result.as_ref().ok().cloned()
                } else {
                    None
                },
                task,
                action: op.action,
                sql,
                success: result.is_ok(),
                time: duolo_core::text::now_secs(),
                at: now_ms(),
                about,
            };
            let mut history = history.lock().unwrap_or_else(|p| p.into_inner());
            history.push_back((c.id.clone(), record));
            if history.len() > HISTORY {
                history.pop_front();
            }
            // The activity list stays cheap. Keep only a few snapshots, never the editor's rows.
            for (_, old) in history.iter_mut().rev().filter(|(_, r)| r.result.is_some()).skip(SNAPSHOTS) {
                old.result = None;
            }
            drop(history);
            if result.is_ok() {
                status.lock().unwrap_or_else(|p| p.into_inner()).insert(c.id.clone(), true);
            }
            to_value(result?.as_ref())
        }))
    }

    /// The panel's `run`: the user's own editor, everything the connection allows.
    fn run_statement(&self, args: Value) -> Result<Job, PluginError> {
        #[derive(Deserialize)]
        struct Run {
            id: String,
            operation: Operation,
        }
        // The editor omits the offset for a fresh query. The pager always sends it, even for page one.
        let has_offset = args["operation"].get("offset").is_some();
        let Run { id, operation } = parse(args)?;
        let c = self.saved(&id)?;
        let browsing = operation.action == Action::Query && (has_offset || operation.cell.is_some());
        self.execute(
            c,
            None,
            operation,
            Access::Write,
            (!browsing).then(|| uuid::Uuid::new_v4().to_string()),
            About::default(),
        )
    }

    /// An agent's `db_describe`, `db_query` or `db_execute`; `None` for another tool.
    fn tool_statement(&mut self, params: &ToolCallParams, worker: bool) -> Option<Result<Job, PluginError>> {
        let action = match params.tool.as_str() {
            "db_describe" => Action::Schema,
            "db_query" => Action::Query,
            "db_execute" => Action::Execute,
            _ => return None,
        };
        let grant = self.granted(params);
        // The actor can enqueue approvals immediately, even when all SQL workers are occupied.
        if worker && action == Action::Execute && matches!(grant, Ok((_, Access::Ask))) {
            return None;
        }
        let prepared = grant.and_then(|(c, access)| {
            let args = &params.arguments;
            let text = |key: &str| args[key].as_str().map(str::to_string);
            let op = Operation {
                action,
                // A query's pages are for people: an agent narrows its query instead.
                offset: args
                    .get("offset")
                    .filter(|_| action == Action::Schema)
                    .map(|v| parse(v.clone()))
                    .transpose()?
                    .unwrap_or_default(),
                cell: None,
                search: text("search").unwrap_or_default(),
                table: text("table"),
                schema: text("schema"),
                sql: text("sql").unwrap_or_default(),
                params: args["params"].as_array().cloned().unwrap_or_default(),
            };
            if access == Access::Ask && action == Action::Execute {
                let pending = self.requests.enqueue(params.task, Some(&c), None, String::new(), Some(op))?;
                return Ok(Box::new(move || Ok(pending)) as Job);
            }
            self.execute(c, Some(params.task), op, access, Some(uuid::Uuid::new_v4().to_string()), About::of(args))
        });
        Some(prepared)
    }

    /// Saves the library the first time, from the connections kept per project before it (`library`), so they
    /// aren't read from every project's key each time; should that fail, the next save holds them all the same.
    /// Then drops the links to projects that are gone; the connections stay in the library, passwords included.
    /// No links are dropped without the list of projects (Duolo could not read its state): no list is not "no
    /// projects". Duolo hands its state to built-in plugins only (`legacy/state`), the one place with the list.
    fn tidy(&self) -> Result<(), PluginError> {
        let stored = self.stored_library()?;
        let first = stored.is_none();
        let mut library = match stored {
            Some(library) => library,
            None => self.old_library()?,
        };
        let before = library.clone();
        let state = self.host()?.call(method::LEGACY_STATE, Value::Null)?;
        if let Some(projects) = state.get("projects").and_then(Value::as_array) {
            let known: Vec<&str> = projects.iter().filter_map(|p| p["id"].as_str()).collect();
            for c in &mut library {
                c.projects.retain(|p| known.contains(&p.as_str()));
            }
        }
        if first || library != before {
            self.save_library(&library)?;
        }
        Ok(())
    }

    fn add(&self, args: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Add {
            /// The projects to link it to; none keeps it for the user's own queries.
            #[serde(default)]
            projects: Vec<String>,
            name: String,
            target: Target,
            password: String,
            #[serde(default)]
            ssh_password: String,
        }
        let Add { projects, name, target, password, ssh_password } = parse(args)?;
        let secrets = Secrets { password, ssh: ssh_password };
        let name = match name.trim() {
            "" => default_name(&target),
            name => name.to_owned(),
        };
        let c = Connection { id: uuid::Uuid::new_v4().to_string(), name, target, projects };
        // Saved only after it connects; the password is taken back when saving the connection fails. The library is
        // read first: failing to read it after saving the password would leave one no connection has.
        self.check(&c, &secrets)?;
        let mut library = self.library()?;
        library.push(c.clone());
        if let Err(err) = self.save_secrets(&c, secrets).and_then(|()| self.save_library(&library)) {
            self.host()?.log(Warn, &format!("saving {}: {}", about_target(&c), err.message));
            let _ = self.forget_password(&c);
            return Err(err);
        }
        Ok(json!(c.id))
    }

    /// A grant is tied to one target. Retargeting rotates the resource id before publication,
    /// so even a cached list of grants cannot authorize the new endpoint.
    fn update(&mut self, args: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Update {
            id: String,
            name: String,
            target: Target,
            #[serde(default)]
            password: String,
            #[serde(default)]
            ssh_password: String,
        }
        let Update { id, name, target, password, ssh_password } = parse(args)?;
        let typed = Secrets { password, ssh: ssh_password };
        let old = self.saved(&id)?;
        let name = match name.trim() {
            "" => default_name(&target),
            name => name.to_owned(),
        };
        let moved = old.target != target;
        let id = if moved { uuid::Uuid::new_v4().to_string() } else { id };
        let c = Connection { id, name, target, projects: old.projects.clone() };
        let secrets = self.resolve_secrets(Some(&old), &c.target, typed)?;
        self.check(&c, &secrets)?;
        // Read before saving the password, as in `add`.
        let library: Vec<Connection> =
            self.library()?.into_iter().map(|saved| if saved.id == old.id { c.clone() } else { saved }).collect();
        if let Err(err) = self.save_secrets(&c, secrets).and_then(|()| self.save_library(&library)) {
            self.host()?.log(Warn, &format!("saving {}: {}", about_target(&c), err.message));
            // Unmoved, these are the ones the saved connection uses.
            if moved {
                let _ = self.forget_password(&c);
            }
            return Err(err);
        }
        if moved {
            self.retire(&old)?;
        }
        Ok(json!(c.id))
    }

    /// What to connect with: what was typed, or else what is saved of the connection being edited, but each only for
    /// the same server and account.
    fn resolve_secrets(
        &self,
        old: Option<&Connection>,
        target: &Target,
        typed: Secrets,
    ) -> Result<Secrets, PluginError> {
        if !target.needs_password() {
            return Ok(Secrets::default());
        }
        let Some(old) = old else { return Ok(typed) };
        let password = if !typed.password.is_empty() {
            typed.password
        } else if same_account(&old.target, target) {
            secrets(self.host()?.as_ref(), old)?.password
        } else {
            return Err(refused(crate::Refusal(duolo_core::t("db.error.passwordNeeded"))));
        };
        // Signing in to the SSH server may need none, so one left out for another server is not an error here.
        let ssh = if typed.ssh.is_empty() && target.ssh().is_some() && same_ssh(&old.target, target) {
            // By itself: the database password may be the one that is gone.
            saved_secret(self.host()?.as_ref(), ssh_key(old))?.unwrap_or_default()
        } else {
            typed.ssh
        };
        Ok(Secrets { password, ssh })
    }

    /// Connects once, remembers whether it worked, and says what it reached: the server's version and how
    /// many tables it has.
    fn check(&self, c: &Connection, secrets: &Secrets) -> Result<Value, PluginError> {
        let result = check(self.host()?, c, secrets);
        self.status.lock().unwrap_or_else(|p| p.into_inner()).insert(c.id.clone(), result.is_ok());
        result
    }

    /// The panel's "Test connection": a connection being added (no `id`) or edited, nothing saved. A job:
    /// connecting may take seconds.
    fn test(&self, args: Value) -> Result<Job, PluginError> {
        #[derive(Deserialize)]
        struct Test {
            #[serde(default)]
            id: Option<String>,
            target: Target,
            #[serde(default)]
            password: String,
            #[serde(default)]
            ssh_password: String,
        }
        let Test { id, target, password, ssh_password } = parse(args)?;
        let typed = Secrets { password, ssh: ssh_password };
        let old = id.map(|id| self.saved(&id)).transpose()?;
        let secrets = self.resolve_secrets(old.as_ref(), &target, typed)?;
        let id = old.map(|c| c.id).unwrap_or_default();
        let c = Connection { id, name: String::new(), target, projects: Vec::new() };
        let (host, status) = (self.host()?.clone(), self.status.clone());
        Ok(Box::new(move || {
            let result = check(&host, &c, &secrets);
            // Only a saved connection has a status; a new one is not in the list yet.
            if !c.id.is_empty() {
                status.lock().unwrap_or_else(|p| p.into_inner()).insert(c.id.clone(), result.is_ok());
            }
            result
        }))
    }

    /// Whether the client library of `kind`'s maker is there (loading it takes a moment, hence a job), and an
    /// install's progress.
    fn client(&self, args: Value) -> Result<Job, PluginError> {
        let client = client_of(&args)?;
        Ok(Box::new(|| Ok(client.status())))
    }

    /// Starts installing that client library, or uses a folder that has one; answers with [`Self::client`].
    fn install_client(&self, args: Value) -> Result<Job, PluginError> {
        let client = client_of(&args)?;
        let source: crate::client::Source = parse(args)?;
        let host = self.host()?.clone();
        Ok(Box::new(move || {
            let started = client.install(source).map_err(|e| failed(format!("{e:#}")))?;
            // Duolo stops a plugin it hears nothing from for a few minutes, and the download with it: with the panel
            // closed, nobody asks how far it is.
            std::thread::spawn(move || {
                while client.installing() {
                    let text = format!("installing the client of {}", client.name());
                    host.log(Info, &text);
                    std::thread::sleep(Duration::from_secs(60));
                }
            });
            Ok(started)
        }))
    }

    /// Deletes a connection from the library: its links, grants, password and saved queries with it.
    fn delete(&mut self, id: &str) -> Result<(), PluginError> {
        let c = self.saved(id)?;
        let left: Vec<Connection> = self.library()?.into_iter().filter(|c| c.id != id).collect();
        self.save_library(&left)?;
        for project in &c.projects {
            if !left.iter().any(|c| c.projects.contains(project)) {
                self.requests.remove_unbound(project);
            }
        }
        self.retire(&c)
    }

    /// Links a connection in the library to a project. Its tasks get nothing until granted, as with a new
    /// connection.
    fn link(&self, project: &str, id: &str) -> Result<(), PluginError> {
        self.saved(id)?;
        let mut library = self.library()?;
        if let Some(c) = library.iter_mut().find(|c| c.id == id && !c.projects.iter().any(|p| p == project)) {
            // Also refuses a project Duolo can't keep grants for (gone, or on another host). A grant left from an
            // earlier link that failed halfway goes: linking again starts from no access.
            self.revoke(project, id)?;
            c.projects.push(project.into());
            self.save_library(&library)?;
        }
        Ok(())
    }

    /// Takes a connection out of a project: its tasks lose it, grants and pending requests included. The
    /// connection stays in the library, and in the other projects.
    fn unlink(&mut self, project: &str, id: &str) -> Result<(), PluginError> {
        self.connection(project, id)?;
        let mut library = self.library()?;
        for c in library.iter_mut().filter(|c| c.id == id) {
            c.projects.retain(|p| p != project);
        }
        // The link goes first: should saving fail, the grants are still there with it. Clearing them after is
        // only logged: a grant left over gives nothing, as agents reach only connections linked to their project
        // and linking again starts from no access.
        self.save_library(&library)?;
        match self.project_tasks(project) {
            Ok(tasks) => self.requests.invalidate(id, |owner| tasks.contains(&owner)),
            Err(_) => self.requests.invalidate(id, |_| true),
        }
        if !library.iter().any(|c| c.projects.iter().any(|p| p == project)) {
            self.requests.remove_unbound(project);
        }
        if let Err(err) = self.revoke(project, id) {
            let message = format!("clearing the grants to {id} in {project}: {}", err.message);
            self.host()?.log(Warn, &message);
        }
        Ok(())
    }

    /// Forgets what belongs to a connection that is gone or moved to another server: in every project it was
    /// linked to.
    fn retire(&mut self, c: &Connection) -> Result<(), PluginError> {
        let id = c.id.as_str();
        self.requests.invalidate(id, |_| true);
        self.history.lock().unwrap_or_else(|p| p.into_inner()).retain(|(k, _)| k != id);
        self.status.lock().unwrap_or_else(|p| p.into_inner()).remove(id);
        // Clean-up after the change is saved, so it never fails it (the window would keep an id that is gone) and
        // one step failing doesn't skip the rest: each is only logged. What is left is harmless: a password and
        // saved queries keyed by an id no connection has, and grants that give nothing, as agents only reach
        // connections linked to their project and linking again starts from no access.
        let warn = |what: &str, err: PluginError| {
            if let Ok(host) = self.host() {
                host.log(Warn, &format!("{what}: {}", err.message));
            }
        };
        if let Err(err) = self.forget_queries(c) {
            warn("forgetting saved queries", err);
        }
        if let Err(err) = self.forget_password(c) {
            warn("forgetting the password", err);
        }
        for project in &c.projects {
            if let Err(err) = self.revoke(project, id) {
                warn("revoking grants", err);
            }
        }
        Ok(())
    }

    /// Every task of the project and what it may do with the connection.
    fn grant_views(&self, project: &str, id: &str) -> Result<Vec<GrantView>, PluginError> {
        let target = secret_key(&self.connection(project, id)?);
        let grants = self.grants(project)?;
        let overview = self.host()?.overview()?;
        let history = self.history.lock().unwrap_or_else(|p| p.into_inner());
        Ok(overview
            .tasks
            .iter()
            .filter(|t| t.project == project)
            .map(|t| {
                let (access, overridden) = task_access(&grants, t.id, id);
                let runs = history.iter().filter(|(c, r)| c == id && r.target == target && r.task == Some(t.id));
                let (used, last) = runs.fold((0, None), |(n, _), (_, r)| (n + 1, Some(r.time)));
                GrantView { task: t.id, access, overridden, used, last }
            })
            .collect())
    }

    /// The connections a task's agent may be granted: those linked to its project. A grant is never enough on its
    /// own: one left after unlinking (a change racing it, a revoke that failed) gives nothing.
    fn reachable(&self, task: TaskId) -> Result<Vec<Connection>, PluginError> {
        let project = self.task_project(task)?;
        self.connections(&project)
    }

    /// The connection an agent's tool call names, among those the task may use.
    fn granted(&self, params: &ToolCallParams) -> Result<(Connection, Access), PluginError> {
        let id = params.arguments["connection"].as_str().unwrap_or_default();
        let mut matched = None;
        let mut ambiguous = false;
        for c in self.reachable(params.task)? {
            let Some(level) = access(params.grants.get(&c.id)) else { continue };
            if c.id == id {
                return Ok((c, level));
            }
            if c.name == id {
                ambiguous |= matched.is_some();
                matched = Some((c, level));
            }
        }
        if let Some(pair) = matched.filter(|_| !ambiguous) {
            return Ok(pair);
        }
        Err(refused(crate::Refusal::access()))
    }
}

/// A command's arguments: one JSON text, or none.
fn command_args(params: &CommandRunParams) -> Result<Value, PluginError> {
    match params.args.first() {
        Some(text) => serde_json::from_str(text).map_err(|e| PluginError::new(ErrorCode::InvalidParams, e.to_string())),
        None => Ok(json!({})),
    }
}

/// A job that answers with the error when preparing it failed.
fn as_job(prepared: Result<Job, PluginError>) -> Job {
    prepared.unwrap_or_else(|err| Box::new(move || Err(err)))
}

/// A connection's saved password, and what is saved for its SSH server.
fn saved_secret(host: &dyn HostApi, key: String) -> Result<Option<String>, PluginError> {
    host.call_as::<SecretValue>(method::SECRETS_GET, StorageKey { key }).map(|saved| saved.value)
}

fn secrets(host: &dyn HostApi, c: &Connection) -> Result<Secrets, PluginError> {
    if !c.target.needs_password() {
        return Ok(Secrets::default());
    }
    let get = |key| saved_secret(host, key);
    let password = get(secret_key(c))?.ok_or_else(|| refused(crate::Refusal::failed("no saved password")))?;
    let ssh = if c.target.ssh().is_some() { get(ssh_key(c))?.unwrap_or_default() } else { String::new() };
    Ok(Secrets { password, ssh })
}

/// The client library a kind of database needs, from `{"kind": …}`.
fn client_of(args: &Value) -> Result<&'static crate::client::Client, PluginError> {
    match args["kind"].as_str() {
        Some("oracle") => Ok(&crate::client::ORACLE),
        Some("db2") => Ok(&crate::client::DB2),
        Some("duckdb") => Ok(&crate::client::DUCKDB),
        kind => Err(failed(format!("no client library for {kind:?}"))),
    }
}

/// How long trying a connection may take in all. Saving one waits for it where the plugin answers Duolo, which takes the
/// plugin for hung and ends it after 30 seconds without a sign of life.
const CHECK: Duration = Duration::from_secs(24);

/// Connects and asks for the server's version and its tables: a connection is saved only when it works.
fn check(host: &Arc<dyn HostApi>, c: &Connection, secrets: &Secrets) -> Result<Value, PluginError> {
    let (host, c, secrets) = (host.clone(), c.clone(), secrets.clone());
    within(CHECK, move || {
        let mut notes = Vec::new();
        let result = reach(&host, &c, &secrets, &mut notes);
        let failed = result.is_err();
        // Apart, as it takes seconds the user needn't wait for.
        std::thread::spawn(move || {
            notes.into_iter().for_each(|note| note.tell(host.as_ref(), &c));
            // Behind a jump host only that one can tell.
            if let Target::Server(server) = &c.target {
                if failed && server.ssh.is_none() {
                    let found = crate::probe::probe(server);
                    host.log(Warn, &format!("reaching the {} server: {found}", server.driver.kind));
                }
            }
        });
        result
    })
}

/// A connection for the log: its kind and settings, not its name, address or account.
fn about_target(c: &Connection) -> String {
    match &c.target {
        Target::File { driver, .. } => driver.kind.into(),
        Target::Server(s) => format!(
            "{} ({}, port {}, TLS {}{})",
            s.driver.kind,
            crate::probe::host_kind(&s.host),
            s.port,
            if s.tls { "on" } else { "off" },
            if s.ssh.is_some() { ", over SSH" } else { "" },
        ),
    }
}

const TIMED_OUT: &str = "timed_out";

/// A failure's kind for the records sent to Duolo's developers (docs/error-reporting.md): a word of Duolo's own, or the
/// server's error number.
#[derive(Debug, PartialEq, Eq)]
enum Kind {
    /// May well be Duolo's fault, or its driver's: the developers are told.
    Ours(&'static str),
    /// A wrong password, a server that is off or can't be reached: only counted.
    Theirs(String),
}

/// Whether `code` is a server's error number or an SQLSTATE (`42P01`): anything else a server sends in its place could be
/// a word of the user's.
fn is_code(code: &str) -> bool {
    let digits = code.strip_prefix('-').unwrap_or(code);
    let number = !digits.is_empty() && digits.len() <= 10 && digits.bytes().all(|b| b.is_ascii_digit());
    let state = code.len() == 5 && code.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_uppercase());
    number || state && code.bytes().any(|b| b.is_ascii_digit())
}

/// `cause` as `crate::cause_of` tells it.
fn kind_of(cause: &str) -> Kind {
    let word = |text: &str| text.split_whitespace().next().unwrap_or_default().to_string();
    if let Some(step) = cause.strip_prefix("timed out: ") {
        // Most servers that don't answer at all are off, or behind a firewall.
        match step.starts_with("connect") {
            true => Kind::Theirs("timed_out.connecting".into()),
            false => Kind::Ours(TIMED_OUT),
        }
    } else if cause.starts_with("unexpected answer") {
        Kind::Ours("unexpected_answer")
    } else if cause.starts_with("the driver crashed") {
        Kind::Ours("crashed")
    } else if let Some(number) = cause.strip_prefix("server error ") {
        let number = word(number);
        Kind::Theirs(if is_code(&number) { format!("server.{number}") } else { "other".into() })
    } else if let Some(kind) = cause.strip_prefix("network: ") {
        Kind::Theirs(format!("network.{}", word(kind)))
    } else {
        Kind::Theirs(if cause == "TLS" { "tls" } else { "other" }.into())
    }
}

/// Records that `what` failed on a connection, by the kind of database and of failure alone.
fn record(what: &str, c: &Connection, cause: &str) {
    let (code, kind) = match kind_of(cause) {
        // A server with very many tables is slow to list them.
        Kind::Ours(TIMED_OUT) if what == "tables" => ("plain", TIMED_OUT.into()),
        Kind::Ours(kind) => ("internal", kind.to_string()),
        Kind::Theirs(kind) => ("plain", kind),
    };
    let cause = format!("{}.{kind}", c.target.driver().kind);
    duolo_core::errors::failure(&format!("plugin.{PLUGIN_ID}.{what}"), code, Some(&cause));
}

/// An error's words without what the connection names: a server repeats the account and the address it sees.
fn without_names(c: &Connection, text: &str) -> String {
    let file = |path: &std::path::Path| {
        [Some(path.as_os_str()), path.file_name(), path.file_stem()]
            .into_iter()
            .flatten()
            .map(|name| (name.to_string_lossy().into_owned(), "[file]"))
            .collect::<Vec<_>>()
    };
    let mut names = vec![(c.name.clone(), "[name]")];
    match &c.target {
        Target::File { path, .. } => names.extend(file(path)),
        Target::Server(s) => {
            names.extend([(s.host.clone(), "[host]"), (s.user.clone(), "[user]"), (s.database.clone(), "[database]")]);
            if let Some(ssh) = &s.ssh {
                names.push((ssh.host.clone(), "[host]"));
                names.extend(ssh.user.clone().map(|user| (user, "[user]")));
                names.extend(ssh.key.iter().flat_map(|key| file(key)));
            }
        }
    }
    // Oracle and Db2 repeat a name in capitals.
    names.extend(names.clone().into_iter().map(|(name, with)| (name.to_uppercase(), with)));
    names.retain(|(name, _)| !name.trim().is_empty());
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    // However short ("app", "crm"), which `private` would leave: these are this connection's own.
    let text = names
        .iter()
        .fold(text.to_owned(), |text, (name, with)| duolo_core::redact::replace_word(&text, name.trim(), with));
    duolo_core::redact::private(&text, &[])
}

/// A statement's error, as the panel or the agent gets it.
fn told(e: anyhow::Error) -> PluginError {
    match e.downcast::<crate::Refusal>() {
        Ok(user) => refused(user),
        Err(e) => failed(format!("{e:#}")),
    }
}

/// The thread at work on it is gone without an answer.
fn ended() -> PluginError {
    refused(crate::Refusal(duolo_core::tf("db.driverCrashed", &[("detail", &"panic")])))
}

/// What `work` answers, unless it takes too long. It ends by itself then, as every step of it has a limit of its own.
fn within(
    most: Duration,
    work: impl FnOnce() -> Result<Value, PluginError> + Send + 'static,
) -> Result<Value, PluginError> {
    let (tx, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    answer.recv_timeout(most).unwrap_or_else(|e| {
        Err(match e {
            std::sync::mpsc::RecvTimeoutError::Timeout => refused(crate::Refusal::failed(crate::timed_out(most))),
            std::sync::mpsc::RecvTimeoutError::Disconnected => ended(),
        })
    })
}

/// Asking whether the account is a superuser.
const ROLE: &str = "role";

/// What trying a connection has to say in the log. Told once the outcome is handed over: Duolo answers each line, and
/// waiting for that must not count as the server's time.
struct Note {
    level: duolo_plugin_api::protocol::LogLevel,
    text: String,
    /// What failed and its cause, to record.
    failed: Option<(&'static str, String)>,
}

impl Note {
    fn tell(self, host: &dyn HostApi, c: &Connection) {
        host.log(self.level, &self.text);
        if let Some((what, cause)) = self.failed {
            record(what, c, &cause);
        }
    }
}

/// One of Duolo's own statements on a connection being tried. An error comes with whether the statement ran out of time.
fn attempt(
    c: &Connection,
    secrets: &Secrets,
    what: &str,
    action: Action,
    sql: &str,
) -> (Result<crate::Output, (PluginError, bool)>, Note) {
    let op = Operation {
        action,
        offset: 0,
        cell: None,
        search: String::new(),
        sql: sql.into(),
        params: vec![],
        table: None,
        schema: None,
    };
    let ran = crate::traced(c, secrets, &op, Access::Read, std::time::Instant::now());
    let (about, steps) = (about_target(c), ran.steps);
    match ran.result.map_err(told) {
        Ok(out) => {
            (Ok(out), Note { level: Info, text: format!("trying {about}: {what} read [{steps}]"), failed: None })
        }
        Err(e) => {
            // The statement is Duolo's own, so the server's words quote nothing of the user's.
            let (cause, words) = (ran.cause.unwrap_or_else(|| "other".into()), without_names(c, &e.message));
            let text = format!("trying {about}: {what} failed: {cause} [{steps}]: {words}");
            let slow = kind_of(&cause) == Kind::Ours(TIMED_OUT);
            // Without the role the connection works all the same.
            let note = match what == ROLE {
                true => Note { level: Info, text, failed: None },
                false => {
                    let part = if action == Action::Schema { "tables" } else { "connect" };
                    Note { level: Warn, text, failed: Some((part, cause)) }
                }
            };
            (Err((e, slow)), note)
        }
    }
}

fn reach(
    host: &Arc<dyn HostApi>,
    c: &Connection,
    secrets: &Secrets,
    notes: &mut Vec<Note>,
) -> Result<Value, PluginError> {
    let begun = std::time::Instant::now();
    let (first, note) = attempt(c, secrets, "version", Action::Query, c.target.driver().version);
    notes.push(note);
    let first = first.map_err(|(e, _)| e)?;
    let text = first.rows.first().and_then(|row| row.first().cloned().flatten()).unwrap_or_default();
    let found = format!("trying {}: it is version {text}", c.target.driver().kind);
    notes.push(Note { level: Info, text: found, failed: None });
    let tables = tables_within(CHECK.saturating_sub(begun.elapsed() + Duration::from_secs(1)), host, c, secrets)?;
    // Only told: not knowing is no reason to refuse the connection, nor is having no time left to ask.
    let superuser = c.target.driver().protocol == Protocol::Postgres && begun.elapsed() + crate::TIMEOUT < CHECK && {
        let sql = "SELECT rolsuper FROM pg_catalog.pg_roles WHERE rolname = current_user";
        let (role, note) = attempt(c, secrets, ROLE, Action::Query, sql);
        notes.push(note);
        role.is_ok_and(|out| out.rows.first().is_some_and(|row| row[0].as_deref() == Some("true")))
    };
    // "16.2 (Debian 16.2-1)" → "16.2".
    let version = text.split_whitespace().next().unwrap_or_default();
    Ok(json!({
        "version": version,
        "tables": tables.as_ref().map(|t| t.rows.len()),
        "truncated": tables.is_some_and(|t| t.truncated),
        "elapsedMs": first.elapsed_ms,
        "superuser": superuser,
    }))
}

/// The connection's tables, or `None` when listing them runs out of time: the connection works all the same, and a
/// server with very many of them must not be refused.
fn tables_within(
    most: Duration,
    host: &Arc<dyn HostApi>,
    c: &Connection,
    secrets: &Secrets,
) -> Result<Option<crate::Output>, PluginError> {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, listed) = std::sync::mpsc::channel();
    let (host, c, secrets) = (host.clone(), c.clone(), secrets.clone());
    std::thread::spawn(move || {
        let (tables, note) = attempt(&c, &secrets, "table list", Action::Schema, "");
        let _ = tx.send(tables);
        note.tell(host.as_ref(), &c);
    });
    match listed.recv_timeout(most) {
        Ok(Ok(tables)) => Ok(Some(tables)),
        Ok(Err((_, true))) | Err(RecvTimeoutError::Timeout) => Ok(None),
        Ok(Err((e, false))) => Err(e),
        Err(RecvTimeoutError::Disconnected) => Err(ended()),
    }
}

/// The same server and account, whose saved password may be kept when other settings change. The way there counts:
/// `localhost` behind another SSH server is another database server.
fn same_account(a: &Target, b: &Target) -> bool {
    match (a, b) {
        (Target::Server(a), Target::Server(b)) => {
            (a.driver, &a.host, a.port, &a.user) == (b.driver, &b.host, b.port, &b.user)
                && a.ssh.as_ref().map(|s| (&s.host, s.port)) == b.ssh.as_ref().map(|s| (&s.host, s.port))
        }
        _ => false,
    }
}

/// The same SSH server, account and key, whose saved password or passphrase may be kept.
fn same_ssh(a: &Target, b: &Target) -> bool {
    a.ssh() == b.ssh()
}

/// Without a name: the database's (SQLite: the file's), or else the host.
fn default_name(target: &Target) -> String {
    match target {
        Target::File { path, .. } => path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        Target::Server(s) if s.database.is_empty() => s.host.clone(),
        Target::Server(s) => s.database.clone(),
    }
}

/// The panel's commands; each takes one argument, a JSON object.
const COMMANDS: &[&str] = &[
    "activity",
    "resolve",
    "settle",
    "drivers",
    "list",
    "library",
    "add",
    "update",
    "test",
    "remove",
    "link",
    "unlink",
    "run",
    "history",
    "setSavedQuery",
    "grants",
    "grant",
    "setDefault",
    "inherit",
    "detect",
    "client",
    "installClient",
];

impl NativePlugin for Database {
    fn activate(&mut self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        self.host = Some(host);
        if let Err(err) = self.tidy() {
            self.host()?.log(Warn, &format!("moving old connections: {err}"));
        }
        Ok(InitializeResult { commands: COMMANDS.iter().map(|c| c.to_string()).collect(), ..Default::default() })
    }

    fn command_job(&mut self, params: &CommandRunParams) -> Option<Job> {
        if params.command == "resolve" {
            // Grant and denial have no database work. Complete them on the dispatch thread.
            let args = command_args(params).ok()?;
            return (args["decision"] == "once").then(|| as_job(self.resolve(args)));
        }
        let prepare = match params.command.as_str() {
            "run" => Self::run_statement,
            "test" => Self::test,
            "client" => Self::client,
            "installClient" => Self::install_client,
            _ => return None,
        };
        Some(as_job(command_args(params).and_then(|args| prepare(self, args))))
    }

    fn command(&mut self, params: CommandRunParams) -> Result<Value, PluginError> {
        let args = command_args(&params)?;
        match params.command.as_str() {
            "activity" => self.activity(args),
            "resolve" => self.resolve(args)?(),
            "settle" => self.settle(args),
            "drivers" => Ok(json!(DRIVERS)),
            "list" => {
                #[derive(Deserialize)]
                struct List {
                    project: String,
                    #[serde(default)]
                    task: Option<TaskId>,
                }
                let List { project, task } = parse(args)?;
                let grants = self.grants(&project)?;
                let status = self.status.lock().unwrap_or_else(|p| p.into_inner()).clone();
                let list: Vec<(ConnectionView, Option<Access>)> = self
                    .connections(&project)?
                    .into_iter()
                    .map(|connection| {
                        let default_access = access(grants.defaults.get(&connection.id));
                        let now = task.and_then(|t| task_access(&grants, t, &connection.id).0);
                        let ok = status.get(&connection.id).copied();
                        (ConnectionView { connection, default_access, ok }, now)
                    })
                    .collect();
                to_value(list)
            }
            "library" => {
                let status = self.status.lock().unwrap_or_else(|p| p.into_inner()).clone();
                // A project whose grants can't be read (removed since Duolo started, or on another host) shows no
                // default rather than keeping the window from opening.
                let mut grants: HashMap<String, Option<ProjectGrants>> = HashMap::new();
                let mut list = Vec::new();
                for connection in self.library()? {
                    let mut defaults = BTreeMap::new();
                    for project in &connection.projects {
                        let known = grants.entry(project.clone()).or_insert_with(|| self.grants(project).ok());
                        let default = known.as_ref().and_then(|g| access(g.defaults.get(&connection.id)));
                        defaults.insert(project.clone(), default);
                    }
                    let ok = status.get(&connection.id).copied();
                    list.push(LibraryView { connection, ok, defaults });
                }
                to_value(list)
            }
            "add" => self.add(args),
            "update" => self.update(args),
            "test" => self.test(args)?(),
            "client" => self.client(args)?(),
            "installClient" => self.install_client(args)?(),
            // Out of the library, from every project.
            "remove" => {
                let IdArgs { id } = parse(args)?;
                self.delete(&id).map(|()| Value::Null)
            }
            "link" => {
                let ConnectionArgs { project, id } = parse(args)?;
                self.link(&project, &id).map(|()| Value::Null)
            }
            "unlink" => {
                let ConnectionArgs { project, id } = parse(args)?;
                self.unlink(&project, &id).map(|()| Value::Null)
            }
            // A job when the host runs it (`command_job`).
            "run" => self.run_statement(args)?(),
            "setSavedQuery" => self.set_saved_query(args),
            "history" => {
                let IdArgs { id } = parse(args)?;
                let target = secret_key(&self.saved(&id)?);
                let history = self.history.lock().unwrap_or_else(|p| p.into_inner());
                let records: Vec<&Record> =
                    history.iter().rev().filter(|(c, r)| *c == id && r.target == target).map(|(_, r)| r).collect();
                to_value(records)
            }
            "grants" => {
                let ConnectionArgs { project, id } = parse(args)?;
                to_value(self.grant_views(&project, &id)?)
            }
            "grant" | "setDefault" => {
                #[derive(Deserialize)]
                struct Grant {
                    project: String,
                    #[serde(default)]
                    task: Option<TaskId>,
                    id: String,
                    access: Option<Access>,
                    request: Option<String>,
                }
                let Grant { project, task, id, access, request } = parse(args)?;
                self.connection(&project, &id)?;
                let task = if params.command == "grant" {
                    Some(task.ok_or_else(|| PluginError::new(ErrorCode::InvalidParams, "grant needs a task"))?)
                } else {
                    None
                };
                let before = self.grants(&project)?;
                let tasks = self.project_tasks(&project)?;
                self.set_grant(&project, task, &id, access)?;
                // Only this project's tasks: those of another project linked to the connection have its grants.
                self.requests.invalidate(&id, |owner| {
                    let (previous, overridden) = task_access(&before, owner, &id);
                    let affected = task.map_or(!overridden, |chosen| chosen == owner);
                    tasks.contains(&owner) && affected && previous != access
                });
                if let (Some(task), Some(_)) = (task, access) {
                    self.requests.granted(task, &id, request.as_deref());
                }
                Ok(Value::Null)
            }
            "inherit" => {
                #[derive(Deserialize)]
                struct Inherit {
                    task: TaskId,
                    id: String,
                }
                let Inherit { task, id } = parse(args)?;
                let before = self.grants(&self.task_project(task)?)?;
                let params = GrantInheritParams { task, resource: id.clone() };
                self.host()?.call(method::GRANTS_INHERIT, json!(params))?;
                if task_access(&before, task, &id).0 != access(before.defaults.get(&id)) {
                    self.requests.invalidate(&id, |owner| owner == task);
                }
                Ok(Value::Null)
            }
            "detect" => {
                #[derive(Deserialize)]
                struct Detect {
                    root: std::path::PathBuf,
                }
                let Detect { root } = parse(args)?;
                to_value(detect(&root))
            }
            other => Err(PluginError::new(ErrorCode::UnknownMethod, format!("no command {other}"))),
        }
    }

    fn tool_job(&mut self, params: &ToolCallParams) -> Option<Job> {
        self.tool_statement(params, true).map(as_job)
    }

    fn tool(&mut self, params: ToolCallParams) -> Result<Value, PluginError> {
        if let Some(job) = self.tool_statement(&params, false) {
            // A job when the host runs it (`tool_job`).
            return job?();
        }
        match params.tool.as_str() {
            "db_request_access" => {
                let project = self.task_project(params.task)?;
                if self.connections(&project)?.is_empty() {
                    return Ok(json!({"status":"no_connections","executed":false}));
                }
                if params.arguments["write"] == true {
                    let (c, access) = self.granted(&params)?;
                    if access != Access::Read {
                        return Ok(json!({"status":"granted","connection":c.id}));
                    }
                    return self.requests.write(params, &c);
                }
                self.requests.read(params, project)
            }
            "db_request_status" => self.requests.status(params),
            "db_propose_query" => self.propose(params),
            "db_list_connections" => {
                let mut list = Vec::new();
                for c in self.reachable(params.task)? {
                    if let Some(access) = access(params.grants.get(&c.id)) {
                        let driver = c.target.driver();
                        list.push(json!({
                            "id": c.id, "name": c.name, "kind": driver.kind,
                            "parameter": driver.parameter, "access": access,
                        }));
                    }
                }
                Ok(Value::Array(list))
            }
            other => Err(PluginError::new(ErrorCode::UnknownMethod, format!("no tool {other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_plugin_api::protocol::TaskGrants;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Duolo as the plugin sees it: storage, grants, secrets and the old state, in memory.
    #[derive(Default)]
    struct FakeHost {
        storage: Mutex<HashMap<String, Value>>,
        secrets: Mutex<HashMap<String, String>>,
        grants: Mutex<HashMap<String, ProjectGrants>>,
        legacy: Mutex<Value>,
        /// Methods, or keys, that fail, as a full disk or a locked credential store would.
        failing: Mutex<Vec<&'static str>>,
        /// `warn: …`
        logged: Mutex<Vec<String>>,
        /// How long Duolo takes to answer a line for the log.
        slow_log: Duration,
    }

    impl HostApi for FakeHost {
        fn call(&self, name: &str, params: Value) -> Result<Value, PluginError> {
            // A project on another host (WSL): Duolo keeps no grants for it.
            if name.starts_with("grants/") && params["project"] == "remote" {
                return Err(PluginError::new(ErrorCode::CommandFailed, "on another host"));
            }
            if name == method::LOG {
                std::thread::sleep(self.slow_log);
            }
            let key = params["key"].as_str().unwrap_or_default();
            if self.failing.lock().unwrap().iter().any(|f| *f == name || *f == key) {
                return Err(PluginError::new(ErrorCode::CommandFailed, format!("{name} failed")));
            }
            let key = || params["key"].as_str().unwrap_or_default().to_string();
            let mut storage = self.storage.lock().unwrap();
            let mut grants = self.grants.lock().unwrap();
            Ok(match name {
                method::STORAGE_GET => json!({ "value": storage.get(&key()).cloned().unwrap_or(Value::Null) }),
                method::STORAGE_SET => {
                    storage.insert(key(), params["value"].clone());
                    Value::Null
                }
                method::STORAGE_DELETE => {
                    storage.remove(&key());
                    Value::Null
                }
                method::STORAGE_KEYS => json!({ "keys": storage.keys().cloned().collect::<Vec<_>>() }),
                method::SECRETS_GET => json!({ "value": self.secrets.lock().unwrap().get(&key()).cloned() }),
                method::SECRETS_SET => {
                    self.secrets.lock().unwrap().insert(key(), params["value"].as_str().unwrap().into());
                    Value::Null
                }
                method::SECRETS_DELETE => {
                    self.secrets.lock().unwrap().remove(&key());
                    Value::Null
                }
                method::LEGACY_STATE => self.legacy.lock().unwrap().clone(),
                method::GRANTS_GET => {
                    json!(grants.get(params["project"].as_str().unwrap()).cloned().unwrap_or_default())
                }
                method::GRANTS_SET => {
                    let p: GrantSetParams = serde_json::from_value(params).unwrap();
                    let project = grants.entry(p.project).or_default();
                    match p.task {
                        None => match p.level {
                            Some(level) => project.defaults.insert(p.resource, level),
                            None => project.defaults.remove(&p.resource),
                        },
                        Some(task) => {
                            if !project.tasks.iter().any(|t| t.task == task) {
                                project.tasks.push(TaskGrants { task, grants: BTreeMap::new() });
                            }
                            let own = project.tasks.iter_mut().find(|t| t.task == task).unwrap();
                            own.grants.insert(p.resource, p.level);
                            None
                        }
                    };
                    Value::Null
                }
                method::GRANTS_INHERIT => {
                    let p: GrantInheritParams = serde_json::from_value(params).unwrap();
                    for project in grants.values_mut() {
                        for own in project.tasks.iter_mut().filter(|t| t.task == p.task) {
                            own.grants.remove(&p.resource);
                        }
                    }
                    Value::Null
                }
                method::OVERVIEW => {
                    let agent = json!({"kind":"test","name":"Test"});
                    json!({"rev":1,"tasks":[{"id":3,"project":"shop","updatedAt":1,"title":"Test","status":"idle","writer":agent,"reviewer":agent}]})
                }
                method::LOG => {
                    let line =
                        format!("{}: {}", params["level"].as_str().unwrap(), params["message"].as_str().unwrap());
                    self.logged.lock().unwrap().push(line);
                    Value::Null
                }
                other => panic!("the database plugin does not call {other}"),
            })
        }
    }

    fn start(legacy: Value) -> (Database, Arc<FakeHost>) {
        let host = Arc::new(FakeHost { legacy: Mutex::new(legacy), ..FakeHost::default() });
        let mut plugin = Database::default();
        plugin.activate(host.clone()).unwrap();
        (plugin, host)
    }

    #[test]
    fn a_failure_is_recorded_by_its_kind_alone() {
        assert_eq!(kind_of("timed out: run"), Kind::Ours("timed_out"));
        assert_eq!(kind_of("timed out: connect and sign in"), Kind::Theirs("timed_out.connecting".into()));
        assert_eq!(kind_of("unexpected answer"), Kind::Ours("unexpected_answer"));
        assert_eq!(kind_of("the driver crashed"), Kind::Ours("crashed"));
        assert_eq!(kind_of("server error 1045 (28000)"), Kind::Theirs("server.1045".into()));
        assert_eq!(kind_of("server error 42P01"), Kind::Theirs("server.42P01".into()));
        assert_eq!(kind_of("server error -2501"), Kind::Theirs("server.-2501".into()));
        assert_eq!(kind_of("server error private_db"), Kind::Theirs("other".into()));
        assert_eq!(kind_of("server error CRMDB"), Kind::Theirs("other".into()));
        assert_eq!(
            kind_of("network: ConnectionRefused (os error 61)"),
            Kind::Theirs("network.ConnectionRefused".into())
        );
        assert_eq!(kind_of("TLS"), Kind::Theirs("tls".into()));
        assert_eq!(kind_of("anything else, private too"), Kind::Theirs("other".into()));
    }

    #[test]
    fn a_connections_own_names_are_left_out_however_short() {
        let of = |target: Value| -> Connection {
            serde_json::from_value(json!({ "id": "c", "name": "Shop", "target": target })).unwrap()
        };
        let server = of(json!({"kind":"mysql","host":"db","port":3306,"database":"crm","user":"app","tls":false}));
        let said = "Access denied for user 'app'@'10.1.2.3' to database 'CRM' on db, not apple";
        assert_eq!(
            without_names(&server, said),
            "Access denied for user '[user]'@'[ip]' to database '[database]' on [host], not apple"
        );
        let file = of(json!({"kind":"sqlite","path":"/Users/jane/My Data/big shop.db"}));
        let text = without_names(&file, "cannot open /Users/jane/My Data/big shop.db: big shop.db is locked");
        assert_eq!(text, "cannot open [file]: [file] is locked");
    }

    /// With a server that turns everyone away as MySQL does (`Access denied`), naming the account.
    #[test]
    fn a_failed_connection_is_logged_without_its_names() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for tcp in listener.incoming() {
                let said = b"\xff\x15\x04#28000Access denied for user 'shopkeeper'@'janes-mac' to 'warehouse'";
                let mut tcp = tcp.unwrap();
                tcp.write_all(&[said.len() as u8, 0, 0, 0]).unwrap();
                tcp.write_all(said).unwrap();
            }
        });
        let (mut db, host) = start(json!({}));
        let target = json!({"kind":"mysql","host":"127.0.0.1","port":port,"database":"warehouse","user":"shopkeeper","tls":false});
        let err = run(&mut db, "test", json!({"target":target,"password":"open-sesame"})).unwrap_err();
        assert!(err.message.contains("shopkeeper"), "the user sees it as it is: {}", err.message);
        // What the probe found comes a moment later.
        let reached = || host.logged.lock().unwrap().iter().any(|l| l.contains("reaching the mysql server"));
        let begun = std::time::Instant::now();
        while !reached() && begun.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let log = host.logged.lock().unwrap().join("\n");
        assert!(log.contains("version failed: server error 1045 (28000) [connect: find the address "), "{log}");
        assert!(log.contains(" ms, connect and sign in "), "{log}");
        assert!(log.contains("greeted after") && log.contains("by error 1045"), "{log}");
        for private in ["shopkeeper", "warehouse", "janes-mac", "open-sesame"] {
            assert!(!log.contains(private), "{private}: {log}");
        }
    }

    #[test]
    fn a_table_list_that_fails_is_no_slow_one_however_long_the_log_takes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shop.db");
        std::fs::write(&path, "not a database, and long enough to have a header of one".repeat(20)).unwrap();
        let c: Connection =
            serde_json::from_value(json!({"id":"c","name":"Shop","target":{"kind":"sqlite","path":path}})).unwrap();
        let host: Arc<dyn HostApi> = Arc::new(FakeHost { slow_log: Duration::from_secs(4), ..FakeHost::default() });
        let listed = tables_within(Duration::from_secs(2), &host, &c, &Secrets::default());
        assert!(listed.is_err(), "{listed:?}");
    }

    #[test]
    fn a_change_duolo_gave_up_on_while_it_waited_its_turn_is_not_made() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shop.db");
        rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE t (n INTEGER)").unwrap();
        let mut db = Database::default();
        db.activate(Arc::new(FakeHost::default())).unwrap();
        let target = json!({"kind":"sqlite","path":path});
        let id = run(&mut db, "add", json!({"projects":[],"name":"Shop","target":target,"password":""})).unwrap();
        let mut insert =
            || run(&mut db, "run", json!({"id":id,"operation":{"action":"execute","sql":"INSERT INTO t VALUES (1)"}}));
        let now = std::time::Instant::now();
        let Some(long_ago) = now.checked_sub(crate::ANSWER) else { return };
        duolo_plugin_api::native::set_asked(long_ago);
        assert!(insert().is_err());
        duolo_plugin_api::native::set_asked(now);
        insert().unwrap();
        let rows: i64 =
            rusqlite::Connection::open(&path).unwrap().query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn a_statement_ends_before_duolo_stops_waiting_for_it() {
        // Takes connections and never says a word.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let kinds = ["mysql", "starrocks", "postgres", "sqlserver", "dameng", "clickhouse"];
        for (kind, tls) in kinds.into_iter().flat_map(|kind| [(kind, false), (kind, true)]) {
            let c: Connection = serde_json::from_value(json!({"id":"c","name":"Shop","target":{
                "kind":kind,"host":"127.0.0.1","port":port,"database":"shop","user":"app","tls":tls
            }}))
            .unwrap();
            let op: Operation = serde_json::from_value(json!({"action":"execute","sql":"DELETE FROM t"})).unwrap();
            let secrets = Secrets { password: "x".into(), ssh: String::new() };
            // Reading the password and the SSH tunnel took this long.
            let begun = std::time::Instant::now();
            let Some(asked) = begun.checked_sub(crate::ANSWER - Duration::from_secs(1)) else { return };
            let ran = crate::traced(&c, &secrets, &op, Access::Write, asked);
            assert!(ran.result.is_err());
            assert!(begun.elapsed() < Duration::from_secs(4), "{kind}, TLS {tls}: {:?}", begun.elapsed());
        }
    }

    #[test]
    fn only_a_number_from_clickhouse_is_its_error_code() {
        use std::io::{Read, Write};
        for (code, cause) in [("private_db", "other"), ("60", "server error 60"), ("159", "timed out: request")] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                let (mut tcp, _) = listener.accept().unwrap();
                let _ = tcp.read(&mut [0; 4096]);
                let head =
                    format!("HTTP/1.1 500 Error\r\nX-ClickHouse-Exception-Code: {code}\r\nContent-Length: 4\r\n");
                tcp.write_all(format!("{head}Connection: close\r\n\r\nfail").as_bytes()).unwrap();
                // Closing with some of the request unread would throw the answer away.
                tcp.shutdown(std::net::Shutdown::Write).unwrap();
                let _ = tcp.read_to_end(&mut Vec::new());
            });
            let c: Connection = serde_json::from_value(json!({"id":"c","name":"Shop","target":{
                "kind":"clickhouse","host":"127.0.0.1","port":port,"database":"shop","user":"app","tls":false
            }}))
            .unwrap();
            let op: Operation = serde_json::from_value(json!({"action":"query","sql":"SELECT 1"})).unwrap();
            let ran = crate::traced(&c, &Secrets::default(), &op, Access::Read, std::time::Instant::now());
            assert_eq!(ran.cause.as_deref(), Some(cause));
        }
    }

    #[test]
    fn a_failed_statement_is_logged_without_its_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shop.db");
        std::fs::write(&path, "").unwrap();
        let (mut db, host) = start(json!({}));
        let add = json!({"projects":[],"name":"Shop","target":{"kind":"sqlite","path":path},"password":""});
        let id = run(&mut db, "add", add).unwrap();
        let sql = json!({"action":"query","sql":"SELECT 'a private value' FROM no_such_table"});
        run(&mut db, "run", json!({"id":id,"operation":sql})).unwrap_err();
        let log = host.logged.lock().unwrap().join("\n");
        assert!(log.contains("warn: the user's query on sqlite failed: "), "{log}");
        for private in ["private value", "no_such_table", "shop.db"] {
            assert!(!log.contains(private), "{private}: {log}");
        }
    }

    fn run(plugin: &mut Database, command: &str, args: Value) -> Result<Value, PluginError> {
        plugin.command(CommandRunParams {
            command: command.into(),
            task: None,
            agent: None,
            args: vec![args.to_string()],
        })
    }

    fn tool(
        plugin: &mut Database,
        tool: &str,
        grants: &[(&str, &str)],
        arguments: Value,
    ) -> Result<Value, PluginError> {
        let grants = grants.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        plugin.tool(ToolCallParams { tool: tool.into(), task: TaskId(3), grants, arguments })
    }

    #[test]
    fn a_deleted_connection_never_comes_back_from_the_old_keys() {
        let old = json!([
            { "id": "c1", "name": "Shop", "target": { "kind": "sqlite", "path": "/x.db" } },
            { "id": "c2", "name": "Logs", "target": { "kind": "sqlite", "path": "/y.db" } },
        ]);
        let host = Arc::new(FakeHost {
            legacy: Mutex::new(json!({ "projects": [{ "id": "shop" }, { "id": "blog" }], "tasks": [] })),
            ..FakeHost::default()
        });
        host.storage.lock().unwrap().insert("connections/shop".into(), old.clone());
        host.grants.lock().unwrap().entry("shop".into()).or_default().defaults.insert("c1".into(), "read".into());
        let mut plugin = Database::default();
        plugin.activate(host.clone()).unwrap();
        let list = run(&mut plugin, "list", json!({ "project": "shop" })).unwrap();
        assert_eq!(list[0][0]["projects"], json!(["shop"]), "linked to the project it was in");
        assert_eq!(list[0][0]["default_access"], "read", "the same id keeps its grants");
        run(&mut plugin, "remove", json!({ "id": "c2" })).unwrap();
        let mut again = Database::default();
        again.activate(host.clone()).unwrap();
        assert_eq!(run(&mut again, "list", json!({ "project": "shop" })).unwrap().as_array().unwrap().len(), 1);
        assert_eq!(host.storage.lock().unwrap()["connections/shop"], old, "left for older versions");
        // A project that is gone takes only its links: the connection stays in the library.
        *host.legacy.lock().unwrap() = json!({ "projects": [{ "id": "blog" }], "tasks": [] });
        let mut third = Database::default();
        third.activate(host.clone()).unwrap();
        let library = run(&mut third, "library", json!({})).unwrap();
        assert_eq!((library[0]["id"].clone(), library[0]["projects"].clone()), (json!("c1"), json!([])));
    }

    #[test]
    fn the_old_keys_are_read_until_the_library_is_first_saved() {
        let host = Arc::new(FakeHost::default());
        let old = json!([{ "id": "s", "name": "S", "target": { "kind": "sqlite", "path": "/s.db" } }]);
        host.storage.lock().unwrap().insert("connections/shop".into(), old);
        // Saving the library on start fails: the connection is still there, and the next save holds it.
        host.failing.lock().unwrap().push(method::STORAGE_SET);
        let mut plugin = Database::default();
        plugin.activate(host.clone()).unwrap();
        host.failing.lock().unwrap().clear();
        assert!(!host.storage.lock().unwrap().contains_key(LIBRARY));
        assert_eq!(run(&mut plugin, "list", json!({ "project": "shop" })).unwrap()[0][0]["id"], "s");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new.db");
        rusqlite::Connection::open(&file).unwrap();
        let add =
            json!({ "projects": [], "name": "New", "target": { "kind": "sqlite", "path": file }, "password": "" });
        run(&mut plugin, "add", add).unwrap();
        let saved = host.storage.lock().unwrap()[LIBRARY].clone();
        let ids: Vec<&str> = saved.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"s"), "the old connection is in the first save: {ids:?}");
    }

    #[test]
    fn each_projects_connections_move_into_the_library() {
        let host = Arc::new(FakeHost {
            legacy: Mutex::new(json!({ "projects": [{ "id": "shop" }, { "id": "blog" }], "tasks": [] })),
            ..FakeHost::default()
        });
        let c = |id: &str| json!({ "id": id, "name": id, "target": { "kind": "sqlite", "path": "/x.db" } });
        {
            let mut storage = host.storage.lock().unwrap();
            storage.insert("connections/shop".into(), json!([c("a"), c("b")]));
            storage.insert("connections/blog".into(), json!([c("c")]));
        }
        for _ in 0..2 {
            let mut plugin = Database::default();
            plugin.activate(host.clone()).unwrap();
            let library = run(&mut plugin, "library", json!({})).unwrap();
            let links: Vec<(String, Value)> = library
                .as_array()
                .unwrap()
                .iter()
                .map(|c| (c["id"].as_str().unwrap().to_string(), c["projects"].clone()))
                .collect();
            let expected = [("c", json!(["blog"])), ("a", json!(["shop"])), ("b", json!(["shop"]))];
            assert_eq!(links, expected.map(|(id, p)| (id.to_string(), p)), "the same on the second start");
        }
    }

    #[test]
    fn one_unreadable_projects_connections_dont_stop_the_others_moving() {
        let host = Arc::new(FakeHost {
            legacy: Mutex::new(json!({ "projects": [{ "id": "shop" }, { "id": "blog" }], "tasks": [] })),
            ..FakeHost::default()
        });
        let bad = json!([{ "id": "b", "name": "B", "target": { "kind": "sqlite" } }]);
        {
            let mut storage = host.storage.lock().unwrap();
            storage.insert(
                "connections/shop".into(),
                json!([{ "id": "a", "name": "A", "target": { "kind": "sqlite", "path": "/a.db" } }]),
            );
            storage.insert("connections/blog".into(), bad.clone());
        }
        let mut plugin = Database::default();
        plugin.activate(host.clone()).unwrap();
        let library = run(&mut plugin, "library", json!({})).unwrap();
        assert_eq!((library[0]["id"].clone(), library.as_array().unwrap().len()), (json!("a"), 1));
        assert!(host.storage.lock().unwrap().contains_key(LIBRARY), "not tried again on every start");
        assert_eq!(host.storage.lock().unwrap()["connections/blog"], bad, "left as it was");
    }

    #[test]
    fn retargeting_returns_the_new_id_when_cleaning_up_fails() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("a.db"), dir.path().join("b.db"));
        rusqlite::Connection::open(&first).unwrap();
        rusqlite::Connection::open(&second).unwrap();
        let (mut db, host) = start(json!({ "projects": [{ "id": "shop" }], "tasks": [] }));
        let add =
            json!({ "projects": ["shop"], "name": "A", "target": { "kind": "sqlite", "path": first }, "password": "" });
        let id = run(&mut db, "add", add).unwrap();
        run(&mut db, "setDefault", json!({ "project": "shop", "id": id, "access": "read" })).unwrap();
        // Forgetting the saved queries fails; the grants are still revoked, and the window gets the new id.
        host.failing.lock().unwrap().push(method::STORAGE_DELETE);
        let next =
            run(&mut db, "update", json!({ "id": id, "name": "A", "target": { "kind": "sqlite", "path": second } }))
                .unwrap();
        host.failing.lock().unwrap().clear();
        assert_ne!(next, id);
        assert_eq!(run(&mut db, "library", json!({})).unwrap()[0]["id"], next);
        assert!(host.grants.lock().unwrap()["shop"].defaults.is_empty());
    }

    #[test]
    fn without_the_list_of_projects_nothing_is_forgotten() {
        let (mut plugin, host) = start(json!({ "projects": [{ "id": "shop" }], "tasks": [] }));
        let c = json!([{ "id": "c1", "name": "Shop", "target": { "kind": "sqlite", "path": "/x.db" }, "projects": ["shop"] }]);
        host.storage.lock().unwrap().insert(LIBRARY.into(), c);
        // Duolo could not read its state (damaged, missing, or a host that has none).
        for unreadable in [Value::Null, json!({}), json!({ "projects": "?" })] {
            *host.legacy.lock().unwrap() = unreadable;
            plugin.activate(host.clone()).unwrap();
            let list = run(&mut plugin, "list", json!({ "project": "shop" })).unwrap();
            assert_eq!(list.as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn a_connection_reaches_only_the_projects_it_is_linked_to() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.db");
        rusqlite::Connection::open(&file).unwrap().execute_batch("CREATE TABLE t (n INTEGER)").unwrap();
        let (mut plugin, host) = start(json!({ "projects": [{ "id": "shop" }, { "id": "blog" }], "tasks": [] }));
        let target = json!({ "kind": "sqlite", "path": file });
        let id = run(&mut plugin, "add", json!({ "projects": [], "name": "Lib", "target": target, "password": "" }))
            .unwrap();
        let id = id.as_str().unwrap().to_string();
        let count = |plugin: &mut Database, project: &str| {
            run(plugin, "list", json!({ "project": project })).unwrap().as_array().unwrap().len()
        };
        // In the library only: the user can query it, no project lists it, no agent reaches it.
        assert_eq!(count(&mut plugin, "shop"), 0);
        let select = json!({ "id": id, "operation": { "action": "query", "sql": "SELECT count(*) FROM t" } });
        run(&mut plugin, "run", select).unwrap();
        let read = [(id.as_str(), "read")];
        let query = json!({ "connection": id, "sql": "SELECT 1" });
        assert!(tool(&mut plugin, "db_query", &read, query.clone()).is_err());
        assert_eq!(tool(&mut plugin, "db_list_connections", &read, json!({})).unwrap(), json!([]));
        assert!(run(&mut plugin, "setDefault", json!({ "project": "shop", "id": id, "access": "read" })).is_err());

        // Linked: listed, and nothing granted until the user says so.
        run(&mut plugin, "link", json!({ "project": "shop", "id": id })).unwrap();
        run(&mut plugin, "link", json!({ "project": "shop", "id": id })).unwrap();
        run(&mut plugin, "link", json!({ "project": "blog", "id": id })).unwrap();
        assert_eq!(count(&mut plugin, "shop"), 1);
        assert_eq!(
            run(&mut plugin, "library", json!({})).unwrap()[0]["defaults"],
            json!({ "shop": null, "blog": null })
        );
        tool(&mut plugin, "db_query", &read, query).unwrap();
        run(&mut plugin, "setDefault", json!({ "project": "shop", "id": id, "access": "read" })).unwrap();
        run(&mut plugin, "setDefault", json!({ "project": "blog", "id": id, "access": "write" })).unwrap();
        run(&mut plugin, "grant", json!({ "project": "shop", "task": 3, "id": id, "access": "write" })).unwrap();
        let library = run(&mut plugin, "library", json!({})).unwrap();
        assert_eq!(library[0]["defaults"], json!({ "shop": "read", "blog": "write" }));
        assert_eq!(library[0]["projects"], json!(["shop", "blog"]));

        // Saving the unlink fails: still linked, its grants with it.
        host.failing.lock().unwrap().push(method::STORAGE_SET);
        assert!(run(&mut plugin, "unlink", json!({ "project": "shop", "id": id })).is_err());
        host.failing.lock().unwrap().clear();
        assert_eq!(count(&mut plugin, "shop"), 1);
        assert_eq!(run(&mut plugin, "library", json!({})).unwrap()[0]["defaults"]["shop"], "read");
        assert_eq!(host.grants.lock().unwrap()["shop"].defaults.get(&id).map(String::as_str), Some("read"));

        // Unlinked from one project: its grants go, the other project's stay, the connection stays.
        run(&mut plugin, "unlink", json!({ "project": "shop", "id": id })).unwrap();
        assert_eq!(count(&mut plugin, "shop"), 0);
        let grants = host.grants.lock().unwrap().clone();
        assert!(grants["shop"].defaults.is_empty() && grants["shop"].tasks.iter().all(|t| t.grants.is_empty()));
        assert_eq!(grants["blog"].defaults.get(&id).map(String::as_str), Some("write"));
        assert!(run(&mut plugin, "unlink", json!({ "project": "shop", "id": id })).is_err(), "not linked any more");

        // Removed: out of the library and every project.
        run(&mut plugin, "remove", json!({ "id": id })).unwrap();
        assert_eq!(run(&mut plugin, "library", json!({})).unwrap(), json!([]));
        assert!(host.grants.lock().unwrap()["blog"].defaults.is_empty());
    }

    #[test]
    fn a_grant_reaches_only_a_connection_linked_to_the_tasks_project() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("other.db");
        rusqlite::Connection::open(&file).unwrap();
        let (mut plugin, _host) = start(json!({ "projects": [{ "id": "shop" }, { "id": "blog" }], "tasks": [] }));
        let target = json!({ "kind": "sqlite", "path": file });
        let id =
            run(&mut plugin, "add", json!({ "projects": ["blog"], "name": "Blog", "target": target, "password": "" }))
                .unwrap();
        let id = id.as_str().unwrap().to_string();
        // Task 3 is in shop: a grant left there (after unlinking, say) gives nothing.
        let read = [(id.as_str(), "read")];
        assert!(tool(&mut plugin, "db_query", &read, json!({ "connection": id, "sql": "SELECT 1" })).is_err());
        assert_eq!(tool(&mut plugin, "db_list_connections", &read, json!({})).unwrap(), json!([]));
        run(&mut plugin, "link", json!({ "project": "shop", "id": id })).unwrap();
        tool(&mut plugin, "db_query", &read, json!({ "connection": id, "sql": "SELECT 1" })).unwrap();
    }

    #[test]
    fn a_project_without_grants_does_not_break_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("remote.db");
        rusqlite::Connection::open(&file).unwrap();
        let (mut plugin, host) = start(json!({ "projects": [{ "id": "shop" }, { "id": "remote" }], "tasks": [] }));
        let target = json!({ "kind": "sqlite", "path": file });
        let id =
            run(&mut plugin, "add", json!({ "projects": ["shop"], "name": "R", "target": target, "password": "" }))
                .unwrap();
        let id = id.as_str().unwrap().to_string();
        assert!(run(&mut plugin, "link", json!({ "project": "remote", "id": id })).is_err(), "no grants there");
        // Linked before (an older version, or a project that went away since Duolo started).
        let library = host.storage.lock().unwrap()[LIBRARY].clone();
        let mut library: Vec<Connection> = serde_json::from_value(library).unwrap();
        library[0].projects.push("remote".into());
        host.storage.lock().unwrap().insert(LIBRARY.into(), json!(library));
        run(&mut plugin, "setDefault", json!({ "project": "shop", "id": id, "access": "read" })).unwrap();
        let listed = run(&mut plugin, "library", json!({})).unwrap();
        assert_eq!(listed[0]["defaults"], json!({ "shop": "read", "remote": null }));
        run(&mut plugin, "remove", json!({ "id": id })).unwrap();
        assert!(host.grants.lock().unwrap()["shop"].defaults.is_empty(), "the other projects' grants still go");
    }

    #[test]
    fn another_projects_default_keeps_this_projects_requests() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shared.db");
        rusqlite::Connection::open(&file).unwrap().execute_batch("CREATE TABLE t (n INTEGER)").unwrap();
        let (mut db, _) = start(json!({ "projects": [{ "id": "shop" }, { "id": "blog" }], "tasks": [] }));
        let target = json!({ "kind": "sqlite", "path": file });
        let id = run(
            &mut db,
            "add",
            json!({ "projects": ["shop", "blog"], "name": "Data", "target": target, "password": "" }),
        )
        .unwrap();
        run(&mut db, "setDefault", json!({ "project": "shop", "id": id, "access": "ask" })).unwrap();
        let ask = [(id.as_str().unwrap(), "ask")];
        let request =
            tool(&mut db, "db_execute", &ask, json!({ "connection": "Data", "sql": "INSERT INTO t VALUES (1)" }))
                .unwrap();
        // Task 3 is in shop; blog's default is not its own.
        run(&mut db, "setDefault", json!({ "project": "blog", "id": id, "access": "read" })).unwrap();
        assert_eq!(tool(&mut db, "db_request_status", &[], request.clone()).unwrap()["status"], "pending");
        run(&mut db, "setDefault", json!({ "project": "shop", "id": id, "access": "read" })).unwrap();
        assert_eq!(tool(&mut db, "db_request_status", &[], request).unwrap()["status"], "unavailable");
    }

    #[test]
    fn retargeting_succeeds_with_a_project_whose_grants_cant_change() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("a.db"), dir.path().join("b.db"));
        rusqlite::Connection::open(&first).unwrap();
        rusqlite::Connection::open(&second).unwrap();
        let (mut db, host) = start(json!({ "projects": [{ "id": "shop" }, { "id": "remote" }], "tasks": [] }));
        let add =
            json!({ "projects": ["shop"], "name": "A", "target": { "kind": "sqlite", "path": first }, "password": "" });
        let id = run(&mut db, "add", add).unwrap();
        // Linked to a project on another host (or one removed since Duolo started).
        let mut library: Vec<Connection> =
            serde_json::from_value(host.storage.lock().unwrap()[LIBRARY].clone()).unwrap();
        library[0].projects.push("remote".into());
        host.storage.lock().unwrap().insert(LIBRARY.into(), json!(library));
        let edit = json!({ "id": id, "name": "A", "target": { "kind": "sqlite", "path": second } });
        let next = run(&mut db, "update", edit).unwrap();
        assert_ne!(next, id);
        assert_eq!(run(&mut db, "library", json!({})).unwrap()[0]["id"], next, "the window gets the id it now has");
    }

    #[test]
    fn a_slow_server_doesnt_hold_the_plugin_up() {
        let (wait, over) = std::sync::mpsc::channel::<()>();
        let timeout = Duration::from_millis(50);
        let slow = within(timeout, move || {
            let _ = over.recv();
            Ok(Value::Null)
        });
        drop(wait);
        assert_eq!(slow.unwrap_err().message, crate::Refusal::failed(crate::timed_out(timeout)).0);
        assert_eq!(within(Duration::from_secs(5), || Ok(json!(1))).unwrap(), 1);
    }

    #[test]
    fn a_lost_database_password_can_be_typed_again_behind_ssh() {
        let (db, host) = start(json!({ "projects": [], "tasks": [] }));
        let ssh = json!({"kind":"postgres","host":"db","port":5432,"database":"shop","user":"app","tls":false,"ssh":{"host":"jump"}});
        let old = Connection { id: "a".into(), name: "A".into(), target: parse(ssh).unwrap(), projects: Vec::new() };
        let typed = || Secrets { password: "new".into(), ssh: String::new() };
        assert_eq!(db.resolve_secrets(Some(&old), &old.target, typed()).unwrap().ssh, "");
        host.secrets.lock().unwrap().insert(ssh_key(&old), "phrase".into());
        let both = db.resolve_secrets(Some(&old), &old.target, typed()).unwrap();
        assert_eq!((both.password.as_str(), both.ssh.as_str()), ("new", "phrase"));
    }

    #[test]
    fn an_unreadable_library_is_never_saved_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new.db");
        rusqlite::Connection::open(&file).unwrap();
        let (mut db, host) = start(json!({ "projects": [{ "id": "shop" }], "tasks": [] }));
        let stored = json!([
            { "id": "good", "name": "Good", "target": { "kind": "sqlite", "path": "/x.db" }, "projects": ["shop"] },
            { "id": "bad", "name": "Bad", "target": { "kind": "sqlite" }, "projects": ["shop"] },
        ]);
        host.storage.lock().unwrap().insert(LIBRARY.into(), stored.clone());
        let add = json!({ "projects": [], "name": "", "target": { "kind": "sqlite", "path": file }, "password": "" });
        assert!(run(&mut db, "add", add).is_err());
        assert!(run(&mut db, "library", json!({})).is_err(), "an error, not an empty list");
        assert_eq!(host.storage.lock().unwrap()[LIBRARY], stored);
    }

    #[test]
    fn a_new_connection_is_linked_to_the_projects_it_was_added_for() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new.db");
        rusqlite::Connection::open(&file).unwrap();
        let (mut plugin, host) = start(json!({ "projects": [{ "id": "shop" }, { "id": "blog" }], "tasks": [] }));
        let target = json!({ "kind": "sqlite", "path": file });
        let add =
            json!({ "project": "shop", "projects": ["blog", "shop"], "name": "", "target": target, "password": "" });
        run(&mut plugin, "add", add).unwrap();
        assert_eq!(run(&mut plugin, "library", json!({})).unwrap()[0]["projects"], json!(["blog", "shop"]));
        assert!(host.grants.lock().unwrap().is_empty(), "no task gets it before the user grants it");
    }

    #[test]
    fn agents_use_only_what_their_task_was_granted() {
        let dir = tempfile::tempdir().unwrap();
        let (mut plugin, host) = start(json!({ "projects": [{ "id": "shop" }], "tasks": [] }));
        let file = dir.path().join("shop.db");
        rusqlite::Connection::open(&file).unwrap().execute_batch("CREATE TABLE seed (n INTEGER)").unwrap();
        let target = json!({ "kind": "sqlite", "path": file });
        let id = run(&mut plugin, "add", json!({ "projects": ["shop"], "name": "", "target": target, "password": "" }))
            .unwrap();
        let id = id.as_str().unwrap().to_string();
        let list = run(&mut plugin, "list", json!({ "project": "shop" })).unwrap();
        assert_eq!(list[0][0]["name"], "shop", "named after the file");
        run(&mut plugin, "run", json!({ "project": "shop", "id": id, "operation": { "action": "execute", "sql": "CREATE TABLE t (n INTEGER)" } }))
            .unwrap();

        let query = json!({ "connection": id, "sql": "SELECT count(*) FROM t" });
        let refused = tool(&mut plugin, "db_query", &[], query.clone()).unwrap_err();
        assert_eq!(refused.message, crate::Refusal::access().0);
        assert_eq!(tool(&mut plugin, "db_list_connections", &[], json!({})).unwrap(), json!([]));
        let read = [(id.as_str(), "read")];
        assert_eq!(tool(&mut plugin, "db_query", &read, query).unwrap()["rows"], json!([["0"]]));
        let insert = json!({ "connection": id, "sql": "INSERT INTO t VALUES (1)" });
        assert!(tool(&mut plugin, "db_execute", &read, insert.clone()).is_err(), "read only");
        tool(&mut plugin, "db_execute", &[(id.as_str(), "write")], insert).unwrap();
        assert_eq!(tool(&mut plugin, "db_list_connections", &read, json!({})).unwrap()[0]["access"], "read");

        let history = run(&mut plugin, "history", json!({ "project": "shop", "id": id })).unwrap();
        assert_eq!(history.as_array().unwrap().len(), 4);
        assert_eq!(history[0]["task"], 3, "newest first, with the task that ran it");

        run(&mut plugin, "setDefault", json!({ "project": "shop", "id": id, "access": "read" })).unwrap();
        run(&mut plugin, "grant", json!({ "project": "shop", "task": 3, "id": id, "access": "write" })).unwrap();
        assert!(
            run(&mut plugin, "grant", json!({ "project": "shop", "task": 3, "id": "nope", "access": "read" })).is_err()
        );
        run(&mut plugin, "remove", json!({ "project": "shop", "id": id })).unwrap();
        let grants = host.grants.lock().unwrap()["shop"].clone();
        assert!(grants.defaults.is_empty() && grants.tasks.iter().all(|t| t.grants.is_empty()), "{grants:?}");
    }

    #[test]
    fn split_tasks_change_only_their_own_saved_query() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saved.db");
        rusqlite::Connection::open(&path).unwrap();
        let (mut db, host) = start(json!({"projects":[{"id":"shop"}]}));
        let id = run(
            &mut db,
            "add",
            json!({"projects":["shop"],"name":"A","target":{"kind":"sqlite","path":path},"password":""}),
        )
        .unwrap();
        let change = |db: &mut Database, sql: &str, saved: bool| {
            run(db, "setSavedQuery", json!({"project":"shop","id":id,"sql":sql,"saved":saved}))
        };
        let key = format!("saved/{}", id.as_str().unwrap());
        change(&mut db, "SELECT 1", true).unwrap();
        change(&mut db, "SELECT 2", true).unwrap();
        change(&mut db, "SELECT 1", true).unwrap();
        assert_eq!(host.storage.lock().unwrap()[&key], json!(["SELECT 2", "SELECT 1"]));
        change(&mut db, "SELECT 1", false).unwrap();
        assert_eq!(host.storage.lock().unwrap()[&key], json!(["SELECT 2"]));
        run(&mut db, "remove", json!({"project":"shop","id":id})).unwrap();
        assert!(change(&mut db, "SELECT 1", true).is_err());
        assert!(!host.storage.lock().unwrap().contains_key(&key));
    }

    #[test]
    fn renaming_keeps_grants_but_retargeting_rotates_identity() {
        let dir = tempfile::tempdir().unwrap();
        let (mut plugin, host) = start(json!({ "projects": [{ "id": "shop" }], "tasks": [] }));
        let (first, second) = (dir.path().join("a.db"), dir.path().join("b.db"));
        for file in [&first, &second] {
            rusqlite::Connection::open(file).unwrap().execute_batch("CREATE TABLE t (n INTEGER)").unwrap();
        }
        let target = json!({ "kind": "sqlite", "path": first });
        let id =
            run(&mut plugin, "add", json!({ "projects": ["shop"], "name": "A", "target": target, "password": "" }))
                .unwrap();
        run(&mut plugin, "setDefault", json!({ "project": "shop", "id": id, "access": "read" })).unwrap();
        run(&mut plugin, "grant", json!({"project":"shop","task":3,"id":id,"access":"write"})).unwrap();
        assert_eq!(
            run(&mut plugin, "update", json!({"project":"shop","id":id,"name":"renamed","target":target})).unwrap(),
            id
        );
        assert_eq!(run(&mut plugin, "list", json!({"project":"shop","task":3})).unwrap()[0][1], "write");
        run(&mut plugin, "run", json!({"project":"shop","id":id,"operation":{"action":"query","sql":"SELECT 1"}}))
            .unwrap();
        let saved = format!("saved/{}", id.as_str().unwrap());
        host.storage.lock().unwrap().insert(saved.clone(), json!(["SELECT 1"]));
        let target = json!({ "kind": "sqlite", "path": second });
        let edit = json!({ "project": "shop", "id": id, "name": "", "target": target });
        let next = run(&mut plugin, "update", edit).unwrap();
        assert_ne!(next, id);
        assert!(plugin.connection("shop", id.as_str().unwrap()).is_err());
        assert_eq!(run(&mut plugin, "history", json!({"project":"shop","id":next})).unwrap(), json!([]));
        assert_eq!(run(&mut plugin, "list", json!({"project":"shop","task":3})).unwrap()[0][1], Value::Null);
        let id = next;
        assert!(!host.storage.lock().unwrap().contains_key(&saved));
        let list = run(&mut plugin, "list", json!({ "project": "shop" })).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0][0]["name"], "b", "named after the new file");
        assert_eq!(list[0][0]["default_access"], Value::Null);
        let tested =
            run(&mut plugin, "test", json!({ "project": "shop", "target": { "kind": "sqlite", "path": first } }))
                .unwrap();
        assert!(!tested["version"].as_str().unwrap().is_empty());
        assert_eq!(tested["tables"], 1);
        assert_eq!(run(&mut plugin, "list", json!({ "project": "shop" })).unwrap()[0][0]["ok"], true);
        let missing = json!({ "kind": "sqlite", "path": dir.path().join("none/c.db") });
        let edit = json!({ "project": "shop", "id": id, "name": "C", "target": missing });
        assert!(run(&mut plugin, "update", edit).is_err(), "only a connection that works is saved");
        assert_eq!(run(&mut plugin, "list", json!({ "project": "shop" })).unwrap()[0][0]["name"], "b");

        // Another server with the password left empty: the saved one is not sent there.
        let pg = |server: &str| json!({ "kind": "postgres", "host": server, "port": 5432, "database": "shop", "user": "app", "tls": true });
        let c = Connection {
            id: "c1".into(),
            name: "Shop".into(),
            target: parse(pg("db.local")).unwrap(),
            projects: vec!["shop".into()],
        };
        host.storage.lock().unwrap().get_mut(LIBRARY).unwrap().as_array_mut().unwrap().push(json!(c));
        host.secrets.lock().unwrap().insert(secret_key(&c), "s3cret".into());
        let edit = json!({ "project": "shop", "id": "c1", "name": "Shop", "target": pg("evil.example") });
        let err = run(&mut plugin, "update", edit).unwrap_err();
        assert_eq!(err.message, duolo_core::t("db.error.passwordNeeded"));
        assert!(same_account(&c.target, &parse(pg("db.local")).unwrap()));
        assert_eq!(host.secrets.lock().unwrap().len(), 1);
    }

    #[test]
    fn passwords_are_secrets_bound_to_the_target() {
        let (plugin, host) = start(json!({ "projects": [], "tasks": [] }));
        let target = |host: &str| -> Target {
            parse(json!({"kind":"postgres","host":host,"port":5432,"database":"shop","user":"app","tls":true})).unwrap()
        };
        let c = Connection { id: "c1".into(), name: "Shop".into(), target: target("db.local"), projects: vec![] };
        host.secrets.lock().unwrap().insert(secret_key(&c), "s3cret".into());
        assert_eq!(plugin.password(&c).unwrap(), "s3cret");
        let moved = Connection { target: target("evil.example"), ..c.clone() };
        assert_ne!(secret_key(&moved), secret_key(&c), "another server never gets the saved password");
        plugin.forget_password(&c).unwrap();
        assert!(host.secrets.lock().unwrap().is_empty());
        assert!(plugin.password(&c).is_err(), "none saved");
    }

    #[test]
    fn an_ssh_server_has_its_own_secret_kept_only_for_itself() {
        let (plugin, host) = start(json!({ "projects": [], "tasks": [] }));
        let target = |ssh: Value| -> Target {
            parse(json!({"kind":"mysql","host":"localhost","port":3306,"database":"shop","user":"app","tls":false,"ssh":ssh}))
                .unwrap()
        };
        let c = Connection {
            id: "c1".into(),
            name: "Shop".into(),
            target: target(json!({"host":"jump","user":"me"})),
            projects: vec![],
        };
        let typed = |password: &str, ssh: &str| Secrets { password: password.into(), ssh: ssh.into() };
        plugin.save_secrets(&c, typed("db", "hop")).unwrap();
        let saved = secrets(host.as_ref(), &c).unwrap();
        assert_eq!((saved.password.as_str(), saved.ssh.as_str()), ("db", "hop"));

        // Saved again for the same connection, half of it failing: what it signs in with is still there.
        host.failing.lock().unwrap().push(ssh_key(&c).leak());
        assert!(plugin.save_secrets(&c, typed("db", "hop")).is_err());
        host.failing.lock().unwrap().clear();
        let saved = secrets(host.as_ref(), &c).unwrap();
        assert_eq!((saved.password.as_str(), saved.ssh.as_str()), ("db", "hop"));

        // Another account on the jump host: the database's password stays, the jump host's doesn't.
        let other = target(json!({"host":"jump","user":"root"}));
        let kept = plugin.resolve_secrets(Some(&c), &other, typed("", "")).unwrap();
        assert_eq!((kept.password.as_str(), kept.ssh.as_str()), ("db", ""));
        // `localhost` behind another jump host, or behind none, is another database.
        for elsewhere in [json!({"host":"evil","user":"me"}), Value::Null] {
            assert!(plugin.resolve_secrets(Some(&c), &target(elsewhere), typed("", "")).is_err());
        }
        plugin.forget_password(&c).unwrap();
        assert!(host.secrets.lock().unwrap().is_empty());
    }

    #[test]
    fn only_effective_access_changes_invalidate_approvals() {
        let (mut db, _) = start(json!({"projects":[{"id":"shop"}]}));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("defaults.db");
        let target = json!({"kind":"sqlite","path":file});
        rusqlite::Connection::open(&file).unwrap().execute_batch("CREATE TABLE t (n INTEGER)").unwrap();
        let id = run(&mut db, "add", json!({"projects":["shop"],"name":"Data","target":target,"password":""})).unwrap();
        let grant = json!({"project":"shop","task":3,"id":id,"access":"ask"});
        run(&mut db, "grant", grant.clone()).unwrap();
        let ask = [(id.as_str().unwrap(), "ask")];
        let sql = json!({"connection":"Data","sql":"INSERT INTO t VALUES (1)"});
        let request = tool(&mut db, "db_execute", &ask, sql.clone()).unwrap();
        let read_default = json!({"project":"shop","id":id,"access":"read"});
        run(&mut db, "setDefault", read_default.clone()).unwrap();
        run(&mut db, "grant", grant).unwrap();
        assert_eq!(tool(&mut db, "db_request_status", &[], request.clone()).unwrap()["status"], "pending");
        let decision = json!({
            "project":"shop","task":3,"id":id,"request":request["request"],"decision":"once","target":target
        });
        run(&mut db, "resolve", decision).unwrap();
        let ask_default = json!({"project":"shop","id":id,"access":"ask"});
        run(&mut db, "setDefault", ask_default.clone()).unwrap();
        run(&mut db, "inherit", json!({"task":3,"id":id})).unwrap();
        assert_eq!(tool(&mut db, "db_request_status", &[], request).unwrap()["status"], "completed");
        let inherited = tool(&mut db, "db_execute", &ask, sql).unwrap();
        run(&mut db, "setDefault", ask_default).unwrap();
        assert_eq!(tool(&mut db, "db_request_status", &[], inherited.clone()).unwrap()["status"], "pending");
        run(&mut db, "setDefault", read_default).unwrap();
        assert_eq!(tool(&mut db, "db_request_status", &[], inherited).unwrap()["status"], "unavailable");
    }

    #[test]
    fn approvals_are_bound_to_task_connection_and_exact_statement() {
        let (mut plugin, _) = start(json!({"projects":[{"id":"shop"}]}));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.db");
        let conn = rusqlite::Connection::open(&file).unwrap();
        conn.execute_batch("CREATE TABLE t (n INTEGER)").unwrap();
        let count = || conn.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap();
        let id = run(
            &mut plugin,
            "add",
            json!({"projects":["shop"],"name":"sample","target":{"kind":"sqlite","path":file},"password":""}),
        )
        .unwrap();
        let grant = json!({"project":"shop","task":3,"id":id,"access":"ask"});
        run(&mut plugin, "grant", grant.clone()).unwrap();
        let ask = [(id.as_str().unwrap(), "ask")];
        let sql = json!({"connection":"sample","sql":"INSERT INTO t VALUES (?1)","params":[7]});
        let queued = tool(&mut plugin, "db_execute", &ask, sql.clone()).unwrap();
        assert_eq!(queued["executed"], false);
        assert_eq!(count(), 0);
        let mut decision = json!({"task":4,"project":"shop","id":id,"request":queued["request"],"decision":"once","target":{"kind":"sqlite","path":file},"sql":"DROP TABLE t"});
        assert!(run(&mut plugin, "resolve", decision.clone()).is_err());
        decision["task"] = json!(3);
        let mut stale = decision.clone();
        stale["target"]["path"] = json!("another.db");
        assert!(plugin.resolve(stale).is_err());
        let job = plugin.resolve(decision.clone()).unwrap();
        assert_eq!(tool(&mut plugin, "db_request_status", &[], decision.clone()).unwrap()["status"], "pending");
        assert!(plugin.resolve(decision.clone()).is_err());
        job().unwrap();
        assert_eq!(count(), 1);
        let mut refusal = decision.clone();
        refusal["request"] = tool(&mut plugin, "db_execute", &ask, sql.clone()).unwrap()["request"].clone();
        refusal["decision"] = json!("deny");
        assert_eq!(tool(&mut plugin, "db_execute", &ask, sql.clone()).unwrap()["status"], "busy");
        run(&mut plugin, "resolve", refusal.clone()).unwrap();
        assert_eq!(tool(&mut plugin, "db_request_status", &[], refusal).unwrap()["status"], "denied");
        assert_eq!(count(), 1);
        let pending = tool(&mut plugin, "db_execute", &ask, sql).unwrap();
        decision["request"] = pending["request"].clone();
        run(&mut plugin, "grant", json!({"project":"shop","task":3,"id":id,"access":null})).unwrap();
        assert!(plugin.resolve(decision.clone()).is_err());
        assert_eq!(tool(&mut plugin, "db_request_status", &[], queued).unwrap()["status"], "unavailable");
        let read =
            tool(&mut plugin, "db_request_access", &[], json!({"reason":"Read a sample","sql":"SELECT n FROM t"}))
                .unwrap();
        decision["request"] = read["request"].clone();
        run(&mut plugin, "resolve", decision.clone()).unwrap();
        assert_eq!(
            tool(&mut plugin, "db_request_status", &[], decision.clone()).unwrap()["result"]["rows"],
            json!([["7"]])
        );
        assert_eq!(tool(&mut plugin, "db_request_status", &[], decision).unwrap()["status"], "unavailable");
        assert!(tool(&mut plugin, "db_query", &[], json!({"connection":id,"sql":"SELECT n FROM t"})).is_err());
        let list = run(&mut plugin, "activity", json!({"project":"shop","task":3})).unwrap();
        let record = &list["records"][0]["record"]["id"];
        assert_eq!(record, &read["request"]);
        assert_eq!(
            run(&mut plugin, "activity", json!({"project":"shop","task":3,"record":record})).unwrap()["rows"],
            json!([["7"]])
        );
        assert_eq!(
            run(&mut plugin, "activity", json!({"project":"shop","task":4,"record":record})).unwrap(),
            Value::Null
        );
    }

    #[test]
    fn asking_to_write_raises_access_only_when_the_user_agrees() {
        let (mut plugin, host) = start(json!({"projects":[{"id":"shop"}]}));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.db");
        rusqlite::Connection::open(&file).unwrap().execute_batch("CREATE TABLE t (n INTEGER)").unwrap();
        let target = json!({"kind":"sqlite","path":file});
        let id = run(&mut plugin, "add", json!({"projects":["shop"],"name":"sample","target":target,"password":""}))
            .unwrap();
        run(&mut plugin, "grant", json!({"project":"shop","task":3,"id":id,"access":"read"})).unwrap();
        let read = [(id.as_str().unwrap(), "read")];
        let level = |host: &FakeHost| host.grants.lock().unwrap()["shop"].tasks[0].grants.clone();
        let ask = json!({"connection":"sample","write":true,"reason":"Fix the statuses"});
        assert!(tool(&mut plugin, "db_request_access", &[], ask.clone()).is_err(), "nothing to raise without access");
        let asked = tool(&mut plugin, "db_request_access", &read, ask.clone()).unwrap();
        assert_eq!(asked["status"], "pending");
        let shown = run(&mut plugin, "activity", json!({"project":"shop","task":3})).unwrap();
        assert_eq!((&shown["pending"]["write"], &shown["pending"]["operation"]), (&json!(true), &Value::Null));
        let mut decision =
            json!({"task":3,"project":"shop","id":id,"request":asked["request"],"decision":"once","target":target});
        assert!(run(&mut plugin, "resolve", decision.clone()).is_err(), "there is no statement to run");
        assert!(format!("{:?}", level(&host)).contains("read"));
        decision["decision"] = json!("ask");
        run(&mut plugin, "resolve", decision).unwrap();
        assert!(format!("{:?}", level(&host)).contains("ask"));
        let ask_now = [(id.as_str().unwrap(), "ask")];
        assert_eq!(tool(&mut plugin, "db_request_access", &ask_now, ask).unwrap()["status"], "granted");
    }

    #[test]
    fn suggested_queries_wait_for_the_user_and_run_nothing() {
        let (mut plugin, _) = start(json!({"projects":[{"id":"shop"}]}));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.db");
        rusqlite::Connection::open(&file).unwrap().execute_batch("CREATE TABLE t (n INTEGER)").unwrap();
        let target = json!({"kind":"sqlite","path":file});
        let id = run(&mut plugin, "add", json!({"projects":["shop"],"name":"sample","target":target,"password":""}))
            .unwrap();
        let read = [(id.as_str().unwrap(), "read")];
        let offer = |sql: &str| json!({"connection":"sample","query":2,"sql":sql,"note":"By month"});
        assert!(tool(&mut plugin, "db_propose_query", &[], offer("SELECT 1")).is_err());
        assert!(tool(&mut plugin, "db_propose_query", &read, offer(" ")).is_err());
        tool(&mut plugin, "db_propose_query", &read, offer("SELECT 1")).unwrap();
        tool(&mut plugin, "db_propose_query", &read, offer("DROP TABLE t")).unwrap();
        let list =
            |plugin: &mut Database, task: i64| run(plugin, "activity", json!({"project":"shop","task":task})).unwrap();
        let shown = list(&mut plugin, 3);
        assert_eq!(shown["proposals"].as_array().unwrap().len(), 1, "the later one took its place");
        assert_eq!(shown["proposals"][0]["sql"], "DROP TABLE t");
        assert_eq!(shown["records"], json!([]), "nothing ran");
        assert_eq!(list(&mut plugin, 4)["proposals"], json!([]));
        let settle = json!({"task":3,"id":shown["proposals"][0]["id"]});
        run(&mut plugin, "settle", settle).unwrap();
        assert_eq!(list(&mut plugin, 3)["proposals"], json!([]));
        let query = json!({"connection":"sample","sql":"SELECT n FROM t","title":" Rows ","measure":""});
        tool(&mut plugin, "db_query", &read, query).unwrap();
        let record = list(&mut plugin, 3)["records"][0]["record"].clone();
        assert_eq!((&record["title"], record.get("measure")), (&json!("Rows"), None));
        assert!(record["at"].as_u64().unwrap() / 1000 >= record["time"].as_u64().unwrap());
    }

    #[test]
    fn approval_preserves_integer_precision_and_retarget_retires_history() {
        let (mut db, _) = start(json!({"projects":[{"id":"shop"}]}));
        let pending = tool(&mut db, "db_request_access", &[], json!({"reason":"test"})).unwrap();
        assert_eq!(pending["status"], "no_connections");
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.sqlite");
        let second = dir.path().join("second.sqlite");
        for path in [&first, &second] {
            rusqlite::Connection::open(path).unwrap().execute_batch("CREATE TABLE t (v INTEGER)").unwrap();
        }
        let id = run(
            &mut db,
            "add",
            json!({"projects":["shop"],"name":"Data","target":{"kind":"sqlite","path":first},"password":""}),
        )
        .unwrap();
        let grant = json!({"project":"shop","task":3,"id":id,"access":"ask"});
        run(&mut db, "grant", grant).unwrap();
        let ask = [(id.as_str().unwrap(), "ask")];
        let sql = json!({"connection":"Data","sql":"INSERT INTO t VALUES (?1)","params":[9007199254740993_i64]});
        let req = tool(&mut db, "db_execute", &ask, sql).unwrap();
        let activity = run(&mut db, "activity", json!({"project":"shop","task":3})).unwrap();
        assert_eq!(activity["pending"]["operation"]["paramsText"], "[9007199254740993]");
        assert!(activity["pending"]["operation"].get("params").is_none());
        let decision = json!({"task":3,"project":"shop","id":id,"request":req["request"],"decision":"once","target":{"kind":"sqlite","path":first}});
        run(&mut db, "resolve", decision).unwrap();
        let v: i64 =
            rusqlite::Connection::open(&first).unwrap().query_row("SELECT v FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 9007199254740993_i64);
        run(&mut db, "grant", json!({"project":"shop","task":3,"id":id,"access":"write"})).unwrap();
        let new_id = run(
            &mut db,
            "update",
            json!({"project":"shop","id":id,"name":"Data","target":{"kind":"sqlite","path":second}}),
        )
        .unwrap();
        let list = run(&mut db, "list", json!({"project":"shop","task":3})).unwrap();
        assert_ne!(new_id, id);
        let hist = run(&mut db, "history", json!({"project":"shop","id":new_id})).unwrap();
        let act = run(&mut db, "activity", json!({"project":"shop","task":3})).unwrap();
        assert_eq!(list[0][1], Value::Null);
        assert_eq!(hist, json!([]));
        assert_eq!(act["records"], json!([]));
    }

    #[test]
    fn manual_grant_resolves_only_the_linked_request_and_running_results_survive() {
        let (mut db, _) = start(json!({"projects":[{"id":"shop"}]}));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.sqlite");
        rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE t (v INTEGER)").unwrap();
        let id = run(
            &mut db,
            "add",
            json!({"projects":["shop"],"name":"Data","target":{"kind":"sqlite","path":path},"password":""}),
        )
        .unwrap();
        let req = tool(&mut db, "db_request_access", &[], json!({"reason":"review"})).unwrap();
        run(&mut db, "grant", json!({"project":"shop","task":3,"id":id,"access":"read"})).unwrap();
        assert_eq!(tool(&mut db, "db_request_status", &[], req.clone()).unwrap()["status"], "pending");
        run(&mut db, "grant", json!({"project":"shop","task":3,"id":id,"access":"read","request":req["request"]}))
            .unwrap();
        assert_eq!(tool(&mut db, "db_request_status", &[], req).unwrap()["status"], "granted");
        let mut job1 = None;
        let mut original = Value::Null;
        for i in 0..17 {
            let req = tool(&mut db, "db_request_access", &[], json!({"reason":"read","sql":"SELECT 1"})).unwrap();
            let job=db.resolve(json!({"task":3,"project":"shop","id":id,"request":req["request"],"decision":"once","target":{"kind":"sqlite","path":path}})).unwrap();
            if i == 0 {
                original = req.clone();
                job1 = Some(job);
            } else {
                job().unwrap();
            }
        }
        let before = tool(&mut db, "db_request_status", &[], original.clone()).unwrap();
        job1.unwrap()().unwrap();
        let after = tool(&mut db, "db_request_status", &[], original).unwrap();
        assert_eq!(before["status"], "pending");
        assert_eq!(after["status"], "completed");
        let mut sql = "SELECT 1".to_string();
        sql.push_str(&" ".repeat(2048 - sql.len()));
        sql.push_str(" WHERE 0");
        run(&mut db, "run", json!({"project":"shop","id":id,"operation":{"action":"query","sql":sql}})).unwrap();
        let hist = run(&mut db, "history", json!({"project":"shop","id":id})).unwrap();
        assert_eq!(hist[0]["complete"], false);
    }

    #[test]
    fn returning_to_the_first_page_does_not_repeat_the_query_in_history() {
        let (mut db, _) = start(json!({"projects":[]}));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        rusqlite::Connection::open(&path).unwrap();
        let id =
            run(&mut db, "add", json!({"name":"Test","target":{"kind":"sqlite","path":path},"password":""})).unwrap();
        let sql =
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<201) SELECT i FROM n ORDER BY i";
        let query = json!({"action":"query","sql":sql});
        let mut page = query.clone();
        run(&mut db, "run", json!({"id":id,"operation":query})).unwrap();
        for (offset, first) in [(200, "201"), (0, "1")] {
            page["offset"] = json!(offset);
            let result = run(&mut db, "run", json!({"id":id,"operation":page})).unwrap();
            assert_eq!(result["rows"][0][0], first);
        }
        page["cell"] = json!(0);
        run(&mut db, "run", json!({"id":id,"operation":page})).unwrap();
        let history = |db: &mut Database| run(db, "history", json!({"id":id})).unwrap().as_array().unwrap().len();
        assert_eq!(history(&mut db), 1);
        run(&mut db, "run", json!({"id":id,"operation":query})).unwrap();
        assert_eq!(history(&mut db), 2, "running the same query again is a separate action");
    }

    #[test]
    fn schema_pages_and_dropped_jobs() {
        let (mut db, _) = start(json!({"projects":[{"id":"shop"}]}));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.sqlite");
        let conn = rusqlite::Connection::open(&path).unwrap();
        let sql = (0..201).map(|i| format!("CREATE TABLE table_{i:03} (v INTEGER);")).collect::<String>();
        conn.execute_batch(&sql).unwrap();
        let id = run(
            &mut db,
            "add",
            json!({"projects":["shop"],"name":"Data","target":{"kind":"sqlite","path":path},"password":""}),
        )
        .unwrap();
        let results = run(&mut db, "run", json!({"project":"shop","id":id,"operation":{"action":"schema"}})).unwrap();
        assert_eq!(results["truncated"], true);
        let page = run(&mut db, "run", json!({"project":"shop","id":id,"operation":{"action":"schema","offset":200}}))
            .unwrap();
        assert_eq!(page["rows"][0][1], "table_200");
        assert_eq!(page["truncated"], false);
        for (search, n) in [("TABLE_200", 1), ("%", 0), ("_", 200)] {
            let page = tool(
                &mut db,
                "db_describe",
                &[(id.as_str().unwrap(), "read")],
                json!({"connection":id,"search":search}),
            )
            .unwrap();
            assert_eq!(page["rows"].as_array().unwrap().len(), n);
        }
        let req = tool(&mut db, "db_request_access", &[], json!({"reason":"read"})).unwrap();
        let job=db.resolve(json!({"task":3,"project":"shop","id":id,"request":req["request"],"decision":"read","target":{"kind":"sqlite","path":path}})).unwrap();
        drop(job);
        let list = run(&mut db, "list", json!({"project":"shop","task":3})).unwrap();
        let status = tool(&mut db, "db_request_status", &[], req).unwrap();
        assert_eq!(list[0][1], "read");
        assert_eq!(status["status"], "granted");
        let req = tool(&mut db, "db_request_access", &[], json!({"reason":"read","sql":"SELECT 1"})).unwrap();
        drop(db.resolve(json!({"task":3,"project":"shop","id":id,"request":req["request"],"decision":"once","target":{"kind":"sqlite","path":path}})).unwrap());
        let status = tool(&mut db, "db_request_status", &[], req).unwrap();
        assert_eq!(status["status"], "failed");
        assert_eq!(status["executed"], false);
    }
}

//! The plugin's code: commands for its panel (the SQL editor), tools for agents, and moving the connections it
//! had before it was a plugin (docs/plugin-database.md).
//!
//! Connections live in the plugin's storage, one key per project. Passwords are secrets, keyed by the
//! connection and a hash of its target, so a hand-edited connection never sends a saved password to another
//! server. Which tasks may use a connection are grants: `read` or `write`, the project's default and each
//! task's own setting, kept by Duolo.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use duolo_plugin_api::protocol::{
    method, CommandRunParams, ErrorCode, GrantInheritParams, GrantSetParams, GrantsGetParams, InitializeResult,
    LegacySecretParams, ProjectGrants, SecretSetParams, SecretValue, StorageKey, StorageKeys, StorageSetParams,
    StorageValue, ToolCallParams,
};
use duolo_plugin_api::{HostApi, HostApiExt, Job, NativeEntry, NativePlugin, PluginError, TaskId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::detect::detect;
use crate::model::{Access, Action, Connection, Operation, Target, DRIVERS};

pub const PLUGIN_ID: &str = "duolo.database";

/// Where Duolo kept the passwords before the database was a plugin (read through `legacy/secret`).
const OLD_SECRETS: &str = "io.duolo.database";

/// Storage keys: a project's connections, and the mark that the old ones were moved.
const CONNECTIONS: &str = "connections/";
const MOVED: &str = "moved-from-state";
/// Statements kept in the history, across connections.
const HISTORY: usize = 100;

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry { id: PLUGIN_ID.into(), manifest: None, make: Arc::new(|| Box::new(Database::default())) }
}

/// One statement run on a connection, for the history tab.
#[derive(Debug, Clone, Serialize)]
pub struct Record {
    task: Option<TaskId>,
    action: Action,
    sql: String,
    success: bool,
    time: u64,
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

#[derive(Default)]
struct Database {
    host: Option<Arc<dyn HostApi>>,
    /// Shared with the statements running as jobs.
    history: Arc<Mutex<VecDeque<(String, Record)>>>,
    /// Connection id → whether it connected the last time; shared with the jobs.
    status: Arc<Mutex<HashMap<String, bool>>>,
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

/// What the old desktop code called the password's entry in the credential store (`io.duolo.database`).
fn secret_key(c: &Connection) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(serde_json::to_vec(&c.target).unwrap_or_default());
    format!("{}-{hash:x}", c.id)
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

impl Database {
    fn host(&self) -> Result<&Arc<dyn HostApi>, PluginError> {
        self.host.as_ref().ok_or_else(|| failed("not started"))
    }

    fn storage_get<T: DeserializeOwned + Default>(&self, key: &str) -> Result<T, PluginError> {
        let value: StorageValue = self.host()?.call_as(method::STORAGE_GET, StorageKey { key: key.into() })?;
        Ok(serde_json::from_value(value.value).unwrap_or_default())
    }

    fn storage_set(&self, key: &str, value: impl Serialize) -> Result<(), PluginError> {
        let value = serde_json::to_value(value).map_err(failed)?;
        self.host()?.call(method::STORAGE_SET, json!(StorageSetParams { key: key.into(), value })).map(|_| ())
    }

    fn connections(&self, project: &str) -> Result<Vec<Connection>, PluginError> {
        self.storage_get(&format!("{CONNECTIONS}{project}"))
    }

    fn save_connections(&self, project: &str, connections: &[Connection]) -> Result<(), PluginError> {
        let key = format!("{CONNECTIONS}{project}");
        if connections.is_empty() {
            return self.host()?.call(method::STORAGE_DELETE, json!(StorageKey { key })).map(|_| ());
        }
        self.storage_set(&key, connections)
    }

    fn connection(&self, project: &str, id: &str) -> Result<Connection, PluginError> {
        let found = self.connections(project)?.into_iter().find(|c| c.id == id);
        found.ok_or_else(|| refused(crate::Refusal::access()))
    }

    /// The projects with connections.
    fn projects(&self) -> Result<Vec<String>, PluginError> {
        let keys: StorageKeys = self.host()?.call_as(method::STORAGE_KEYS, Value::Null)?;
        Ok(keys.keys.into_iter().filter_map(|k| k.strip_prefix(CONNECTIONS).map(str::to_string)).collect())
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
        password(self.host()?.as_ref(), c)
    }

    /// Deletes the saved password. `old_too` also deletes the one saved before the database was a plugin, which
    /// every Duolo data folder on this computer shares: only when the user removes the connection themselves.
    fn forget_password(&self, c: &Connection, old_too: bool) -> Result<(), PluginError> {
        if c.target.needs_password() {
            self.host()?.call(method::SECRETS_DELETE, json!(StorageKey { key: secret_key(c) }))?;
            if old_too {
                let old = LegacySecretParams { service: OLD_SECRETS.into(), key: secret_key(c), delete: true };
                let _ = self.host()?.call(method::LEGACY_SECRET, json!(old));
            }
        }
        Ok(())
    }

    /// Runs one statement and keeps it in the history, as a job: a statement may take seconds, and the
    /// panel and other agents' statements don't wait behind it.
    fn execute(&self, c: Connection, task: Option<TaskId>, op: Operation, access: Access) -> Result<Job, PluginError> {
        let (host, history, status) = (self.host()?.clone(), self.history.clone(), self.status.clone());
        Ok(Box::new(move || {
            let result = password(host.as_ref(), &c).and_then(|password| {
                crate::run(&c, &password, &op, access).map_err(|e| match e.downcast::<crate::Refusal>() {
                    Ok(user) => refused(user),
                    Err(e) => failed(format!("{e:#}")),
                })
            });
            let record = Record {
                task,
                action: op.action,
                sql: op.sql.chars().take(2048).collect(),
                success: result.is_ok(),
                time: duolo_core::text::now_secs(),
            };
            let mut history = history.lock().unwrap_or_else(|p| p.into_inner());
            history.push_back((c.id.clone(), record));
            if history.len() > HISTORY {
                history.pop_front();
            }
            drop(history);
            if result.is_ok() {
                status.lock().unwrap_or_else(|p| p.into_inner()).insert(c.id.clone(), true);
            }
            serde_json::to_value(result?).map_err(failed)
        }))
    }

    /// The panel's `run`: the user's own editor, everything the connection allows.
    fn run_statement(&self, args: Value) -> Result<Job, PluginError> {
        #[derive(Deserialize)]
        struct Run {
            project: String,
            id: String,
            operation: Operation,
        }
        let Run { project, id, operation } = parse(args)?;
        let c = self.connection(&project, &id)?;
        self.execute(c, None, operation, Access::Write)
    }

    /// An agent's `db_describe`, `db_query` or `db_execute`; `None` for another tool.
    fn tool_statement(&self, params: &ToolCallParams) -> Option<Result<Job, PluginError>> {
        let action = match params.tool.as_str() {
            "db_describe" => Action::Schema,
            "db_query" => Action::Query,
            "db_execute" => Action::Execute,
            _ => return None,
        };
        let prepared = self.granted(params).and_then(|(c, access)| {
            let args = &params.arguments;
            let text = |key: &str| args[key].as_str().map(str::to_string);
            let op = Operation {
                action,
                table: text("table"),
                schema: text("schema"),
                sql: text("sql").unwrap_or_default(),
                params: args["params"].as_array().cloned().unwrap_or_default(),
            };
            self.execute(c, Some(params.task), op, access)
        });
        Some(prepared)
    }

    /// Before it was a plugin, connections were kept with the projects in Duolo's state and the grants on the
    /// connections and tasks. Moved once; the old fields stay for older versions. Connections of projects that
    /// are gone are forgotten, passwords included. Nothing happens without the list of projects (Duolo could
    /// not read its state): no list is not "no projects".
    fn tidy(&self) -> Result<(), PluginError> {
        let state = self.host()?.call(method::LEGACY_STATE, Value::Null)?;
        let Some(projects) = state.get("projects").and_then(Value::as_array) else {
            return Ok(());
        };
        let empty = Vec::new();
        if !self.storage_get::<bool>(MOVED)? {
            for project in projects {
                let Some(id) = project["id"].as_str() else { continue };
                let old: Vec<Connection> = serde_json::from_value(project["databases"].clone()).unwrap_or_default();
                if old.is_empty() || !self.connections(id)?.is_empty() {
                    continue;
                }
                self.save_connections(id, &old)?;
                for c in old.iter().filter(|c| c.default_access.is_some()) {
                    self.set_grant(id, None, &c.id, c.default_access)?;
                }
            }
            for task in state["tasks"].as_array().unwrap_or(&empty) {
                let (Some(id), Some(project)) = (task["id"].as_u64(), task["project"].as_str()) else { continue };
                let own: BTreeMap<String, Option<Access>> =
                    serde_json::from_value(task["databases"].clone()).unwrap_or_default();
                for (connection, access) in own {
                    self.set_grant(project, Some(TaskId(id)), &connection, access)?;
                }
            }
            self.storage_set(MOVED, true)?;
        }
        let known: Vec<&str> = projects.iter().filter_map(|p| p["id"].as_str()).collect();
        for project in self.projects()?.into_iter().filter(|p| !known.contains(&p.as_str())) {
            for c in self.connections(&project)? {
                self.forget_password(&c, false)?;
            }
            self.save_connections(&project, &[])?;
        }
        Ok(())
    }

    fn add(&self, args: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Add {
            project: String,
            name: String,
            target: Target,
            password: String,
        }
        let Add { project, name, target, password } = parse(args)?;
        let name = match name.trim() {
            "" => default_name(&target),
            name => name.to_owned(),
        };
        let c = Connection { default_access: None, id: uuid::Uuid::new_v4().to_string(), name, target };
        // Saved only after it connects; the password is taken back when saving the connection fails.
        self.check(&c, &password)?;
        if c.target.needs_password() {
            let params = SecretSetParams { key: secret_key(&c), value: password };
            self.host()?.call(method::SECRETS_SET, json!(params))?;
        }
        let mut connections = self.connections(&project)?;
        connections.push(c.clone());
        if let Err(err) = self.save_connections(&project, &connections) {
            let _ = self.forget_password(&c, false);
            return Err(err);
        }
        Ok(json!(c.id))
    }

    /// Changes a saved connection in place, so the tasks' grants stay. An empty password keeps the saved one,
    /// but only for the same server and account: a saved password never goes to another server.
    fn update(&self, args: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Update {
            project: String,
            id: String,
            name: String,
            target: Target,
            #[serde(default)]
            password: String,
        }
        let Update { project, id, name, target, password: typed } = parse(args)?;
        let old = self.connection(&project, &id)?;
        let name = match name.trim() {
            "" => default_name(&target),
            name => name.to_owned(),
        };
        let c = Connection { default_access: None, id, name, target };
        let password = self.resolve_password(Some(&old), &c.target, typed)?;
        self.check(&c, &password)?;
        let moved = secret_key(&old) != secret_key(&c);
        if c.target.needs_password() {
            let params = SecretSetParams { key: secret_key(&c), value: password };
            self.host()?.call(method::SECRETS_SET, json!(params))?;
        }
        let connections: Vec<Connection> = self
            .connections(&project)?
            .into_iter()
            .map(|saved| if saved.id == c.id { c.clone() } else { saved })
            .collect();
        if let Err(err) = self.save_connections(&project, &connections) {
            if moved {
                let _ = self.forget_password(&c, false);
            }
            return Err(err);
        }
        if moved {
            self.forget_password(&old, false)?;
        }
        Ok(json!(c.id))
    }

    /// The password to connect with: the one typed, or else the saved one of the connection being edited, but
    /// only for the same server and account.
    fn resolve_password(
        &self,
        old: Option<&Connection>,
        target: &Target,
        typed: String,
    ) -> Result<String, PluginError> {
        if !target.needs_password() {
            return Ok(String::new());
        }
        if !typed.is_empty() {
            return Ok(typed);
        }
        match old {
            Some(old) if same_account(&old.target, target) => password(self.host()?.as_ref(), old),
            Some(_) => Err(refused(crate::Refusal(duolo_core::t("db.error.passwordNeeded")))),
            None => Ok(String::new()),
        }
    }

    /// Connects once, remembers whether it worked, and says what it reached: the server's version and how
    /// many tables it has.
    fn check(&self, c: &Connection, password: &str) -> Result<Value, PluginError> {
        let result = check(c, password);
        self.status.lock().unwrap_or_else(|p| p.into_inner()).insert(c.id.clone(), result.is_ok());
        result
    }

    /// The panel's "Test connection": a connection being added (no `id`) or edited, nothing saved. A job:
    /// connecting may take seconds.
    fn test(&self, args: Value) -> Result<Job, PluginError> {
        #[derive(Deserialize)]
        struct Test {
            project: String,
            #[serde(default)]
            id: Option<String>,
            target: Target,
            #[serde(default)]
            password: String,
        }
        let Test { project, id, target, password: typed } = parse(args)?;
        let old = id.map(|id| self.connection(&project, &id)).transpose()?;
        let password = self.resolve_password(old.as_ref(), &target, typed)?;
        let c =
            Connection { default_access: None, id: old.map(|c| c.id).unwrap_or_default(), name: String::new(), target };
        let status = self.status.clone();
        Ok(Box::new(move || {
            let result = check(&c, &password);
            // Only a saved connection has a status; a new one is not in the list yet.
            if !c.id.is_empty() {
                status.lock().unwrap_or_else(|p| p.into_inner()).insert(c.id.clone(), result.is_ok());
            }
            result
        }))
    }

    fn remove(&self, project: &str, id: &str) -> Result<(), PluginError> {
        let c = self.connection(project, id)?;
        let left: Vec<Connection> = self.connections(project)?.into_iter().filter(|c| c.id != id).collect();
        self.save_connections(project, &left)?;
        let grants = self.grants(project)?;
        if grants.defaults.contains_key(id) {
            self.set_grant(project, None, id, None)?;
        }
        for task in grants.tasks.iter().filter(|t| t.grants.contains_key(id)) {
            let params = GrantInheritParams { task: task.task, resource: id.into() };
            self.host()?.call(method::GRANTS_INHERIT, json!(params))?;
        }
        self.forget_password(&c, true)
    }

    /// Every task of the project and what it may do with the connection.
    fn grant_views(&self, project: &str, id: &str) -> Result<Vec<GrantView>, PluginError> {
        self.connection(project, id)?;
        let grants = self.grants(project)?;
        let overview = self.host()?.overview()?;
        let history = self.history.lock().unwrap_or_else(|p| p.into_inner());
        Ok(overview
            .tasks
            .iter()
            .filter(|t| t.project == project)
            .map(|t| {
                let (access, overridden) = task_access(&grants, t.id, id);
                let runs = history.iter().filter(|(c, r)| c == id && r.task == Some(t.id));
                let (used, last) = runs.fold((0, None), |(n, _), (_, r)| (n + 1, Some(r.time)));
                GrantView { task: t.id, access, overridden, used, last }
            })
            .collect())
    }

    /// The connection an agent's tool call names, among those the task may use.
    fn granted(&self, params: &ToolCallParams) -> Result<(Connection, Access), PluginError> {
        let id = params.arguments["connection"].as_str().unwrap_or_default();
        let access = access(params.grants.get(id)).ok_or_else(|| refused(crate::Refusal::access()))?;
        for project in self.projects()? {
            if let Some(c) = self.connections(&project)?.into_iter().find(|c| c.id == id) {
                return Ok((c, access));
            }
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

/// A connection's saved password.
fn password(host: &dyn HostApi, c: &Connection) -> Result<String, PluginError> {
    if !c.target.needs_password() {
        return Ok(String::new());
    }
    let key = secret_key(c);
    let saved: SecretValue = host.call_as(method::SECRETS_GET, StorageKey { key: key.clone() })?;
    if let Some(password) = saved.value {
        return Ok(password);
    }
    // Saved before the database was a plugin: move it over the first time it is used.
    let old = LegacySecretParams { service: OLD_SECRETS.into(), key: key.clone(), delete: false };
    let old: SecretValue = host.call_as(method::LEGACY_SECRET, old)?;
    let password = old.value.ok_or_else(|| refused(crate::Refusal::failed("no saved password")))?;
    let params = SecretSetParams { key, value: password.clone() };
    // The old entry stays: an older Duolo still reads it there.
    host.call(method::SECRETS_SET, json!(params))?;
    Ok(password)
}

/// Connects and asks for the server's version and its tables: a connection is saved only when it works.
fn check(c: &Connection, password: &str) -> Result<Value, PluginError> {
    let sql = match c.target {
        Target::Sqlite { .. } => "SELECT sqlite_version()",
        Target::Postgres { .. } => "SHOW server_version",
        Target::Mysql { .. } | Target::Mariadb { .. } => "SELECT VERSION()",
    };
    let run = |action, sql: &str| {
        let op = Operation { action, sql: sql.into(), params: vec![], table: None, schema: None };
        crate::run(c, password, &op, Access::Read).map_err(|e| match e.downcast::<crate::Refusal>() {
            Ok(user) => refused(user),
            Err(e) => failed(format!("{e:#}")),
        })
    };
    let first = run(Action::Query, sql)?;
    let tables = run(Action::Schema, "")?;
    let text = first.rows.first().and_then(|row| row.first().cloned().flatten()).unwrap_or_default();
    // "16.2 (Debian 16.2-1)" → "16.2".
    let version = text.split_whitespace().next().unwrap_or_default();
    Ok(json!({ "version": version, "tables": tables.rows.len(), "elapsedMs": first.elapsed_ms }))
}

/// The same server and account, whose saved password may be kept when other settings change.
fn same_account(a: &Target, b: &Target) -> bool {
    match (a, b) {
        (
            Target::Postgres { host: h1, port: p1, user: u1, .. },
            Target::Postgres { host: h2, port: p2, user: u2, .. },
        )
        | (Target::Mysql { host: h1, port: p1, user: u1, .. }, Target::Mysql { host: h2, port: p2, user: u2, .. })
        | (
            Target::Mariadb { host: h1, port: p1, user: u1, .. },
            Target::Mariadb { host: h2, port: p2, user: u2, .. },
        ) => h1 == h2 && p1 == p2 && u1 == u2,
        _ => false,
    }
}

/// Without a name: the database's (SQLite: the file's), or else the host.
fn default_name(target: &Target) -> String {
    match target {
        Target::Sqlite { path } => path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        Target::Postgres { host, database, .. }
        | Target::Mysql { host, database, .. }
        | Target::Mariadb { host, database, .. } => {
            if database.is_empty() {
                host.clone()
            } else {
                database.clone()
            }
        }
    }
}

/// The panel's commands; each takes one argument, a JSON object.
const COMMANDS: &[&str] = &[
    "drivers",
    "list",
    "add",
    "update",
    "test",
    "remove",
    "run",
    "history",
    "grants",
    "grant",
    "setDefault",
    "inherit",
    "detect",
];

impl NativePlugin for Database {
    fn activate(&mut self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        self.host = Some(host);
        if let Err(err) = self.tidy() {
            self.host()?.log(duolo_plugin_api::protocol::LogLevel::Warn, &format!("moving old connections: {err}"));
        }
        Ok(InitializeResult { commands: COMMANDS.iter().map(|c| c.to_string()).collect(), ..Default::default() })
    }

    fn command_job(&mut self, params: &CommandRunParams) -> Option<Job> {
        let prepare = match params.command.as_str() {
            "run" => Self::run_statement,
            "test" => Self::test,
            _ => return None,
        };
        Some(as_job(command_args(params).and_then(|args| prepare(self, args))))
    }

    fn command(&mut self, params: CommandRunParams) -> Result<Value, PluginError> {
        let args = command_args(&params)?;
        match params.command.as_str() {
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
            "add" => self.add(args),
            "update" => self.update(args),
            "test" => self.test(args)?(),
            "remove" => {
                let ConnectionArgs { project, id } = parse(args)?;
                self.remove(&project, &id).map(|()| Value::Null)
            }
            // A job when the host runs it (`command_job`).
            "run" => self.run_statement(args)?(),
            "history" => {
                let ConnectionArgs { project, id } = parse(args)?;
                self.connection(&project, &id)?;
                let history = self.history.lock().unwrap_or_else(|p| p.into_inner());
                let records: Vec<&Record> = history.iter().rev().filter(|(c, _)| *c == id).map(|(_, r)| r).collect();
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
                }
                let Grant { project, task, id, access } = parse(args)?;
                self.connection(&project, &id)?;
                let task = if params.command == "grant" {
                    Some(task.ok_or_else(|| PluginError::new(ErrorCode::InvalidParams, "grant needs a task"))?)
                } else {
                    None
                };
                self.set_grant(&project, task, &id, access).map(|()| Value::Null)
            }
            "inherit" => {
                #[derive(Deserialize)]
                struct Inherit {
                    task: TaskId,
                    id: String,
                }
                let Inherit { task, id } = parse(args)?;
                let params = GrantInheritParams { task, resource: id };
                self.host()?.call(method::GRANTS_INHERIT, json!(params)).map(|_| Value::Null)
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
        self.tool_statement(params).map(as_job)
    }

    fn tool(&mut self, params: ToolCallParams) -> Result<Value, PluginError> {
        if let Some(job) = self.tool_statement(&params) {
            // A job when the host runs it (`tool_job`).
            return job?();
        }
        match params.tool.as_str() {
            "db_list_connections" => {
                let mut list = Vec::new();
                for project in self.projects()? {
                    for c in self.connections(&project)? {
                        if let Some(access) = access(params.grants.get(&c.id)) {
                            let driver = c.target.driver();
                            list.push(json!({
                                "id": c.id, "name": c.name, "kind": driver.kind,
                                "parameter": driver.parameter, "access": access,
                            }));
                        }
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
        /// Passwords under the service from before the plugin (`legacy/secret`).
        old: Mutex<HashMap<String, String>>,
        grants: Mutex<HashMap<String, ProjectGrants>>,
        legacy: Mutex<Value>,
    }

    impl HostApi for FakeHost {
        fn call(&self, name: &str, params: Value) -> Result<Value, PluginError> {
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
                method::LEGACY_SECRET => {
                    assert_eq!(params["service"], OLD_SECRETS);
                    let mut old = self.old.lock().unwrap();
                    if params["delete"] == true {
                        old.remove(&key());
                        json!({ "value": null })
                    } else {
                        json!({ "value": old.get(&key()) })
                    }
                }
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
                method::LOG => Value::Null,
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
    fn old_connections_and_grants_move_once() {
        let legacy = json!({
            "projects": [
                { "id": "shop", "databases": [
                    { "id": "c1", "name": "Shop", "target": { "kind": "sqlite", "path": "/x.db" }, "default_access": "read" },
                    { "id": "c2", "name": "Logs", "target": { "kind": "sqlite", "path": "/y.db" } },
                ] },
                { "id": "blog" },
            ],
            "tasks": [{ "id": 3, "project": "shop", "databases": { "c1": "write", "c2": null } }],
        });
        let (mut plugin, host) = start(legacy.clone());
        let list = run(&mut plugin, "list", json!({ "project": "shop", "task": 3 })).unwrap();
        assert_eq!(list[0][0]["name"], "Shop");
        assert_eq!(list[0][0]["default_access"], "read");
        assert_eq!(list[0][1], "write", "the task's own setting");
        assert_eq!(list[1][1], Value::Null);
        // Moved once: removing a connection afterwards does not bring it back on the next start.
        run(&mut plugin, "remove", json!({ "project": "shop", "id": "c2" })).unwrap();
        let mut again = Database::default();
        again.activate(host.clone()).unwrap();
        assert_eq!(run(&mut again, "list", json!({ "project": "shop" })).unwrap().as_array().unwrap().len(), 1);
        // A project that is gone takes its connections with it.
        *host.storage.lock().unwrap().get_mut("connections/shop").unwrap() =
            json!([{ "id": "c9", "name": "Gone", "target": { "kind": "sqlite", "path": "/z.db" } }]);
        host.storage.lock().unwrap().insert("connections/old".into(), json!([]));
        let mut third = Database::default();
        third.activate(host.clone()).unwrap();
        assert!(!host.storage.lock().unwrap().contains_key("connections/old"));
    }

    #[test]
    fn without_the_list_of_projects_nothing_is_forgotten() {
        let (mut plugin, host) = start(json!({ "projects": [{ "id": "shop" }], "tasks": [] }));
        let c = json!([{ "id": "c1", "name": "Shop", "target": { "kind": "sqlite", "path": "/x.db" } }]);
        host.storage.lock().unwrap().insert("connections/shop".into(), c);
        // Duolo could not read its state (damaged, missing, or a host that has none).
        for unreadable in [Value::Null, json!({}), json!({ "projects": "?" })] {
            *host.legacy.lock().unwrap() = unreadable;
            plugin.activate(host.clone()).unwrap();
            let list = run(&mut plugin, "list", json!({ "project": "shop" })).unwrap();
            assert_eq!(list.as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn agents_use_only_what_their_task_was_granted() {
        let dir = tempfile::tempdir().unwrap();
        let (mut plugin, host) = start(json!({ "projects": [{ "id": "shop" }], "tasks": [] }));
        let file = dir.path().join("shop.db");
        rusqlite::Connection::open(&file).unwrap().execute_batch("CREATE TABLE seed (n INTEGER)").unwrap();
        let target = json!({ "kind": "sqlite", "path": file });
        let id = run(&mut plugin, "add", json!({ "project": "shop", "name": "", "target": target, "password": "" }))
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
    fn editing_a_connection_keeps_its_grants_but_not_its_password_on_another_server() {
        let dir = tempfile::tempdir().unwrap();
        let (mut plugin, host) = start(json!({ "projects": [{ "id": "shop" }], "tasks": [] }));
        let (first, second) = (dir.path().join("a.db"), dir.path().join("b.db"));
        for file in [&first, &second] {
            rusqlite::Connection::open(file).unwrap().execute_batch("CREATE TABLE t (n INTEGER)").unwrap();
        }
        let target = json!({ "kind": "sqlite", "path": first });
        let id = run(&mut plugin, "add", json!({ "project": "shop", "name": "A", "target": target, "password": "" }))
            .unwrap();
        run(&mut plugin, "setDefault", json!({ "project": "shop", "id": id, "access": "read" })).unwrap();
        let target = json!({ "kind": "sqlite", "path": second });
        let edit = json!({ "project": "shop", "id": id, "name": "", "target": target });
        assert_eq!(run(&mut plugin, "update", edit).unwrap(), id, "the same connection");
        let list = run(&mut plugin, "list", json!({ "project": "shop" })).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0][0]["name"], "b", "named after the new file");
        assert_eq!(list[0][0]["default_access"], "read", "grants stay");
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
            default_access: None,
        };
        host.storage.lock().unwrap().insert("connections/shop".into(), json!([c]));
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
        let target = |host: &str| Target::Postgres {
            host: host.into(),
            port: 5432,
            database: "shop".into(),
            user: "app".into(),
            tls: true,
        };
        let c = Connection { id: "c1".into(), name: "Shop".into(), target: target("db.local"), default_access: None };
        host.secrets.lock().unwrap().insert(secret_key(&c), "s3cret".into());
        assert_eq!(plugin.password(&c).unwrap(), "s3cret");
        let moved = Connection { target: target("evil.example"), ..c.clone() };
        assert_ne!(secret_key(&moved), secret_key(&c), "another server never gets the saved password");
        plugin.forget_password(&c, false).unwrap();
        assert!(host.secrets.lock().unwrap().is_empty());

        // Saved before the database was a plugin: moved over when first used, and the old one stays (an older
        // Duolo reads it) until the user removes the connection.
        host.old.lock().unwrap().insert(secret_key(&c), "older".into());
        assert_eq!(plugin.password(&c).unwrap(), "older");
        assert_eq!(host.secrets.lock().unwrap().get(&secret_key(&c)).map(String::as_str), Some("older"));
        plugin.forget_password(&c, false).unwrap();
        assert_eq!(host.old.lock().unwrap().len(), 1, "tidying up leaves the old one");
        plugin.forget_password(&c, true).unwrap();
        assert!(host.old.lock().unwrap().is_empty());
    }
}

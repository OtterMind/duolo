//! The models a task's writer can be started on (docs/design/task-models.md): the lists each kind of agent offers,
//! cached by account in `models.json`, and the model a start uses.
//!
//! Lists are looked up only when they may have changed: the agent's version is another, or a day has gone by. A
//! chat session updates its agent's list as it opens, at no cost. Looking one up runs the agent (seconds): never
//! with the engine's lock held.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use duolo_agent::{Account, ModelSwitch, Plugin};
use duolo_chat::{Chat, Protocol};
use duolo_core::models::ModelInfo;
use duolo_core::process::{output_within, OneShot, Prompted};
use duolo_core::{AgentKey, AgentKind, AgentRole, Settings, TaskModel, UserEnv, UserError};
use serde::{Deserialize, Serialize};

use crate::engine::Engine;

/// A list older than this may be missing models since put online, or offer some since taken down.
const FRESH_FOR: Duration = Duration::from_secs(24 * 60 * 60);
/// After a lookup failed (signed out, offline), it isn't tried again for this long, unless the user asks.
const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
/// A list this new isn't looked up again because a model chosen for a task is missing from it.
const RECHECK_AFTER: Duration = Duration::from_secs(10 * 60);
const TIMEOUT: Duration = Duration::from_secs(10);
/// A handshake can take longer than a list command: the agent loads its settings and plugins first.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

/// Where a list came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListSource {
    /// The agent's own command listing its models (`[models].list`).
    Command,
    /// The chat protocol's handshake (Claude's `initialize`, Codex's `model/list`).
    Handshake,
    /// A chat session as it opened.
    Session,
}

/// The models one agent offers with one account, as last listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelList {
    pub models: Vec<ModelInfo>,
    /// Unix seconds.
    pub checked_at: u64,
    /// The agent's version then: another may offer other models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub source: ListSource,
    /// The ids can be given in the terminal (`[models].args`); otherwise the list is for chat mode only.
    pub terminal: bool,
    /// Lists saved before effort discovery need one refresh even if the agent version is unchanged.
    #[serde(default)]
    pub includes_efforts: bool,
    /// When the settings the default comes from (`[models].settings`) were last written, as this list was looked up:
    /// written since, the default may be another. None: not known, or the agent declares no such file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<u64>,
}

/// When `file` was last written (Unix milliseconds); 0 when it isn't there.
fn written_at(file: &std::path::Path) -> u64 {
    let modified = std::fs::metadata(file).and_then(|m| m.modified()).ok();
    modified.and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

impl ModelList {
    /// It may be out of date: listed by another version of the agent, or a day ago.
    pub fn stale(&self, version: Option<&str>, now: u64) -> bool {
        let other_version = matches!((self.version.as_deref(), version), (Some(then), Some(now)) if then != now);
        !self.includes_efforts || other_version || now.saturating_sub(self.checked_at) >= FRESH_FOR.as_secs()
    }

    pub fn has(&self, model: &str) -> bool {
        self.models.iter().any(|m| m.id == model)
    }

    /// This list, from a chat session, with the default `known` has. The session's own may be its project's, while
    /// the list is for every new task of the account.
    fn with_default_of(mut self, known: &ModelList) -> Self {
        let default = known.models.iter().find(|m| m.default);
        self.models.retain(|m| !(m.default && m.hidden));
        for m in &mut self.models {
            // The level is the project's too, on the model it marks.
            match known.models.iter().find(|k| k.id == m.id) {
                Some(k) => m.default_effort = k.default_effort.clone(),
                None if m.default => m.default_effort = None,
                None => {}
            }
            m.default = default.is_some_and(|d| d.id == m.id);
        }
        // An agent may list the configured model only while it is on it, as Claude does with one it wouldn't suggest.
        if let Some(missing) = default.filter(|d| !self.has(&d.id)) {
            self.models.push(missing.clone());
        }
        self.settings = known.settings;
        self
    }

    /// This list with the reasoning levels `known` has for the models it tells none of.
    fn with_efforts_of(mut self, known: &ModelList) -> Self {
        for m in self.models.iter_mut().filter(|m| m.efforts.is_empty()) {
            if let Some(k) = known.models.iter().find(|k| k.id == m.id) {
                m.efforts.clone_from(&k.efforts);
            }
        }
        self
    }

    /// The one of `id`, or the default.
    fn find(&self, id: Option<&str>) -> Option<&ModelInfo> {
        self.models.iter().find(|m| id.map_or(m.default, |id| m.id == id))
    }

    /// The agent says it works with `in_use`, which is another model of the list than `chosen`.
    fn is_another(&self, in_use: &str, chosen: Option<&ModelInfo>) -> bool {
        let is = |m: &ModelInfo| {
            // Records leave the variant some agents add in brackets out (Claude's `[1m]`).
            let base = |id: &str| id.split('[').next().unwrap_or_default().to_string();
            base(&m.id) == base(in_use) || m.resolved.as_deref().is_some_and(|r| base(r) == base(in_use))
        };
        chosen.is_some_and(|m| !is(m)) && self.models.iter().any(is)
    }

    fn supports_effort(&self, model: Option<&str>, effort: &str) -> bool {
        self.find(model).is_some_and(|m| m.efforts.iter().any(|level| level == effort))
    }
}

/// The lists by agent and account. Can be copied: the copy is the same cache.
#[derive(Debug, Clone)]
pub struct ModelCache {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug, Default)]
struct Inner {
    file: PathBuf,
    /// Read from the file on first use.
    lists: Option<BTreeMap<String, ModelList>>,
    /// Lookups running now: whoever asks for the same one waits for it.
    flights: HashMap<String, Arc<OnceLock<()>>>,
    /// When a lookup last failed.
    failed: HashMap<String, Instant>,
}

impl Inner {
    fn lists(&mut self) -> &mut BTreeMap<String, ModelList> {
        let file = &self.file;
        self.lists.get_or_insert_with(|| duolo_core::store::load_json(file).unwrap_or_default())
    }

    /// Changes the lists and saves them, over what is in the file now: another process (the command line, the
    /// desktop app) may have saved lists of its own meanwhile.
    fn change(&mut self, change: impl FnOnce(&mut BTreeMap<String, ModelList>)) {
        let mut lists = duolo_core::store::load_json(&self.file).unwrap_or_else(|_| self.lists().clone());
        change(&mut lists);
        if let Err(err) = duolo_core::store::save_json(&self.file, &lists) {
            eprintln!("cannot save the model lists: {err:#}");
            duolo_core::errors::failed("models.save", &err);
        }
        self.lists = Some(lists);
    }
}

fn key_of(kind: &AgentKind, account: &str) -> String {
    format!("{}\n{account}", kind.0)
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

/// The chat protocol that lists the agent's models in its handshake, with how to start it.
fn handshake(plugin: &Plugin) -> Option<(Protocol, duolo_agent::ChatLaunch)> {
    let launch = plugin.chat()?;
    let protocol = Protocol::from_name(&launch.protocol)?;
    (protocol != Protocol::Acp || plugin.acp_model_list().is_some()).then_some((protocol, launch))
}

/// The agent's list can be looked up without a session: its own command, or a handshake.
fn can_list(plugin: &Plugin) -> bool {
    plugin.model_list().is_some() || handshake(plugin).is_some()
}

/// How to look one agent's list up with one account; made under the engine's lock, used outside it.
#[derive(Debug, Clone)]
pub struct ModelTarget {
    plugin: Plugin,
    account: Account,
    set: UserEnv,
    /// With the user's variables for this kind of agent.
    run: duolo_agent::RunAs,
    env_remove: Vec<String>,
    version: Option<String>,
    /// The settings file its default model comes from.
    settings: Option<PathBuf>,
    /// User-supplied terminal arguments take precedence over both task controls.
    pub model_overridden: bool,
    pub effort_overridden: bool,
}

impl ModelTarget {
    pub fn kind(&self) -> AgentKind {
        self.plugin.kind()
    }

    pub fn account_id(&self) -> String {
        self.account.id()
    }

    /// The list may be out of date for the agent as it is now. Looks at its settings file: not with the engine's lock
    /// held.
    pub fn stale(&self, list: &ModelList) -> bool {
        list.stale(self.version.as_deref(), unix_now())
            || self.settings.as_deref().is_some_and(|file| list.settings != Some(written_at(file)))
    }

    /// The agent's list can be looked up without a session: its own command, or a handshake.
    pub fn can_list(&self) -> bool {
        can_list(&self.plugin)
    }

    fn handshake(&self) -> Option<(Protocol, duolo_agent::ChatLaunch)> {
        handshake(&self.plugin)
    }

    /// Runs a command listing the models in `dir`.
    fn run_list(&self, command: OneShot, dir: &std::path::Path) -> Result<Vec<ModelInfo>> {
        let command = OneShot { env_remove: self.env_remove.clone(), ..self.run.command(command) };
        let run = Prompted::new_in(&command, None, Some(dir)).context("cannot run the model list")?;
        let run = match self.plugin.model_list_input() {
            Some(input) => run.with_stdin(format!("{input}\n")),
            None => run,
        };
        let (status, out) = output_within(run, TIMEOUT)?;
        if !status.success() {
            bail!("the model list failed: {status}");
        }
        Ok(self.plugin.parse_models(&out))
    }

    /// Looks the list up: runs the agent, for seconds.
    fn look_up(&self) -> Result<ModelList> {
        self.plugin.share_named_files(&self.account, &self.set);
        // An empty folder of its own: nothing of a project is read, and nothing is left in one.
        let dir = std::env::temp_dir().join(format!("duolo-models-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        // Before it is read: written meanwhile, the list is stale.
        let settings = self.settings.as_deref().map(written_at);
        let (models, source, terminal) = if let Some(command) = self.plugin.model_list() {
            let detailed = self.plugin.model_list_efforts().and_then(|command| self.run_list(command, &dir).ok());
            let mut models = match detailed.filter(|models| !models.is_empty()) {
                Some(models) => models,
                None => self.run_list(command, &dir)?,
            };
            if let Some(file) = &self.settings {
                self.plugin.mark_configured_model(file, &mut models);
            }
            (models, ListSource::Command, true)
        } else if let Some((protocol, mut launch)) = self.handshake() {
            self.run.launch(&mut launch.args, &mut launch.env);
            let spec = duolo_chat::Spec {
                protocol,
                acp_model_list: self.plugin.acp_model_list().map(String::from),
                program: launch.program,
                args: launch.args,
                env: launch.env,
                env_remove: self.env_remove.clone(),
                cwd: dir,
                ..Default::default()
            };
            (Chat::list_models(spec, HANDSHAKE_TIMEOUT)?, ListSource::Handshake, self.plugin.chat_model_ids())
        } else {
            bail!("{} lists no models without a session", self.plugin.id());
        };
        if models.is_empty() {
            bail!("no models listed");
        }
        Ok(ModelList {
            models,
            checked_at: unix_now(),
            version: self.version.clone(),
            source,
            terminal,
            includes_efforts: true,
            settings,
        })
    }
}

/// What a lookup asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// Only what is cached.
    Never,
    /// Looks it up when the cached one is missing or stale (and the last try didn't just fail).
    IfStale,
    /// Looks it up now (the user asked).
    Now,
}

impl ModelCache {
    pub fn new(file: PathBuf) -> Self {
        Self { inner: Arc::new(Mutex::new(Inner { file, ..Inner::default() })) }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The cached list.
    pub fn get(&self, kind: &AgentKind, account: &str) -> Option<ModelList> {
        self.lock().lists().get(&key_of(kind, account)).cloned()
    }

    /// Keeps a list the agent gave (a chat session's), replacing the one before. Saved when it is another, or the
    /// saved one is no longer new: not each time a session opens.
    pub fn put(&self, kind: &AgentKind, account: &str, list: ModelList) {
        let mut inner = self.lock();
        let key = key_of(kind, account);
        inner.failed.remove(&key);
        let same = inner.lists().get(&key).is_some_and(|old| {
            let new = (old.checked_at..old.checked_at + RECHECK_AFTER.as_secs()).contains(&list.checked_at);
            new && ModelList { checked_at: old.checked_at, ..list.clone() } == *old
        });
        if !same {
            inner.change(|lists| {
                lists.insert(key, list);
            });
        }
    }

    /// Forgets an agent's lists: all of its accounts' (it was updated), or one account's (signed in again,
    /// removed).
    pub fn forget(&self, kind: &AgentKind, account: Option<&str>) {
        let mut inner = self.lock();
        let prefix = format!("{}\n", kind.0);
        let mine = |key: &String| match account {
            Some(account) => *key == key_of(kind, account),
            None => key.starts_with(&prefix),
        };
        if inner.lists().keys().any(mine) {
            inner.change(|lists| lists.retain(|key, _| !mine(key)));
        }
    }

    /// A lookup of this one is running now.
    pub fn looking_up(&self, target: &ModelTarget) -> bool {
        self.lock().flights.contains_key(&key_of(&target.kind(), &target.account_id()))
    }

    /// The list, looked up first as `refresh` asks; one lookup at a time for each agent and account, others wait for
    /// it. Takes seconds when it looks up: never with the engine's lock held.
    pub fn list(&self, target: &ModelTarget, refresh: Refresh) -> Option<ModelList> {
        let key = key_of(&target.kind(), &target.account_id());
        let cached = self.get(&target.kind(), &target.account_id());
        if refresh == Refresh::Never {
            return cached;
        }
        let stale = cached.is_none_or(|l| target.stale(&l));
        let flight = {
            let mut inner = self.lock();
            let failed_lately = inner.failed.get(&key).is_some_and(|at| at.elapsed() < RETRY_AFTER);
            let wanted = match refresh {
                Refresh::Never => false,
                Refresh::IfStale => stale && !failed_lately,
                Refresh::Now => true,
            };
            match inner.flights.get(&key) {
                Some(flight) => Some((flight.clone(), false)),
                None if wanted && target.can_list() => {
                    let flight = Arc::new(OnceLock::new());
                    inner.flights.insert(key.clone(), flight.clone());
                    Some((flight, true))
                }
                None => None,
            }
        };
        if let Some((flight, ours)) = flight {
            if ours {
                let found = target.look_up();
                let mut inner = self.lock();
                match found {
                    Ok(list) => {
                        inner.failed.remove(&key);
                        // One that tells no levels at all (OpenCode 2) doesn't take back those its chats told.
                        let told = list.models.iter().any(|m| !m.efforts.is_empty());
                        let list = match inner.lists().get(&key).filter(|_| !told) {
                            Some(known) => list.with_efforts_of(known),
                            None => list,
                        };
                        inner.change(|lists| {
                            lists.insert(key.clone(), list);
                        });
                    }
                    Err(err) => {
                        eprintln!("cannot list the models of {}: {err:#}", target.plugin.id());
                        duolo_core::errors::failed_with(
                            "models.list",
                            &err,
                            crate::hidden_cmd::plugin_facts(&target.plugin, target.plugin.command()),
                        );
                        inner.failed.insert(key.clone(), Instant::now());
                    }
                }
                inner.flights.remove(&key);
                drop(inner);
                let _ = flight.set(());
            } else {
                flight.wait();
            }
        }
        self.get(&target.kind(), &target.account_id())
    }

    /// Before a task is made with `model`: when the agent's list doesn't have it, the list is looked up again (the
    /// model may be newer than the list), so its start doesn't leave out a model that is there. Not when it was
    /// listed or failed just now: each task made with a model the agent doesn't list would wait for it again. Takes
    /// seconds: never with the engine's lock held.
    pub fn confirm(&self, target: &ModelTarget, model: &str) {
        if !target.plugin.strict_models(&target.account, &target.set) {
            return;
        }
        let key = key_of(&target.kind(), &target.account_id());
        let look_up = {
            let mut inner = self.lock();
            let Some(list) = inner.lists().get(&key) else { return };
            let lately = unix_now().saturating_sub(list.checked_at) < RECHECK_AFTER.as_secs();
            let missing = !list.has(model.trim());
            missing && !lately && inner.failed.get(&key).is_none_or(|at| at.elapsed() >= RETRY_AFTER)
        };
        if look_up {
            self.list(target, Refresh::Now);
        }
    }

    /// Looks the list up in the background when it is stale, for the next start.
    pub fn refresh_in_background(&self, target: ModelTarget) {
        let cache = self.clone();
        std::thread::spawn(move || cache.list(&target, Refresh::IfStale));
    }
}

/// The model a start uses, and whether the one chosen was left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelChoice {
    /// Given to the agent; None: its own default.
    pub model: Option<String>,
    /// The one chosen, left out because the agent doesn't offer it.
    pub unavailable: Option<String>,
}

impl Engine {
    pub fn model_cache(&self) -> &ModelCache {
        &self.models
    }

    /// How to look up the models of `kind` with `account` ([`Account::id`]; None: the one chosen for its kind).
    pub fn model_target(&self, kind: &AgentKind, account: Option<&str>) -> Result<ModelTarget> {
        let plugin = self.agents.get(kind)?.clone();
        let account = match account {
            Some(id) => self.account_at(kind, id).ok_or(duolo_core::UserError::AccountNotFound)?,
            None => self.chosen_account(kind),
        };
        let settings = Settings::load(&self.paths.settings_file()).unwrap_or_default();
        let set = settings.env_for(&kind.0);
        let run = plugin.run_as(&account, &set);
        let home = plugin.home_for(&self.live.home, &account, &set);
        let version = plugin.version();
        let args = settings.args_for(&kind.0);
        Ok(ModelTarget {
            model_overridden: plugin.sets_model(&args),
            effort_overridden: plugin.sets_effort(&args),
            settings: plugin.model_settings_file(&home),
            plugin,
            account,
            set,
            run,
            env_remove: self.agents.env_remove(),
            version,
        })
    }

    /// The model chosen for the agent's task, when it is the task's writer of the kind it was chosen for.
    fn model_settings(&self, key: AgentKey) -> Option<&TaskModel> {
        let task = self.state.task(key.task)?;
        let chosen = task.model.as_ref()?;
        task.agent(key.agent).filter(|a| a.role == AgentRole::Writer && a.kind == chosen.agent)?;
        Some(chosen)
    }

    pub(crate) fn chosen_model(&self, key: AgentKey) -> Option<String> {
        self.model_settings(key).filter(|m| !m.id.is_empty()).map(|m| m.id.clone())
    }

    /// A subsequent start may use a different account, catalog or surface.
    pub(crate) fn chosen_effort(&self, key: AgentKey) -> Option<String> {
        let settings = self.model_settings(key)?;
        let effort = settings.effort.as_deref()?;
        let plugin = self.plugin_of(key).ok()?;
        if !plugin.picks_effort(self.runs_in_chat(key)) {
            return None;
        }
        let account = self.accounts.used.get(&key).map(Account::id).unwrap_or_default();
        let model = (!settings.id.is_empty()).then_some(settings.id.as_str());
        // In chat a resumed thread's default may differ from the catalog, which may also not know a model's levels
        // before a session was on it: a driver that sets the level through the protocol checks it on open. One passed
        // as a start argument (Claude's) is checked here, as in the terminal.
        if self.runs_in_chat(key) && plugin.chat_checks_effort() {
            return Some(effort.to_owned());
        }
        if let Some(list) = self.models.lock().lists().get(&key_of(&settings.agent, &account)) {
            if list.includes_efforts && !list.supports_effort(model, effort) {
                return None;
            }
        }
        Some(effort.to_owned())
    }

    /// Never apply a level to a different model when an override or a fallback replaced the selection.
    pub(crate) fn terminal_effort_args(&self, key: AgentKey, model: Option<&str>, extra: &[String]) -> Vec<String> {
        let Some(effort) = self.chosen_effort(key) else { return Vec::new() };
        let Ok(plugin) = self.plugin_of(key) else { return Vec::new() };
        let chosen = self.chosen_model(key);
        if plugin.sets_model(extra) || (chosen.is_some() && chosen.as_deref() != model) {
            return Vec::new();
        }
        plugin.effort_args(&effort, extra, false)
    }

    /// Whether the running agent takes new model settings without a restart: a chat at the next turn boundary, a
    /// terminal by the agent's own commands (`[models.switch]`).
    pub fn can_set_model_live(&mut self, key: AgentKey) -> bool {
        match self.chats.get(&key) {
            Some(chat) => chat.can_set_model(),
            None => self.is_running(key) && self.plugin_of(key).is_ok_and(Plugin::switches_model),
        }
    }

    /// Whether the running terminal has a menu of its own for the model, or the reasoning level, that Duolo opens
    /// instead ([`Engine::open_model_menu`]).
    pub fn has_model_menu(&mut self, key: AgentKey, effort: bool) -> bool {
        !self.runs_in_chat(key)
            && self.is_running(key)
            && self.plugin_of(key).is_ok_and(|p| p.switch_menu(effort).is_some())
    }

    /// Opens the agent's own menu of models, or of reasoning levels, in its terminal; the user chooses there.
    pub fn open_model_menu(&mut self, key: AgentKey, effort: bool) -> Result<()> {
        self.check_open(key.task)?;
        if self.writer_key(key.task)? != key || !self.has_model_menu(key, effort) {
            return Err(UserError::TaskChanged.into());
        }
        let command = self.plugin_of(key)?.switch_menu(effort).unwrap_or_default().to_string();
        if !self.takes_command(key) {
            return Err(UserError::ModelSwitchWait.into());
        }
        self.type_menu(key, &command)
    }

    /// The user chose a model in the agent's own menu, or the one chosen here never got to it: the session is picked up
    /// again on the model it is on, which the agent's next reply tells.
    pub(crate) fn drop_model_choice(&mut self, key: AgentKey) {
        self.forget_model_in_use(key);
        let dropped = self.update(|state| {
            if let Some(task) = state.task_mut(key.task) {
                task.model = None;
            }
            Ok(())
        });
        if let Err(err) = dropped {
            eprintln!("task {} agent {}: cannot drop its model: {err:#}", key.task, key.agent);
            duolo_core::errors::failed("models.drop", &err);
        }
        self.changes.raise();
    }

    fn forget_model_in_use(&self, key: AgentKey) {
        if let Some(watch) = self.live.watchers.get(&key) {
            watch.forget_in_use();
        }
    }

    /// The commands that change the running terminal from what it works with to `model` and `effort`. None when the
    /// default would have to be named and isn't known.
    fn switch_commands(&mut self, key: AgentKey, model: Option<&str>, effort: Option<&str>) -> Option<Vec<String>> {
        let in_use = self.model_in_use(key);
        let (old_model, old_effort) = (self.chosen_model(key), self.model_settings(key).and_then(|m| m.effort.clone()));
        let plugin = self.plugin_of(key).ok()?;
        // The project's own default goes before the agent's, which is what its word for the default means.
        let project = self.state.task(key.task).and_then(|t| plugin.project_model(t.folder()));
        let account = self.accounts.used.get(&key).map(Account::id).unwrap_or_default();
        let list = self.models.get(&plugin.kind(), &account);
        let named = model.or(project.as_deref());
        let target = list.as_ref().and_then(|l| l.find(named));
        let listed_effort = target.and_then(|m| m.default_effort.as_deref());
        // Changed in its own terminal since: the same choice as before goes back to it.
        let moved = |(id, _): &(String, _)| list.as_ref().is_some_and(|l| l.is_another(id, target));
        let model_changes = old_model.as_deref() != model || in_use.as_ref().is_some_and(moved);
        let level = in_use.as_ref().and_then(|(_, level)| level.as_deref());
        let effort_changes = old_effort.as_deref() != effort
            || level.is_some_and(|level| match effort {
                Some(effort) => effort != level,
                // Another model has its own level; only going back to it on this one is said.
                None => {
                    !model_changes
                        && listed_effort.map_or(plugin.switch_names_default_effort(), |own| {
                            own != level && plugin.switch_sets_effort()
                        })
                }
            });
        plugin.switch_commands(&ModelSwitch {
            model: named,
            model_changes,
            effort,
            effort_changes,
            listed_model: target.filter(|m| m.default).map(|m| m.id.as_str()),
            listed_effort,
        })
    }

    pub fn model_defaults(&self, key: AgentKey) -> (Option<String>, Option<String>) {
        self.chats.get(&key).map(Chat::model_defaults).unwrap_or_default()
    }

    /// The model (its full id) and reasoning level the running agent works with, as it says itself: whatever was
    /// chosen for the task, or changed in its terminal since. None when it isn't running or hasn't said yet.
    pub fn model_in_use(&mut self, key: AgentKey) -> Option<(String, Option<String>)> {
        if let Some(chat) = self.chats.get(&key) {
            return chat.model_in_use();
        }
        if !self.is_running(key) {
            return None;
        }
        let in_use = self.live.watchers.get(&key)?.in_use()?;
        Some((in_use.model, in_use.effort))
    }

    /// Apply both choices together, only to the writer the menu was opened for. An active process that
    /// cannot change in place must have a confirmed restart, even if it started while the menu was open.
    pub fn set_task_model(
        &mut self,
        key: AgentKey,
        model: Option<String>,
        effort: Option<String>,
        restart: bool,
    ) -> Result<()> {
        self.check_open(key.task)?;
        if self.writer_key(key.task)? != key {
            return Err(UserError::TaskChanged.into());
        }
        let running = self.is_running(key);
        let live = running && self.can_set_model_live(key);
        let relaunch = running && !live;
        if relaunch && !restart {
            return Err(UserError::TaskChanged.into());
        }
        let plugin = self.plugin_of(key)?;
        let kind = plugin.kind();
        let keeps_model = plugin.resume_keeps_model();
        let chat = self.runs_in_chat(key);
        if !chat && !plugin.picks_model() {
            return Err(UserError::TaskChanged.into());
        }
        let model = model.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        if model.as_deref().is_some_and(|m| !duolo_agent::is_model_name(m)) {
            return Err(UserError::ModelInvalid.into());
        }
        if let Some(level) = &effort {
            let account =
                if running && !relaunch { self.accounts.used.get(&key).cloned() } else { self.account_to_use(key) };
            let account = account.as_ref().map(Account::id).unwrap_or_default();
            let (default_model, _) = self.model_defaults(key);
            let effective = model.as_deref().or(default_model.as_deref());
            if !plugin.picks_effort(chat)
                || !self
                    .models
                    .lock()
                    .lists()
                    .get(&key_of(&kind, &account))
                    .is_some_and(|l| (chat || l.terminal) && l.supports_effort(effective, level))
            {
                return Err(UserError::UnsupportedEffort.into());
            }
        }
        if relaunch {
            self.available_agent(&kind)?;
            // A normal start can replay the original prompt when the session is unknown. Never do that
            // for a model change, or ask for the latest session in a folder shared with another task.
            let agent = self.state.task(key.task).and_then(|t| t.agent(key.agent)).ok_or(UserError::TaskChanged)?;
            if agent.launched
                && ((!chat && !plugin.can_resume(agent.session.as_deref()))
                    || (agent.session.is_none() && crate::live::shares_folder(&self.state, key)))
            {
                return Err(UserError::ModelRestartUnsafe.into());
            }
        }
        let commands = match live && !chat {
            true => {
                let commands = self.switch_commands(key, model.as_deref(), effort.as_deref());
                let commands = commands.ok_or(UserError::ModelDefaultUnknown)?;
                if !commands.is_empty() && !self.takes_switch(key) {
                    return Err(UserError::ModelSwitchWait.into());
                }
                commands
            }
            false => Vec::new(),
        };
        // A chat picked up again doesn't know the default: it has to be named, or the session would stay on its model.
        let asks_default = |c: &Chat| model.is_none() && c.model_defaults().0.is_none();
        let named = match self.chats.get(&key).filter(|c| live && asks_default(c)) {
            Some(chat) => {
                let named = self.listed_default(key, true);
                if named.is_none() && chat.model_in_use().is_some() && self.chosen_model(key).is_some() {
                    return Err(UserError::ModelDefaultUnknown.into());
                }
                named
            }
            None => None,
        };
        let since = self.live.log.last_seq(key.task);
        // Changed in the agent's own terminal since: the same choice as before goes back to it.
        let moved = relaunch && self.model_in_use(key).is_some();
        if relaunch {
            self.ready_folder(key)?;
        }
        let before = self.state.task(key.task).and_then(|t| t.model.clone());
        let changed = self.update(|state| {
            let task = state.task_mut(key.task).ok_or(UserError::TaskNotFound)?;
            if !task.agent(key.agent).is_some_and(|a| a.role == AgentRole::Writer && a.kind == kind) {
                return Err(UserError::TaskChanged.into());
            }
            let launched = task.agent(key.agent).is_some_and(|a| a.launched);
            let names_default = launched && keeps_model;
            let next = (model.is_some() || effort.is_some() || names_default).then(|| TaskModel {
                agent: kind,
                id: model.clone().unwrap_or_default(),
                effort: effort.clone(),
                since,
            });
            let same = |a: &TaskModel, b: &TaskModel| (&a.agent, &a.id, &a.effort) == (&b.agent, &b.id, &b.effort);
            let changed = match (&task.model, &next) {
                (Some(a), Some(b)) => !same(a, b),
                (a, b) => a.is_some() != b.is_some(),
            };
            if changed {
                task.model = next;
            }
            Ok(changed)
        })?;
        if relaunch && (changed || moved) {
            self.relaunch(key)?;
        } else if running && !relaunch {
            // The same choice too: the session may be on another one by now, which the user goes back from.
            match self.chats.get(&key) {
                Some(chat) => chat.set_model(model.or(named), effort),
                None if !commands.is_empty() => {
                    if let Err(err) = self.type_switch(key, commands) {
                        // It never got there: the task doesn't claim it, and the same choice is typed again.
                        self.update(|state| {
                            if let Some(task) = state.task_mut(key.task) {
                                task.model = before;
                            }
                            Ok(())
                        })?;
                        return Err(err);
                    }
                    self.forget_model_in_use(key);
                }
                None => {}
            }
        }
        Ok(())
    }

    /// The default model, when the user chose it and the agent has to be told: its session would stay on the last one.
    pub(crate) fn default_to_name(&self, key: AgentKey, chat: bool) -> Option<String> {
        self.model_settings(key).filter(|m| m.id.is_empty())?;
        let resumes = self.state.task(key.task)?.agent(key.agent)?.launched;
        if !resumes || !self.plugin_of(key).ok()?.resume_keeps_model() {
            return None;
        }
        self.listed_default(key, chat)
    }

    /// The default model of the agent in this task's folder, as far as its list tells.
    fn listed_default(&self, key: AgentKey, chat: bool) -> Option<String> {
        let plugin = self.plugin_of(key).ok()?;
        if let Some(own) = plugin.project_model(self.state.task(key.task)?.folder()) {
            return Some(own);
        }
        let account = self.accounts.used.get(&key).map(Account::id).unwrap_or_default();
        let mut cache = self.models.lock();
        let list = cache.lists().get(&key_of(&plugin.kind(), &account)).filter(|l| chat || l.terminal)?;
        list.models.iter().find(|m| m.default).map(|m| m.id.clone())
    }

    /// The model the agent starts on in the terminal: the one chosen, unless the agent's list (for the account it
    /// starts with) says it isn't offered. A list that may be out of date doesn't leave it out (a model newer than
    /// the list): it is passed as it is, and the list looked up again in the background for the next start. Nor
    /// does a list that can't be looked up again (a chat session's only): the agent tells. The user's own arguments
    /// picking a model win: none is given.
    pub(crate) fn terminal_model(&self, key: AgentKey) -> ModelChoice {
        let none = ModelChoice { model: None, unavailable: None };
        let Some(model) = self.chosen_model(key).or_else(|| self.default_to_name(key, false)) else { return none };
        let given = ModelChoice { model: Some(model.clone()), unavailable: None };
        let Ok(plugin) = self.plugin_of(key) else { return given };
        if !plugin.picks_model() || plugin.sets_model(&self.launch_prefs(key).args) {
            return none;
        }
        let account = self.used_account(key);
        let cache_key = key_of(&plugin.kind(), &account.id());
        let list = {
            let mut cache = self.models.lock();
            if cache.failed.contains_key(&cache_key) || cache.flights.contains_key(&cache_key) {
                return given;
            }
            let Some(list) = cache.lists().get(&cache_key).filter(|l| l.terminal) else { return given };
            if list.has(&model) {
                return given;
            }
            list.clone()
        };
        if !can_list(plugin) || !plugin.strict_models(&account, &self.user_env(&plugin.kind())) {
            return given;
        }
        if list.stale(plugin.version().as_deref(), unix_now()) {
            if let Ok(target) = self.model_target(&plugin.kind(), Some(&account.id())) {
                self.models.refresh_in_background(target);
            }
            return given;
        }
        ModelChoice { model: None, unavailable: Some(model) }
    }

    /// The models a chat session offers, kept for the next task's menu.
    pub(crate) fn chat_models(&self, key: AgentKey, models: Vec<ModelInfo>) {
        let Ok(plugin) = self.plugin_of(key) else { return };
        let account = self.accounts.used.get(&key).map(Account::id).unwrap_or_default();
        let protocol = plugin.chat().and_then(|launch| Protocol::from_name(&launch.protocol));
        let tells_efforts = protocol.is_none_or(Protocol::lists_efforts);
        let list = ModelList {
            models,
            checked_at: unix_now(),
            version: plugin.version(),
            source: ListSource::Session,
            terminal: plugin.chat_model_ids(),
            includes_efforts: true,
            settings: None,
        };
        let list = match self.models.get(&plugin.kind(), &account) {
            _ if tells_efforts => list,
            // Its own command tells the levels of all models: that list is due when it was.
            Some(known) if plugin.model_list_efforts().is_some() => {
                let (checked_at, version, includes_efforts) =
                    (known.checked_at, known.version.clone(), known.includes_efforts);
                ModelList { checked_at, version, includes_efforts, ..list.with_efforts_of(&known) }
            }
            Some(known) => list.with_efforts_of(&known),
            None => ModelList { includes_efforts: plugin.model_list_efforts().is_none(), ..list },
        };
        // Nor does a session picked up again tell the default: it goes on with a model of its own.
        let told = list.models.iter().any(|m| m.default);
        let known = self.models.get(&plugin.kind(), &account).filter(|l| l.settings.is_some() || !told);
        let list = match known {
            Some(known) => list.with_default_of(&known),
            None => list,
        };
        self.models.put(&plugin.kind(), &account, list);
    }

    /// The task's writer was started without its chosen model.
    pub(crate) fn model_unavailable(&mut self, key: AgentKey, model: String) {
        self.record(key.task, duolo_core::EventKind::ModelUnavailable { agent: key.agent, model });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(ids: &[&str], checked_at: u64, version: Option<&str>) -> ModelList {
        ModelList {
            models: ids.iter().map(|id| ModelInfo::new(*id)).collect(),
            checked_at,
            version: version.map(String::from),
            source: ListSource::Command,
            terminal: true,
            includes_efforts: true,
            settings: None,
        }
    }

    #[test]
    fn a_list_goes_stale_when_the_agents_settings_are_written() {
        let (dir, mut engine, _project) = crate::engine::tests::engine_with_repo();
        let claude = AgentKind("claude".into());
        let mut target = engine.model_target(&claude, None).unwrap();
        assert!(target.settings.as_ref().is_some_and(|f| f.ends_with("settings.json")), "declared by the plugin");
        assert_eq!(engine.model_target(&AgentKind("copilot".into()), None).unwrap().settings, None);
        let file = dir.path().join("settings.json");
        target.settings = Some(file.clone());
        let mut known = list(&["opus"], unix_now(), target.version.as_deref());
        assert!(target.stale(&known), "listed before the settings counted");
        known.settings = Some(written_at(&file));
        assert!(!target.stale(&known), "no settings then, none now");
        std::fs::write(&file, "{}").unwrap();
        assert!(target.stale(&known));
        known.settings = Some(written_at(&file));
        assert!(!target.stale(&known));
        engine.shutdown();
    }

    /// A project can set a model of its own: new tasks elsewhere don't start on it.
    #[test]
    fn a_chats_list_keeps_the_accounts_default() {
        let mut known = list(&["opus", "opus-next"], 1, None);
        known.settings = Some(7);
        known.models[1].default = true;
        known.models[1].default_effort = Some("high".into());
        let mut chat = list(&["opus", "opus-next", "haiku", "gateway"], 2, None);
        chat.models[3].default = true;
        chat.models[3].hidden = true;
        chat.models[2].default_effort = Some("low".into());
        let kept = chat.clone().with_default_of(&known);
        let ids: Vec<_> = kept.models.iter().map(|m| (m.id.as_str(), m.default)).collect();
        assert_eq!(ids, [("opus", false), ("opus-next", true), ("haiku", false)]);
        assert_eq!(kept.models[1].default_effort.as_deref(), Some("high"));
        assert_eq!(kept.models[2].default_effort.as_deref(), Some("low"), "the model's own level");
        assert_eq!((kept.settings, kept.checked_at), (Some(7), 2));
        // The account's own is one the agent doesn't suggest.
        known.models = vec![ModelInfo { default: true, hidden: true, ..ModelInfo::new("own") }];
        let kept = chat.with_default_of(&known);
        assert_eq!(kept.models.iter().find(|m| m.default).map(|m| m.id.as_str()), Some("own"));
        // Or one listed only while the session is on it.
        known.models[0].hidden = false;
        let kept = kept.with_default_of(&known);
        assert_eq!(kept.models.iter().filter(|m| m.default).map(|m| m.id.as_str()).collect::<Vec<_>>(), ["own"]);
        let mut chat = list(&["opus"], 3, None);
        chat.models[0].default = true;
        let kept = chat.with_default_of(&known);
        let ids: Vec<_> = kept.models.iter().map(|m| (m.id.as_str(), m.default)).collect();
        assert_eq!(ids, [("opus", false), ("own", true)]);
    }

    /// An ACP session tells the levels of the model it is on only.
    #[test]
    fn a_chats_list_keeps_the_levels_known_of_other_models() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("opencode".into());
        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let of = |ids: &[(&str, &[&str])]| -> Vec<ModelInfo> {
            let efforts = |levels: &[&str]| levels.iter().map(|l| l.to_string()).collect();
            ids.iter().map(|(id, levels)| ModelInfo { efforts: efforts(levels), ..ModelInfo::new(*id) }).collect()
        };
        let kept = |engine: &Engine| engine.models.get(&kind, "").unwrap();

        engine.chat_models(key, of(&[("a/one", &["low"]), ("a/two", &[])]));
        assert!(!kept(&engine).includes_efforts, "its command, not asked yet, tells those of all models");
        let listed = ModelList { models: of(&[("a/one", &["low"]), ("a/two", &["max"])]), ..list(&[], 7, None) };
        engine.models.put(&kind, "", listed);
        engine.chat_models(key, of(&[("a/one", &["low", "high"]), ("a/two", &[]), ("a/new", &[])]));
        let list = kept(&engine);
        assert_eq!(list.models, of(&[("a/one", &["low", "high"]), ("a/two", &["max"]), ("a/new", &[])]));
        assert_eq!((list.checked_at, list.includes_efforts), (7, true), "due again when it was");
        engine.shutdown();
    }

    #[test]
    fn a_list_goes_stale_with_another_version_or_a_day() {
        let now = 1_000_000;
        let fresh = list(&["a"], now - 60, Some("1.0.0"));
        assert!(!fresh.stale(Some("1.0.0"), now));
        assert!(fresh.stale(Some("1.1.0"), now), "updated agents may offer other models");
        assert!(!fresh.stale(None, now), "a version not known yet says nothing");
        assert!(list(&["a"], now - FRESH_FOR.as_secs(), Some("1.0.0")).stale(Some("1.0.0"), now));
        let old: ModelList = serde_json::from_value(serde_json::json!({
            "models": [{"id":"a"}], "checked_at": now, "terminal": true, "source": "handshake"
        }))
        .unwrap();
        assert!(old.stale(None, now), "refresh a pre-effort catalog once");
        let previous: TaskModel = serde_json::from_str(r#"{"agent":"demo","id":"a"}"#).unwrap();
        assert_eq!(previous.effort, None);
    }

    #[test]
    fn changing_both_settings_is_atomic_and_only_changes_the_selected_writer() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("codex".into());
        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let mut catalog = list(&["base", "fast"], unix_now(), None);
        catalog.models[0].default = true;
        catalog.models[0].efforts = vec!["medium".into(), "high".into()];
        catalog.models[1].efforts = vec!["low".into()];
        engine.models.put(&kind, "", catalog);
        let args = |engine: &Engine| engine.session_spec(key, false, None, None).unwrap().0.args;

        let typed = crate::TaskOptions { model: Some("--help".into()), ..opts.clone() };
        let invalid = engine.create_task_with(&project, "y", &typed).unwrap_err();
        assert_eq!(
            invalid.downcast_ref::<UserError>(),
            Some(&UserError::ModelInvalid),
            "not saved for a new task either"
        );
        let refused = engine.set_task_model(key, Some("--yolo".into()), None, false).unwrap_err();
        assert_eq!(refused.downcast_ref::<UserError>(), Some(&UserError::ModelInvalid));
        engine.set_task_model(key, None, Some("high".into()), false).unwrap();
        assert_eq!(engine.chosen_model(key), None, "effort alone does not pin the default model");
        assert!(args(&engine).contains(&"model_reasoning_effort=high".to_string()));
        let refused = engine.set_task_model(key, Some("fast".into()), Some("high".into()), false).unwrap_err();
        assert_eq!(refused.downcast_ref::<UserError>(), Some(&UserError::UnsupportedEffort));
        assert_eq!(engine.chosen_model(key), None);
        assert_eq!(engine.chosen_effort(key).as_deref(), Some("high"));

        engine.set_task_model(key, Some(" fast ".into()), Some("low".into()), false).unwrap();
        // Refused, then chosen again after another: that refusal was of the earlier choice.
        engine.model_unavailable(key, "fast".into());
        let refused_at = engine.digest(task).model_unavailable.unwrap().0;
        let since = |engine: &Engine| engine.state().task(task).unwrap().model.as_ref().unwrap().since;
        assert!(since(&engine) < refused_at);
        let unchanged = since(&engine);
        engine.set_task_model(key, Some("fast".into()), Some("low".into()), false).unwrap();
        assert_eq!(since(&engine), unchanged, "the same choice again changes nothing");
        engine.set_task_model(key, Some("base".into()), None, false).unwrap();
        engine.set_task_model(key, Some("fast".into()), Some("low".into()), false).unwrap();
        assert!(since(&engine) >= refused_at);
        let command = args(&engine);
        assert!(command.windows(2).any(|pair| pair == ["--model", "fast"]));
        assert!(command.windows(2).any(|pair| pair == ["-c", "model_reasoning_effort=low"]));
        assert!(!engine.is_running(key), "changing an unstarted task must not start it");
        let wrong = AgentKey { agent: key.agent + 1, ..key };
        assert!(engine.set_task_model(wrong, None, None, false).is_err());
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"));
        engine.models.put(&kind, "", list(&["base"], unix_now(), None));
        assert!(!args(&engine).iter().any(|arg| arg.starts_with("model_reasoning_effort=")));
        engine.set_task_model(key, None, None, false).unwrap();
        assert_eq!(engine.state().task(task).unwrap().model, None);
        engine.shutdown();
    }

    /// Codex picks a session up on the model it was last on: the default the user went back to is named.
    #[test]
    fn going_back_to_the_default_names_it_where_a_session_keeps_its_model() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("codex".into());
        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let mut catalog = list(&["base", "fast"], unix_now(), None);
        catalog.models[0].default = true;
        catalog.models[0].efforts = vec!["high".into()];
        engine.models.put(&kind, "", catalog);
        let args = |engine: &Engine| engine.session_spec(key, false, None, None).unwrap().0.args;
        let names = |args: &[String], model: &str| args.windows(2).any(|pair| pair == ["--model", model]);
        engine
            .update(|state| {
                state.task_mut(task).unwrap().agent_mut(key.agent).unwrap().launched = true;
                Ok(())
            })
            .unwrap();
        assert!(!args(&engine).contains(&"--model".to_string()), "nothing chosen: the session goes on as it was");
        engine.set_task_model(key, Some("fast".into()), None, false).unwrap();
        assert!(names(&args(&engine), "fast"));
        engine.set_task_model(key, None, None, false).unwrap();
        assert_eq!(engine.chosen_model(key), None);
        assert!(names(&args(&engine), "base"));
        assert_eq!(engine.default_to_name(key, true).as_deref(), Some("base"), "in chat too");
        engine.set_task_model(key, None, Some("high".into()), false).unwrap();
        assert!(names(&args(&engine), "base"));
        assert!(args(&engine).contains(&"model_reasoning_effort=high".to_string()));
        engine.shutdown();
    }

    /// A task whose agent is running and has no command changing its model.
    fn restarting_agent() -> (tempfile::TempDir, Engine, AgentKey) {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        drop(engine);
        let config = "[agents.codebuddy]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n";
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(duolo_core::Paths::at(dir.path().join("home"))).unwrap();
        let opts = crate::TaskOptions { writer: Some(AgentKind("codebuddy".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert!(!engine.can_set_model_live(key) && !engine.has_model_menu(key, false));
        (dir, engine, key)
    }

    #[test]
    fn a_running_terminal_keeps_its_session_until_restart_is_confirmed() {
        let (_dir, mut engine, key) = restarting_agent();
        let before = engine.session_id(key).unwrap();
        assert!(engine.set_task_model(key, Some("fast".into()), None, false).is_err());
        assert_eq!(engine.session_id(key), Some(before));
        assert_eq!(engine.chosen_model(key), None);
        engine.set_task_model(key, Some("fast".into()), None, true).unwrap();
        assert_ne!(engine.session_id(key).unwrap(), before);
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"));
        let after = engine.session_id(key);
        engine.set_task_model(key, Some("fast".into()), None, true).unwrap();
        assert_eq!(engine.session_id(key), after);
        engine.shutdown();
    }

    /// A task whose writer reports itself idle and writes what is typed into it down in the file returned.
    #[cfg(unix)]
    fn listening_agent(switch: &str) -> (tempfile::TempDir, Engine, AgentKey, PathBuf) {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        drop(engine);
        let (toy, heard) = (dir.path().join("toy"), dir.path().join("heard"));
        let script = format!(
            "#!/bin/sh\nstty raw -echo; printf '\\033]7501;state=idle\\033\\\\> '; exec cat > '{}'\n",
            heard.display()
        );
        crate::engine::tests::write_script(&toy, script);
        duolo_core::process::remember(toy.to_str().unwrap(), &["--version".into()], "toy 2.0.0");
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = {:?}\n[start]\nprompt = \"argument\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n\
             [models]\nargs = [\"--model\", \"{{model}}\"]\neffort_args = [\"--effort\", \"{{effort}}\"]\n\
             settings = \"toy.json\"\nsettings_key = \"model\"\nproject_settings = [\"toy.json\"]\n\
             [models.switch]\nsince = \"2.0.0\"\n{switch}\n",
            toy.display().to_string()
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(duolo_core::Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let kind = AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let mut catalog = list(&["base", "fast"], unix_now(), None);
        catalog.models[0].default = true;
        for model in &mut catalog.models {
            model.efforts = vec!["low".into(), "high".into()];
        }
        engine.models.put(&kind, "", catalog);
        engine.start_agent(key).unwrap();
        until(&mut engine, "ready", |engine| engine.takes_command(key));
        (dir, engine, key, heard)
    }

    /// What isn't typed by then waits for something else than time.
    #[cfg(unix)]
    const LONG_ENOUGH: Duration = crate::live::SWITCH_SETTLES.saturating_add(crate::live::TYPING_PAUSE);

    #[cfg(unix)]
    fn until(engine: &mut Engine, what: &str, mut done: impl FnMut(&mut Engine) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(12);
        while !done(engine) {
            assert!(Instant::now() < deadline, "{what}");
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[cfg(unix)]
    fn typed(heard: &std::path::Path) -> Vec<String> {
        let text = std::fs::read_to_string(heard).unwrap_or_default();
        let text = text.replace("\u{1b}[200~", "").replace("\u{1b}[201~", "");
        text.split_terminator('\r').map(str::to_string).collect()
    }

    #[cfg(unix)]
    #[test]
    fn a_running_terminal_changes_model_and_effort_by_its_own_commands() {
        let (_dir, mut engine, key, heard) =
            listening_agent("model = \"/model {model}\"\neffort = \"/effort {effort}\"\ndefault_effort = \"auto\"");
        let session = engine.session_id(key);
        assert!(engine.can_set_model_live(key));

        engine.set_task_model(key, Some("fast".into()), Some("low".into()), false).unwrap();
        until(&mut engine, "the model", |_| typed(&heard) == ["/model fast"]);
        engine.poll_events();
        assert_eq!(typed(&heard).len(), 1, "it may ask about the model first");
        engine.set_task_model(key, Some("fast".into()), Some("high".into()), false).unwrap();
        until(&mut engine, "the last level chosen", |_| typed(&heard) == ["/model fast", "/effort high"]);
        until(&mut engine, "ready again", |engine| engine.takes_command(key));
        engine.set_task_model(key, Some("fast".into()), Some("high".into()), false).unwrap();
        engine.set_task_model(key, Some("fast".into()), None, false).unwrap();
        until(&mut engine, "only the level", |_| typed(&heard).len() == 3);
        assert_eq!(typed(&heard)[2], "/effort auto");
        until(&mut engine, "ready again", |engine| engine.takes_command(key));
        engine.set_task_model(key, None, None, false).unwrap();
        until(&mut engine, "the default, by its name", |_| typed(&heard).last().unwrap() == "/model base");
        assert_eq!(engine.session_id(key), session, "never restarted");

        // It would be sent as the end of what the user is writing.
        until(&mut engine, "ready again", |engine| engine.takes_command(key));
        engine.paste(key, "my draft", false).unwrap();
        let held = engine.set_task_model(key, Some("fast".into()), None, false).unwrap_err();
        assert_eq!(held.downcast_ref::<UserError>(), Some(&UserError::ModelSwitchWait));
        assert_eq!(engine.chosen_model(key), None, "a refused change isn't kept");
        engine.shutdown();
    }

    /// Its word for the default means the user's own: a project's goes before that, as when it starts there.
    #[cfg(unix)]
    #[test]
    fn going_back_to_the_default_takes_the_projects_own() {
        let (_dir, mut engine, key, heard) = listening_agent("model = \"/model {model}\"\ndefault_model = \"default\"");
        choose_fast(&mut engine, key);
        engine.set_task_model(key, None, None, false).unwrap();
        until(&mut engine, "the default", |_| typed(&heard) == ["/model default"]);
        until(&mut engine, "ready again", |engine| engine.takes_command(key));
        let folder = engine.state.task(key.task).unwrap().folder().to_path_buf();
        std::fs::write(folder.join("toy.json"), r#"{"model":"own"}"#).unwrap();
        choose_fast(&mut engine, key);
        engine.set_task_model(key, None, None, false).unwrap();
        until(&mut engine, "the project's", |_| typed(&heard) == ["/model default", "/model own"]);
        engine.shutdown();
    }

    /// A click tells nothing of where it went: only the menu gone after it, or another there, is a choice.
    #[cfg(unix)]
    #[test]
    fn a_click_that_leaves_the_menu_there_chooses_nothing() {
        let (_dir, mut engine, key, heard) =
            listening_agent("model_menu = \"/models\"\nmenus = [\"select model esc\", \"select level esc\"]");
        choose_fast(&mut engine, key);
        engine.open_model_menu(key, false).unwrap();
        let entered = |_: &mut Engine| std::fs::read_to_string(&heard).is_ok_and(|text| text.ends_with("/models\r"));
        until(&mut engine, "its command", entered);
        engine.write(key, b"gpt").unwrap();
        assert!(!engine.live.held.contains_key(&key), "typed right as it opened, into its search");

        let click = |engine: &mut Engine| {
            engine.write(key, b"\x1b[<0;5;5M").unwrap();
            engine.write(key, b"\x1b[<0;5;5m").unwrap();
            let end = Instant::now() + LONG_ENOUGH;
            while Instant::now() < end {
                engine.poll_events();
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        show(&engine, key, "\x1b[2J\x1b[H  Select model     esc\r\n");
        engine.submit(key, "later").unwrap();
        click(&mut engine);
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"), "still choosing");
        assert!(!typed(&heard).concat().contains("later"));

        engine.write(key, b"\x1b[<0;5;5M").unwrap();
        show(&engine, key, "\x1b[2J\x1b[H  Select level     esc\r\n");
        until(&mut engine, "the choice, with the menu of levels after it", |engine| engine.chosen_model(key).is_none());
        choose_fast(&mut engine, key);
        engine.write(key, b"\x1b[<0;5;5M").unwrap();
        show(&engine, key, "\x1b[2J\x1b[H");
        until(&mut engine, "the choice that closed it", |engine| engine.chosen_model(key).is_none());
        until(&mut engine, "the message", |_| typed(&heard).concat().contains("later"));
        engine.shutdown();
    }

    /// The question it asks before it switches is answered once, unless the user is at it.
    #[cfg(unix)]
    #[test]
    fn the_question_whether_to_switch_is_answered_for_the_user_once() {
        let (_dir, mut engine, key, heard) =
            listening_agent("model = \"/model {model}\"\nconfirm = [\"switch model?\", \"is cached\"]");
        show(&engine, key, "\r\nSwitch model?\r\nThis is\r\ncached\r\n");
        engine.poll_events();
        assert!(typed(&heard).is_empty(), "Duolo changed nothing");

        engine.set_task_model(key, Some("fast".into()), None, false).unwrap();
        until(&mut engine, "the answer", |_| typed(&heard) == ["/model fast", ""]);
        for _ in 0..10 {
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(typed(&heard).len(), 2, "still on the screen, answered once");

        until(&mut engine, "over", |engine| engine.live.switched.is_empty());
        engine.type_switch(key, vec!["/model base".into()]).unwrap();
        engine.write(key, b"\x1b[B").unwrap();
        for _ in 0..10 {
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(typed(&heard)[2..], ["/model base", "\u{1b}[B"], "the user is choosing");
        engine.shutdown();
    }

    #[cfg(unix)]
    fn tty_of(pid: u32) -> Option<PathBuf> {
        let out = std::process::Command::new("ps").args(["-o", "tty=", "-p", &pid.to_string()]).output().ok()?;
        let tty = String::from_utf8(out.stdout).ok()?;
        Some(PathBuf::from("/dev").join(tty.trim()))
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_with_only_a_menu_for_its_model_has_that_opened() {
        let (_dir, mut engine, key, heard) = listening_agent("model_menu = \"/models\"\neffort_menu = \"/variants\"");
        choose_fast(&mut engine, key);
        assert!(!engine.can_set_model_live(key) && engine.has_model_menu(key, false));
        engine.open_model_menu(key, true).unwrap();
        until(&mut engine, "the menu", |engine| engine.live.typing.is_empty());
        until(&mut engine, "its command", |_| typed(&heard) == ["\u{15}/variants"]);
        engine.submit(key, "later").unwrap();
        engine.write(key, b"\x1b[B").unwrap();
        for _ in 0..10 {
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!typed(&heard).concat().contains("later"), "its Enter would choose in the menu");
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"), "nothing chosen yet");
        engine.write(key, b"\r").unwrap();
        assert_eq!(engine.chosen_model(key), None, "chosen there from now on");
        engine.poll_events();
        std::thread::sleep(Duration::from_millis(300));
        engine.poll_events();
        assert!(!typed(&heard).concat().contains("later"), "another list may follow");
        until(&mut engine, "the message, once the menu is left", |_| typed(&heard).concat().contains("later"));
        let events = engine.events_since(key.task, 0).unwrap();
        assert!(!format!("{events:?}").contains("/variants"), "not something the user said");
        engine.shutdown();
    }

    #[cfg(unix)]
    fn show(engine: &Engine, key: AgentKey, text: &str) {
        let tty = engine.session(key).unwrap().pid().and_then(tty_of).unwrap();
        std::fs::write(tty, text).unwrap();
        std::thread::sleep(Duration::from_millis(300));
    }

    #[cfg(unix)]
    fn choose_fast(engine: &mut Engine, key: AgentKey) {
        let model = TaskModel { agent: AgentKind("toy".into()), id: "fast".into(), effort: None, since: 0 };
        engine
            .update(|state| {
                state.task_mut(key.task).unwrap().model = Some(model);
                Ok(())
            })
            .unwrap();
    }

    /// Leaving the menu keeps the task's model, choosing there drops it, from the desktop and a phone alike; and
    /// messages go on either way.
    #[cfg(unix)]
    #[test]
    fn only_a_choice_in_the_agents_own_menu_replaces_the_tasks_model() {
        let (_dir, mut engine, key, heard) =
            listening_agent("model_menu = \"/models\"\nmenus = [\"select level esc\"]");
        choose_fast(&mut engine, key);
        let open = |engine: &mut Engine| {
            engine.stop_awaiting_reports(key);
            until(engine, "ready", |engine| engine.takes_command(key));
            engine.open_model_menu(key, false).unwrap();
            until(engine, "the menu", |engine| engine.live.typing.is_empty() && !engine.takes_command(key));
        };

        open(&mut engine);
        engine.submit(key, "after esc").unwrap();
        engine.write(key, b"\x1b").unwrap();
        until(&mut engine, "the first message", |_| typed(&heard).concat().contains("after esc"));
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"), "only looked at");

        // Stopped by its button, not by a key in its terminal.
        open(&mut engine);
        engine.interrupt(key.task).unwrap();
        until(&mut engine, "ready after the stop", |engine| engine.takes_command(key));
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"));

        // It opened none, and nobody pressed a key.
        open(&mut engine);
        engine.submit(key, "after a while").unwrap();
        let long_ago = Instant::now().checked_sub(crate::live::MENU_STAYS).unwrap();
        engine.live.in_menu.get_mut(&key).unwrap().used = long_ago;
        until(&mut engine, "the second message", |_| typed(&heard).concat().contains("after a while"));
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"));

        // Another menu follows the choice, wherever it is on the screen.
        open(&mut engine);
        engine.submit(key, "after both").unwrap();
        show(&engine, key, "\x1b[2J\x1b[H  Select level     esc\r\n  Search\r\n");
        engine.write(key, b"\x1b").unwrap();
        let end = Instant::now() + LONG_ENOUGH;
        while Instant::now() < end {
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        engine.write(key, b"hi").unwrap();
        assert!(!engine.live.held.contains_key(&key), "typed into the menu's search, not the input box");
        assert!(!typed(&heard).concat().contains("after both"), "it would go into the menu that followed");
        show(&engine, key, "\x1b[2J\x1b[H");
        engine.write(key, b"\x1b").unwrap();
        until(&mut engine, "the third message", |_| typed(&heard).concat().contains("after both"));

        // A number is a choice in a numbered list only: elsewhere it goes into a search field.
        open(&mut engine);
        engine.write(key, b"2").unwrap();
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"));
        show(&engine, key, "\r\nSelect Model\r\n\r\n\u{203a} 1. one (current)\r\n  2. two\r\n");
        engine.write(key, b"2").unwrap();
        assert_eq!(engine.chosen_model(key), None, "chosen there from now on");
        engine.shutdown();
    }

    /// The level waits for what is in the input box, the user's or a message whose Enter is still due, to be sent.
    #[cfg(unix)]
    #[test]
    fn a_level_chosen_with_the_model_waits_for_the_input_box() {
        let (_dir, mut engine, key, heard) =
            listening_agent("model = \"/model {model}\"\neffort = \"/effort {effort}\"\ndefault_effort = \"auto\"");
        let settle = |engine: &mut Engine| {
            let end = Instant::now() + LONG_ENOUGH;
            while Instant::now() < end {
                engine.poll_events();
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        engine.set_task_model(key, Some("fast".into()), Some("low".into()), false).unwrap();
        engine.paste(key, "my draft", false).unwrap();
        settle(&mut engine);
        assert_eq!(typed(&heard), ["/model fast", "my draft"]);
        engine.write(key, b"\r").unwrap();
        until(&mut engine, "the level", |_| typed(&heard) == ["/model fast", "my draft", "/effort low"]);

        until(&mut engine, "over", |engine| engine.live.switched.is_empty());
        engine.set_task_model(key, Some("fast".into()), Some("high".into()), false).unwrap();
        engine.set_task_model(key, Some("base".into()), Some("low".into()), false).unwrap();
        let process = engine.session_id(key);
        let due = crate::live::Submitting::new("a message", None, Duration::from_secs(60), process, 0);
        engine.live.submitting.insert(key, due);
        settle(&mut engine);
        assert_eq!(typed(&heard).last().unwrap(), "/effort high", "not behind the message");
        engine.live.submitting.remove(&key);
        until(&mut engine, "the rest", |_| typed(&heard).last().unwrap() == "/effort low");
        assert!(typed(&heard).contains(&"/model base".to_string()));

        // It never got there: the task doesn't claim it, and the same choice is typed again.
        until(&mut engine, "over", |engine| engine.live.switched.is_empty());
        engine.set_task_model(key, Some("fast".into()), Some("high".into()), false).unwrap();
        engine.paste(key, "a long draft", false).unwrap();
        let long_ago = Instant::now().checked_sub(crate::live::SWITCH_WAITS).unwrap();
        engine.live.switched.get_mut(&key).unwrap().at = long_ago;
        engine.poll_events();
        assert_eq!((engine.chosen_model(key), engine.chosen_effort(key)), (None, None));
        engine.shutdown();
    }

    /// The level was changed in the terminal: going back to the model's own is typed, though the task has none.
    #[cfg(unix)]
    #[test]
    fn the_models_own_level_is_restored_after_a_change_in_the_terminal() {
        let (dir, mut engine, key, heard) = listening_agent(
            "model = \"/model {model}\"\neffort = \"/effort {effort}\"\ndefault_effort = \"auto\"\n\
             [transcript]\nformat = \"claude\"\nhome = \".claude\"",
        );
        let folder = engine.state().task(key.task).unwrap().worktree.display().to_string();
        let folder: String =
            folder.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
        let sessions = dir.path().join("user-home/.claude/projects").join(folder);
        std::fs::create_dir_all(&sessions).unwrap();
        let reply = "{\"type\":\"assistant\",\"timestamp\":\"2100-01-01T00:00:00Z\",\"effort\":\"max\",\
                     \"message\":{\"model\":\"base\",\"content\":[]}}\n";
        std::fs::write(sessions.join("aaaa-1.jsonl"), reply).unwrap();
        until(&mut engine, "its reply", |engine| engine.model_in_use(key) == Some(("base".into(), Some("max".into()))));
        until(&mut engine, "ready", |engine| engine.takes_command(key));
        engine.set_task_model(key, None, None, false).unwrap();
        until(&mut engine, "the level", |_| typed(&heard) == ["/effort auto"]);
        engine.shutdown();
    }

    #[cfg(unix)]
    #[test]
    fn changing_a_running_terminals_model_runs_nothing_slow_under_the_lock() {
        // The fewest of a few tries: other tests change the places looked in, which forgets what was found.
        fn slow_calls(engine: Engine, key: AgentKey, mut change: impl FnMut(&mut Engine, usize)) -> usize {
            let engine = Mutex::new(engine);
            let fewest = (0..3).map(|i| {
                until(&mut crate::held::lock(&engine), "ready", |engine| engine.takes_command(key));
                let before = crate::held::slow_calls();
                change(&mut crate::held::lock(&engine), i);
                crate::held::slow_calls() - before
            });
            let fewest = fewest.min().unwrap();
            crate::held::lock(&engine).shutdown();
            fewest
        }
        let (_dir, engine, key, _) =
            listening_agent("model = \"/model {model}\"\neffort = \"/effort {effort}\"\ndefault_effort = \"auto\"");
        let calls = slow_calls(engine, key, |engine, i| {
            let model = ["fast", "base"][i % 2];
            engine.set_task_model(key, Some(model.into()), None, false).unwrap();
        });
        assert_eq!(calls, 0, "typed");
        let (_dir, engine, key, _) = listening_agent("model_menu = \"/models\"");
        let calls = slow_calls(engine, key, |engine, _| {
            engine.open_model_menu(key, false).unwrap();
            engine.interrupt(key.task).unwrap();
        });
        assert_eq!(calls, 0, "its menu opened");
    }

    #[test]
    fn switching_models_never_resumes_an_unidentified_session_in_a_shared_folder() {
        let (_dir, mut engine, key) = restarting_agent();
        let before = engine.session_id(key).unwrap();
        engine
            .update(|state| {
                let task = state.task_mut(key.task).unwrap();
                let writer = task.agent_mut(key.agent).unwrap();
                writer.session = None;
                let mut reviewer = writer.clone();
                reviewer.id += 1;
                reviewer.role = AgentRole::Reviewer;
                task.agents.push(reviewer);
                Ok(())
            })
            .unwrap();
        let err = engine.set_task_model(key, Some("fast".into()), None, true).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::ModelRestartUnsafe));
        assert_eq!(engine.session_id(key), Some(before));
        assert_eq!(engine.chosen_model(key), None);
        engine.shutdown();
    }

    #[test]
    fn an_advisory_list_does_not_reject_a_custom_model() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let opts = crate::TaskOptions { model: Some(" opus ".into()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let claude = AgentKind("claude".into());
        let chosen = engine.state().task(task).unwrap().model.clone();
        assert_eq!(chosen, Some(TaskModel { agent: claude.clone(), id: "opus".into(), effort: None, since: 0 }));
        let model_arg = |engine: &Engine| {
            let (spec, _) = engine.session_spec(key, true, None, None).unwrap();
            spec.args.windows(2).find(|w| w[0] == "--model").map(|w| w[1].clone())
        };
        // No list: given as it is, the agent tells.
        assert_eq!(model_arg(&engine).as_deref(), Some("opus"));
        let version = engine.plugin_of(key).unwrap().version();
        let listed = |ids: &[&str], at| ModelList { version: version.clone(), ..list(ids, at, None) };
        // An alias or a gateway model may be missing even from a fresh picker.
        engine.models.put(&claude, "", listed(&["sonnet"], unix_now()));
        assert_eq!(model_arg(&engine).as_deref(), Some("opus"));
        assert_eq!(engine.terminal_model(key).unavailable, None);
        // The user's own arguments pick one: theirs wins, and nothing is said.
        let settings = engine.paths.settings_file();
        duolo_core::Settings::update(&settings, |s| {
            s.agent_args.insert("claude".into(), "--model sonnet".into());
        })
        .unwrap();
        assert_eq!(engine.terminal_model(key), ModelChoice { model: None, unavailable: None });
        duolo_core::Settings::update(&settings, |s| {
            s.agent_args.remove("claude");
        })
        .unwrap();
        // Out of date: the model may be newer than the list, so it is given.
        engine.models.put(&claude, "", listed(&["sonnet"], unix_now() - FRESH_FOR.as_secs()));
        assert_eq!(model_arg(&engine).as_deref(), Some("opus"));
        // A list for chat mode only says nothing about the terminal.
        engine.models.put(&claude, "", ModelList { terminal: false, ..listed(&["sonnet"], unix_now()) });
        assert_eq!(model_arg(&engine).as_deref(), Some("opus"));
        engine.models.put(&claude, "", listed(&["sonnet", "opus"], unix_now()));
        assert_eq!(model_arg(&engine).as_deref(), Some("opus"));
        engine.model_unavailable(key, "opus".into());
        assert_eq!(engine.digest(task).model_unavailable.map(|(_, _, m)| m).as_deref(), Some("opus"));
        engine.shutdown();
    }

    #[test]
    fn only_a_fresh_authoritative_catalog_can_rule_out_a_model() {
        let (dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("codex".into());
        let opts = crate::TaskOptions { writer: Some(kind.clone()), model: Some("extra".into()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let mut account = Account::default_account();
        account.dir = Some(dir.path().to_owned());
        engine.accounts.used.insert(key, account.clone());
        engine.models.put(&kind, &account.id(), list(&["main"], unix_now(), None));
        assert_eq!(engine.terminal_model(key).unavailable.as_deref(), Some("extra"));
        let mut with_hidden = list(&["main", "extra"], unix_now(), None);
        with_hidden.models[1].hidden = true;
        engine.models.put(&kind, &account.id(), with_hidden);
        assert_eq!(engine.terminal_model(key).model.as_deref(), Some("extra"));
        engine.models.put(&kind, &account.id(), list(&["main"], unix_now(), None));
        let cache_key = key_of(&kind, &account.id());
        engine.models.lock().failed.insert(cache_key.clone(), Instant::now());
        assert_eq!(engine.terminal_model(key).model.as_deref(), Some("extra"));
        engine.models.lock().failed.remove(&cache_key);
        std::fs::write(dir.path().join("config.toml"), "model_provider = 'gateway'").unwrap();
        assert_eq!(engine.terminal_model(key).model.as_deref(), Some("extra"));
        engine.shutdown();
    }

    #[test]
    fn lists_are_kept_by_agent_and_account_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("models.json");
        let cache = ModelCache::new(file.clone());
        let (claude, codex) = (AgentKind("claude".into()), AgentKind("codex".into()));
        cache.put(&claude, "", list(&["opus"], 1, None));
        cache.put(&claude, "/work", list(&["sonnet"], 1, None));
        cache.put(&codex, "", list(&["gpt"], 1, None));
        // Read again from the file, as another process would.
        let again = ModelCache::new(file);
        assert!(again.get(&claude, "/work").unwrap().has("sonnet"));
        assert!(!again.get(&claude, "").unwrap().has("sonnet"));
        again.forget(&claude, Some("/work"));
        assert!(again.get(&claude, "/work").is_none());
        assert!(again.get(&claude, "").is_some());
        again.forget(&claude, None);
        assert!(again.get(&claude, "").is_none());
        assert!(again.get(&codex, "").is_some(), "other agents keep theirs");
        // Each saves over what the other saved meanwhile.
        cache.put(&claude, "/other", list(&["haiku"], 1, None));
        again.put(&codex, "/work", list(&["gpt"], 1, None));
        let read = ModelCache::new(dir.path().join("models.json"));
        assert!(read.get(&claude, "/other").is_some() && read.get(&codex, "/work").is_some());
    }
}

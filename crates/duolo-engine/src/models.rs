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
use duolo_agent::{Account, Plugin};
use duolo_chat::{Chat, Protocol};
use duolo_core::models::ModelInfo;
use duolo_core::process::{output_within, OneShot, Prompted};
use duolo_core::{AgentKey, AgentKind, AgentRole, Settings, TaskModel, UserError};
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
    #[serde(default)]
    pub includes_speed: bool,
}

impl ModelList {
    /// It may be out of date: listed by another version of the agent, or a day ago.
    pub fn stale(&self, version: Option<&str>, now: u64) -> bool {
        let other_version = matches!((self.version.as_deref(), version), (Some(then), Some(now)) if then != now);
        !self.includes_efforts
            || !self.includes_speed
            || other_version
            || now.saturating_sub(self.checked_at) >= FRESH_FOR.as_secs()
    }

    pub fn has(&self, model: &str) -> bool {
        self.models.iter().any(|m| m.id == model)
    }

    fn info(&self, model: Option<&str>) -> Option<&ModelInfo> {
        self.models.iter().find(|m| model.map_or(m.default, |id| m.id == id))
    }

    fn supports_effort(&self, model: Option<&str>, effort: &str) -> bool {
        self.info(model).is_some_and(|m| m.efforts.iter().any(|level| level == effort))
    }

    fn supports_speed(&self, model: Option<&str>) -> bool {
        self.info(model).is_some_and(|m| m.fast_tier.is_some())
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
    /// The variables it starts with: the user's for this kind of agent, then the account's.
    env: Vec<(String, String)>,
    env_remove: Vec<String>,
    version: Option<String>,
    /// User-supplied terminal arguments take precedence over task controls.
    pub model_overridden: bool,
    pub effort_overridden: bool,
    pub speed_overridden: bool,
    pub terminal_effort: bool,
    pub terminal_speed: bool,
    pub chat_effort: bool,
}

impl ModelTarget {
    pub fn kind(&self) -> AgentKind {
        self.plugin.kind()
    }

    pub fn account_id(&self) -> String {
        self.account.id()
    }

    /// The list may be out of date for the agent as it is now.
    pub fn stale(&self, list: &ModelList) -> bool {
        list.stale(self.version.as_deref(), unix_now())
    }

    /// The agent's list can be looked up without a session: its own command, or a handshake.
    pub fn can_list(&self) -> bool {
        can_list(&self.plugin)
    }

    fn handshake(&self) -> Option<(Protocol, duolo_agent::ChatLaunch)> {
        handshake(&self.plugin)
    }

    /// Looks the list up: runs the agent, for seconds.
    fn look_up(&self) -> Result<ModelList> {
        // An empty folder of its own: nothing of a project is read, and nothing is left in one.
        let dir = std::env::temp_dir().join(format!("duolo-models-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let (models, source, terminal) = if let Some(command) = self.plugin.model_list() {
            let mut env = command.env.clone();
            env.extend(self.env.iter().cloned());
            let command = OneShot { env, env_remove: self.env_remove.clone(), ..command };
            let run = Prompted::new_in(&command, None, Some(&dir)).context("cannot run the model list")?;
            let run = match self.plugin.model_list_input() {
                Some(input) => run.with_stdin(format!("{input}\n")),
                None => run,
            };
            let (status, out) = output_within(run, TIMEOUT)?;
            if !status.success() {
                bail!("the model list failed: {status}");
            }
            (self.plugin.parse_models(&out), ListSource::Command, true)
        } else if let Some((protocol, launch)) = self.handshake() {
            let spec = duolo_chat::Spec {
                protocol,
                acp_model_list: self.plugin.acp_model_list().map(String::from),
                program: launch.program,
                args: launch.args,
                env: launch.env.into_iter().chain(self.env.iter().cloned()).collect(),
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
            includes_speed: true,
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
        let flight = {
            let mut inner = self.lock();
            let cached = inner.lists().get(&key).cloned();
            let stale = cached.as_ref().is_none_or(|l| l.stale(target.version.as_deref(), unix_now()));
            let failed_lately = inner.failed.get(&key).is_some_and(|at| at.elapsed() < RETRY_AFTER);
            let wanted = match refresh {
                Refresh::Never => false,
                Refresh::IfStale => stale && !failed_lately,
                Refresh::Now => true,
            };
            if refresh == Refresh::Never {
                return cached;
            }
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
                        inner.change(|lists| {
                            lists.insert(key.clone(), list);
                        });
                    }
                    Err(err) => {
                        eprintln!("cannot list the models of {}: {err:#}", target.plugin.id());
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
        if !target.plugin.strict_models(&target.account) {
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
            Some(id) => self
                .accounts_of(kind)?
                .into_iter()
                .find(|a| a.id() == id)
                .ok_or(duolo_core::UserError::AccountNotFound)?,
            None => self.chosen_account(kind),
        };
        let settings = Settings::load(&self.paths.settings_file()).unwrap_or_default();
        let env = settings.env_for(&kind.0).into_iter().chain(plugin.account_vars(&account)).collect();
        let version = plugin.version();
        let args = settings.args_for(&kind.0);
        Ok(ModelTarget {
            model_overridden: plugin.sets_model(&args),
            effort_overridden: plugin.sets_effort(&args),
            speed_overridden: plugin.sets_speed(&args),
            terminal_effort: plugin.picks_effort(false),
            terminal_speed: plugin.picks_speed(),
            chat_effort: plugin.picks_effort(true),
            plugin,
            account,
            env,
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
        // In chat a resumed thread's default may differ from the catalog: a driver that sends the level with the
        // turn checks it on open. One passed as a start argument (Claude's) is checked here, as in the terminal.
        if model.is_none() && self.runs_in_chat(key) && plugin.chat_checks_effort() {
            return Some(effort.to_owned());
        }
        if let Some(list) = self.models.lock().lists().get(&key_of(&settings.agent, &account)) {
            if list.includes_efforts && !list.supports_effort(model, effort) {
                return None;
            }
        }
        Some(effort.to_owned())
    }

    pub(crate) fn chosen_fast(&self, key: AgentKey) -> Option<bool> {
        let settings = self.model_settings(key)?;
        let fast = settings.fast?;
        let chat = self.runs_in_chat(key);
        if chat && self.plugin_of(key).ok()?.speed_setting().is_none() {
            // The driver checks the actual model on open, including resumed threads.
            return Some(fast);
        }
        let account = self.accounts.used.get(&key).map(Account::id).unwrap_or_default();
        let model = (!settings.id.is_empty()).then_some(settings.id.as_str());
        let mut cache = self.models.lock();
        let list = cache.lists().get(&key_of(&settings.agent, &account))?;
        ((chat || list.terminal) && list.supports_speed(model)).then_some(fast)
    }

    /// Never apply settings to a different model after a fallback or a command-line override.
    pub(crate) fn terminal_tuning_args(
        &self,
        key: AgentKey,
        model: Option<&str>,
        extra: &[String],
        settings_file: bool,
    ) -> Vec<String> {
        let Ok(plugin) = self.plugin_of(key) else { return Vec::new() };
        if plugin.sets_model(extra) || self.chosen_model(key).as_deref() != model {
            return Vec::new();
        }
        let mut args = Vec::new();
        if let Some(effort) = self.chosen_effort(key) {
            args.extend(plugin.effort_args(&effort, extra, false));
        }
        if !settings_file || plugin.speed_setting().is_none() {
            if let Some(fast) = self.chosen_fast(key) {
                args.extend(plugin.speed_args(fast, extra));
            }
        }
        args
    }

    /// Whether the running chat takes new model settings at the next turn boundary.
    pub fn can_set_model_live(&self, key: AgentKey) -> bool {
        self.chats.get(&key).is_some_and(Chat::can_set_model)
    }

    pub fn model_defaults(&self, key: AgentKey) -> (Option<String>, Option<String>, Option<bool>) {
        self.chats.get(&key).map(Chat::model_defaults).unwrap_or_default()
    }

    /// Both creation and later edits must use the selected account's advertised options.
    pub(crate) fn check_model_controls(
        &self,
        plugin: &Plugin,
        account: &str,
        chat: bool,
        model: Option<&str>,
        effort: Option<&str>,
        fast: Option<bool>,
    ) -> Result<()> {
        let mut cache = self.models.lock();
        let list = cache.lists().get(&key_of(&plugin.kind(), account)).filter(|l| chat || l.terminal);
        if let Some(level) = effort {
            if !plugin.picks_effort(chat) || !list.is_some_and(|l| l.supports_effort(model, level)) {
                return Err(UserError::UnsupportedEffort.into());
            }
        }
        if fast.is_some() && ((!chat && !plugin.picks_speed()) || !list.is_some_and(|l| l.supports_speed(model))) {
            return Err(UserError::UnsupportedSpeed.into());
        }
        Ok(())
    }

    /// Apply model settings together, only to the writer the menu was opened for. An active process that
    /// cannot change in place must have a confirmed restart, even if it started while the menu was open.
    pub fn set_task_model(
        &mut self,
        key: AgentKey,
        model: Option<String>,
        effort: Option<String>,
        fast: Option<bool>,
        restart: bool,
    ) -> Result<()> {
        self.check_open(key.task)?;
        if self.writer_key(key.task)? != key {
            return Err(UserError::TaskChanged.into());
        }
        let running = self.is_running(key);
        let relaunch = running && !self.can_set_model_live(key);
        if relaunch && !restart {
            return Err(UserError::TaskChanged.into());
        }
        let plugin = self.plugin_of(key)?;
        let kind = plugin.kind();
        let chat = self.runs_in_chat(key);
        if !chat && !plugin.picks_model() {
            return Err(UserError::TaskChanged.into());
        }
        let model = model.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        if model.as_deref().is_some_and(|m| !duolo_agent::is_model_name(m)) {
            return Err(UserError::ModelInvalid.into());
        }
        if effort.is_some() || fast.is_some() {
            let account =
                if running && !relaunch { self.accounts.used.get(&key).cloned() } else { self.account_to_use(key) };
            let account = account.as_ref().map(Account::id).unwrap_or_default();
            let (default_model, _, _) = self.model_defaults(key);
            let effective = model.as_deref().or(default_model.as_deref());
            self.check_model_controls(plugin, &account, chat, effective, effort.as_deref(), fast)?;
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
        let since = self.live.log.last_seq(key.task);
        let changed = self.update(|state| {
            let task = state.task_mut(key.task).ok_or(UserError::TaskNotFound)?;
            if !task.agent(key.agent).is_some_and(|a| a.role == AgentRole::Writer && a.kind == kind) {
                return Err(UserError::TaskChanged.into());
            }
            let next = (model.is_some() || effort.is_some() || fast.is_some()).then(|| TaskModel {
                agent: kind,
                id: model.clone().unwrap_or_default(),
                effort: effort.clone(),
                fast,
                since,
            });
            let same = |a: &TaskModel, b: &TaskModel| {
                (&a.agent, &a.id, &a.effort, a.fast) == (&b.agent, &b.id, &b.effort, b.fast)
            };
            let changed = match (&task.model, &next) {
                (Some(a), Some(b)) => !same(a, b),
                (a, b) => a.is_some() != b.is_some(),
            };
            if changed {
                task.model = next;
            }
            Ok(changed)
        })?;
        if changed && relaunch {
            self.relaunch(key)?;
        } else if changed && running {
            if let Some(chat) = self.chats.get(&key) {
                chat.set_model(model, effort, fast);
            }
        }
        Ok(())
    }

    /// The model the agent starts on in the terminal: the one chosen, unless the agent's list (for the account it
    /// starts with) says it isn't offered. A list that may be out of date doesn't leave it out (a model newer than
    /// the list): it is passed as it is, and the list looked up again in the background for the next start. Nor
    /// does a list that can't be looked up again (a chat session's only): the agent tells. The user's own arguments
    /// picking a model win: none is given.
    pub(crate) fn terminal_model(&self, key: AgentKey) -> ModelChoice {
        let none = ModelChoice { model: None, unavailable: None };
        let Some(model) = self.chosen_model(key) else { return none };
        let given = ModelChoice { model: Some(model.clone()), unavailable: None };
        let Ok(plugin) = self.plugin_of(key) else { return given };
        if !plugin.picks_model() || plugin.sets_model(&self.launch_prefs(key).args) {
            return none;
        }
        let account = self.accounts.used.get(&key).cloned().unwrap_or_else(Account::default_account);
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
        if !can_list(plugin) || !plugin.strict_models(&account) {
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
        let list = ModelList {
            models,
            checked_at: unix_now(),
            version: plugin.version(),
            source: ListSource::Session,
            terminal: plugin.chat_model_ids(),
            includes_efforts: true,
            includes_speed: true,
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
            includes_speed: true,
        }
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
        assert_eq!(previous.fast, None);
    }

    #[test]
    fn a_new_task_validates_and_applies_speed_and_effort_before_the_first_launch() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("claude".into());
        let mut supported = list(&["main", "other"], unix_now(), None);
        supported.models[0].default = true;
        supported.models[0].efforts = vec!["medium".into(), "high".into()];
        supported.models[0].fast_tier = Some("fast".into());
        engine.models.put(&kind, "", supported);
        let mut opts = crate::TaskOptions {
            writer: Some(kind),
            effort: Some("high".into()),
            fast: Some(true),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        assert_eq!(engine.chosen_model(key), None);
        let args = engine.session_spec(key, true, None).unwrap().0.args;
        assert!(args.windows(2).any(|w| w == ["--effort", "high"]));
        assert!(args.windows(2).any(|w| w == ["--settings", r#"{"fastMode":true}"#]));
        opts.model = Some("other".into());
        let invalid = engine.create_task_with(&project, "y", &opts).unwrap_err();
        assert_eq!(invalid.downcast_ref::<UserError>(), Some(&UserError::UnsupportedEffort));
        opts.effort = None;
        assert!(engine.create_task_with(&project, "z", &opts).is_err());
        engine.shutdown();
    }

    #[test]
    fn changing_model_settings_is_atomic_and_only_changes_the_selected_writer() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("codex".into());
        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let mut catalog = list(&["base", "fast"], unix_now(), None);
        catalog.models[0].default = true;
        catalog.models[0].fast_tier = Some("priority".into());
        catalog.models[0].efforts = vec!["medium".into(), "high".into()];
        catalog.models[1].efforts = vec!["low".into()];
        engine.models.put(&kind, "", catalog);
        let args = |engine: &Engine| engine.session_spec(key, false, None).unwrap().0.args;

        let typed = crate::TaskOptions { model: Some("--help".into()), ..opts.clone() };
        let invalid = engine.create_task_with(&project, "y", &typed).unwrap_err();
        assert_eq!(
            invalid.downcast_ref::<UserError>(),
            Some(&UserError::ModelInvalid),
            "not saved for a new task either"
        );
        let refused = engine.set_task_model(key, Some("--yolo".into()), None, None, false).unwrap_err();
        assert_eq!(refused.downcast_ref::<UserError>(), Some(&UserError::ModelInvalid));
        engine.set_task_model(key, None, None, Some(false), false).unwrap();
        assert_eq!(engine.chosen_model(key), None);
        assert!(args(&engine).contains(&"service_tier=default".to_string()));
        engine.set_task_model(key, None, None, Some(true), false).unwrap();
        assert_eq!(engine.chosen_effort(key), None);
        assert!(args(&engine).contains(&"service_tier=fast".to_string()));
        engine.set_task_model(key, None, Some("high".into()), Some(true), false).unwrap();
        assert!(args(&engine).contains(&"service_tier=fast".to_string()));
        assert!(engine.set_task_model(key, Some("fast".into()), None, Some(true), false).is_err());
        assert_eq!(engine.chosen_model(key), None, "speed and effort do not pin the default model");
        assert!(args(&engine).contains(&"model_reasoning_effort=high".to_string()));
        let refused = engine.set_task_model(key, Some("fast".into()), Some("high".into()), None, false).unwrap_err();
        assert_eq!(refused.downcast_ref::<UserError>(), Some(&UserError::UnsupportedEffort));
        assert_eq!(engine.chosen_model(key), None);
        assert_eq!(engine.chosen_effort(key).as_deref(), Some("high"));

        engine.set_task_model(key, Some(" fast ".into()), Some("low".into()), None, false).unwrap();
        // Refused, then chosen again after another: that refusal was of the earlier choice.
        engine.model_unavailable(key, "fast".into());
        let refused_at = engine.digest(task).model_unavailable.unwrap().0;
        let since = |engine: &Engine| engine.state().task(task).unwrap().model.as_ref().unwrap().since;
        assert!(since(&engine) < refused_at);
        let unchanged = since(&engine);
        engine.set_task_model(key, Some("fast".into()), Some("low".into()), None, false).unwrap();
        assert_eq!(since(&engine), unchanged, "the same choice again changes nothing");
        engine.set_task_model(key, Some("base".into()), None, None, false).unwrap();
        engine.set_task_model(key, Some("fast".into()), Some("low".into()), None, false).unwrap();
        assert!(since(&engine) >= refused_at);
        let command = args(&engine);
        assert!(command.windows(2).any(|pair| pair == ["--model", "fast"]));
        assert!(!command.iter().any(|arg| arg.starts_with("service_tier=")));
        assert!(command.windows(2).any(|pair| pair == ["-c", "model_reasoning_effort=low"]));
        assert!(!engine.is_running(key), "changing an unstarted task must not start it");
        let wrong = AgentKey { agent: key.agent + 1, ..key };
        assert!(engine.set_task_model(wrong, None, None, None, false).is_err());
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"));
        engine.models.put(&kind, "", list(&["base"], unix_now(), None));
        assert!(!args(&engine).iter().any(|arg| arg.starts_with("model_reasoning_effort=")));
        engine.set_task_model(key, None, None, None, false).unwrap();
        assert_eq!(engine.state().task(task).unwrap().model, None);
        engine.shutdown();
    }

    #[test]
    fn a_running_terminal_keeps_its_session_until_restart_is_confirmed() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let task = engine.create_task(&project, "x").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let before = engine.session_id(key).unwrap();
        assert!(engine.set_task_model(key, Some("fast".into()), None, None, false).is_err());
        assert_eq!(engine.session_id(key), Some(before));
        assert_eq!(engine.chosen_model(key), None);
        engine.set_task_model(key, Some("fast".into()), None, None, true).unwrap();
        assert_ne!(engine.session_id(key).unwrap(), before);
        assert_eq!(engine.chosen_model(key).as_deref(), Some("fast"));
        let after = engine.session_id(key);
        engine.set_task_model(key, Some("fast".into()), None, None, true).unwrap();
        assert_eq!(engine.session_id(key), after);
        engine.shutdown();
    }

    #[test]
    fn switching_models_never_resumes_an_unidentified_session_in_a_shared_folder() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let task = engine.create_task(&project, "x").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let before = engine.session_id(key).unwrap();
        engine
            .update(|state| {
                let task = state.task_mut(task).unwrap();
                let writer = task.agent_mut(key.agent).unwrap();
                writer.session = None;
                let mut reviewer = writer.clone();
                reviewer.id += 1;
                reviewer.role = AgentRole::Reviewer;
                task.agents.push(reviewer);
                Ok(())
            })
            .unwrap();
        let err = engine.set_task_model(key, Some("fast".into()), None, None, true).unwrap_err();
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
        assert_eq!(
            chosen,
            Some(TaskModel { agent: claude.clone(), id: "opus".into(), effort: None, fast: None, since: 0 })
        );
        let model_arg = |engine: &Engine| {
            let (spec, _) = engine.session_spec(key, true, None).unwrap();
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

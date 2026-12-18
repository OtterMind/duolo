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
use duolo_core::{AgentKey, AgentKind, AgentRole, Settings};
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
}

impl ModelList {
    /// It may be out of date: listed by another version of the agent, or a day ago.
    pub fn stale(&self, version: Option<&str>, now: u64) -> bool {
        let other_version = matches!((self.version.as_deref(), version), (Some(then), Some(now)) if then != now);
        other_version || now.saturating_sub(self.checked_at) >= FRESH_FOR.as_secs()
    }

    pub fn has(&self, model: &str) -> bool {
        self.models.iter().any(|m| m.id == model)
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
    /// The variables it starts with: tenant home vars, the user's for this kind of agent, then the account's.
    env: Vec<(String, String)>,
    env_remove: Vec<String>,
    version: Option<String>,
    home: duolo_agent::Home,
    work_dir: PathBuf,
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
        // An isolated empty folder per Engine/tenant: nothing of a project is read, and tenants do not share one cwd.
        let dir = self.work_dir.clone();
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
        Ok(ModelList { models, checked_at: unix_now(), version: self.version.clone(), source, terminal })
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
        if !target.plugin.strict_models_in(&target.account, &target.home) {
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
        let env = self
            .live
            .home
            .vars()
            .into_iter()
            .chain(settings.env_for(&kind.0))
            .chain(plugin.account_vars(&account))
            .collect();
        let version = plugin.version();
        let home = self.live.home.clone();
        let work_dir = self.paths.root().join("models-probe");
        Ok(ModelTarget { plugin, account, env, env_remove: self.agents.env_remove(), version, home, work_dir })
    }

    /// The model chosen for the agent's task, when it is the task's writer of the kind it was chosen for.
    pub(crate) fn chosen_model(&self, key: AgentKey) -> Option<String> {
        let task = self.state.task(key.task)?;
        let chosen = task.model.as_ref()?;
        task.agent(key.agent).filter(|a| a.role == AgentRole::Writer && a.kind == chosen.agent)?;
        Some(chosen.id.clone())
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
    }

    #[test]
    fn an_advisory_list_does_not_reject_a_custom_model() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let opts = crate::TaskOptions { model: Some(" opus ".into()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let claude = AgentKind("claude".into());
        let chosen = engine.state().task(task).unwrap().model.clone();
        assert_eq!(chosen, Some(duolo_core::TaskModel { agent: claude.clone(), id: "opus".into() }));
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

//! 多个账号（见 `duolo_agent::Account`）：每种 Agent 用哪个账号；一个账号的额度用完时换下一个，接着原来的会话继续做。
//!
//! 额度用完由 Agent 自己报（钩子、聊天协议里的错误类型，插件的 `[account].limit_errors`），不认画面上的字。
//! 换账号就是换启动时的环境变量：结束现在的进程，用新账号接着同一次会话启动，再让它继续。
//! 对话记录在各个账号之间共用（账号文件夹里链接到默认文件夹），所以接得回来。
//! 会话的上下文太大时不接回（新账号要把它整个重读一遍），开新会话接着做，见 docs/agents.md「额度用完换账号」。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::Result;
use duolo_agent::{Account, AccountSource, Context, Home, Registry};
use duolo_core::process::{output_within, OneShot, Prompted};
use duolo_core::settings::AccountNote;
use duolo_core::{AgentKey, AgentKind, AgentRole, Settings, TaskId, UserEnv, UserError};

use crate::engine::Engine;
use crate::quota::Limits;

/// 换账号时，写代码的 Agent 的上下文到了模型窗口的这个比例（%），就开新会话接着做，不接回原来的会话。
const FRESH_SESSION_PERCENT: u64 = 15;
/// The longest name an account can be given.
const ACCOUNT_NAME_MAX: usize = 60;
/// How long an agent may take to sign a removed account out.
const SIGN_OUT_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);
/// Said in the handoff to a session of another account.
const APART_INTRO: &str = "An earlier session worked on it in this folder with another account, whose conversations \
this one can't open, so you get this handoff instead.";

#[derive(Debug, Default)]
pub(crate) struct Accounts {
    /// 每种 Agent 选的账号（`settings.json` 的 `accounts`）。
    chosen: BTreeMap<String, String>,
    /// 额度用完时自动换账号（`settings.json` 的 `auto_switch_account`）。
    auto_switch: bool,
    /// 换账号时上下文太大就开新会话（`settings.json` 的 `fresh_session_on_switch`）。
    fresh_session: bool,
    /// The names and pauses the user gave accounts (`account_notes` in `settings.json`).
    notes: BTreeMap<String, BTreeMap<String, AccountNote>>,
    /// The order the user gave them (`account_order`).
    order: BTreeMap<String, Vec<String>>,
    /// 每个正在运行的 Agent 用的是哪个账号（启动时定下）。
    pub(crate) used: HashMap<AgentKey, Account>,
    /// Agents whose account ran out of usage, and those accounts.
    pub(crate) limits: Limits,
    /// Goes up whenever the chosen accounts or the switches change, here or from a phone ([`Engine::accounts_rev`]).
    rev: u64,
}

impl Accounts {
    pub(crate) fn new(settings: &Settings) -> Self {
        Self {
            chosen: settings.accounts.clone(),
            notes: settings.account_notes.clone(),
            order: settings.account_order.clone(),
            auto_switch: settings.auto_switch_account.unwrap_or(true),
            fresh_session: settings.fresh_session_on_switch.unwrap_or(true),
            ..Default::default()
        }
    }
}

/// Prepared without changing the task. Only the successful launch commits the new session and its handoff.
#[derive(Default)]
pub(crate) struct SessionChange {
    pub account: Option<String>,
    pub leave: bool,
    pub handoff: Option<String>,
}

impl SessionChange {
    pub fn apply(&self, agent: &mut duolo_core::AgentSpec) {
        if let Some(account) = &self.account {
            agent.session_account = Some(account.clone());
        }
        if self.leave {
            agent.imported = false;
            agent.launched = false;
            agent.session = None;
            agent.resume_note = None;
            if self.handoff.is_some() {
                agent.prompt.clone_from(&self.handoff);
            }
        }
    }
}

/// Owned inputs for one account listing. Directory scans and login reads happen after releasing the engine.
#[derive(Debug)]
pub struct AccountReader {
    plugin: duolo_agent::Plugin,
    root: PathBuf,
    home: Home,
    notes: BTreeMap<String, AccountNote>,
    order: Vec<String>,
    /// The ids of the accounts chosen for new tasks and for a task, and the one a waiting agent ran with.
    pub(crate) in_use: Vec<String>,
    settings: PathBuf,
    env_remove: Vec<String>,
}

/// One scan supplies the same accounts, numbers and order to the desktop, phones and CLI.
#[derive(Debug)]
pub struct AccountList {
    pub accounts: Vec<Account>,
    /// What the user set for the agent, read with them.
    pub set: UserEnv,
    numbers: HashMap<String, usize>,
    first: String,
}

impl AccountList {
    pub fn number(&self, id: &str) -> usize {
        self.numbers.get(id).copied().unwrap_or_default()
    }

    pub fn chosen(&self, id: String) -> String {
        if self.numbers.contains_key(&id) {
            id
        } else {
            self.first.clone()
        }
    }
}

impl AccountReader {
    fn removed(&self, account: &Account) -> bool {
        self.notes.get(&account.id()).is_some_and(|n| n.removed)
    }

    /// Left out of automatic switching.
    pub(crate) fn paused(&self, account: &Account) -> bool {
        self.notes.get(&account.id()).is_some_and(|n| n.paused)
    }

    pub fn removed_count(&self) -> usize {
        if !self.notes.values().any(|n| n.removed) {
            return 0;
        }
        self.plugin.account_folders(&self.root, &self.home).iter().filter(|a| self.removed(a)).count()
    }

    /// Every folder signed in to and not removed, also a second one of a login, which isn't listed: what is kept in a
    /// folder (its conversations) doesn't depend on that. Only looks at folders.
    pub fn folders(&self) -> Vec<Account> {
        let mut folders = self.plugin.account_folders(&self.root, &self.home);
        folders.retain(|a| !self.removed(a));
        folders
    }

    /// The account whose folder is `id` ([`Account::id`]), listed or not.
    pub fn at(&self, id: &str) -> Option<Account> {
        self.folders().into_iter().find(|a| a.id() == id)
    }

    /// Whether the folders `a` and `b` are signed in to with one login, which shares its usage.
    pub(crate) fn same_login(&self, a: &str, b: &str) -> bool {
        let (folders, set) = (self.folders(), self.user_env());
        let login = |id: &str| {
            let account = folders.iter().find(|a| a.id() == id)?;
            self.plugin.login(&self.home, account, &set)
        };
        login(a).is_some_and(|of| login(b) == Some(of))
    }

    /// What the user set for the agent in Settings.
    pub(crate) fn user_env(&self) -> UserEnv {
        Settings::load(&self.settings).unwrap_or_default().env_for(self.plugin.id())
    }

    /// Before an agent runs: which account it will run as may still change, so for all of Duolo's own.
    pub(crate) fn share_named_files(&self) {
        self.plugin.share_named_in(&self.root, &self.user_env());
    }

    pub fn read(&self) -> AccountList {
        let folders = self.plugin.account_folders(&self.root, &self.home);
        let set = self.user_env();
        let in_use = |a: &Account| self.in_use.contains(&a.id());
        let mut rows = self.plugin.numbered_accounts(folders, &self.home, &set, |a| self.removed(a), in_use);
        if rows.is_empty() {
            rows.push((Account::default_account(), 0));
        }
        let first = rows[0].0.id();
        let numbers = rows.iter().map(|(account, number)| (account.id(), *number)).collect();
        let mut accounts: Vec<_> = rows.into_iter().map(|(a, _)| a).collect();
        order_by(&mut accounts, &self.order);
        AccountList { accounts, set, numbers, first }
    }

    /// Resolve the selected account from the same scan as the fallback.
    pub fn selected(&self, id: String) -> (Account, UserEnv) {
        let list = self.read();
        let chosen = list.chosen(id);
        let account = list.accounts.into_iter().find(|a| a.id() == chosen).unwrap_or_else(Account::default_account);
        (account, list.set)
    }

    pub fn usage_targets(&self, list: &AccountList) -> Vec<crate::usage::UsageTarget> {
        let Some(source) = self.plugin.usage_source().and_then(duolo_agent::usage_source) else { return Vec::new() };
        list.accounts
            .iter()
            .map(|account| {
                let note = self.notes.get(&account.id()).cloned().unwrap_or_default();
                crate::usage::UsageTarget::new(
                    source,
                    self.plugin.clone(),
                    account.clone(),
                    note,
                    self.home.clone(),
                    list.set.clone(),
                    self.env_remove.clone(),
                )
            })
            .collect()
    }
}

/// The folder of an account added in Duolo, on its way out ([`Engine::own_folder`]).
#[derive(Debug)]
pub(crate) struct OwnFolder {
    plugin: duolo_agent::Plugin,
    dir: PathBuf,
    /// Where it goes.
    keep_in: PathBuf,
    env_remove: Vec<String>,
    settings: PathBuf,
}

impl OwnFolder {
    /// Signs the account out, moves the folder away and deletes the sign-in in it, the only thing in it known to be of
    /// no more use: whatever else an agent keeps there (conversations, settings) may be the only copy. Takes seconds:
    /// not under the engine's lock.
    pub fn put_away(self) -> Result<()> {
        // Never signed in to: adding it was cancelled.
        if !holds_files(&self.dir) {
            return Ok(std::fs::remove_dir_all(&self.dir)?);
        }
        // Whatever can fail comes before the sign-out, except the move: a sign-in in the credential store goes by the
        // folder's path.
        let name = self.dir.file_name().ok_or(UserError::AccountNotFound)?.to_string_lossy();
        let kept = self.keep_in.join(format!("{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&self.keep_in)?;
        self.sign_out();
        // Move the whole profile in one operation: the database, WAL and other session files stay together.
        // If the move fails, leave the original untouched. Never enumerate backups as active accounts.
        std::fs::rename(&self.dir, &kept).map_err(|err| UserError::AccountNotMoved {
            path: self.dir.display().to_string(),
            detail: err.to_string(),
        })?;
        let plugin = self.plugin;
        plugin.delete_sign_in(&kept);
        if !holds_files(&kept) {
            let _ = std::fs::remove_dir_all(&kept);
        }
        Ok(())
    }

    /// Has the agent sign the account out, where it can. The account is removed all the same when that fails: what is
    /// in its folder is deleted next.
    fn sign_out(&self) {
        let account = Account { dir: Some(self.dir.clone()), source: AccountSource::Duolo };
        let set = Settings::load(&self.settings).unwrap_or_default().env_for(self.plugin.id());
        self.plugin.share_named_files(&account, &set);
        let Some(run) = self.plugin.sign_out(&account, &set).filter(|_| self.plugin.is_installed()) else { return };
        let Some(run) = Prompted::new(&OneShot { env_remove: self.env_remove.clone(), ..run }, None) else { return };
        let failed = match output_within(run, SIGN_OUT_WITHIN) {
            Ok((exit, _)) if exit.success() => return,
            Ok((exit, _)) => exit.to_string(),
            Err(err) => err.to_string(),
        };
        eprintln!("cannot sign a removed {} account out: {failed}", self.plugin.id());
        let agent = self.plugin.reported_id();
        duolo_core::errors::failure_with("accounts.sign_out", "internal", None, vec![("agent", agent.to_string())]);
    }
}

/// A session that is in one of the agent's accounts, not known which ([`Engine::unplaced_session`]).
#[derive(Debug)]
pub(crate) struct UnplacedSession {
    reader: AccountReader,
    cwd: PathBuf,
    pub id: String,
}

impl UnplacedSession {
    /// The account that has its record. Scans the account folders: not under the engine's lock.
    pub fn find(&self) -> Option<String> {
        let (reader, set) = (&self.reader, self.reader.user_env());
        let holds = |account: &&Account| {
            let home = reader.plugin.home_for(&reader.home, account, &set);
            reader.plugin.holds_session(&self.cwd, &home, &self.id)
        };
        reader.folders().iter().find(holds).map(Account::id)
    }
}

/// What [`Engine::chosen_accounts`] needs of every agent, taken under the lock.
#[derive(Debug)]
pub struct ChosenReader(Vec<(AgentKind, AccountReader, String)>);

impl ChosenReader {
    /// Scans the account folders and reads their sign-ins.
    pub fn read(self) -> crate::env::ChosenAccounts {
        self.0.into_iter().map(|(kind, reader, chosen)| (kind, reader.selected(chosen))).collect()
    }
}

/// Whether there is any file in `dir` itself, not at the other end of a link. What can't be read counts as one.
fn holds_files(dir: &Path) -> bool {
    let Ok(mut entries) = std::fs::read_dir(dir) else { return true };
    entries.any(|entry| {
        let Ok((entry, kind)) = entry.and_then(|e| e.file_type().map(|kind| (e, kind))) else { return true };
        if kind.is_dir() {
            holds_files(&entry.path())
        } else {
            !kind.is_symlink()
        }
    })
}

fn order_by(accounts: &mut [Account], order: &[String]) {
    if !order.is_empty() {
        let positions: HashMap<_, _> = order.iter().enumerate().map(|(i, id)| (id, i)).collect();
        accounts.sort_by_cached_key(|a| positions.get(&a.id()).copied().unwrap_or(usize::MAX));
    }
}

impl Engine {
    /// 在 Duolo 里添加的账号放在哪里。
    pub(crate) fn own_accounts(&self, kind: &AgentKind) -> PathBuf {
        self.paths.root().join("accounts").join(&kind.0)
    }

    /// The accounts of `kind` to choose from, the default first, each login once. Only looks at folders. An account
    /// that is known by its id is looked up with [`Self::account_at`] instead.
    pub fn accounts_of(&self, kind: &AgentKind) -> Result<Vec<Account>> {
        let plugin = self.agents.get(kind)?;
        let mut found = plugin.account_folders(&self.own_accounts(kind), &self.live.home);
        // Before looking for the same login twice: one kept in a folder of its own stays when the other was removed.
        found.retain(|a| !self.account_note(kind, &a.id()).removed);
        if found.is_empty() {
            // The ones left are gone from the disk: there is always one to start with.
            found.push(Account::default_account());
        }
        // One is one login: nothing to compare.
        if found.len() < 2 {
            return Ok(found);
        }
        Ok(plugin.one_per_login(found, &self.live.home, &self.user_env(kind)))
    }

    /// Every folder `kind` is signed in from and that isn't removed, the default first.
    fn account_folders(&self, kind: &AgentKind) -> Vec<Account> {
        self.account_reader(kind).map(|reader| reader.folders()).unwrap_or_default()
    }

    /// The account whose folder is `id` ([`Account::id`]), listed or not.
    pub fn account_at(&self, kind: &AgentKind, id: &str) -> Option<Account> {
        self.account_folders(kind).into_iter().find(|a| a.id() == id)
    }

    /// [`duolo_agent::Plugin::keeps_apart`] of account `id`. Another app's that is gone does: what it had isn't with the
    /// others.
    fn keeps_apart(&self, kind: &AgentKind, id: &str) -> bool {
        let Ok(plugin) = self.agents.get(kind) else { return true };
        let source =
            if self.is_own_account(kind, id) { AccountSource::Duolo } else { AccountSource::App(String::new()) };
        let account = if id.is_empty() { Account::default_account() } else { Account { dir: Some(id.into()), source } };
        plugin.keeps_apart(&account, &self.user_env(kind))
    }

    /// Account `id` was added in Duolo.
    fn is_own_account(&self, kind: &AgentKind, id: &str) -> bool {
        Path::new(id).parent() == Some(self.own_accounts(kind).as_path())
    }

    /// Account `id` is another app's folder with conversations of its own.
    fn is_elsewhere(&self, kind: &AgentKind, id: &str) -> bool {
        !id.is_empty() && !self.is_own_account(kind, id) && self.keeps_apart(kind, id)
    }

    /// Who account `id` is signed in as, when that can be told, and the folders signed in to as them, itself included:
    /// they run out of usage together.
    pub(crate) fn same_login(&self, kind: &AgentKind, id: &str) -> (Option<String>, Vec<String>) {
        let (folders, set) = (self.account_folders(kind), self.user_env(kind));
        let login = |a: &Account| self.agents.get(kind).ok()?.login(&self.live.home, a, &set);
        let of = folders.iter().find(|a| a.id() == id).and_then(login);
        let others = folders.iter().filter(|a| of.is_some() && a.id() != id && login(a) == of).map(Account::id);
        let folders = std::iter::once(id.to_string()).chain(others).collect();
        (of, folders)
    }

    /// Whether the user ever chose an account for `kind`, the default one included.
    pub(crate) fn account_was_chosen(&self, kind: &AgentKind) -> bool {
        self.accounts.chosen.contains_key(&kind.0)
    }

    /// What the user set for `kind` in Settings.
    pub fn user_env(&self, kind: &AgentKind) -> UserEnv {
        Settings::load(&self.paths.settings_file()).unwrap_or_default().env_for(&kind.0)
    }

    /// Copy only in-memory inputs under the lock; call `read` on the result outside it.
    pub fn account_reader(&self, kind: &AgentKind) -> Result<AccountReader> {
        let of_tasks = self.state.tasks.iter().filter_map(|t| t.account.as_ref()).filter(|a| a.agent == *kind);
        let mut in_use: Vec<String> = of_tasks.map(|a| a.id.clone()).collect();
        in_use.push(self.chosen_account_id(kind));
        Ok(AccountReader {
            in_use,
            plugin: self.agents.get(kind)?.clone(),
            root: self.own_accounts(kind),
            home: self.live.home.clone(),
            notes: self.accounts.notes.get(&kind.0).cloned().unwrap_or_default(),
            order: self.accounts.order.get(&kind.0).cloned().unwrap_or_default(),
            settings: self.paths.settings_file(),
            env_remove: self.agents.env_remove(),
        })
    }

    /// See [`crate::ops::restore_accounts`].
    pub(crate) fn restore_accounts(&mut self, kind: &AgentKind) -> Result<()> {
        let mut notes = self.accounts.notes.clone();
        if let Some(of) = notes.get_mut(&kind.0) {
            of.values_mut().for_each(|note| note.removed = false);
        }
        self.save_account_notes(notes, self.accounts.order.clone())
    }

    /// The account new tasks of each agent use, for [`crate::check_environment`]: call `read` on it outside the lock.
    pub fn chosen_accounts(&self) -> ChosenReader {
        let kinds = self.agents.iter().map(|p| p.kind());
        let of = |kind: AgentKind| {
            let reader = self.account_reader(&kind).ok()?;
            let chosen = self.chosen_account_id(&kind);
            Some((kind, reader, chosen))
        };
        ChosenReader(kinds.filter_map(of).collect())
    }

    /// Its accounts in the order the user gave them, which is the one they are switched in; the rest as they were added.
    pub fn ordered_accounts(&self, kind: &AgentKind) -> Result<Vec<Account>> {
        Ok(self.account_reader(kind)?.read().accounts)
    }

    /// What the user set for an account.
    pub fn account_note(&self, kind: &AgentKind, id: &str) -> AccountNote {
        self.accounts.notes.get(&kind.0).and_then(|notes| notes.get(id)).cloned().unwrap_or_default()
    }

    /// Names an account; an empty name goes back to who is signed in. `accounts`, here and below: those of `kind` as
    /// listed now, read without the engine's lock ([`crate::ops::change_accounts`]).
    pub fn rename_account(&mut self, kind: &AgentKind, id: &str, name: &str, accounts: &[Account]) -> Result<()> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        self.change_note(kind, id, accounts, |note| note.name = name.chars().take(ACCOUNT_NAME_MAX).collect())
    }

    /// Leaves an account out when switching automatically, or no longer.
    pub fn pause_account(&mut self, kind: &AgentKind, id: &str, paused: bool, accounts: &[Account]) -> Result<()> {
        self.change_note(kind, id, accounts, |note| note.paused = paused)
    }

    /// Notes which values for reading an account's usage are in the credential store now: `saved` are, `cleared` aren't.
    pub fn note_usage_keys(
        &mut self,
        kind: &AgentKind,
        id: &str,
        saved: &[String],
        cleared: &[String],
        accounts: &[Account],
    ) -> Result<()> {
        self.change_note(kind, id, accounts, |note| {
            note.usage_keys.retain(|name| !cleared.contains(name) && !saved.contains(name));
            note.usage_keys.extend(saved.iter().cloned());
            note.usage_keys.sort();
        })
    }

    /// Puts an agent's accounts in this order (their ids). One added meanwhile, not in it, stays last.
    pub fn order_accounts(&mut self, kind: &AgentKind, ids: Vec<String>, accounts: &[Account]) -> Result<()> {
        let mut order = self.accounts.order.clone();
        let mut seen = std::collections::HashSet::new();
        let ids = ids.into_iter().filter(|id| accounts.iter().any(|a| a.id() == *id) && seen.insert(id.clone()));
        let ids: Vec<String> = ids.collect();
        order.insert(kind.0.clone(), ids);
        self.save_account_notes(self.accounts.notes.clone(), order)
    }

    fn change_note(
        &mut self,
        kind: &AgentKind,
        id: &str,
        accounts: &[Account],
        change: impl FnOnce(&mut AccountNote),
    ) -> Result<()> {
        if !accounts.iter().any(|a| a.id() == id) {
            return Err(UserError::AccountNotFound.into());
        }
        let mut notes = self.accounts.notes.clone();
        let of = notes.entry(kind.0.clone()).or_default();
        change(of.entry(id.to_string()).or_default());
        self.save_account_notes(notes, self.accounts.order.clone())
    }

    /// Like [`Engine::save_account_settings`], for what the user set for accounts.
    fn save_account_notes(
        &mut self,
        mut notes: BTreeMap<String, BTreeMap<String, AccountNote>>,
        order: BTreeMap<String, Vec<String>>,
    ) -> Result<()> {
        notes.values_mut().for_each(|of| of.retain(|_, note| *note != AccountNote::default()));
        notes.retain(|_, of| !of.is_empty());
        Settings::update(&self.paths.settings_file(), |settings| {
            settings.account_notes.clone_from(&notes);
            settings.account_order.clone_from(&order);
        })?;
        self.accounts.notes = notes;
        self.accounts.order = order;
        self.accounts.rev += 1;
        Ok(())
    }

    /// The id of the account chosen for `kind` (the default's is empty), as remembered: nothing is read.
    pub fn chosen_account_id(&self, kind: &AgentKind) -> String {
        self.accounts.chosen.get(&kind.0).cloned().unwrap_or_default()
    }

    /// The account new tasks use; the first one when the folder of the one chosen is gone.
    pub fn chosen_account(&self, kind: &AgentKind) -> Account {
        let first = || self.account_folders(kind).into_iter().next();
        self.account_at(kind, &self.chosen_account_id(kind)).or_else(first).unwrap_or_else(Account::default_account)
    }

    /// Chooses an account ([`Account::id`]): what starts from now on uses it, what runs goes on as it is.
    pub fn choose_account(&mut self, kind: &AgentKind, id: &str) -> Result<()> {
        self.agents.get(kind)?;
        if self.account_at(kind, id).is_none() {
            return Err(UserError::AccountNotFound.into());
        }
        self.save_chosen_account(kind, id)?;
        self.accounts.limits.not_out(kind, id);
        self.wake_quota_waits(kind, id);
        Ok(())
    }

    /// New tasks use account `id` from now on.
    pub(crate) fn save_chosen_account(&mut self, kind: &AgentKind, id: &str) -> Result<()> {
        let mut chosen = self.accounts.chosen.clone();
        chosen.insert(kind.0.clone(), id.to_string());
        self.save_account_settings(chosen, self.accounts.auto_switch, self.accounts.fresh_session)
    }

    /// The account of `kind` phones know by `token` ([`account_token`]): its folder.
    pub fn account_by_token(&self, kind: &AgentKind, token: &str) -> Option<String> {
        self.account_folders(kind).iter().map(Account::id).find(|id| account_token(id) == token)
    }

    /// The kind of agent writing in the task.
    pub fn writer_kind(&self, task: TaskId) -> Option<AgentKind> {
        self.state.task(task)?.agent_with_role(AgentRole::Writer).map(|w| w.kind.clone())
    }

    /// [`Engine::choose_account`] by the id phones know it by ([`account_token`]).
    pub fn choose_account_by_token(&mut self, kind: &AgentKind, token: &str) -> Result<()> {
        let id = self.account_by_token(kind, token).ok_or(UserError::AccountNotFound)?;
        self.choose_account(kind, &id)
    }

    /// The phone names the change so its undo can compare against it under the settings file lock.
    pub fn change_account(
        &mut self,
        kind: &AgentKind,
        token: &str,
        previous: &str,
        version: &str,
        expected: Option<&str>,
    ) -> Result<()> {
        let accounts: Vec<String> = self.account_folders(kind).iter().map(Account::id).collect();
        let id = accounts.iter().find(|id| account_token(id) == token).cloned().ok_or(UserError::AccountNotFound)?;
        let path = self.paths.settings_file();
        let _lock = duolo_core::store::Store::new(&path).lock()?;
        let mut settings = Settings::load(&path)?;
        // The one in use, as phones see it: a chosen folder that is gone means the first one (`chosen_account`).
        let stored = settings.accounts.get(&kind.0).map_or("", String::as_str);
        let current = accounts.iter().find(|a| *a == stored).or(accounts.first()).cloned().unwrap_or_default();
        if account_token(&current) != previous
            || expected.is_some_and(|v| v != settings.account_version)
            || version.is_empty()
        {
            return Err(UserError::TaskChanged.into());
        }
        settings.accounts.insert(kind.0.clone(), id.clone());
        settings.account_version = version.into();
        settings.save(&path)?;
        self.accounts.chosen = settings.accounts;
        self.accounts.limits.not_out(kind, &id);
        self.accounts.rev += 1;
        self.wake_quota_waits(kind, &id);
        Ok(())
    }

    /// For each account of `kind` in use or run out: how many running agents use it, and when it ran out (Unix
    /// milliseconds), by [`Account::id`].
    pub fn account_states(&mut self, kind: &AgentKind) -> HashMap<String, (u32, Option<u64>)> {
        let mut states: HashMap<String, (u32, Option<u64>)> = HashMap::new();
        let used: Vec<(AgentKey, String)> = self.accounts.used.iter().map(|(key, a)| (*key, a.id())).collect();
        for (key, id) in used {
            if self.plugin_of(key).is_ok_and(|p| p.kind() == *kind) && self.is_running(key) {
                states.entry(id).or_default().0 += 1;
            }
        }
        let now = crate::events::now_millis();
        for (id, ago) in self.accounts.limits.out_since(kind) {
            let ago = u64::try_from(ago.as_millis()).unwrap_or(u64::MAX);
            states.entry(id.to_string()).or_default().1 = Some(now.saturating_sub(ago));
        }
        states
    }

    /// The account a running agent started with ([`Account::id`]); None when it isn't running.
    pub fn started_account(&mut self, key: AgentKey) -> Option<String> {
        if !self.is_running(key) {
            return None;
        }
        self.accounts.used.get(&key).map(Account::id)
    }

    /// See [`Accounts::rev`].
    pub fn accounts_rev(&self) -> u64 {
        self.accounts.rev
    }

    pub fn auto_switch_account(&self) -> Option<bool> {
        Some(self.accounts.auto_switch)
    }

    pub fn set_auto_switch_account(&mut self, on: bool) -> Result<()> {
        self.save_account_settings(self.accounts.chosen.clone(), on, self.accounts.fresh_session)
    }

    pub fn fresh_session_on_switch(&self) -> bool {
        self.accounts.fresh_session
    }

    /// 换账号时上下文太大就开新会话；关掉时总是接回原来的会话。
    pub fn set_fresh_session_on_switch(&mut self, on: bool) -> Result<()> {
        self.save_account_settings(self.accounts.chosen.clone(), self.accounts.auto_switch, on)
    }

    /// Saves the chosen accounts and switches, and only once they are saved uses them here and moves
    /// [`Accounts::rev`] on (docs/design/mobile-architecture-rules.md, rule 5): a phone told it worked keeps it
    /// after a restart.
    fn save_account_settings(
        &mut self,
        chosen: BTreeMap<String, String>,
        auto_switch: bool,
        fresh: bool,
    ) -> Result<()> {
        Settings::update(&self.paths.settings_file(), |settings| {
            settings.account_version = uuid::Uuid::new_v4().to_string();
            settings.accounts.clone_from(&chosen);
            settings.auto_switch_account = Some(auto_switch);
            settings.fresh_session_on_switch = Some(fresh);
        })?;
        self.accounts.chosen = chosen;
        self.accounts.auto_switch = auto_switch;
        self.accounts.fresh_session = fresh;
        self.accounts.rev += 1;
        Ok(())
    }

    /// A new account's folder, made and with the conversations linked, to sign in with. Removed with
    /// [`crate::ops::remove_account`] when that fails.
    pub fn new_account_dir(&self, kind: &AgentKind) -> Result<PathBuf> {
        let plugin = self.agents.get(kind)?;
        if plugin.account_env().is_none() {
            return Err(UserError::AccountNotFound.into());
        }
        // 按添加的先后排序。
        let mut millis =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
        // Two added within the same millisecond are still two.
        while self.own_accounts(kind).join(format!("{millis:015}")).exists() {
            millis += 1;
        }
        let dir = self.own_accounts(kind).join(format!("{millis:015}"));
        plugin.prepare_account(&dir, &self.user_env(kind))?;
        Ok(dir)
    }

    /// The folder of account `id` when it was added in Duolo, for [`crate::ops::remove_account`]. A sign-in from
    /// elsewhere has none: it only leaves the list ([`Engine::hide_account`]).
    pub(crate) fn own_folder(&self, kind: &AgentKind, id: &str) -> Result<Option<OwnFolder>> {
        let dir = PathBuf::from(id);
        if id.is_empty() || dir.parent() != Some(self.own_accounts(kind).as_path()) {
            return Ok(None);
        }
        let keep_in = self.paths.root().join("removed-accounts").join(&kind.0);
        let (env_remove, settings) = (self.agents.env_remove(), self.paths.settings_file());
        Ok(Some(OwnFolder { plugin: self.agents.get(kind)?.clone(), dir, keep_in, env_remove, settings }))
    }

    /// Takes a sign-in from elsewhere off the list; it can be brought back.
    pub(crate) fn hide_account(&mut self, kind: &AgentKind, id: &str, accounts: &[Account]) -> Result<()> {
        // The only one stays: there would be none to start with.
        if accounts.len() < 2 {
            return Err(UserError::AccountNotFound.into());
        }
        self.change_note(kind, id, accounts, |note| note.removed = true)
    }

    /// Nothing is kept of account `id`, whose folder is gone.
    pub(crate) fn forget_account(&mut self, kind: &AgentKind, id: &str) -> Result<()> {
        self.models.forget(kind, Some(id));
        let (mut notes, mut order) = (self.accounts.notes.clone(), self.accounts.order.clone());
        notes.entry(kind.0.clone()).or_default().remove(id);
        order.entry(kind.0.clone()).or_default().retain(|other| other != id);
        self.save_account_notes(notes, order)
    }

    /// Account `id` was removed, leaving `accounts`: when new tasks used it, they use the first one from now on.
    pub(crate) fn choose_instead(&mut self, kind: &AgentKind, id: &str, accounts: &[Account]) -> Result<()> {
        match accounts.first().filter(|_| self.chosen_account_id(kind) == id) {
            Some(first) => self.save_chosen_account(kind, &first.id()),
            None => Ok(()),
        }
    }

    /// Register the exact account used to prepare this start.
    pub(crate) fn use_account(&mut self, key: AgentKey, account: Account) {
        self.accounts.used.insert(key, account);
        // The environment of its last start: where it keeps its data now is the account's ([`Engine::home_of`]).
        self.launch_env.remove(&key);
    }

    /// The account the agent's next start uses: the one chosen for its task, or for its kind of agent.
    pub(crate) fn account_to_use(&self, key: AgentKey) -> Option<Account> {
        let kind = self.plugin_of(key).map(|p| p.kind()).ok()?;
        Some(self.task_account(key).unwrap_or_else(|| self.chosen_account(&kind)))
    }

    /// The account chosen for the agent's task ([`duolo_core::Task::account`]), when it is the task's writer of that
    /// kind and the account is still there.
    pub(crate) fn task_account(&self, key: AgentKey) -> Option<Account> {
        let id = self.pinned_account(key)?;
        let kind = &self.state.task(key.task)?.agent(key.agent)?.kind;
        self.account_at(kind, &id)
    }

    /// The same as remembered: the account may be gone.
    pub(crate) fn pinned_account(&self, key: AgentKey) -> Option<String> {
        let task = self.state.task(key.task)?;
        let chosen = task.account.as_ref()?;
        task.agent(key.agent).filter(|a| a.role == AgentRole::Writer && a.kind == chosen.agent)?;
        Some(chosen.id.clone())
    }

    /// The account the task's writer starts with next ([`Account::id`]): the one chosen for the task, or for its kind.
    pub fn next_writer_account(&self, task: TaskId) -> Option<String> {
        self.writer_key(task).ok().and_then(|key| self.account_to_use(key)).map(|a| a.id())
    }

    /// Whether `id` is one of the accounts of `agent` (the default writer when None).
    pub fn has_account(&self, agent: Option<&AgentKind>, id: &str) -> bool {
        let kind = agent.cloned().unwrap_or_else(|| self.default_writer());
        self.account_at(&kind, id).is_some()
    }

    /// The account chosen for the task's writer ([`duolo_core::Task::account`]): its folder, when one is.
    pub fn chosen_task_account(&self, task: TaskId) -> Option<String> {
        let task = self.state.task(task)?;
        let chosen = task.account.as_ref()?;
        task.agent_with_role(AgentRole::Writer).filter(|w| w.kind == chosen.agent).map(|_| chosen.id.clone())
    }

    /// Chooses the account the task's writer uses (`id`, [`Account::id`]; None: the one chosen for its kind, switching
    /// when one runs out). From its next start, or now when `restart` (stopping what it is doing and going on with
    /// the new account).
    pub fn set_task_account(&mut self, task: TaskId, id: Option<&str>, restart: bool) -> Result<()> {
        let key = self.writer_key(task)?;
        let kind = self.plugin_of(key)?.kind();
        // A disabled adapter can keep running, but it cannot be started again. Check before saving or stopping.
        if restart {
            self.available_agent(&kind)?;
        }
        if let Some(id) = id {
            if self.account_at(&kind, id).is_none() {
                return Err(UserError::AccountNotFound.into());
            }
        }
        let account = id.map(|id| duolo_core::TaskAccount { agent: kind.clone(), id: id.to_string() });
        self.update(|state| {
            state.task_mut(task).ok_or(UserError::TaskNotFound)?.account = account.clone();
            Ok(())
        })?;
        let waiting = self.accounts.limits.busy(key) || self.restart_failed(task).is_some();
        if restart && (waiting || self.is_running(key)) {
            self.restart_now(key)?;
        } else {
            // Its next start is when the wait ends: now, with the account just chosen.
            let next = self.account_to_use(key).map(|a| a.id()).unwrap_or_default();
            self.wake_quota_wait(key, &next);
        }
        Ok(())
    }

    /// 这个 Agent 用的账号：启动过的是启动时定下的，没启动过的是下次启动会用的。
    pub(crate) fn account_of(&self, key: AgentKey, kind: &AgentKind) -> Account {
        self.accounts.used.get(&key).cloned().unwrap_or_else(|| self.chosen_account(kind))
    }

    /// The account this agent started with, or is being started with.
    pub(crate) fn used_account(&self, key: AgentKey) -> Account {
        self.accounts.used.get(&key).cloned().unwrap_or_else(Account::default_account)
    }

    /// Where the agent keeps its data, with the environment it was started with (terminal or chat mode, kept at
    /// the launch). Before its first start: its declared variables, those the user set for this kind of agent in
    /// the settings (e.g. Qwen Code's QWEN_RUNTIME_DIR), then its account.
    pub(crate) fn home_of(&self, key: AgentKey) -> Home {
        if let Some(env) = self.launch_env.get(&key) {
            return self.live.home.with_vars(env.iter().cloned());
        }
        self.start_home(key, self.accounts.used.get(&key))
    }

    /// The environment for a prospective start, independent of any previous launch.
    pub(crate) fn start_home(&self, key: AgentKey, account: Option<&Account>) -> Home {
        let Ok(plugin) = self.plugin_of(key) else { return self.live.home.clone() };
        let account = account.cloned().unwrap_or_else(Account::default_account);
        plugin.home_for(&self.live.home, &account, &self.launch_prefs(key).env)
    }

    /// Its next start can't go on with the session it had: the account keeps its conversations apart.
    #[cfg(all(test, unix))]
    pub(crate) fn leaves_session(&self, key: AgentKey) -> bool {
        self.account_to_use(key).is_some_and(|account| self.leaves_for(key, &account))
    }

    /// Started with `account`, it can't go on with the session it had: the account keeps its conversations apart.
    pub(crate) fn leaves_for(&self, key: AgentKey, account: &Account) -> bool {
        let Some(agent) = self.state.task(key.task).and_then(|t| t.agent(key.agent)) else { return false };
        let Ok(plugin) = self.plugin_of(key) else { return false };
        if !agent.launched {
            return false;
        }
        let id = account.id();
        let elsewhere = |id: &str| self.is_elsewhere(&agent.kind, id);
        match &agent.session_account {
            Some(had) => id != *had && (self.keeps_apart(&agent.kind, had) || self.keeps_apart(&agent.kind, &id)),
            // Not noted, nor found in an account ([`crate::ops::place_session`]): from before Duolo knew several
            // accounts for this agent, or from a version of the agent that kept every account's conversations with the
            // default one's, whichever it ran as (it may have been updated since). Either way it is in the default
            // account, unless it runs in another app's folder that shares with no other. Where only links are missing it
            // could be in any of Duolo's own.
            None => match self.accounts.used.get(&key).map(Account::id).filter(|used| elsewhere(used)) {
                Some(used) => id != used,
                None => elsewhere(&id) || (plugin.own_sessions() && !id.is_empty()),
            },
        }
    }

    /// The session of `key`, when it is in one account only and which isn't noted.
    pub(crate) fn unplaced_session(&self, key: AgentKey) -> Option<UnplacedSession> {
        let task = self.state.task(key.task)?;
        let agent = task.agent(key.agent).filter(|a| a.launched && a.session_account.is_none())?;
        let apart = self.plugin_of(key).ok()?.sessions_apart();
        // Another app's folder comes into it: the one it starts with next, or the one it runs with.
        let elsewhere = |account: Option<Account>| account.is_some_and(|a| self.is_elsewhere(&agent.kind, &a.id()));
        if !apart && !elsewhere(self.account_to_use(key)) && !elsewhere(self.accounts.used.get(&key).cloned()) {
            return None;
        }
        Some(UnplacedSession {
            reader: self.account_reader(&agent.kind).ok()?,
            cwd: task.folder().to_path_buf(),
            id: agent.session.clone()?,
        })
    }

    /// Notes that session `id` of `key` is in `account`, unless it went on in another meanwhile.
    pub(crate) fn place_session(&mut self, key: AgentKey, id: &str, account: &str) -> Result<()> {
        self.update(|state| {
            let agent = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent));
            if let Some(agent) = agent.filter(|a| a.session_account.is_none() && a.session.as_deref() == Some(id)) {
                agent.session_account = Some(account.to_string());
            }
            Ok(())
        })
    }

    /// Prepare a new conversation for an account that cannot resume the old one. The previous conversation must
    /// remain resumable if the agent cannot start.
    pub(crate) fn session_change(&self, key: AgentKey, fresh: bool, account: &Account) -> SessionChange {
        let Some(task) = self.state.task(key.task) else { return SessionChange::default() };
        let Some(agent) = task.agent(key.agent) else { return SessionChange::default() };
        let Ok(plugin) = self.plugin_of(key) else { return SessionChange::default() };
        let left = !fresh && self.leaves_for(key, account);
        let id = account.id();
        let elsewhere = |id: &String| self.is_elsewhere(&agent.kind, id);
        let apart = plugin.sessions_apart() || elsewhere(&id) || agent.session_account.as_ref().is_some_and(elsewhere);
        if !left && !apart {
            return SessionChange::default();
        }
        let mut change = SessionChange {
            account: (agent.session_account.as_ref() != Some(&id)).then_some(id),
            leave: left,
            handoff: None,
        };
        if !left {
            return change;
        }
        let handoff = (agent.role == AgentRole::Writer)
            .then(|| self.handoff_text(task, &format!("{}. {APART_INTRO}", crate::handoff::FRESH_INTRO)))
            .flatten()
            .map(|text| self.deliver_handoff(key.task, text));
        let request = agent.resume_note.as_deref().and_then(crate::handoff::passed_request);
        change.handoff = crate::switch::with_request(handoff, request.unwrap_or_default());
        change
    }

    /// 写代码的 Agent 的会话上下文到了窗口的 [`FRESH_SESSION_PERCENT`] 时，它有多大；不是写代码的（审阅者、
    /// Duolo Bot）、读不出来、不够大时为 None。只读会话文件的末尾，很快。
    pub(crate) fn large_context(&self, key: AgentKey) -> Option<Context> {
        if self.is_bot(key.task) {
            return None;
        }
        let task = self.state.task(key.task)?;
        let agent = task.agent(key.agent).filter(|a| a.role == AgentRole::Writer)?;
        let session = agent.session.as_deref()?;
        let context = self.plugin_of(key).ok()?.context(task.folder(), &self.home_of(key), session)?;
        large_enough(context).then_some(context)
    }
}

/// 上下文到了窗口的 [`FRESH_SESSION_PERCENT`]。
fn large_enough(context: Context) -> bool {
    context
        .window
        .is_some_and(|window| context.tokens.saturating_mul(100) >= window.saturating_mul(FRESH_SESSION_PERCENT))
}

/// What phones call an account: a hash of its folder, so the folder (and the user name in its path) stays on this
/// computer. Empty for the default account.
pub fn account_token(id: &str) -> String {
    use sha2::{Digest, Sha256};
    if id.is_empty() {
        return String::new();
    }
    Sha256::digest(id.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// 一个账号登录了没有、登录的是谁。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountStatus {
    /// 不知道（插件没有查登录的命令、查不出来）时为 None。
    pub signed_in: Option<bool>,
    /// Who it is, an email or a user name: as the sign-in check prints it, or from its sign-in file.
    pub email: Option<String>,
}

/// 查一个账号的登录状态。要一小会儿，不要拿着引擎的锁调用。
pub fn account_status(agents: &Registry, kind: &AgentKind, account: &Account, set: &UserEnv) -> AccountStatus {
    let Ok(plugin) = agents.get(kind) else { return AccountStatus::default() };
    if plugin.uses_own_provider(account, set) {
        return AccountStatus { signed_in: Some(true), email: None };
    }
    let on_file = || {
        let (signed_in, email) = plugin.login_on_file(account, set);
        AccountStatus { signed_in, email }
    };
    if !plugin.has_account_status() {
        return on_file();
    }
    // Its sign-in check can't run without its command: nothing on this computer can use the account yet.
    if !plugin.is_installed() {
        return AccountStatus { signed_in: Some(false), email: None };
    }
    plugin.probe_status_version();
    plugin.share_named_files(account, set);
    let Some(status) = plugin.account_status_of(account, set) else { return on_file() };
    let status = OneShot { env_remove: agents.env_remove(), ..status };
    let Some(run) = Prompted::new(&status, None) else { return AccountStatus::default() };
    let Ok((exit, out)) = output_within(run, std::time::Duration::from_secs(10)) else {
        return AccountStatus::default();
    };
    let email = if exit.success() { email_in(&out) } else { None };
    AccountStatus { signed_in: crate::env::says_signed_in(exit), email }
}

/// Who a sign-in check says it is: the `email` of its JSON, or the address in its text ("Signed in as a@b.c (…)").
fn email_in(out: &str) -> Option<String> {
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(out.trim()) {
        return json["email"].as_str().filter(|e| !e.is_empty()).map(str::to_string);
    }
    out.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .find(|word| word.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.')))
        .map(str::to_string)
}

#[cfg(test)]
impl Engine {
    /// The accounts of `kind` as listed now.
    pub(crate) fn listed(&self, kind: &AgentKind) -> Vec<Account> {
        self.account_reader(kind).unwrap().read().accounts
    }

    /// The steps of [`crate::ops::remove_account`], for a test that holds the engine itself.
    pub(crate) fn remove_account(&mut self, kind: &AgentKind, id: &str) -> Result<()> {
        match self.own_folder(kind, id)? {
            Some(folder) => {
                folder.put_away()?;
                self.forget_account(kind, id)?;
            }
            None => self.hide_account(kind, id, &self.listed(kind))?,
        }
        self.choose_instead(kind, id, &self.listed(kind))
    }

    /// The same for [`crate::ops::limit_reset`].
    pub(crate) fn limit_reset(&mut self, kind: &AgentKind, id: &str) {
        self.account_back(kind, id);
        for check in self.wait_checks().into_iter().filter(|check| check.wait.kind == *kind) {
            if let Some(account) = check.waits_for(id) {
                self.quota_checked(&check, &[], crate::WaitStep::GoOn(account));
            }
        }
    }

    /// Whom the waiting `key` may go on with.
    #[cfg(unix)]
    pub(crate) fn may_go_on(&self, key: AgentKey) -> crate::Next {
        self.wait_check(key).unwrap().next()
    }

    /// A check of what `key` waits for, once usage is back.
    #[cfg(unix)]
    pub(crate) fn usage_back(&mut self, key: AgentKey) {
        let check = self.wait_check(key).unwrap();
        let step = match check.next() {
            crate::Next::Now(account) => crate::WaitStep::GoOn(account),
            crate::Next::Back(accounts) => crate::WaitStep::GoOn(check.untold(&accounts).unwrap()),
            crate::Next::Choose => crate::WaitStep::Choose,
        };
        assert!(self.quota_checked(&check, &[], step));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_check_says_who_it_is() {
        assert_eq!(email_in("{\"email\": \"a@b.com\"}\n").as_deref(), Some("a@b.com"));
        assert_eq!(email_in("Signed in as a.b+c@d.com (Google OAuth).\n").as_deref(), Some("a.b+c@d.com"));
        assert_eq!(email_in("Logged in using ChatGPT\n"), None);
        assert_eq!(email_in("{\"loggedIn\": true}"), None);
    }

    #[test]
    fn an_agent_whose_command_is_missing_is_not_signed_in() {
        let config: duolo_core::Config =
            toml::from_str("[agents.claude]\ncommand = \"duolo-test-missing-claude\"\n").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (agents, _) = Registry::load(&config, dir.path());
        let kind = AgentKind("claude".into());
        let status = account_status(&agents, &kind, &Account::default_account(), &UserEnv::default());
        assert_eq!(status, AccountStatus { signed_in: Some(false), email: None });
        let unknown =
            account_status(&agents, &AgentKind("opencode".into()), &Account::default_account(), &UserEnv::default());
        assert_eq!(unknown.signed_in, None, "without a sign-in check it stays unknown");
    }

    /// A variable the user set for this kind of agent in the settings (Qwen Code's QWEN_RUNTIME_DIR) is part of
    /// where its sessions are looked for, as it is of the environment it starts with.
    #[test]
    fn the_agents_own_variables_move_its_data() {
        let (dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let settings = r#"{"permission": "own", "agent_env": {"qwen": {"QWEN_RUNTIME_DIR": "/runtime/qwen"}}}"#;
        std::fs::write(dir.path().join("home/settings.json"), settings).unwrap();
        let opts = crate::TaskOptions { writer: Some(AgentKind("qwen".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        // The user's own home, as outside tests (tests use a folder of their own, which no variable moves).
        engine.live.home = Home::User;
        let Home::With(vars) = engine.home_of(key) else { panic!("{:?}", engine.home_of(key)) };
        let runtime = vars.iter().rev().find(|(k, _)| k == "QWEN_RUNTIME_DIR").map(|(_, v)| v.clone());
        assert_eq!(runtime.as_deref(), Some(std::ffi::OsStr::new("/runtime/qwen")));
    }

    /// Once started, where an agent keeps its data follows the environment it was started with, not the
    /// settings changed since.
    #[test]
    fn a_started_agent_keeps_the_environment_it_was_started_with() {
        let (dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        // The agent's home and config folders are the test's own: with the user's home in use, starting it
        // trusts the task's folder in its config file, which must not be the real one.
        let agent_home = dir.path().join("agent-home");
        std::fs::create_dir_all(&agent_home).unwrap();
        std::fs::write(agent_home.join(".claude.json"), "{}").unwrap();
        let own = serde_json::to_string(&agent_home.display().to_string()).unwrap();
        let settings = |value: &str| {
            let text = format!(
                r#"{{"permission": "own", "agent_env": {{"claude": {{"X_DATA": "{value}", "HOME": {own},
                    "USERPROFILE": {own}, "CLAUDE_CONFIG_DIR": {own}}}}}}}"#
            );
            std::fs::write(dir.path().join("home/settings.json"), text).unwrap();
        };
        settings("/started/with");
        let task = engine.create_task(&project, "x").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.live.home = Home::User;
        engine.start_agent(key).unwrap();
        settings("/changed/later");
        let value = engine.home_of(key).vars().into_iter().rev().find(|(k, _)| k == "X_DATA").map(|(_, v)| v);
        assert_eq!(value.as_deref(), Some("/started/with"));
        let config = std::fs::read_to_string(agent_home.join(".claude.json")).unwrap();
        assert!(config.contains("hasTrustDialogAccepted"), "trusted in the test's own config: {config}");
        engine.shutdown();
    }

    #[test]
    fn fresh_session_from_15_percent_of_the_window() {
        let context = |tokens, window| Context { tokens, window };
        assert!(large_enough(context(30_000, Some(200_000))));
        assert!(!large_enough(context(29_999, Some(200_000))));
        assert!(large_enough(context(40_000, Some(258_400))));
        assert!(!large_enough(context(1_000_000, None)), "不知道窗口多大时接回原会话");
    }

    #[test]
    fn review_count_scans() {
        use crate::held::lock;
        use std::sync::Mutex;

        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        engine.set_agent_home(dir.path().join("user-home"));
        let kind = AgentKind("claude".into());
        let folders = engine.own_accounts(&kind);
        for n in 1..=3 {
            std::fs::create_dir_all(folders.join(n.to_string())).unwrap();
        }
        let last = folders.join("3").display().to_string();
        engine.order_accounts(&kind, vec![last.clone()], &engine.listed(&kind)).unwrap();
        let engine = Mutex::new(engine);
        let before = crate::held::slow_calls();
        let reader = lock(&engine).account_reader(&kind).unwrap();
        let list = reader.read();
        // A second scan would see only the default account. All numbers and usage targets must be from the first.
        std::fs::rename(&folders, dir.path().join("away")).unwrap();
        let targets = reader.usage_targets(&list);
        let engine = lock(&engine);
        assert_eq!(list.chosen(engine.chosen_account_id(&kind)), "");
        assert_eq!(list.accounts.iter().map(|a| list.number(&a.id())).collect::<Vec<_>>(), [3, 0, 1, 2]);
        assert_eq!(targets.len(), 4);
        assert_eq!(targets[0].account_id(), last);
        drop(engine);
        assert_eq!(crate::held::slow_calls(), before);
    }

    #[cfg(unix)]
    #[test]
    fn reopening_repairs_missing_shared_directories_without_replacing_private_sessions() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path());
        let plugin = paths.agents().join("toy");
        let default = dir.path().join("default");
        let root = dir.path().join("accounts/toy");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("agent.toml"),
            format!(
                "schema = 1\nid = 'toy'\nname = 'Toy'\ncommand = 'toy'\n[account]\nhome_env = 'DUOLO_TOY_HOME'\nhome = {:?}\nshare = ['sessions/', 'settings.json']\n",
                default.display().to_string()
            ),
        )
        .unwrap();
        fs::create_dir_all(root.join("1")).unwrap();
        fs::create_dir_all(root.join("2/sessions")).unwrap();
        fs::write(root.join("2/sessions/private"), "keep").unwrap();
        fs::create_dir_all(&default).unwrap();
        fs::write(default.join("settings.json"), "{}").unwrap();
        drop(Engine::open(paths.clone()).unwrap());
        assert_eq!(fs::read_link(root.join("1/sessions")).unwrap(), default.join("sessions"));
        fs::write(default.join("sessions/later"), "shared").unwrap();
        drop(Engine::open(paths).unwrap());
        assert_eq!(fs::read_to_string(root.join("1/sessions/later")).unwrap(), "shared");
        assert_eq!(fs::read_to_string(root.join("2/sessions/private")).unwrap(), "keep");
        assert!(!root.join("1/settings.json").exists());
    }

    /// Signed in to again elsewhere (in Orca), a login has a second folder with conversations of its own: chosen, it is
    /// used and listed, and running out there isn't answered by going on with the same login.
    #[test]
    fn a_second_folder_of_one_login_can_be_chosen() {
        let (dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let codex = AgentKind("codex".into());
        // The claims {"sub":"alice"} and {"sub":"bob"}.
        let sign_in = |folder: &std::path::Path, claims: &str| {
            std::fs::create_dir_all(folder).unwrap();
            let auth = format!("{{\"tokens\":{{\"account_id\":\"team\",\"id_token\":\"x.{claims}.y\"}}}}");
            std::fs::write(folder.join("auth.json"), auth).unwrap();
        };
        let default = dir.path().join("codex-home");
        sign_in(&default, "eyJzdWIiOiJhbGljZSJ9");
        engine.live.home = Home::User.with_vars([("CODEX_HOME".to_string(), default.display().to_string())]);
        let again = engine.own_accounts(&codex).join("again");
        sign_in(&again, "eyJzdWIiOiJhbGljZSJ9");
        let again = again.display().to_string();
        // As listed, with their numbers.
        let ids = |engine: &Engine| {
            let list = engine.account_reader(&codex).unwrap().read();
            list.accounts.iter().map(|a| (a.id(), list.number(&a.id()))).collect::<Vec<_>>()
        };
        assert_eq!(ids(&engine), [(String::new(), 0)]);

        engine.choose_account(&codex, &again).unwrap();
        assert_eq!(engine.chosen_account(&codex).id(), again);
        assert_eq!(ids(&engine), [(String::new(), 0), (again.clone(), 2)]);
        engine.set_auto_switch_account(true).unwrap();
        assert!(engine.ran_out(&codex, &again, None).is_none(), "the same login has run out too");
        let other = engine.own_accounts(&codex).join("other");
        sign_in(&other, "eyJzdWIiOiJib2IifQ");
        let other = other.display().to_string();
        assert_eq!(engine.ran_out(&codex, &again, None).map(|a| a.id()), Some(other.clone()));
        // Its second folder is not listed now, but the login is still the one that ran out.
        assert_eq!(ids(&engine), [(String::new(), 0), (other.clone(), 1)]);
        assert!(engine.ran_out(&codex, &other, None).is_none(), "back to a login that ran out");
        engine.limit_reset(&codex, "");
        assert_eq!(engine.ran_out(&codex, &other, None).map(|a| a.id()), Some(String::new()));
        assert!(engine.choose_account(&codex, "/nowhere").is_err());

        // A task with the second folder as its own account waits there, and the login has run out for everyone.
        engine.choose_account(&codex, &other).unwrap();
        let opts = crate::TaskOptions { writer: Some(codex.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        engine.set_task_account(task, Some(&again), false).unwrap();
        let key = engine.writer_key(task).unwrap();
        let account = engine.account_at(&codex, &again).unwrap();
        engine.use_account(key, account);
        assert!(engine.agent_failed(key, "usageLimitExceeded", ""));
        assert!(engine.quota_wait(task).is_some());
        assert!(engine.ran_out(&codex, &other, None).is_none(), "the default folder is the same login");
        // An agent that goes on in the second folder is still known to use it, whatever is chosen.
        assert_eq!(engine.account_at(&codex, &again).map(|a| a.id()), Some(again));
    }

    /// Listed because it is in use, the second folder of a login has its place in the order: the next one is after it.
    #[test]
    fn switching_goes_on_from_a_second_folder_of_a_login() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let codex = AgentKind("codex".into());
        // The claims {"sub":"alice"}, {"sub":"bob"} and {"sub":"carol"}.
        let sign_in = |folder: PathBuf, claims: &str| {
            std::fs::create_dir_all(&folder).unwrap();
            let auth = format!("{{\"tokens\":{{\"account_id\":\"team\",\"id_token\":\"x.{claims}.y\"}}}}");
            std::fs::write(folder.join("auth.json"), auth).unwrap();
            folder.display().to_string()
        };
        let own = engine.own_accounts(&codex);
        let default = sign_in(dir.path().join("codex-home"), "eyJzdWIiOiJhbGljZSJ9");
        engine.live.home = Home::User.with_vars([("CODEX_HOME".to_string(), default)]);
        let bob = sign_in(own.join("bob"), "eyJzdWIiOiJib2IifQ");
        let again = sign_in(own.join("again"), "eyJzdWIiOiJhbGljZSJ9");
        let carol = sign_in(own.join("carol"), "eyJzdWIiOiJjYXJvbCJ9");
        engine.set_auto_switch_account(true).unwrap();
        engine.choose_account(&codex, &again).unwrap();
        let order = vec![String::new(), bob, again.clone(), carol.clone()];
        engine.order_accounts(&codex, order.clone(), &engine.listed(&codex)).unwrap();
        assert_eq!(engine.ordered_accounts(&codex).unwrap().iter().map(Account::id).collect::<Vec<_>>(), order);
        assert_eq!(engine.ran_out(&codex, &again, None).map(|a| a.id()), Some(carol.clone()));
    }

    /// Two folders of one login have usage again together: what waits stays in the folder it ran in, which may be the
    /// only one with its session, whichever of them the reset was for.
    #[test]
    fn what_waits_goes_on_in_the_folder_it_ran_in() {
        let (dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let codex = AgentKind("codex".into());
        // The claims {"sub":"alice"}.
        let sign_in = |folder: PathBuf| {
            std::fs::create_dir_all(&folder).unwrap();
            let auth = r#"{"tokens":{"account_id":"team","id_token":"x.eyJzdWIiOiJhbGljZSJ9.y"}}"#;
            std::fs::write(folder.join("auth.json"), auth).unwrap();
            folder.display().to_string()
        };
        let default = sign_in(dir.path().join("codex-home"));
        engine.live.home = Home::User.with_vars([("CODEX_HOME".to_string(), default)]);
        let again = sign_in(engine.own_accounts(&codex).join("again"));
        engine.set_auto_switch_account(true).unwrap();
        engine.choose_account(&codex, &again).unwrap();
        let opts = crate::TaskOptions { writer: Some(codex.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.use_account(key, engine.account_at(&codex, &again).unwrap());
        assert!(engine.agent_failed(key, "usageLimitExceeded", ""));
        for chosen in [again.as_str(), ""] {
            // Also when new tasks use the other one by now, and it is listed only because this one waits.
            engine.save_chosen_account(&codex, chosen).unwrap();
            let check = engine.wait_check(key).unwrap();
            for reset in [again.as_str(), ""] {
                assert_eq!(check.waits_for(reset).map(|a| a.id()), Some(again.clone()), "{chosen:?} {reset:?}");
            }
            let crate::Next::Back(back) = check.next() else { panic!() };
            assert_eq!(back.iter().map(Account::id).collect::<Vec<_>>(), [again.as_str()]);
        }
    }

    #[test]
    fn skip_paused_chosen() {
        let (_dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("claude".into());
        let b = engine.new_account_dir(&kind).unwrap().display().to_string();
        let c = engine.new_account_dir(&kind).unwrap().display().to_string();
        engine.choose_account(&kind, &b).unwrap();
        engine.pause_account(&kind, &b, true, &engine.listed(&kind)).unwrap();
        assert_eq!(engine.ran_out(&kind, "", None).unwrap().id(), c);
    }

    #[test]
    fn removing_local_account_keeps_session_data() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("opencode".into());
        let account = dir.path().join("home/accounts/opencode/123");
        let data = account.join("opencode");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("opencode.db"), b"session").unwrap();
        std::fs::write(data.join("opencode.db-wal"), b"pending").unwrap();
        engine.remove_account(&kind, &account.display().to_string()).unwrap();
        assert!(!account.exists());
        assert_eq!(engine.accounts_of(&kind).unwrap(), [Account::default_account()]);
        let saved = dir.path().join("home/removed-accounts/opencode");
        let backup = std::fs::read_dir(saved).unwrap().next().unwrap().unwrap().path().join("opencode");
        assert_eq!(std::fs::read(backup.join("opencode.db")).unwrap(), b"session");
        assert_eq!(std::fs::read(backup.join("opencode.db-wal")).unwrap(), b"pending");
    }

    /// Which conversations its account can open depends on its version, which isn't known when Duolo has just started.
    #[cfg(unix)]
    #[test]
    fn the_version_is_known_before_an_agent_with_accounts_starts() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("opencode");
        crate::engine::tests::write_script(
            &program,
            "#!/bin/sh\n[ \"$1\" = --version ] && echo 1.19.6 && exit\nexec cat\n",
        );
        let config = format!("[agents.opencode]\ncommand = {:?}\n", program.display().to_string());
        let (repo, engine, project) = crate::engine::tests::engine_with_repo();
        drop(engine);
        std::fs::write(repo.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(duolo_core::Paths::at(repo.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let opts = crate::TaskOptions { writer: Some(AgentKind("opencode".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        assert!(engine.plugin_of(key).unwrap().own_sessions(), "not known yet");
        let engine = std::sync::Mutex::new(engine);
        crate::ops::find_to_restart(&engine, key);
        assert!(!crate::held::lock(&engine).plugin_of(key).unwrap().own_sessions());
    }

    /// What the user set is checked against the accounts there are now.
    #[test]
    fn only_accounts_still_there_are_changed() {
        let (_dir, engine, _) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("claude".into());
        let b = engine.new_account_dir(&kind).unwrap().display().to_string();
        let engine = std::sync::Mutex::new(engine);
        crate::ops::change_accounts(&engine, &kind, |engine, all| engine.pause_account(&kind, &b, true, all)).unwrap();
        assert!(crate::held::lock(&engine).account_note(&kind, &b).paused);
        crate::ops::remove_account(&engine, &kind, &b).unwrap();
        assert!(crate::ops::change_accounts(&engine, &kind, |engine, all| engine.pause_account(&kind, &b, true, all))
            .is_err());
        crate::ops::remove_account(&engine, &kind, "").unwrap_err();
        crate::ops::restore_accounts(&engine, &kind).unwrap();
    }

    /// Two removed at once: what new tasks use is one that is left.
    #[test]
    fn removing_two_accounts_at_once_leaves_one_that_is_there_chosen() {
        let (_dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("claude".into());
        let add = |engine: &Engine| engine.new_account_dir(&kind).unwrap().display().to_string();
        let (b, c) = (add(&engine), add(&engine));
        engine.choose_account(&kind, &b).unwrap();
        engine.order_accounts(&kind, vec![c.clone(), b.clone(), String::new()], &engine.listed(&kind)).unwrap();
        let engine = std::sync::Mutex::new(engine);
        std::thread::scope(|scope| {
            for id in [&b, &c] {
                scope.spawn(|| crate::ops::remove_account(&engine, &kind, id).unwrap());
            }
        });
        assert_eq!(crate::held::lock(&engine).chosen_account_id(&kind), "");
    }

    /// Settings of the user's own next to the sign-in, which can't be linked: kept with the folder.
    #[test]
    fn removing_an_account_keeps_settings_that_are_not_shared() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        for (kind, file) in [("kimi", "config.toml"), ("gemini", ".gemini/settings.json")] {
            let kind = AgentKind(kind.into());
            let account = engine.new_account_dir(&kind).unwrap();
            std::fs::create_dir_all(account.join(file).parent().unwrap()).unwrap();
            std::fs::write(account.join(file), "mine").unwrap();
            // Something nobody declared.
            std::fs::write(account.join("notes.txt"), "mine").unwrap();
            engine.remove_account(&kind, &account.display().to_string()).unwrap();
            assert!(!account.exists());
            let saved = std::fs::read_dir(dir.path().join("home/removed-accounts").join(&kind.0)).unwrap();
            let kept = saved.flatten().next().unwrap().path();
            for file in [file, "notes.txt"] {
                assert_eq!(std::fs::read_to_string(kept.join(file)).unwrap(), "mine");
            }
        }
    }

    /// Its sign-in goes with the account; with nothing else in the folder, no copy is kept.
    #[test]
    fn the_sign_in_of_a_removed_account_is_deleted() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("devin".into());
        let removed = dir.path().join("home/removed-accounts/devin");
        let kept = || std::fs::read_dir(&removed).map_or(0, |found| found.count());
        for (files, copies) in [(&[][..], 0), (&["credentials.toml"][..], 0), (&["credentials.toml", "data.db"], 1)] {
            let account = engine.own_accounts(&kind).join("1");
            std::fs::create_dir_all(account.join("devin")).unwrap();
            for file in files {
                std::fs::write(account.join("devin").join(file), "x").unwrap();
            }
            engine.remove_account(&kind, &account.display().to_string()).unwrap();
            assert!(!account.exists());
            assert_eq!(kept(), copies, "{files:?}");
        }
        let copy = std::fs::read_dir(&removed).unwrap().next().unwrap().unwrap().path().join("devin");
        assert!(copy.join("data.db").is_file() && !copy.join("credentials.toml").exists());
    }

    /// Nothing is signed out when there is nowhere to move the folder to; when only the move fails, the user hears that
    /// the account is still there and may be signed out.
    #[cfg(unix)]
    #[test]
    fn an_account_that_cannot_be_moved_stays_and_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path().join("home"));
        let (plugin, program, log) = (paths.agents().join("toy"), dir.path().join("toy"), dir.path().join("log"));
        std::fs::create_dir_all(&plugin).unwrap();
        crate::engine::tests::write_script(
            &program,
            format!("#!/bin/sh\necho out >> {:?}\n", log.display().to_string()),
        );
        let manifest = format!(
            "schema = 1\nid = 'toy'\nname = 'Toy'\ncommand = {:?}\n[account]\nhome_env = 'TOY_HOME'\nhome = '~/.toy'\n\
             logout_args = ['logout']\n",
            program.display().to_string()
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let kind = AgentKind("toy".into());
        let engine = Engine::open(paths).unwrap();
        let account = engine.new_account_dir(&kind).unwrap();
        std::fs::write(account.join("history.db"), "x").unwrap();
        let engine = std::sync::Mutex::new(engine);
        let remove = || crate::ops::remove_account(&engine, &kind, &account.display().to_string());
        let removed = dir.path().join("home/removed-accounts");

        std::fs::write(&removed, "in the way").unwrap();
        remove().unwrap_err();
        assert!(!log.exists(), "signed out, though it could not be removed");

        std::fs::remove_file(&removed).unwrap();
        std::fs::create_dir_all(removed.join("toy")).unwrap();
        std::fs::set_permissions(removed.join("toy"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let err = remove().unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::AccountNotMoved { .. })), "{err:#}");
        assert!(log.exists() && account.join("history.db").exists());
        assert_eq!(crate::held::lock(&engine).accounts_of(&kind).unwrap().len(), 2);

        std::fs::set_permissions(removed.join("toy"), std::fs::Permissions::from_mode(0o755)).unwrap();
        remove().unwrap();
        assert!(!account.exists());
    }

    /// A config that names a file which isn't in the account's folder fails every command there, the sign-in check too.
    #[cfg(unix)]
    #[test]
    fn the_sign_in_check_finds_what_the_shared_config_names() {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path().join("home"));
        let (plugin, program, default) =
            (paths.agents().join("toy"), dir.path().join("toy"), dir.path().join("default"));
        crate::engine::tests::write_script(&program, "#!/bin/sh\n[ -f \"$TOY_HOME/models.json\" ]\n");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::create_dir_all(&default).unwrap();
        let manifest = format!(
            "schema = 1\nid = 'toy'\nname = 'Toy'\ncommand = {:?}\n[account]\nhome_env = 'TOY_HOME'\nhome = {:?}\n\
             status_args = ['status']\nshare = ['config.toml']\nshare_named = {{ file = 'config.toml', keys = ['models'] }}\n",
            program.display().to_string(),
            default.display().to_string()
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        std::fs::write(default.join("config.toml"), "").unwrap();
        let kind = AgentKind("toy".into());
        let engine = Engine::open(paths).unwrap();
        let folder = engine.new_account_dir(&kind).unwrap();
        // A tool sets the agent up after the account was added.
        std::fs::write(default.join("config.toml"), "models = 'models.json'\n").unwrap();
        std::fs::write(default.join("models.json"), "{}").unwrap();
        let account = Account { dir: Some(folder), source: AccountSource::Duolo };
        let status = account_status(engine.agents(), &kind, &account, &UserEnv::default());
        assert_eq!(status.signed_in, Some(true));
    }

    /// A sign-in in the system's credential store goes by the account's folder: the agent signs out while that is still
    /// there, with what the user set for it, and without the engine's lock. The account goes even when that fails.
    #[cfg(unix)]
    #[test]
    fn a_removed_account_is_signed_out_by_its_agent() {
        for exit in [0, 1] {
            let dir = tempfile::tempdir().unwrap();
            let paths = duolo_core::Paths::at(dir.path().join("home"));
            let (plugin, program, log) = (paths.agents().join("toy"), dir.path().join("toy"), dir.path().join("log"));
            let script = format!(
                "#!/bin/sh\n[ -f \"$TOY_HOME/auth.json\" ] && echo \"$* $TOY_SITE $TOY_HOME\" >> {:?}\nexit {exit}\n",
                log.display().to_string()
            );
            crate::engine::tests::write_script(&program, script);
            std::fs::create_dir_all(&plugin).unwrap();
            let manifest = format!(
                "schema = 1\nid = 'toy'\nname = 'Toy'\ncommand = {:?}\n[account]\nhome_env = 'TOY_HOME'\n\
                 home = '~/.toy'\nlogout_args = ['auth', 'logout']\nsign_in = ['auth.json']\n",
                program.display().to_string()
            );
            std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
            let kind = AgentKind("toy".into());
            let engine = Engine::open(paths.clone()).unwrap();
            let set = |s: &mut Settings| {
                s.agent_env
                    .insert("toy".into(), vec![("TOY_SITE".to_string(), "eu".to_string())].into_iter().collect());
            };
            Settings::update(&paths.settings_file(), set).unwrap();
            let account = engine.new_account_dir(&kind).unwrap();
            for file in ["auth.json", "history.db"] {
                std::fs::write(account.join(file), "x").unwrap();
            }
            let (engine, before) = (std::sync::Mutex::new(engine), crate::held::slow_calls());
            crate::ops::remove_account(&engine, &kind, &account.display().to_string()).unwrap();
            assert_eq!(crate::held::slow_calls(), before, "signed out under the engine's lock");
            let said = std::fs::read_to_string(&log).unwrap();
            assert_eq!(said, format!("auth logout eu {}\n", account.display()));
            let kept =
                std::fs::read_dir(dir.path().join("home/removed-accounts/toy")).unwrap().next().unwrap().unwrap();
            assert!(kept.path().join("history.db").is_file() && !kept.path().join("auth.json").exists());
        }
    }

    /// The folder is put away without the engine: what the user chose meanwhile stays chosen.
    #[test]
    fn a_choice_made_while_an_account_is_removed_stays() {
        let (_dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let claude = AgentKind("claude".into());
        let add = || engine.new_account_dir(&claude).unwrap().display().to_string();
        let (a, b, c) = (add(), add(), add());
        engine.choose_account(&claude, &a).unwrap();
        engine.own_folder(&claude, &a).unwrap().unwrap().put_away().unwrap();
        assert_eq!(engine.chosen_account(&claude).id(), "", "its folder is gone: the first one left");
        engine.choose_account(&claude, &c).unwrap();
        engine.forget_account(&claude, &a).unwrap();
        engine.choose_instead(&claude, &a, &engine.listed(&claude)).unwrap();
        assert_eq!(engine.chosen_account_id(&claude), c);
        // Still chosen: the first one left takes over.
        engine.remove_account(&claude, &c).unwrap();
        assert_eq!(engine.chosen_account_id(&claude), "");
        assert!(engine.has_account(Some(&claude), &b));
    }

    /// Added while the default account had no conversations yet, and the link to them made too late or by hand undone:
    /// what the account holds itself isn't deleted with it.
    #[cfg(unix)]
    #[test]
    fn removing_an_account_keeps_conversations_only_it_has() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let kind = AgentKind("copilot".into());
        let accounts = dir.path().join("home/accounts/copilot");
        let (own, linked) = (accounts.join("1"), accounts.join("2"));
        std::fs::create_dir_all(own.join("session-state/s1")).unwrap();
        std::fs::write(own.join("session-state/s1/events.jsonl"), "{}").unwrap();
        std::fs::create_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(dir.path(), linked.join("session-state")).unwrap();
        for account in [&own, &linked] {
            engine.remove_account(&kind, &account.display().to_string()).unwrap();
            assert!(!account.exists());
        }
        let saved: Vec<_> = std::fs::read_dir(dir.path().join("home/removed-accounts/copilot")).unwrap().collect();
        assert_eq!(saved.len(), 1, "the one with only links is deleted");
        assert!(saved[0].as_ref().unwrap().path().join("session-state/s1").is_dir());
    }

    /// The user's order is the one accounts are switched in, without the paused ones; a removed one leaves nothing.
    #[test]
    fn switching_follows_the_users_order_and_skips_paused_accounts() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let claude = AgentKind("claude".into());
        engine.set_auto_switch_account(true).unwrap();
        let add = || engine.new_account_dir(&claude).unwrap().display().to_string();
        let (a, b, c) = (add(), add(), add());
        engine
            .order_accounts(&claude, vec![c.clone(), String::new(), "/gone".into(), b.clone()], &engine.listed(&claude))
            .unwrap();
        let ids = |engine: &Engine| -> Vec<String> {
            engine.ordered_accounts(&claude).unwrap().iter().map(Account::id).collect()
        };
        assert_eq!(ids(&engine), [c.clone(), String::new(), b.clone(), a.clone()], "one not in it is last");
        assert_eq!(engine.accounts_of(&claude).unwrap()[1].id(), a, "their numbers stay");

        engine.pause_account(&claude, &b, true, &engine.listed(&claude)).unwrap();
        engine.rename_account(&claude, &b, "  Work\n team ", &engine.listed(&claude)).unwrap();
        assert_eq!(
            engine.account_note(&claude, &b),
            AccountNote { name: "Work team".into(), paused: true, ..Default::default() }
        );
        let first = Account::default_account().id();
        assert_eq!(engine.ran_out(&claude, &first, None).map(|next| next.id()), Some(a.clone()), "not the paused one");
        // Kept, and gone with the account.
        let file = dir.path().join("home/settings.json");
        assert_eq!(Settings::load(&file).unwrap().account_notes["claude"][&b].name, "Work team");
        engine.remove_account(&claude, &b).unwrap();
        let saved = Settings::load(&file).unwrap();
        assert!(saved.account_notes.is_empty() || saved.account_notes["claude"].is_empty());
        assert!(!saved.account_order["claude"].contains(&b));
        assert!(engine.rename_account(&claude, "/gone", "x", &engine.listed(&claude)).is_err());
    }

    /// Any account can be the one new tasks use, and then this computer's own sign-in can be taken off the list: its
    /// folder is left alone, and it can be brought back.
    #[test]
    fn this_computers_sign_in_can_be_removed_and_brought_back() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let claude = AgentKind("claude".into());
        let own = Account::default_account().id();
        assert!(engine.remove_account(&claude, &own).is_err(), "the only one stays");
        let added = engine.new_account_dir(&claude).unwrap().display().to_string();
        let ids =
            |engine: &Engine| -> Vec<String> { engine.accounts_of(&claude).unwrap().iter().map(Account::id).collect() };
        engine.choose_account(&claude, &added).unwrap();
        engine.remove_account(&claude, &own).unwrap();
        assert_eq!(engine.account_reader(&claude).unwrap().read().number(&added), 1, "its number stays");
        assert_eq!((ids(&engine), engine.account_reader(&claude).unwrap().removed_count()), (vec![added.clone()], 1));
        assert_eq!(engine.chosen_accounts().read()[&claude].0.id(), added);
        assert!(engine.choose_account(&claude, &own).is_err() && !engine.has_account(Some(&claude), &own));
        assert_eq!(engine.ran_out(&claude, &added, None), None, "never switched to");
        assert!(engine.remove_account(&claude, "/gone").is_err());
        // Kept over a restart.
        let saved = Settings::load(&dir.path().join("home/settings.json")).unwrap();
        assert!(saved.account_notes["claude"][&own].removed);
        engine.restore_accounts(&claude).unwrap();
        assert_eq!(
            (ids(&engine), engine.account_reader(&claude).unwrap().removed_count()),
            (vec![own.clone(), added.clone()], 0)
        );
        assert_eq!(engine.chosen_account(&claude).id(), added, "bringing it back doesn't choose it");
        // Removing the one in use goes to the first one left, never to a removed one.
        let third = engine.new_account_dir(&claude).unwrap().display().to_string();
        engine.remove_account(&claude, &own).unwrap();
        engine.remove_account(&claude, &added).unwrap();
        assert_eq!(engine.chosen_account(&claude).id(), third);
        assert_eq!(engine.chosen_account_id(&claude), third);
    }

    /// An account whose limit was reset is switched back to when the next one runs out, within the hour.
    #[test]
    fn a_reset_account_is_switched_to_again() {
        let (_dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let claude = AgentKind("claude".into());
        engine.set_auto_switch_account(true).unwrap();
        let first = Account::default_account().id();
        let second = engine.new_account_dir(&claude).unwrap().display().to_string();
        assert_eq!(engine.ran_out(&claude, &first, None).map(|a| a.id()), Some(second.clone()));
        engine.limit_reset(&claude, &first);
        assert_eq!(engine.ran_out(&claude, &second, None).map(|a| a.id()), Some(first));
    }

    /// A review whose account's sign-in expired runs again as the next account, within a snapshot, which holds the lock.
    #[cfg(unix)]
    #[test]
    fn a_review_moves_on_from_an_expired_sign_in_without_anything_slow_under_the_lock() {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        drop(engine);
        let (home, reviewer) = (dir.path().join("home"), dir.path().join("reviewer"));
        let second = home.join("accounts/claude/1");
        std::fs::create_dir_all(&second).unwrap();
        // Says whether it was told the commit to compare with, in the copy where it runs.
        let script = format!(
            r#"#!/bin/sh
if [ "$CLAUDE_CONFIG_DIR" != {second:?} ]; then
  echo '{{"type":"assistant","error":"authentication_failed","message":{{"content":[{{"type":"text","text":"Login expired"}}]}}}}'
  exit 1
fi
case "$*" in *"$(git rev-parse HEAD~1)"*"explain {{commit}} in"*) told=yes ;; *) told=no ;; esac
echo '{{"type":"result","is_error":false,"result":"[PASS] fork told: '$told'"}}'
"#
        );
        crate::engine::tests::write_script(&reviewer, script);
        let command = reviewer.display().to_string();
        std::fs::write(home.join("config.toml"), format!("[agents.claude]\ncommand = {command:?}\n")).unwrap();
        duolo_core::process::remember(&command, &["--version".to_string()], "2.1.300 (Claude Code)");
        let mut engine = Engine::open(duolo_core::Paths::at(&home)).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        engine.set_auto_switch_account(true).unwrap();
        let claude = AgentKind("claude".into());
        let engine = std::sync::Mutex::new(engine);
        let lock = crate::held::lock;
        let review = || {
            let task = {
                let mut engine = lock(&engine);
                engine.choose_account(&claude, "").unwrap();
                engine.signed_in(&claude, "");
                let task = engine.create_task(&project, "Export orders").unwrap();
                engine.set_reviewer(task, claude.clone()).unwrap();
                task
            };
            duolo_core::process::find(&command);
            let before = crate::held::slow_calls();
            // The user's own words stay as they are.
            lock(&engine).start_review_with(task, None, Some("explain {commit} in the docs".into())).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while lock(&engine).poll_reviews().is_empty() {
                assert!(std::time::Instant::now() < deadline, "review timed out");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let slow = crate::held::slow_calls() - before;
            let engine = lock(&engine);
            assert_eq!(engine.chosen_account_id(&claude), second.display().to_string());
            let review = engine.state().task(task).unwrap().review.clone().unwrap();
            assert!(review.ok && review.output.contains("fork told: yes"), "{}", review.output);
            slow
        };
        // Other tests change the places programs are looked for in, which forgets what was found.
        assert!((0..5).any(|_| review() == 0));
    }

    /// An account whose sign-in expired is skipped until it is signed in again, and isn't said to be out of usage.
    #[test]
    fn a_signed_out_account_is_skipped_until_it_is_signed_in() {
        let (_dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let claude = AgentKind("claude".into());
        engine.set_auto_switch_account(true).unwrap();
        let says = |kind: &str, error| engine.agents().get(&AgentKind(kind.into())).unwrap().is_sign_in_error(error);
        assert!(says("claude", "authentication_failed") && says("codex", "unauthorized"));
        assert!(!says("claude", "rate_limit") && !says("codex", "usageLimitExceeded"));
        let first = Account::default_account().id();
        let second = engine.new_account_dir(&claude).unwrap().display().to_string();
        let next = |engine: &mut Engine, used: &str, signed_out| {
            let next = if signed_out { engine.signed_out(&claude, used) } else { engine.ran_out(&claude, used, None) };
            next.map(|a| a.id())
        };
        assert_eq!(next(&mut engine, &first, true), Some(second.clone()));
        assert_eq!(engine.chosen_account_id(&claude), second);
        assert!(engine.take_quota_limits().is_empty());
        assert_eq!(engine.account_states(&claude).get(&first), None, "phones don't say when its usage is back");
        // The other one runs out: there is nothing to go back to until the first is signed in.
        assert_eq!(next(&mut engine, &second, false), None);
        engine.signed_in(&claude, &first);
        assert_eq!(next(&mut engine, &second, false), Some(first.clone()));
        // Choosing it counts too.
        assert_eq!(next(&mut engine, &first, true), None, "the second one ran out");
        engine.choose_account(&claude, &second).unwrap();
        assert_eq!(next(&mut engine, &first, true), Some(second.clone()));
    }

    /// A switch that can't be saved isn't used either, and says so: a phone isn't told it worked only for it to be
    /// gone after a restart.
    #[test]
    fn a_setting_counts_only_once_saved() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let rev = engine.accounts_rev();
        engine.set_auto_switch_account(false).unwrap();
        assert_eq!((engine.auto_switch_account(), engine.accounts_rev()), (Some(false), rev + 1));
        assert_eq!(Settings::load(&dir.path().join("home/settings.json")).unwrap().auto_switch_account, Some(false));

        let file = dir.path().join("home/settings.json");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(engine.set_auto_switch_account(true).is_err());
        assert!(engine.set_fresh_session_on_switch(false).is_err());
        assert_eq!((engine.auto_switch_account(), engine.accounts_rev()), (Some(false), rev + 1));
        assert!(engine.fresh_session_on_switch());
    }

    /// The chosen account's folder went away: phones see the default one in use, and switching from it works.
    #[test]
    fn a_gone_chosen_account_is_switched_from_as_the_default() {
        let (_dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let claude = AgentKind("claude".into());
        let added = engine.new_account_dir(&claude).unwrap();
        let other = engine.new_account_dir(&claude).unwrap();
        engine.choose_account(&claude, &added.display().to_string()).unwrap();
        std::fs::remove_dir_all(&added).unwrap();
        let shown = engine.chosen_account(&claude).id();
        assert_eq!(shown, Account::default_account().id());
        let to = account_token(&other.display().to_string());
        engine.change_account(&claude, &to, &account_token(&shown), "v1", None).unwrap();
        assert_eq!(engine.chosen_account(&claude).id(), other.display().to_string());
    }
}

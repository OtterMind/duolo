//! 多个账号（见 `duolo_agent::Account`）：每种 Agent 用哪个账号；一个账号的额度用完时换下一个，接着原来的会话继续做。
//!
//! 额度用完由 Agent 自己报（钩子、聊天协议里的错误类型，插件的 `[account].limit_errors`），不认画面上的字。
//! 换账号就是换启动时的环境变量：结束现在的进程，用新账号接着同一次会话启动，再让它继续。
//! 对话记录在各个账号之间共用（账号文件夹里链接到默认文件夹），所以接得回来。
//! 会话的上下文太大时不接回（新账号要把它整个重读一遍），开新会话接着做，见 docs/agents.md「额度用完换账号」。

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_agent::{Account, Context, Home, Registry};
use duolo_core::process::{output_within, OneShot, Prompted};
use duolo_core::{AgentKey, AgentKind, AgentRole, Settings, TaskId, UserError};

use crate::engine::Engine;

/// 换账号时，写代码的 Agent 的上下文到了模型窗口的这个比例（%），就开新会话接着做，不接回原来的会话。
const FRESH_SESSION_PERCENT: u64 = 15;

#[derive(Debug, Default)]
pub(crate) struct Accounts {
    /// 每种 Agent 选的账号（`settings.json` 的 `accounts`）。
    chosen: BTreeMap<String, String>,
    /// 额度用完时自动换账号（`settings.json` 的 `auto_switch_account`）。
    auto_switch: bool,
    /// 换账号时上下文太大就开新会话（`settings.json` 的 `fresh_session_on_switch`）。
    fresh_session: bool,
    /// 每个正在运行的 Agent 用的是哪个账号（启动时定下）。
    pub(crate) used: HashMap<AgentKey, Account>,
    /// One restart may use a fallback while the persisted global choice stays in effect.
    pub(crate) restart_account: Option<(duolo_core::TaskId, Account)>,
    /// 额度用完的账号，什么时候发现的。
    exhausted: HashMap<(AgentKind, String), Instant>,
    /// When a run-out account's usage is back (Unix seconds), as the host read it from its usage: switching skips it
    /// until then instead of for an hour.
    exhausted_until: HashMap<(AgentKind, String), u64>,
    /// Agents waiting out a usage limit and restarts to try again ([`crate::quota_wait`]).
    pub(crate) waits: crate::quota_wait::Waits,
    /// Distinct agent-reported limits awaiting delivery to local quota observers.
    reported_limits: Vec<(String, String)>,
    /// Goes up whenever the chosen accounts or the switches change, here or from a phone ([`Engine::accounts_rev`]).
    rev: u64,
}

impl Accounts {
    pub(crate) fn new(settings: &Settings) -> Self {
        Self {
            chosen: settings.accounts.clone(),
            auto_switch: settings.auto_switch_account.unwrap_or(true),
            fresh_session: settings.fresh_session_on_switch.unwrap_or(true),
            ..Default::default()
        }
    }
}

impl Engine {
    /// 在 Duolo 里添加的账号放在哪里。
    pub(crate) fn own_accounts(&self, kind: &AgentKind) -> PathBuf {
        self.paths.root().join("accounts").join(&kind.0)
    }

    /// 这种 Agent 能用的账号，第一个是默认的。只看文件夹，很快。
    pub fn accounts_of(&self, kind: &AgentKind) -> Result<Vec<Account>> {
        Ok(self.agents.get(kind)?.accounts(&self.own_accounts(kind), &self.live.home))
    }

    /// 现在选的账号；选过的文件夹没了时用默认的。
    pub fn chosen_account(&self, kind: &AgentKind) -> Account {
        let id = self.accounts.chosen.get(&kind.0).cloned().unwrap_or_default();
        self.accounts_of(kind)
            .unwrap_or_default()
            .into_iter()
            .find(|a| a.id() == id)
            .unwrap_or_else(Account::default_account)
    }

    /// 选账号（`id` 见 [`Account::id`]）：之后启动的用它，正在运行的不受影响。
    pub fn choose_account(&mut self, kind: &AgentKind, id: &str) -> Result<()> {
        if !self.accounts_of(kind)?.iter().any(|a| a.id() == id) {
            return Err(UserError::AccountNotFound.into());
        }
        let mut chosen = self.accounts.chosen.clone();
        chosen.insert(kind.0.clone(), id.to_string());
        self.save_account_settings(chosen, self.accounts.auto_switch, self.accounts.fresh_session)?;
        self.accounts.exhausted.remove(&(kind.clone(), id.to_string()));
        self.accounts.exhausted_until.remove(&(kind.clone(), id.to_string()));
        self.wake_quota_waits(kind);
        Ok(())
    }

    /// One of the account's usage-limit resets was spent: it no longer counts as run out when switching, and what
    /// waits for it goes on now.
    pub fn limit_reset(&mut self, kind: &AgentKind, id: &str) {
        self.accounts.exhausted.remove(&(kind.clone(), id.to_string()));
        self.accounts.exhausted_until.remove(&(kind.clone(), id.to_string()));
        self.reset_quota_waits(kind, id);
    }

    /// The host read from a run-out account's usage when it is back (Unix seconds).
    pub fn note_exhausted_until(&mut self, kind: &AgentKind, id: &str, until: u64) {
        let key = (kind.clone(), id.to_string());
        if self.accounts.exhausted.contains_key(&key) {
            self.accounts.exhausted_until.insert(key, until);
        }
    }

    /// When a run-out account is back (Unix seconds), as far as known.
    pub(crate) fn exhausted_until(&self, kind: &AgentKind, id: &str) -> Option<u64> {
        self.accounts.exhausted_until.get(&(kind.clone(), id.to_string())).copied()
    }

    /// The account of `kind` phones know by `token` ([`account_token`]): its folder.
    pub fn account_by_token(&self, kind: &AgentKind, token: &str) -> Option<String> {
        self.accounts_of(kind).ok()?.iter().map(Account::id).find(|id| account_token(id) == token)
    }

    /// The kind of agent writing in the task.
    pub fn writer_kind(&self, task: TaskId) -> Option<AgentKind> {
        self.state.task(task)?.agent_with_role(AgentRole::Writer).map(|w| w.kind.clone())
    }

    /// [`Engine::choose_account`] by the id phones know it by ([`account_token`]).
    pub fn choose_account_by_token(&mut self, kind: &AgentKind, token: &str) -> Result<()> {
        let id = self
            .accounts_of(kind)?
            .iter()
            .map(Account::id)
            .find(|id| account_token(id) == token)
            .ok_or(UserError::AccountNotFound)?;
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
        let accounts: Vec<String> = self.accounts_of(kind)?.iter().map(Account::id).collect();
        let id = accounts.iter().find(|id| account_token(id) == token).cloned().ok_or(UserError::AccountNotFound)?;
        let path = self.paths.settings_file();
        let _lock = duolo_core::store::Store::new(&path).lock()?;
        let mut settings = Settings::load(&path)?;
        // The one in use, as phones see it: a chosen folder that is gone means the default one (`chosen_account`).
        let stored = settings.accounts.get(&kind.0).map_or("", String::as_str);
        let current =
            if accounts.iter().any(|a| a == stored) { stored.to_string() } else { Account::default_account().id() };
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
        self.accounts.exhausted.remove(&(kind.clone(), id.clone()));
        self.accounts.exhausted_until.remove(&(kind.clone(), id));
        self.accounts.rev += 1;
        self.wake_quota_waits(kind);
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
        for ((of, id), at) in &self.accounts.exhausted {
            if of == kind {
                let ago = u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX);
                states.entry(id.clone()).or_default().1 = Some(now.saturating_sub(ago));
            }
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

    /// 新账号的文件夹（建好、对话记录链接好），在里面登录。登录没成功时用 [`Engine::remove_account`] 删掉。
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
        plugin.prepare_account_in(&dir, &self.live.home)?;
        Ok(dir)
    }

    /// 删掉在 Duolo 里添加的账号（文件夹）。别的软件里的、默认的不能删。
    pub fn remove_account(&mut self, kind: &AgentKind, id: &str) -> Result<()> {
        let root = self.own_accounts(kind);
        let dir = PathBuf::from(id);
        if id.is_empty() || dir.parent() != Some(root.as_path()) {
            return Err(UserError::AccountNotFound.into());
        }
        // 链接只删链接本身，不会删到默认文件夹里的对话记录。
        std::fs::remove_dir_all(&dir)?;
        self.models.forget(kind, Some(id));
        if self.accounts.chosen.get(&kind.0).map(String::as_str) == Some(id) {
            let mut chosen = self.accounts.chosen.clone();
            chosen.remove(&kind.0);
            self.save_account_settings(chosen, self.accounts.auto_switch, self.accounts.fresh_session)?;
        }
        Ok(())
    }

    /// 启动前定下这个 Agent 用哪个账号。
    pub(crate) fn use_account(&mut self, key: AgentKey) {
        let Some(account) = self.account_to_use(key) else { return };
        self.accounts.restart_account.take_if(|(task, _)| *task == key.task);
        self.accounts.used.insert(key, account);
        // It starts: whatever it waited for is over.
        self.accounts.waits.started(key);
    }

    /// The account the agent's next start uses: a fallback for this one restart, the one chosen for its task, or the
    /// one chosen for its kind of agent.
    pub(crate) fn account_to_use(&self, key: AgentKey) -> Option<Account> {
        let kind = self.plugin_of(key).map(|p| p.kind()).ok()?;
        Some(match &self.accounts.restart_account {
            Some((task, account)) if *task == key.task => account.clone(),
            _ => self.task_account(key).unwrap_or_else(|| self.chosen_account(&kind)),
        })
    }

    /// The account chosen for the agent's task ([`duolo_core::Task::account`]), when it is the task's writer of that
    /// kind and the account is still there.
    pub(crate) fn task_account(&self, key: AgentKey) -> Option<Account> {
        let task = self.state.task(key.task)?;
        let chosen = task.account.as_ref()?;
        let agent = task.agent(key.agent).filter(|a| a.role == AgentRole::Writer && a.kind == chosen.agent)?;
        self.accounts_of(&agent.kind).ok()?.into_iter().find(|a| a.id() == chosen.id)
    }

    /// The account the task's writer starts with next ([`Account::id`]): the one chosen for the task, or for its kind.
    pub fn next_writer_account(&self, task: TaskId) -> Option<String> {
        self.writer_key(task).ok().and_then(|key| self.account_to_use(key)).map(|a| a.id())
    }

    /// Whether `id` is one of the accounts of `agent` (the default writer when None).
    pub fn has_account(&self, agent: Option<&AgentKind>, id: &str) -> bool {
        let kind = agent.cloned().unwrap_or_else(|| self.default_writer());
        self.accounts_of(&kind).is_ok_and(|accounts| accounts.iter().any(|a| a.id() == id))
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
        if let Some(id) = id {
            if !self.accounts_of(&kind)?.iter().any(|a| a.id() == id) {
                return Err(UserError::AccountNotFound.into());
            }
        }
        let account = id.map(|id| duolo_core::TaskAccount { agent: kind.clone(), id: id.to_string() });
        self.update(|state| {
            state.task_mut(task).ok_or(UserError::TaskNotFound)?.account = account.clone();
            Ok(())
        })?;
        let waiting = self.accounts.waits.busy(key) || self.restart_failed(task).is_some();
        if restart && (waiting || self.is_running(key)) {
            self.restart_now(key)?;
        } else {
            // Its next start is when the wait ends: now, with the account just chosen.
            self.wake_quota_wait(key);
        }
        Ok(())
    }

    /// 这个 Agent 用的账号：启动过的是启动时定下的，没启动过的是下次启动会用的。
    pub(crate) fn account_of(&self, key: AgentKey, kind: &AgentKind) -> Account {
        self.accounts.used.get(&key).cloned().unwrap_or_else(|| self.chosen_account(kind))
    }

    /// 这个 Agent 用的账号要设的环境变量。
    pub(crate) fn account_vars(&self, key: AgentKey) -> Vec<(String, String)> {
        match (self.accounts.used.get(&key), self.plugin_of(key)) {
            (Some(account), Ok(plugin)) => plugin.account_vars(account),
            _ => Vec::new(),
        }
    }

    /// 这个 Agent 的数据目录（读会话记录、写信任），跟着它用的账号。
    /// Where the agent keeps its data, with the environment it was started with (terminal or chat mode, kept at
    /// the launch). Before its first start: its declared variables, those the user set for this kind of agent in
    /// the settings (e.g. Qwen Code's QWEN_RUNTIME_DIR), then its account.
    pub(crate) fn home_of(&self, key: AgentKey) -> Home {
        if let Some(env) = self.launch_env.get(&key) {
            return self.live.home.with_vars(env.iter().cloned());
        }
        let Ok(plugin) = self.plugin_of(key) else { return self.live.home.clone() };
        let home = self.live.home.with_vars(plugin.start_env().into_iter().chain(self.launch_prefs(key).env));
        match self.accounts.used.get(&key) {
            Some(account) => plugin.home_for(&home, account),
            None => home,
        }
    }

    pub fn take_quota_limits(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.accounts.reported_limits)
    }

    /// Record structured limit errors even when automatic account switching is off.
    pub(crate) fn agent_failed(&mut self, key: AgentKey, error: &str) {
        let Ok(plugin) = self.plugin_of(key) else { return };
        if !plugin.is_limit_error(error) {
            return;
        }
        let kind = plugin.kind();
        let used = self.accounts.used.get(&key).map(Account::id).unwrap_or_default();
        // Reported again while it already waits (or is being restarted).
        if self.accounts.waits.busy(key) {
            return;
        }
        // An account chosen for the task: only that one, so it waits rather than using up the others. Chosen while it
        // ran with another, it goes on with the task's own, leaving the one chosen for its kind as it is.
        if let Some(account) = self.task_account(key) {
            self.note_limit(&kind, &used);
            self.accounts.exhausted.insert((kind.clone(), used.clone()), Instant::now());
            self.accounts.exhausted_until.remove(&(kind.clone(), used.clone()));
            if account.id() == used {
                self.wait_for_quota(key, &kind, &used, Some(account));
            } else {
                self.restart_after_limit(key, &used);
            }
            return;
        }
        let Some((next, saved)) = self.ran_out(&kind, &used) else {
            self.wait_for_quota(key, &kind, &used, None);
            return;
        };
        if !saved {
            // Keep the previous selection until a switch can be saved.
            self.accounts.restart_account = Some((key.task, next));
        }
        self.restart_after_limit(key, &used);
        self.accounts.restart_account = None;
    }

    /// Account `used` of `kind` ran out (a session's or a review's): noted for the quota observers, and, while
    /// switching automatically, the account to go on with — the chosen one when something else already moved on
    /// from `used`, otherwise the next one that hasn't run out lately, chosen from now on (`saved`: false when that
    /// couldn't be saved). None when switching is off or every account ran out lately.
    pub(crate) fn ran_out(&mut self, kind: &AgentKind, used: &str) -> Option<(Account, bool)> {
        self.note_limit(kind, used);
        if !self.accounts.auto_switch {
            return None;
        }
        self.accounts.exhausted.insert((kind.clone(), used.to_string()), Instant::now());
        // What was read of it before is old now; the host reads when it is back again.
        self.accounts.exhausted_until.remove(&(kind.clone(), used.to_string()));
        let now = duolo_core::text::now_secs();
        let exhausted_for = |a: &Account| {
            let key = (kind.clone(), a.id());
            match self.accounts.exhausted_until.get(&key) {
                Some(&until) if until > now => Some(Duration::ZERO),
                Some(_) => None,
                None => self.accounts.exhausted.get(&key).map(Instant::elapsed),
            }
        };
        let chosen = self.chosen_account(kind);
        if chosen.id() != used {
            // Something else already moved on, unless to an account that has run out too.
            if exhausted_for(&chosen).is_none_or(|elapsed| elapsed >= Duration::from_secs(3600)) {
                return Some((chosen, true));
            }
        }
        let accounts = self.accounts_of(kind).ok()?;
        let next = next_account(&accounts, used, &exhausted_for)?;
        let mut chosen = self.accounts.chosen.clone();
        chosen.insert(kind.0.clone(), next.id());
        let saved = match self.save_account_settings(chosen, true, self.accounts.fresh_session) {
            Ok(()) => true,
            Err(err) => {
                eprintln!("cannot save the switched account: {err:#}");
                false
            }
        };
        Some((next, saved))
    }

    /// Account `used` of `kind` ran out: noted for the quota observers.
    fn note_limit(&mut self, kind: &AgentKind, used: &str) {
        let limit = (kind.0.clone(), used.to_string());
        if self.accounts.reported_limits.len() < 256 && !self.accounts.reported_limits.contains(&limit) {
            self.accounts.reported_limits.push(limit);
        }
    }

    /// The variables that run `kind` as `account`.
    pub(crate) fn vars_for(&self, kind: &AgentKind, account: &Account) -> Vec<(String, String)> {
        self.agents.get(kind).map(|plugin| plugin.account_vars(account)).unwrap_or_default()
    }

    /// Stops the agent whose account `from` ran out and starts it again with the account it uses now: in a new session
    /// when its context is large, otherwise the same one, told to go on. Said in the task
    /// ([`duolo_core::EventKind::AccountSwitched`]); a start that fails is tried once more ([`Engine::retry_restarts`]).
    pub(crate) fn restart_after_limit(&mut self, key: AgentKey, from: &str) {
        // The account it starts with: a fallback for this restart is gone after the first try.
        let target = self.account_to_use(key);
        let large = if self.accounts.fresh_session { self.large_context(key) } else { None };
        self.stop_agent(key);
        if let Some(context) = large {
            match self.fresh_session(key, context) {
                Ok(next) => {
                    if self.is_running(next) {
                        let to = self.accounts.used.get(&next).map(Account::id).unwrap_or_default();
                        self.switched(next, from, &to, true, true);
                    } else {
                        self.accounts.waits.retry_later(next, from, true, target);
                    }
                    return;
                }
                Err(err) => eprintln!("fresh session after switching accounts: {err:#}"),
            }
        }
        let to = self.account_to_use(key).map(|a| a.id()).unwrap_or_default();
        if self.spawn(key, false).is_ok() {
            self.queue_message(key, crate::quota_wait::continue_message(from, &to, true));
            self.switched(key, from, &to, false, true);
        } else {
            self.accounts.waits.retry_later(key, from, false, target);
        }
    }

    /// 写代码的 Agent 的会话上下文到了窗口的 [`FRESH_SESSION_PERCENT`] 时，它有多大；不是写代码的（审阅者、
    /// Duolo Bot）、读不出来、不够大时为 None。只读会话文件的末尾，很快。
    fn large_context(&self, key: AgentKey) -> Option<Context> {
        if self.is_bot(key.task) {
            return None;
        }
        let task = self.state.task(key.task)?;
        let agent = task.agent(key.agent).filter(|a| a.role == AgentRole::Writer)?;
        let session = agent.session.as_deref()?;
        let context = self.plugin_of(key).ok()?.context(&task.worktree, &self.home_of(key), session)?;
        large_enough(context).then_some(context)
    }
}

/// 上下文到了窗口的 [`FRESH_SESSION_PERCENT`]。
fn large_enough(context: Context) -> bool {
    context
        .window
        .is_some_and(|window| context.tokens.saturating_mul(100) >= window.saturating_mul(FRESH_SESSION_PERCENT))
}

/// The account to switch to when `used` ran out: the next ones in order, skipping accounts that ran out within
/// the last hour.
fn next_account(
    accounts: &[Account],
    used: &str,
    exhausted_for: &dyn Fn(&Account) -> Option<Duration>,
) -> Option<Account> {
    let start = accounts.iter().position(|a| a.id() == used).unwrap_or(0);
    (1..accounts.len())
        .map(|i| &accounts[(start + i) % accounts.len()])
        .find(|a| exhausted_for(a).is_none_or(|elapsed| elapsed >= Duration::from_secs(3600)))
        .cloned()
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
    /// 查登录的命令输出 JSON、里面有 `email` 时。
    pub email: Option<String>,
}

/// Checks an account's sign-in status against the default user home. Do not hold the engine lock while calling.
pub fn account_status(agents: &Registry, kind: &AgentKind, account: &Account) -> AccountStatus {
    account_status_in(agents, kind, account, &duolo_agent::Home::User)
}

/// Checks an account's sign-in status within `home` (respecting tenant agent-home isolation). Do not hold the engine
/// lock while calling.
pub fn account_status_in(
    agents: &Registry,
    kind: &AgentKind,
    account: &Account,
    home: &duolo_agent::Home,
) -> AccountStatus {
    if agents.get(kind).is_ok_and(|p| p.uses_own_provider_in(account, home)) {
        return AccountStatus { signed_in: Some(true), email: None };
    }
    let Some(status) = agents.get(kind).ok().and_then(|p| p.account_status_in(account, home)) else {
        return AccountStatus::default();
    };
    let status = OneShot { env_remove: agents.env_remove(), ..status };
    let Some(run) = Prompted::new(&status, None) else { return AccountStatus::default() };
    let Ok((exit, out)) = output_within(run, std::time::Duration::from_secs(10)) else {
        return AccountStatus::default();
    };
    let email = serde_json::from_str::<serde_json::Value>(out.trim())
        .ok()
        .and_then(|v| v["email"].as_str().map(str::to_string))
        .filter(|e| !e.is_empty());
    AccountStatus { signed_in: Some(exit.success()), email }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_agent::AccountSource;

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
    fn rotation_skips_recently_exhausted_accounts_and_wraps() {
        let accounts: Vec<_> =
            ["a", "b", "c"].map(|id| Account { dir: Some(id.into()), source: AccountSource::Duolo }).into();
        assert_eq!(
            next_account(&accounts, "a", &|a| (a.id() == "b").then_some(Duration::ZERO)),
            Some(accounts[2].clone())
        );
        assert_eq!(next_account(&accounts, "c", &|_| Some(Duration::from_secs(3600))), Some(accounts[0].clone()));
        assert_eq!(next_account(&accounts, "c", &|_| Some(Duration::ZERO)), None);
        assert_eq!(next_account(&accounts[..1], "a", &|_| None), None);
    }

    /// An account whose limit was reset is switched back to when the next one runs out, within the hour.
    #[test]
    fn a_reset_account_is_switched_to_again() {
        let (_dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let claude = AgentKind("claude".into());
        engine.set_auto_switch_account(true).unwrap();
        let first = Account::default_account().id();
        let second = engine.new_account_dir(&claude).unwrap().display().to_string();
        assert_eq!(engine.ran_out(&claude, &first).map(|(a, _)| a.id()), Some(second.clone()));
        engine.limit_reset(&claude, &first);
        assert_eq!(engine.ran_out(&claude, &second).map(|(a, _)| a.id()), Some(first));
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

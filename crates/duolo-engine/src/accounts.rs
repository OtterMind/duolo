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
use duolo_core::{t, AgentKey, AgentKind, AgentRole, Settings, UserError};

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
    used: HashMap<AgentKey, Account>,
    /// 额度用完的账号，什么时候发现的。
    exhausted: HashMap<(AgentKind, String), Instant>,
    /// Distinct agent-reported limits awaiting delivery to local quota observers.
    reported_limits: Vec<(String, String)>,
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
    fn own_accounts(&self, kind: &AgentKind) -> PathBuf {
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
        self.accounts.chosen.insert(kind.0.clone(), id.to_string());
        self.accounts.exhausted.remove(&(kind.clone(), id.to_string()));
        self.save_account_settings();
        Ok(())
    }

    pub fn auto_switch_account(&self) -> Option<bool> {
        Some(self.accounts.auto_switch)
    }

    pub fn set_auto_switch_account(&mut self, on: bool) {
        self.accounts.auto_switch = on;
        self.save_account_settings();
    }

    pub fn fresh_session_on_switch(&self) -> bool {
        self.accounts.fresh_session
    }

    /// 换账号时上下文太大就开新会话；关掉时总是接回原来的会话。
    pub fn set_fresh_session_on_switch(&mut self, on: bool) {
        self.accounts.fresh_session = on;
        self.save_account_settings();
    }

    fn save_account_settings(&self) {
        let file = self.paths.settings_file();
        if let Ok(mut settings) = Settings::load(&file) {
            settings.accounts.clone_from(&self.accounts.chosen);
            settings.auto_switch_account = Some(self.accounts.auto_switch);
            settings.fresh_session_on_switch = Some(self.accounts.fresh_session);
            let _ = settings.save(&file);
        }
    }

    /// 新账号的文件夹（建好、对话记录链接好），在里面登录。登录没成功时用 [`Engine::remove_account`] 删掉。
    pub fn new_account_dir(&self, kind: &AgentKind) -> Result<PathBuf> {
        let plugin = self.agents.get(kind)?;
        if plugin.account_env().is_none() {
            return Err(UserError::AccountNotFound.into());
        }
        // 按添加的先后排序。
        let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
        let dir = self.own_accounts(kind).join(format!("{millis:015}"));
        plugin.prepare_account(&dir)?;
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
        if self.accounts.chosen.get(&kind.0).map(String::as_str) == Some(id) {
            self.accounts.chosen.remove(&kind.0);
            self.save_account_settings();
        }
        Ok(())
    }

    /// 启动前定下这个 Agent 用哪个账号。
    pub(crate) fn use_account(&mut self, key: AgentKey) {
        let Ok(kind) = self.plugin_of(key).map(|p| p.kind()) else { return };
        let account = self.chosen_account(&kind);
        self.accounts.used.insert(key, account);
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
        let limit = (kind.0.clone(), used.clone());
        if self.accounts.reported_limits.len() < 256 && !self.accounts.reported_limits.contains(&limit) {
            self.accounts.reported_limits.push(limit);
        }
        if !self.accounts.auto_switch {
            return;
        }
        self.accounts.exhausted.insert((kind.clone(), used.clone()), Instant::now());
        let Ok(accounts) = self.accounts_of(&kind) else { return };
        let exhausted_for = |a: &Account| self.accounts.exhausted.get(&(kind.clone(), a.id())).map(Instant::elapsed);
        let Some(next) = next_account(&accounts, &used, &exhausted_for) else { return };
        // 别的任务已经换过了（选的已经不是用完的那个）就跟着它，不再往后换。
        if self.chosen_account(&kind).id() == used {
            self.accounts.chosen.insert(kind.0.clone(), next.id());
            self.save_account_settings();
        }
        let large = if self.accounts.fresh_session { self.large_context(key) } else { None };
        self.stop_agent(key);
        if let Some(context) = large {
            match self.fresh_session(key, context) {
                Ok(_) => return,
                Err(err) => eprintln!("fresh session after switching accounts: {err:#}"),
            }
        }
        if self.spawn(key, false).is_ok() {
            self.queue_message(key, t("account.continue"));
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

/// 一个账号登录了没有、登录的是谁。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountStatus {
    /// 不知道（插件没有查登录的命令、查不出来）时为 None。
    pub signed_in: Option<bool>,
    /// 查登录的命令输出 JSON、里面有 `email` 时。
    pub email: Option<String>,
}

/// 查一个账号的登录状态。要一小会儿，不要拿着引擎的锁调用。
pub fn account_status(agents: &Registry, kind: &AgentKind, account: &Account) -> AccountStatus {
    let Some(status) = agents.get(kind).ok().and_then(|p| p.account_status_of(account)) else {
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
}

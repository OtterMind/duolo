//! The agents' accounts and their usage, one reading for the desktop's settings and for phones
//! (docs/design/mobile-notify-accounts-review.md, section 2). Sign-ins are read from each agent and usage asked of the
//! provider: seconds, so never under the engine lock.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use duolo_core::settings::AccountNote;
use duolo_core::wire::{AccountOverview, AccountsOverview, AgentAccounts, ExtraUsageOverview, UsageWindowOverview};
use duolo_core::AgentKind;
use duolo_engine::usage::AccountUsage;
use duolo_engine::{Account, AccountList, AccountStatus, UsageWindow};

use crate::view::{self, ExtraUsageView, UsageView};
use crate::HostState;

/// The sign-in of each of `accounts`, asked of all at once (each reads the keychain or runs the agent).
pub fn statuses(agents: &duolo_engine::Registry, kind: &AgentKind, list: &AccountList) -> Vec<AccountStatus> {
    std::thread::scope(|scope| {
        let running: Vec<_> = list
            .accounts
            .iter()
            .map(|account| scope.spawn(|| duolo_engine::account_status(agents, kind, account, &list.set)))
            .collect();
        running.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// Spends one of an account's usage-limit resets (`id` as the desktop knows it, or as phones do when `token`): what it
/// did, `reset`, `nothingToReset` or `noCredit`. Takes seconds: the engine is let go before asking the provider.
pub fn reset_usage_limit(host: &HostState, kind: &AgentKind, id: &str, token: bool) -> Result<&'static str> {
    use duolo_core::UserError;
    use duolo_engine::usage::ResetProblem;
    let target = host.engine().usage_target_of(kind, id, token).ok_or(UserError::AccountNotFound)?;
    match host.usage.reset(&target) {
        Ok(duolo_engine::usage::ResetOutcome::Reset { .. }) => {
            duolo_engine::ops::limit_reset(&host.engine, kind, &target.account_id());
            Ok("reset")
        }
        Ok(duolo_engine::usage::ResetOutcome::NothingToReset) => Ok("nothingToReset"),
        Ok(duolo_engine::usage::ResetOutcome::NoCredit) => Ok("noCredit"),
        Err(ResetProblem::NotOffered) => Err(UserError::UsageResetNotOffered.into()),
        Err(ResetProblem::SignedOut) => Err(UserError::UsageResetSignedOut.into()),
        Err(ResetProblem::Failed) => Err(UserError::UsageResetFailed.into()),
    }
}

/// What was known of an account's usage when an agent was opened to use one of its resets, by agent and account.
pub type OpenResets = Mutex<HashMap<(AgentKind, String), AccountUsage>>;

/// An agent opens for the user to use one of the account's resets there. Its usage is read in the background meanwhile,
/// so how it was is noted now, for [`limit_reset_used`].
pub fn limit_reset_opened(host: &HostState, kind: &AgentKind, id: &str) {
    let Some(target) = host.engine().usage_target_of(kind, id, false) else { return };
    let mut resets = host.resets.lock().unwrap_or_else(|p| p.into_inner());
    resets.insert((kind.clone(), id.to_string()), host.usage.cached(&target));
}

/// The agent opened for a reset ([`limit_reset_opened`]) is done, or was interrupted: whether a credit was spent or
/// usage returned meanwhile. What waits for the account then goes on.
pub fn limit_reset_used(host: &HostState, kind: &AgentKind, id: &str) -> Result<bool> {
    use duolo_core::UserError;
    let target = host.engine().usage_target_of(kind, id, false).ok_or(UserError::AccountNotFound)?;
    let opened = host.resets.lock().unwrap_or_else(|p| p.into_inner()).remove(&(kind.clone(), id.to_string()));
    let Some(before) = opened else { return Ok(false) };
    let usage = host.usage.force(&target);
    if usage.problem.is_some() {
        return Ok(false);
    }
    let changed = spent(before.reset_credits, usage.reset_credits) || fell(&before.windows, &usage.windows);
    let available = !usage.windows.is_empty() && usage.windows.iter().all(|w| w.percent < 100.0);
    // Closed without using one: what waits keeps its wait, rather than being refused again.
    if available && changed {
        duolo_engine::ops::limit_reset(&host.engine, kind, id);
    }
    Ok(changed)
}

/// Whether usage returned in a window between two readings: within a window it only grows, and one that is gone hasn't
/// started again. Says so also where the number of resets isn't known, which is asked for only once a limit is used up.
fn fell(before: &[UsageWindow], after: &[UsageWindow]) -> bool {
    let now = |w: &UsageWindow| after.iter().find(|a| (a.minutes, &a.model) == (w.minutes, &w.model));
    !after.is_empty() && before.iter().any(|w| now(w).map_or(0.0, |now| now.percent) < w.percent)
}

/// Whether a reset was used between two readings. A count that couldn't be read says nothing.
fn spent(before: Option<u32>, after: Option<u32>) -> bool {
    before.zip(after).is_some_and(|(before, after)| after < before)
}

/// An agent's accounts and whether each is signed in (settings → AI accounts).
pub fn agent_accounts(host: &HostState, kind: &AgentKind) -> Result<Vec<view::AccountView>> {
    let (agents, reader) = {
        let engine = host.engine();
        (engine.agents().clone(), engine.account_reader(kind)?)
    };
    let list = reader.read();
    let statuses = statuses(&agents, kind, &list);
    let engine = host.engine();
    let chosen = list.chosen(engine.chosen_account_id(kind));
    let views = list.accounts.iter().zip(statuses).zip(given(&engine, kind, &list));
    Ok(views.map(|((a, s), given)| view::AccountView::new(a, s, &chosen, given)).collect())
}

/// Match the current notes with the numbers from the same scan as the displayed accounts.
fn given(engine: &duolo_engine::Engine, kind: &AgentKind, list: &AccountList) -> Vec<(usize, AccountNote)> {
    list.accounts.iter().map(Account::id).map(|id| (list.number(&id), engine.account_note(kind, &id))).collect()
}

/// The credential store for what the user saved for reading accounts' usage. Which ones there are is noted with the
/// account ([`AccountNote::usage_keys`]), so the store isn't touched for an account without any.
#[derive(Debug, Clone)]
pub struct UsageKeyStore(pub Arc<dyn duolo_plugin_host::secrets::Secrets>);

impl Default for UsageKeyStore {
    fn default() -> Self {
        Self(Arc::new(duolo_plugin_host::secrets::Keychain::for_accounts()))
    }
}

impl UsageKeyStore {
    fn key(account: &str, name: &str) -> String {
        format!("{account}/{name}")
    }
}

impl duolo_engine::usage::UsageKeys for UsageKeyStore {
    fn get(&self, agent: &str, account: &str, name: &str) -> Result<Option<String>> {
        self.0.get(agent, &Self::key(account, name))
    }
}

/// Saves (or, with none, deletes) values for reading an account's usage, by the variable its usage source knows them by.
/// The credential store may ask the user first: never under the engine lock.
pub fn set_usage_keys(
    host: &HostState,
    kind: &AgentKind,
    id: &str,
    keys: BTreeMap<String, Option<String>>,
) -> Result<()> {
    use duolo_core::UserError;
    let target = host.engine().usage_target_of(kind, id, false).ok_or(UserError::AccountNotFound)?;
    anyhow::ensure!(keys.keys().all(|name| target.takes_key(name)), "not a value this agent's usage is read with");
    let (mut saved, mut cleared, mut failed) = (Vec::new(), Vec::new(), None);
    for (name, value) in keys {
        // They go into headers: one copied over several lines is joined.
        let value = value.map(|v| v.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|v| !v.is_empty());
        let key = UsageKeyStore::key(id, &name);
        let done = match &value {
            Some(value) => host.usage_keys.0.set(&kind.0, &key, value),
            None => host.usage_keys.0.delete(&kind.0, &key),
        };
        match done {
            Ok(()) if value.is_some() => saved.push(name),
            Ok(()) => cleared.push(name),
            Err(err) => failed = Some(err),
        }
    }
    // What went in is noted even when another didn't.
    duolo_engine::ops::change_accounts(&host.engine, kind, |engine, all| {
        engine.note_usage_keys(kind, id, &saved, &cleared, all)
    })?;
    host.usage.forget(&target);
    match failed {
        Some(err) => Err(UserError::CredentialStoreFailed { detail: err.to_string() }.into()),
        None => Ok(()),
    }
}

/// Removes an account, and what was saved for reading its usage when its folder goes with it.
pub fn remove_account(host: &HostState, kind: &AgentKind, id: &str) -> Result<()> {
    let names = host.engine().account_note(kind, id).usage_keys;
    duolo_engine::ops::remove_account(&host.engine, kind, id)?;
    // One only taken off the list can be brought back: its note stays, and so do they.
    if host.engine().account_note(kind, id).removed {
        return Ok(());
    }
    for name in names {
        if let Err(err) = host.usage_keys.0.delete(&kind.0, &UsageKeyStore::key(id, &name)) {
            eprintln!("cannot delete the saved {name} of a removed {} account: {err}", kind.0);
        }
    }
    Ok(())
}

/// What phones last heard of each account's sign-in, by agent and account: a quick answer says the same until it is
/// checked again.
pub type KnownStatuses = Mutex<HashMap<(String, String), AccountStatus>>;

/// The accounts of every agent that can have more than one, for a phone. `checked`: wait for the sign-ins and usage
/// (`force` asks the provider again even when it was asked a moment ago); otherwise what is known now, at once.
/// Which account is chosen, the switch and `at` are read together once the slow part is done, so a phone keeping the
/// latest by `at` never takes back a choice made meanwhile (docs/design/mobile-architecture-rules.md, rule 5).
pub fn phone_accounts(host: &HostState, force: bool, checked: bool, known: &KnownStatuses) -> AccountsOverview {
    crate::phone::look_up_agents(host);
    let (registry, agents) = {
        let engine = host.engine();
        let kinds: Vec<AgentKind> = engine
            .available_agents()
            .iter()
            .filter(|p| p.known_installed() && p.account_env().is_some())
            .map(|p| AgentKind(p.id().to_string()))
            .collect();
        let agents: Vec<_> = kinds
            .into_iter()
            .filter_map(|kind| Some((crate::phone::agent_option(&engine, &kind), engine.account_reader(&kind).ok()?)))
            .collect();
        (engine.agents().clone(), agents)
    };
    let read: Vec<_> = agents
        .into_iter()
        .map(|(option, reader)| {
            let kind = AgentKind(option.kind.clone());
            let list = reader.read();
            let targets = reader.usage_targets(&list);
            let statuses = if checked {
                let statuses = statuses(&registry, &kind, &list);
                let mut known = known.lock().unwrap_or_else(|p| p.into_inner());
                for (account, status) in list.accounts.iter().zip(&statuses) {
                    known.insert((kind.0.clone(), account.id()), status.clone());
                }
                statuses
            } else {
                let known = known.lock().unwrap_or_else(|p| p.into_inner());
                list.accounts
                    .iter()
                    .map(|a| known.get(&(kind.0.clone(), a.id())).cloned().unwrap_or_default())
                    .collect()
            };
            // Usage targets follow the accounts' order; none when the agent's usage can't be read.
            let usage: Vec<UsageView> = if checked {
                host.usage.all(&targets, force)
            } else {
                targets.iter().map(|t| host.usage.cached(t)).collect()
            }
            .into_iter()
            .map(UsageView::new)
            .zip(&targets)
            // Phones offer to spend what is counted here, which this computer must be able to do itself.
            .map(|(usage, target)| UsageView {
                reset_credits: usage.reset_credits.filter(|_| target.offers_reset()),
                ..usage
            })
            .collect();
            (kind, option, list, !targets.is_empty(), statuses, usage)
        })
        .collect();
    let mut engine = host.engine();
    let agents = read
        .into_iter()
        .map(|(kind, option, list, has_usage, statuses, usage)| {
            let chosen = list.chosen(engine.chosen_account_id(&kind));
            let states = engine.account_states(&kind);
            let given = given(&engine, &kind, &list);
            let accounts = list
                .accounts
                .iter()
                .zip(statuses)
                .zip(given)
                .map(|((account, status), given)| {
                    let id = account.id();
                    let usage = usage.iter().find(|u| u.account == id);
                    let (in_use, exhausted_at) = states.get(&id).copied().unwrap_or_default();
                    let view = view::AccountView::new(account, status, &chosen, given);
                    phone_account(view, usage, in_use, exhausted_at)
                })
                .collect();
            AgentAccounts { agent: option, usage: has_usage, accounts }
        })
        .collect();
    let auto_switch = engine.auto_switch_account().unwrap_or(true);
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    AccountsOverview { at, auto_switch, agents, request: None, checked }
}

/// One account as phones see it: its folder only as a hash, times in milliseconds.
fn phone_account(
    view: view::AccountView,
    usage: Option<&UsageView>,
    in_use: u32,
    exhausted_at: Option<u64>,
) -> AccountOverview {
    let email = if view.email.is_empty() { usage.map(|u| u.email.clone()).unwrap_or_default() } else { view.email };
    AccountOverview {
        id: duolo_engine::account_token(&view.id),
        source: view.source,
        name: view.name,
        number: Some(view.number as u32),
        paused: view.paused,
        email,
        signed_in: view.signed_in,
        chosen: view.chosen,
        in_use,
        exhausted_at,
        plan: usage.and_then(|u| u.plan.clone()),
        windows: usage
            .map(|u| {
                u.windows
                    .iter()
                    .map(|w| UsageWindowOverview {
                        minutes: w.minutes,
                        model: w.model.clone(),
                        percent: w.percent,
                        resets_at: w.resets_at.map(|s| s * 1000),
                        level: w.level.to_string(),
                        runs_out_at: w.runs_out_at.map(|s| s * 1000),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        extra: usage.and_then(|u| u.extra.as_ref()).map(|extra| match extra {
            ExtraUsageView::Spend { currency, spent, limit } => {
                ExtraUsageOverview::Spend { currency: currency.clone(), spent: *spent, limit: *limit }
            }
            ExtraUsageView::Credits { balance, unlimited } => {
                ExtraUsageOverview::Credits { balance: *balance, unlimited: *unlimited }
            }
            ExtraUsageView::Balance { currency, balance } => {
                ExtraUsageOverview::Balance { currency: currency.clone(), balance: *balance }
            }
        }),
        reset_credits: usage.and_then(|u| u.reset_credits),
        renews_at: usage.and_then(|u| u.renews_at).map(|s| s * 1000),
        checked_at: usage.and_then(|u| u.checked_at).map(|s| s * 1000),
        problem: usage.and_then(|u| u.problem).map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{AccountView, UsageWindowView};

    fn usage(extra: Option<ExtraUsageView>, renews_at: Option<u64>) -> UsageView {
        UsageView {
            agent: "codex".into(),
            account: String::new(),
            source: "default".into(),
            name: String::new(),
            email: "a@example.com".into(),
            plan: Some("Plus".into()),
            renews_at,
            windows: vec![UsageWindowView {
                minutes: 10080,
                model: None,
                percent: 61.5,
                resets_at: Some(1_796_126_400),
                level: "normal",
                runs_out_at: Some(1_796_000_000),
            }],
            extra,
            reset_credits: Some(2),
            checked_at: Some(1_795_369_900),
            problem: None,
        }
    }

    fn account() -> AccountView {
        AccountView {
            id: String::new(),
            source: "default".into(),
            email: String::new(),
            signed_in: Some(true),
            chosen: true,
            name: "Work".into(),
            paused: true,
            number: 2,
            usage_keys: Vec::new(),
        }
    }

    /// A credential store as slow as the system's, refusing one name.
    #[derive(Debug, Default)]
    struct SlowSecrets(duolo_plugin_host::secrets::MemorySecrets);

    impl duolo_plugin_host::secrets::Secrets for SlowSecrets {
        fn get(&self, agent: &str, key: &str) -> Result<Option<String>> {
            let _ = duolo_core::process::command("slow");
            self.0.get(agent, key)
        }
        fn set(&self, agent: &str, key: &str, value: &str) -> Result<()> {
            let _ = duolo_core::process::command("slow");
            anyhow::ensure!(!key.ends_with("/MINIMAX_GROUP_ID"), "locked");
            self.0.set(agent, key, value)
        }
        fn delete(&self, agent: &str, key: &str) -> Result<()> {
            let _ = duolo_core::process::command("slow");
            self.0.delete(agent, key)
        }
        fn legacy_get(&self, _: &str, _: &str) -> Result<Option<String>> {
            Ok(None)
        }
        fn legacy_delete(&self, _: &str, _: &str) -> Result<()> {
            Ok(())
        }
    }

    fn host() -> (tempfile::TempDir, HostState, UsageKeyStore) {
        let dir = tempfile::tempdir().unwrap();
        let engine = duolo_engine::Engine::open(duolo_core::Paths::at(dir.path().join(".duolo"))).unwrap();
        let mut host = HostState::new(engine);
        let store = UsageKeyStore(Arc::new(SlowSecrets::default()));
        host.usage_keys = store.clone();
        host.usage = duolo_engine::usage::UsageCache::with_keys(Arc::new(store.clone()));
        (dir, host, store)
    }

    fn keys(list: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
        list.iter().map(|(name, value)| (name.to_string(), value.map(str::to_string))).collect()
    }

    #[test]
    fn what_usage_is_read_with_is_kept_in_the_credential_store_and_only_named_in_the_settings() {
        use duolo_engine::usage::UsageKeys;
        let (dir, host, store) = host();
        let minimax = AgentKind("minimax".into());
        let names = || host.engine().account_note(&minimax, "").usage_keys;
        let before = duolo_engine::held::slow_calls();

        let both = keys(&[("MINIMAX_API_KEY", Some(" sk-secret\n")), ("MINIMAX_COOKIE", Some("a=1;\n b=2"))]);
        set_usage_keys(&host, &minimax, "", both).unwrap();
        assert_eq!(names(), ["MINIMAX_API_KEY", "MINIMAX_COOKIE"]);
        assert_eq!(store.get("minimax", "", "MINIMAX_API_KEY").unwrap().as_deref(), Some("sk-secret"));
        assert_eq!(store.get("minimax", "", "MINIMAX_COOKIE").unwrap().as_deref(), Some("a=1; b=2"));
        let settings = std::fs::read_to_string(dir.path().join(".duolo/settings.json")).unwrap();
        assert!(settings.contains("MINIMAX_API_KEY") && !settings.contains("sk-secret"));

        // One refused: the others are still noted as they are now.
        let some = keys(&[("MINIMAX_API_KEY", None), ("MINIMAX_GROUP_ID", Some("7"))]);
        let err = set_usage_keys(&host, &minimax, "", some).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(duolo_core::UserError::CredentialStoreFailed { .. })), "{err}");
        assert_eq!(names(), ["MINIMAX_COOKIE"]);
        assert_eq!(store.get("minimax", "", "MINIMAX_API_KEY").unwrap(), None);

        assert!(set_usage_keys(&host, &minimax, "", keys(&[("PATH", Some("x"))])).is_err(), "not one it declares");
        assert_eq!(duolo_engine::held::slow_calls(), before, "the store was used under the engine's lock");
    }

    #[test]
    fn using_the_last_reset_counts() {
        assert!(spent(Some(2), Some(1)) && spent(Some(1), Some(0)));
        assert!(!spent(Some(1), Some(1)) && !spent(None, Some(1)) && !spent(Some(1), None), "not known is not used");
    }

    /// Before a limit is used up the number of resets isn't known, and the reading may be from before it was.
    #[test]
    fn a_reset_shows_in_the_usage_that_returned() {
        let window = |minutes, percent| UsageWindow { minutes, percent, resets_at: None, model: None };
        let opus = |percent| UsageWindow { model: Some("Opus".into()), ..window(10080, percent) };
        let before = [window(300, 50.0), window(10080, 30.0), opus(20.0)];
        assert!(fell(&before, &[window(300, 0.0), window(10080, 30.0), opus(20.0)]));
        assert!(fell(&before, &[window(10080, 30.0), opus(20.0)]), "the 5 hours haven't started again");
        // Another one is still used up.
        assert!(fell(&[window(300, 100.0), window(10080, 100.0)], &[window(300, 0.0), window(10080, 100.0)]));
        assert!(!fell(&before, &before) && !fell(&before, &[window(300, 51.0), window(10080, 30.0), opus(20.5)]));
        assert!(!fell(&before, &[]) && !fell(&[], &before), "nothing to compare");
    }

    /// What was known as the agent opened is compared with, once, not what a reading in the background found since.
    #[test]
    fn a_reset_is_told_from_how_the_usage_was_when_the_agent_opened() {
        let (_dir, host, _store) = host();
        let claude = AgentKind("claude".into());
        let noted = || host.resets.lock().unwrap().len();
        limit_reset_opened(&host, &claude, "/gone");
        assert_eq!(noted(), 0);
        limit_reset_opened(&host, &claude, "");
        limit_reset_opened(&host, &claude, "");
        assert_eq!(noted(), 1);
        assert!(limit_reset_used(&host, &claude, "/gone").is_err());
        assert_eq!(noted(), 1, "another account's");
    }

    #[test]
    fn removing_an_account_deletes_what_was_saved_for_it() {
        use duolo_engine::usage::UsageKeys;
        let (_dir, host, store) = host();
        let opencode = AgentKind("opencode".into());
        let folder = host.engine().new_account_dir(&opencode).unwrap();
        std::fs::create_dir_all(folder.join("opencode")).unwrap();
        std::fs::write(folder.join("opencode/auth.json"), r#"{"opencode-go":{"type":"api","key":"k"}}"#).unwrap();
        let id = folder.to_string_lossy().into_owned();
        for account in ["", id.as_str()] {
            set_usage_keys(&host, &opencode, account, keys(&[("OPENCODE_API_KEY", Some("mine"))])).unwrap();
        }
        let before = duolo_engine::held::slow_calls();
        remove_account(&host, &opencode, &id).unwrap();
        assert_eq!(duolo_engine::held::slow_calls(), before, "the store was used under the engine's lock");
        assert_eq!(store.get("opencode", &id, "OPENCODE_API_KEY").unwrap(), None);
        assert_eq!(store.get("opencode", "", "OPENCODE_API_KEY").unwrap().as_deref(), Some("mine"), "another's stays");
    }

    #[test]
    fn phones_get_times_in_milliseconds_and_every_kind_of_extra_usage() {
        let balance = ExtraUsageView::Balance { currency: "CNY".into(), balance: 42.5 };
        let phone = phone_account(account(), Some(&usage(Some(balance), Some(1_797_753_600))), 1, None);
        assert_eq!(phone.email, "a@example.com", "the usage's email when the sign-in has none");
        assert_eq!((phone.name.as_str(), phone.number, phone.paused), ("Work", Some(2), true));
        assert_eq!(phone.renews_at, Some(1_797_753_600_000));
        assert_eq!(phone.checked_at, Some(1_795_369_900_000));
        assert_eq!(phone.windows[0].resets_at, Some(1_796_126_400_000));
        assert_eq!(phone.windows[0].runs_out_at, Some(1_796_000_000_000));
        assert_eq!(phone.extra, Some(ExtraUsageOverview::Balance { currency: "CNY".into(), balance: 42.5 }));

        let spend = ExtraUsageView::Spend { currency: "USD".into(), spent: 12.5, limit: Some(50.0) };
        let phone = phone_account(account(), Some(&usage(Some(spend), None)), 0, None);
        assert_eq!(phone.renews_at, None);
        assert_eq!(
            phone.extra,
            Some(ExtraUsageOverview::Spend { currency: "USD".into(), spent: 12.5, limit: Some(50.0) })
        );

        let phone = phone_account(account(), None, 0, None);
        assert!(
            phone.windows.is_empty()
                && phone.extra.is_none()
                && phone.renews_at.is_none()
                && phone.checked_at.is_none()
        );
    }
}

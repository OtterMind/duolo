//! The agents' accounts and their usage, one reading for the desktop's settings and for phones
//! (docs/design/mobile-notify-accounts-review.md, section 2). Sign-ins are read from each agent and usage asked of the
//! provider: seconds, so never under the engine lock.

use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::Result;
use duolo_core::wire::{AccountOverview, AccountsOverview, AgentAccounts, ExtraUsageOverview, UsageWindowOverview};
use duolo_core::AgentKind;
use duolo_engine::{Account, AccountStatus};

use crate::view::{self, ExtraUsageView, UsageView};
use crate::HostState;

/// The sign-in of each of `accounts`, asked of all at once (each reads the keychain or runs the agent).
pub fn statuses(agents: &duolo_engine::Registry, kind: &AgentKind, accounts: &[Account]) -> Vec<AccountStatus> {
    std::thread::scope(|scope| {
        let running: Vec<_> = accounts
            .iter()
            .map(|account| scope.spawn(|| duolo_engine::account_status(agents, kind, account)))
            .collect();
        running.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// An agent's accounts and whether each is signed in (settings → AI accounts).
/// Spends one of an account's usage-limit resets (`id` as the desktop knows it, or as phones do when `token`): what it
/// did, `reset`, `nothingToReset` or `noCredit`. Takes seconds: the engine is let go before asking the provider.
pub fn reset_usage_limit(host: &HostState, kind: &AgentKind, id: &str, token: bool) -> Result<&'static str> {
    use duolo_core::UserError;
    use duolo_engine::usage::ResetProblem;
    let target = host.engine().usage_target_of(kind, id, token).ok_or(UserError::AccountNotFound)?;
    match host.usage.reset(&target) {
        Ok(duolo_engine::usage::ResetOutcome::Reset { .. }) => {
            host.engine().limit_reset(kind, &target.account_id());
            Ok("reset")
        }
        Ok(duolo_engine::usage::ResetOutcome::NothingToReset) => Ok("nothingToReset"),
        Ok(duolo_engine::usage::ResetOutcome::NoCredit) => Ok("noCredit"),
        Err(ResetProblem::NotOffered) => Err(UserError::UsageResetNotOffered.into()),
        Err(ResetProblem::SignedOut) => Err(UserError::UsageResetSignedOut.into()),
        Err(ResetProblem::Failed) => Err(UserError::UsageResetFailed.into()),
    }
}

pub fn agent_accounts(host: &HostState, kind: &AgentKind) -> Result<Vec<view::AccountView>> {
    let (agents, accounts, chosen) = {
        let engine = host.engine();
        (engine.agents().clone(), engine.accounts_of(kind)?, engine.chosen_account(kind).id())
    };
    let statuses = statuses(&agents, kind, &accounts);
    Ok(accounts.iter().zip(statuses).map(|(a, s)| view::AccountView::new(a, s, &chosen)).collect())
}

/// What phones last heard of each account's sign-in, by agent and account: a quick answer says the same until it is
/// checked again.
pub type KnownStatuses = Mutex<HashMap<(String, String), AccountStatus>>;

/// The accounts of every agent that can have more than one, for a phone. `checked`: wait for the sign-ins and usage
/// (`force` asks the provider again even when it was asked a moment ago); otherwise what is known now, at once.
/// Which account is chosen, the switch and `at` are read together once the slow part is done, so a phone keeping the
/// latest by `at` never takes back a choice made meanwhile (docs/design/mobile-architecture-rules.md, rule 5).
pub fn phone_accounts(host: &HostState, force: bool, checked: bool, known: &KnownStatuses) -> AccountsOverview {
    struct Agent {
        option: duolo_core::wire::AgentOption,
        accounts: Vec<Account>,
        targets: Vec<duolo_engine::usage::UsageTarget>,
    }
    crate::phone::look_up_agents(host);
    let (registry, agents) = {
        let engine = host.engine();
        let kinds: Vec<AgentKind> = engine
            .available_agents()
            .iter()
            .filter(|p| p.known_installed() && p.account_env().is_some())
            .map(|p| AgentKind(p.id().to_string()))
            .collect();
        let agents: Vec<Agent> = kinds
            .into_iter()
            .map(|kind| Agent {
                option: crate::phone::agent_option(&engine, &kind),
                accounts: engine.accounts_of(&kind).unwrap_or_default(),
                targets: engine.usage_targets(&kind),
            })
            .collect();
        (engine.agents().clone(), agents)
    };
    let read: Vec<_> = agents
        .into_iter()
        .map(|agent| {
            let kind = AgentKind(agent.option.kind.clone());
            let statuses = if checked {
                let statuses = statuses(&registry, &kind, &agent.accounts);
                let mut known = known.lock().unwrap_or_else(|p| p.into_inner());
                for (account, status) in agent.accounts.iter().zip(&statuses) {
                    known.insert((kind.0.clone(), account.id()), status.clone());
                }
                statuses
            } else {
                let known = known.lock().unwrap_or_else(|p| p.into_inner());
                agent
                    .accounts
                    .iter()
                    .map(|a| known.get(&(kind.0.clone(), a.id())).cloned().unwrap_or_default())
                    .collect()
            };
            // Usage targets follow the accounts' order; none when the agent's usage can't be read.
            let usage: Vec<UsageView> = if checked {
                host.usage.all(&agent.targets, force)
            } else {
                agent.targets.iter().map(|t| host.usage.cached(t)).collect()
            }
            .into_iter()
            .map(UsageView::new)
            .collect();
            (kind, agent, statuses, usage)
        })
        .collect();
    let mut engine = host.engine();
    let agents = read
        .into_iter()
        .map(|(kind, agent, statuses, usage)| {
            let chosen = engine.chosen_account(&kind).id();
            let states = engine.account_states(&kind);
            let accounts = agent
                .accounts
                .iter()
                .zip(statuses)
                .map(|(account, status)| {
                    let id = account.id();
                    let usage = usage.iter().find(|u| u.account == id);
                    let (in_use, exhausted_at) = states.get(&id).copied().unwrap_or_default();
                    let view = view::AccountView::new(account, status, &chosen);
                    phone_account(view, usage, in_use, exhausted_at)
                })
                .collect();
            AgentAccounts { agent: agent.option, usage: !agent.targets.is_empty(), accounts }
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
        }
    }

    #[test]
    fn phones_get_times_in_milliseconds_and_every_kind_of_extra_usage() {
        let balance = ExtraUsageView::Balance { currency: "CNY".into(), balance: 42.5 };
        let phone = phone_account(account(), Some(&usage(Some(balance), Some(1_797_753_600))), 1, None);
        assert_eq!(phone.email, "a@example.com", "the usage's email when the sign-in has none");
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

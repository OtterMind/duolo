//! Agents waiting out a usage limit (`duolo_engine::QuotaWait`) go on once their accounts' usage is back
//! (docs/design/task-accounts.md), and a failed turn that doesn't say why has its account's usage read, to tell whether
//! it ran out ([`check_failures`]). Usage is read here, outside the engine's lock: a read may take seconds.

use duolo_engine::usage::{AccountUsage, UsageTarget};
use duolo_engine::{Account, LimitCheck, Next, QuotaWait, WaitStep as Step};

use crate::HostState;

/// The shortest wait before going on when usage looks back: an account that ran out may still read below its limits
/// (a limit its usage doesn't show). Doubles with each time it ran out again right away, up to [`LONGEST_WAIT`].
const SHORTEST_WAIT: u64 = 5 * 60;
const LONGEST_WAIT: u64 = 60 * 60;
/// How long to wait when no account's usage can be read since the wait started.
const UNKNOWN_WAIT: u64 = 60 * 60;

/// When each account is back, read from its usage (`reads`: None when it can't be read): the windows at their
/// limit are back when the last of them resets. None when unknown or not at a limit.
fn back_at(usage: &AccountUsage) -> Option<u64> {
    let full: Vec<Option<u64>> = usage.windows.iter().filter(|w| w.percent >= 100.0).map(|w| w.resets_at).collect();
    if full.is_empty() {
        return None;
    }
    full.into_iter().collect::<Option<Vec<u64>>>()?.into_iter().max()
}

/// Whether usage read after the wait started is below every limit.
fn free(usage: &AccountUsage, since: u64) -> bool {
    usage.checked_at.is_some_and(|at| at > since) && usage.windows.iter().all(|w| w.percent < 100.0)
}

/// What the usage read for the accounts of `wait` says to do. `untold`: the one to go on with when none can be read for
/// long.
fn step(wait: &QuotaWait, reads: &[(Account, Option<AccountUsage>)], untold: Option<Account>, now: u64) -> Step {
    let until = reads.iter().filter_map(|(_, usage)| usage.as_ref().and_then(back_at)).min();
    let waited = now.saturating_sub(wait.since);
    let shortest = (SHORTEST_WAIT << wait.tries.min(4)).min(LONGEST_WAIT);
    if waited >= shortest {
        if let Some((account, _)) = reads.iter().find(|(_, usage)| usage.as_ref().is_some_and(|u| free(u, wait.since)))
        {
            return Step::GoOn(account.clone());
        }
    }
    // Only what was read since it started says anything about now: a read failing ever since leaves the cache's old one.
    let read =
        reads.iter().any(|(_, usage)| usage.as_ref().is_some_and(|u| u.checked_at.is_some_and(|at| at > wait.since)));
    if !read && waited >= UNKNOWN_WAIT.max(shortest) {
        if let Some(account) = untold {
            return Step::GoOn(account);
        }
    }
    Step::Wait { until }
}

/// Only the windows that count for turns on `model`; all of them when it isn't known.
fn for_model(mut usage: AccountUsage, target: &UsageTarget, model: &str) -> AccountUsage {
    usage.windows.retain(|w| target.limits(w, model));
    usage
}

/// What `usage`, read after a turn failed, says: when it is back if it ran out, None if it didn't or can't be read (an
/// older reading says nothing of this turn).
fn ran_out(usage: &AccountUsage) -> Option<Option<u64>> {
    let full = usage.windows.iter().any(|w| w.percent >= 100.0);
    (usage.problem.is_none() && full).then(|| back_at(usage))
}

/// Reads the usage of the accounts whose turns failed without saying why, and has those that ran out switched or
/// wait. Called from the automation loop.
pub fn check_failures(host: &HostState) {
    let checks: Vec<(LimitCheck, Option<UsageTarget>)> = {
        let engine = host.engine();
        let target = |check: &LimitCheck| engine.account_usage_target(&check.kind, check.account.clone());
        engine.limit_checks().into_iter().map(|check| (check.clone(), target(&check))).collect()
    };
    for (check, target) in checks {
        let read = target.map(|target| for_model(host.usage.force(&target), &target, &check.model));
        let ran_out = read.as_ref().and_then(ran_out);
        if ran_out.is_some() {
            duolo_engine::ops::find_to_restart(&host.engine, check.key);
        }
        host.engine().limit_checked(&check, ran_out);
    }
}

/// Checks every waiting agent against its accounts' usage. Called from the automation loop.
pub fn resume_due(host: &HostState) {
    let checks = host.engine().wait_checks();
    for check in checks {
        let wait = &check.wait;
        let (next, back) = match check.next() {
            Next::Now(account) => (Step::GoOn(account), Vec::new()),
            Next::Choose => (Step::Choose, Vec::new()),
            Next::Back(accounts) => {
                let untold = check.untold(&accounts);
                let reads = read(host, wait, accounts);
                let back = |(account, usage): &(Account, Option<AccountUsage>)| {
                    Some((account.id(), back_at(usage.as_ref()?)?))
                };
                let back = reads.iter().filter_map(back).collect();
                (step(wait, &reads, untold, duolo_core::text::now_secs()), back)
            }
        };
        if matches!(next, Step::GoOn(_)) {
            duolo_engine::ops::find_to_restart(&host.engine, wait.key);
        }
        host.engine().quota_checked(&check, &back, next);
    }
}

/// The usage of `accounts` that counts for `wait`.
fn read(host: &HostState, wait: &QuotaWait, accounts: Vec<Account>) -> Vec<(Account, Option<AccountUsage>)> {
    let targets: Vec<_> = {
        let engine = host.engine();
        let target = |a: Account| (a.clone(), engine.account_usage_target(&wait.kind, a));
        accounts.into_iter().map(target).collect()
    };
    let read: Vec<_> = targets.iter().filter_map(|(_, target)| target.clone()).collect();
    let mut usages = host.usage.all(&read, false).into_iter();
    let mut next = |target: UsageTarget| Some(for_model(usages.next()?, &target, &wait.model));
    targets.into_iter().map(|(account, target)| (account, target.and_then(&mut next))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_core::{AgentKey, AgentKind, TaskId};
    use duolo_engine::{Cause, UsageWindow};

    fn account(id: &str) -> Account {
        Account { dir: Some(id.into()), source: duolo_engine::AccountSource::Duolo }
    }

    fn untold() -> Option<Account> {
        Some(account("b"))
    }

    fn wait(tries: u32) -> QuotaWait {
        QuotaWait {
            key: AgentKey { task: TaskId(1), agent: 0 },
            kind: AgentKind("claude".into()),
            seq: 3,
            since: 1_000,
            used: "a".into(),
            cause: Cause::RanOut,
            until: None,
            model: String::new(),
            tries,
            chose: None,
            sessions: Vec::new(),
            needs_choice: false,
        }
    }

    fn usage(of: &Account, checked_at: u64, windows: &[(f64, Option<u64>)]) -> Option<AccountUsage> {
        Some(AccountUsage {
            agent: AgentKind("claude".into()),
            account: of.clone(),
            name: String::new(),
            email: None,
            plan: None,
            renews_at: None,
            windows: windows
                .iter()
                .map(|&(percent, resets_at)| UsageWindow { minutes: 300, percent, resets_at, model: None })
                .collect(),
            extra: None,
            reset_credits: None,
            checked_at: Some(checked_at),
            problem: None,
        })
    }

    #[test]
    fn waits_until_the_earliest_account_is_back_and_goes_on_with_the_free_one() {
        let (a, b) = (account("a"), account("b"));
        let reads = vec![
            (a.clone(), usage(&a, 1_100, &[(100.0, Some(9_000)), (40.0, Some(5_000))])),
            (b.clone(), usage(&b, 1_100, &[(100.0, Some(7_000)), (100.0, Some(8_000))])),
        ];
        assert_eq!(step(&wait(0), &reads, untold(), 2_000), Step::Wait { until: Some(8_000) });
        // b's windows reset: read again, it's free.
        let reads = vec![reads[0].clone(), (b.clone(), usage(&b, 8_100, &[(0.0, None)]))];
        assert_eq!(step(&wait(0), &reads, untold(), 8_200), Step::GoOn(b));
    }

    #[test]
    fn usage_that_looks_free_waits_longer_each_time_it_ran_out_again() {
        let a = account("a");
        let reads = vec![(a.clone(), usage(&a, 1_100, &[(20.0, None)]))];
        assert_eq!(step(&wait(0), &reads, untold(), 1_000 + 299), Step::Wait { until: None });
        assert_eq!(step(&wait(0), &reads, untold(), 1_000 + 300), Step::GoOn(a.clone()));
        assert_eq!(step(&wait(2), &reads, untold(), 1_000 + 1_199), Step::Wait { until: None });
        assert_eq!(step(&wait(9), &reads, untold(), 1_000 + 3_600), Step::GoOn(a.clone()));
        // Read before the wait started: it says nothing about now, and reads failing since go on after an hour.
        let old = vec![(a.clone(), usage(&a, 900, &[(20.0, None)]))];
        assert_eq!(step(&wait(0), &old, untold(), 1_000 + 3_599), Step::Wait { until: None });
        assert_eq!(step(&wait(0), &old, untold(), 1_000 + 3_600), Step::GoOn(account("b")));
    }

    #[test]
    fn a_failed_turn_ran_out_only_with_a_window_at_its_limit_just_read() {
        let a = account("a");
        let read = |windows: &[(f64, Option<u64>)]| usage(&a, 1_100, windows).unwrap();
        assert_eq!(ran_out(&read(&[(99.0, Some(9_000))])), None, "failed on something else");
        assert_eq!(ran_out(&read(&[(100.0, Some(9_000)), (40.0, None)])), Some(Some(9_000)));
        assert_eq!(ran_out(&read(&[(100.0, None)])), Some(None));
        let old =
            AccountUsage { problem: Some(duolo_engine::usage::UsageProblem::Failed), ..read(&[(100.0, Some(9_000))]) };
        assert_eq!(ran_out(&old), None);
    }

    #[test]
    fn goes_on_after_an_hour_when_usage_cant_be_read() {
        let reads = vec![(account("a"), None), (account("b"), None)];
        assert_eq!(step(&wait(0), &reads, untold(), 1_000 + 3_599), Step::Wait { until: None });
        assert_eq!(step(&wait(0), &reads, untold(), 1_000 + 3_600), Step::GoOn(account("b")));
    }
}

//! Agents waiting out a usage limit (`duolo_engine::QuotaWait`) go on once their accounts' usage is back
//! (docs/design/task-accounts.md). Usage is read here, outside the engine's lock: a read may take seconds.

use duolo_engine::usage::AccountUsage;
use duolo_engine::{Account, QuotaWait};

use crate::HostState;

/// The shortest wait before going on when usage looks back: an account that ran out may still read below its limits
/// (a limit its usage doesn't show). Doubles with each time it ran out again right away, up to [`LONGEST_WAIT`].
const SHORTEST_WAIT: u64 = 5 * 60;
const LONGEST_WAIT: u64 = 60 * 60;
/// How long to wait when no account's usage can be read since the wait started.
const UNKNOWN_WAIT: u64 = 60 * 60;

/// What to do with a waiting agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// Keep waiting; usage is back at `until` (Unix seconds) as far as known.
    Wait { until: Option<u64> },
    /// Go on, with this account when given, otherwise the one chosen now.
    GoOn(Option<Account>),
}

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

pub(crate) fn step(wait: &QuotaWait, reads: &[(Account, Option<AccountUsage>)], now: u64) -> Step {
    if wait.now {
        return Step::GoOn(None);
    }
    let until = reads.iter().filter_map(|(_, usage)| usage.as_ref().and_then(back_at)).min();
    let waited = now.saturating_sub(wait.since);
    let shortest = (SHORTEST_WAIT << wait.tries.min(4)).min(LONGEST_WAIT);
    if waited >= shortest {
        if let Some((account, _)) = reads.iter().find(|(_, usage)| usage.as_ref().is_some_and(|u| free(u, wait.since)))
        {
            return Step::GoOn(Some(account.clone()));
        }
    }
    // Only what was read since it started says anything about now: a read failing ever since leaves the cache's old one.
    let read =
        reads.iter().any(|(_, usage)| usage.as_ref().is_some_and(|u| u.checked_at.is_some_and(|at| at > wait.since)));
    if !read && waited >= UNKNOWN_WAIT.max(shortest) {
        return Step::GoOn(None);
    }
    Step::Wait { until }
}

/// Checks every waiting agent against its accounts' usage. Called from the automation loop.
pub fn resume_due(host: &HostState) {
    let waits = host.engine().quota_waits();
    for wait in waits {
        // The user chose to go on: nothing to read.
        let reads: Vec<(Account, Option<AccountUsage>)> = if wait.now {
            Vec::new()
        } else {
            let targets: Vec<_> = {
                let engine = host.engine();
                wait.accounts.iter().map(|a| (a.clone(), engine.account_usage_target(&wait.kind, a.clone()))).collect()
            };
            let read: Vec<_> = targets.iter().filter_map(|(_, target)| target.clone()).collect();
            let mut usages = host.usage.all(&read, false).into_iter();
            targets.into_iter().map(|(account, target)| (account, target.and_then(|_| usages.next()))).collect()
        };
        let next = step(&wait, &reads, duolo_core::text::now_secs());
        let mut engine = host.engine();
        for (account, usage) in &reads {
            if let Some(back) = usage.as_ref().and_then(back_at) {
                engine.note_exhausted_until(&wait.kind, &account.id(), back);
            }
        }
        // By its `seq`: a wait that started while usage was read (it went on and ran out again) is left for the next check.
        match next {
            Step::Wait { until } if until != wait.until => engine.set_quota_until(wait.key, wait.seq, until),
            Step::Wait { .. } => {}
            Step::GoOn(account) => engine.end_quota_wait(wait.key, wait.seq, account),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_core::{AgentKey, AgentKind, TaskId};
    use duolo_engine::UsageWindow;

    fn account(id: &str) -> Account {
        Account { dir: Some(id.into()), source: duolo_engine::AccountSource::Duolo }
    }

    fn wait(tries: u32) -> QuotaWait {
        QuotaWait {
            key: AgentKey { task: TaskId(1), agent: 0 },
            kind: AgentKind("claude".into()),
            seq: 3,
            since: 1_000,
            until: None,
            accounts: vec![account("a"), account("b")],
            tries,
            now: false,
        }
    }

    fn usage(of: &Account, checked_at: u64, windows: &[(f64, Option<u64>)]) -> Option<AccountUsage> {
        Some(AccountUsage {
            agent: AgentKind("claude".into()),
            account: of.clone(),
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
        assert_eq!(step(&wait(0), &reads, 2_000), Step::Wait { until: Some(8_000) });
        // b's windows reset: read again, it's free.
        let reads = vec![reads[0].clone(), (b.clone(), usage(&b, 8_100, &[(0.0, None)]))];
        assert_eq!(step(&wait(0), &reads, 8_200), Step::GoOn(Some(b)));
    }

    #[test]
    fn usage_that_looks_free_waits_longer_each_time_it_ran_out_again() {
        let a = account("a");
        let reads = vec![(a.clone(), usage(&a, 1_100, &[(20.0, None)]))];
        assert_eq!(step(&wait(0), &reads, 1_000 + 299), Step::Wait { until: None });
        assert_eq!(step(&wait(0), &reads, 1_000 + 300), Step::GoOn(Some(a.clone())));
        assert_eq!(step(&wait(2), &reads, 1_000 + 1_199), Step::Wait { until: None });
        assert_eq!(step(&wait(9), &reads, 1_000 + 3_600), Step::GoOn(Some(a.clone())));
        // Read before the wait started: it says nothing about now, and reads failing since go on after an hour.
        let old = vec![(a.clone(), usage(&a, 900, &[(20.0, None)]))];
        assert_eq!(step(&wait(0), &old, 1_000 + 3_599), Step::Wait { until: None });
        assert_eq!(step(&wait(0), &old, 1_000 + 3_600), Step::GoOn(None));
    }

    #[test]
    fn goes_on_after_an_hour_when_usage_cant_be_read_and_at_once_when_the_user_chose() {
        let reads = vec![(account("a"), None), (account("b"), None)];
        assert_eq!(step(&wait(0), &reads, 1_000 + 3_599), Step::Wait { until: None });
        assert_eq!(step(&wait(0), &reads, 1_000 + 3_600), Step::GoOn(None));
        assert_eq!(step(&QuotaWait { now: true, ..wait(0) }, &reads, 1_001), Step::GoOn(None));
    }
}

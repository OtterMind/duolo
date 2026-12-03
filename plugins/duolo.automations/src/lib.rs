//! Local-time schedules, catch-up rules and run claims for the bundled Automations plugin.

use chrono::{DateTime, Local, TimeZone, Utc};
pub use croner::Cron;
use duolo_core::{Automation, AutomationId, AutomationRun, RunOutcome, RunTrigger, State, UserError};
use std::str::FromStr;
use std::time::Duration;

pub const PLUGIN_ID: &str = "duolo.automations";

pub const CHECK_EVERY: Duration = Duration::from_secs(30);

const STALE_STARTING_SECS: u64 = 10 * 60;

pub mod skip {
    pub const MISSED: &str = "missed";
    pub const BUSY: &str = "busy";
    pub const INTERRUPTED: &str = "interrupted";
}

pub fn parse_cron(expr: &str) -> Result<Cron, UserError> {
    let expr = expr.trim();
    let invalid = || UserError::InvalidSchedule { expr: expr.to_string() };
    if !expr.starts_with('@') && expr.split_whitespace().count() != 5 {
        return Err(invalid());
    }
    Cron::from_str(expr).map_err(|_| invalid())
}

pub fn next_in<Tz: TimeZone>(cron: &Cron, after: u64, tz: &Tz) -> Option<u64> {
    let from = DateTime::<Utc>::from_timestamp(i64::try_from(after).ok()?, 0)?.with_timezone(tz);
    let next = cron.find_next_occurrence(&from, false).ok()?;
    u64::try_from(next.timestamp()).ok()
}

fn latest_in<Tz: TimeZone>(cron: &Cron, now: u64, tz: &Tz) -> Option<u64> {
    let at = DateTime::<Utc>::from_timestamp(i64::try_from(now).ok()?, 0)?.with_timezone(tz);
    let latest = cron.find_previous_occurrence(&at, true).ok()?;
    u64::try_from(latest.timestamp()).ok()
}

pub fn next_run(expr: &str, after: u64) -> Option<u64> {
    next_in(&parse_cron(expr).ok()?, after, &Local)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    scheduled_for: u64,
    trigger: RunTrigger,
    skip: Option<&'static str>,
}

fn plan<Tz: TimeZone>(automation: &Automation, now: u64, tz: &Tz, busy: bool) -> Option<(Plan, Option<u64>)> {
    let skip_if_busy = |plan: Plan| Plan { skip: plan.skip.or(busy.then_some(skip::BUSY)), ..plan };
    if automation.run_requested {
        let plan = Plan { scheduled_for: now, trigger: RunTrigger::Manual, skip: None };
        return Some((skip_if_busy(plan), automation.next_run_at));
    }
    let due = automation.next_run_at.filter(|&at| at <= now)?;
    if !automation.enabled {
        return None;
    }
    let cron = parse_cron(&automation.cron).ok()?;

    // Recover only the most recent missed occurrence.
    let scheduled_for = latest_in(&cron, now, tz).unwrap_or(due).max(due);
    let next = next_in(&cron, now, tz);
    let grace = u64::from(automation.missed_grace_minutes) * 60 + 2 * CHECK_EVERY.as_secs();
    let plan = Plan { scheduled_for, trigger: RunTrigger::Scheduled, skip: None };
    if now.saturating_sub(scheduled_for) > grace {
        return Some((Plan { skip: Some(skip::MISSED), ..plan }, next));
    }
    Some((skip_if_busy(plan), next))
}

#[derive(Debug, Clone)]
pub struct Launch {
    pub automation: Automation,
    pub scheduled_for: u64,
}

/// Claim due work and advance its schedule inside a single persistent state update.
pub fn claim<Tz: TimeZone>(state: &mut State, now: u64, tz: &Tz, busy: &[AutomationId]) -> Vec<Launch> {
    let mut launches = Vec::new();
    for automation in &mut state.automations {
        for run in &mut automation.runs {
            if run.outcome == RunOutcome::Starting && now.saturating_sub(run.at) > STALE_STARTING_SECS {
                run.outcome = RunOutcome::Skipped { reason: skip::INTERRUPTED.into() };
            }
        }
        let starting = automation.runs.iter().any(|r| r.outcome == RunOutcome::Starting);
        let Some((plan, next)) = plan(automation, now, tz, starting || busy.contains(&automation.id)) else {
            continue;
        };
        automation.next_run_at = next;
        automation.run_requested = false;
        let outcome = match plan.skip {
            Some(reason) => RunOutcome::Skipped { reason: reason.into() },
            None => RunOutcome::Starting,
        };
        if outcome == RunOutcome::Starting {
            launches.push(Launch { automation: automation.clone(), scheduled_for: plan.scheduled_for });
        }
        automation.push_run(AutomationRun {
            scheduled_for: plan.scheduled_for,
            at: now,
            trigger: plan.trigger,
            outcome,
            result: None,
        });
    }
    launches
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use duolo_core::ProjectId;

    fn tz() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> u64 {
        tz().with_ymd_and_hms(y, m, d, h, min, 0).unwrap().timestamp() as u64
    }

    fn automation(cron: &str, next: u64) -> Automation {
        Automation {
            id: AutomationId(1),
            name: "Nightly".into(),
            project: ProjectId("shop".into()),
            prompt: "Fix flaky tests".into(),
            task: None,
            agent: None,
            base: None,
            cron: cron.into(),
            enabled: true,
            auto_paused: false,
            next_run_at: Some(next),
            missed_grace_minutes: Automation::default_grace(),
            run_requested: false,
            created_at: 0,
            runs: Vec::new(),
        }
    }

    #[test]
    fn parses_five_fields_and_aliases_only() {
        assert!(parse_cron("0 9 * * 1-5").is_ok());
        assert!(parse_cron(" @daily ").is_ok());
        for bad in ["", "0 9 * *", "0 0 9 * * *", "61 9 * * *", "every day"] {
            assert!(matches!(parse_cron(bad), Err(UserError::InvalidSchedule { .. })), "{bad}");
        }
    }

    #[test]
    fn next_time_follows_the_time_zone() {
        let cron = parse_cron("0 9 * * 1-5").unwrap();

        assert_eq!(next_in(&cron, at(2026, 11, 27, 8, 0), &tz()), Some(at(2026, 11, 27, 9, 0)));
        assert_eq!(
            next_in(&cron, at(2026, 11, 27, 9, 0), &tz()),
            Some(at(2026, 11, 30, 9, 0)),
            "skip the weekend and exclude the current time"
        );
        assert_eq!(latest_in(&cron, at(2026, 11, 29, 12, 0), &tz()), Some(at(2026, 11, 27, 9, 0)));
    }

    #[test]
    fn runs_when_due_and_moves_on() {
        let a = automation("0 9 * * *", at(2026, 11, 27, 9, 0));
        assert_eq!(plan(&a, at(2026, 11, 27, 8, 59), &tz(), false), None, "not due yet");
        let (plan_, next) = plan(&a, at(2026, 11, 27, 9, 0) + 20, &tz(), false).unwrap();
        assert_eq!(plan_, Plan { scheduled_for: at(2026, 11, 27, 9, 0), trigger: RunTrigger::Scheduled, skip: None });
        assert_eq!(next, Some(at(2026, 11, 28, 9, 0)));
    }

    #[test]
    fn catches_up_once_within_grace_and_skips_older() {
        let a = automation("0 9 * * *", at(2026, 11, 24, 9, 0));
        let (p, next) = plan(&a, at(2026, 11, 27, 12, 0), &tz(), false).unwrap();
        assert_eq!((p.scheduled_for, p.skip), (at(2026, 11, 27, 9, 0), None));
        assert_eq!(next, Some(at(2026, 11, 28, 9, 0)));

        let weekly = automation("0 9 * * 1", at(2026, 11, 23, 9, 0));
        let (p, next) = plan(&weekly, at(2026, 11, 26, 9, 0), &tz(), false).unwrap();
        assert_eq!(p.skip, Some(skip::MISSED));
        assert_eq!(next, Some(at(2026, 11, 30, 9, 0)));
    }

    #[test]
    fn busy_and_paused() {
        let a = automation("0 9 * * *", at(2026, 11, 27, 9, 0));
        let (p, _) = plan(&a, at(2026, 11, 27, 9, 1), &tz(), true).unwrap();
        assert_eq!(p.skip, Some(skip::BUSY));
        let paused = Automation { enabled: false, ..a.clone() };
        assert_eq!(plan(&paused, at(2026, 11, 27, 9, 1), &tz(), false), None);

        let manual = Automation { run_requested: true, ..paused };
        let (p, next) = plan(&manual, at(2026, 11, 27, 9, 1), &tz(), false).unwrap();
        assert_eq!((p.trigger, p.skip, next), (RunTrigger::Manual, None, Some(at(2026, 11, 27, 9, 0))));
    }

    #[test]
    fn claims_once_and_records_runs() {
        let mut state = State::default();
        state.automations.push(automation("0 9 * * *", at(2026, 11, 27, 9, 0)));
        let now = at(2026, 11, 27, 9, 0) + 5;
        let launches = claim(&mut state, now, &tz(), &[]);
        assert_eq!(launches.len(), 1);
        let a = &state.automations[0];
        assert_eq!(a.runs.last().map(|r| &r.outcome), Some(&RunOutcome::Starting));
        assert_eq!(a.next_run_at, Some(at(2026, 11, 28, 9, 0)));
        assert!(claim(&mut state, now + 30, &tz(), &[]).is_empty(), "a run can only be claimed once");

        let later = at(2026, 11, 28, 9, 0) + 5;
        assert_eq!(claim(&mut state, later, &tz(), &[]).len(), 1);
        let runs = &state.automations[0].runs;
        assert_eq!(runs[0].outcome, RunOutcome::Skipped { reason: skip::INTERRUPTED.into() });
        assert_eq!(runs[1].outcome, RunOutcome::Starting);
    }
}

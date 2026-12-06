//! Keeping the computer from idle sleep while agents work (Settings → General, on by default). The hold itself is
//! `platform::KeepAwake`; this decides when to take it, with each snapshot.

use crate::view::Snapshot;

/// An automation due this soon keeps the computer awake too, so it does not sleep through it.
const AUTOMATION_AHEAD_SECS: u64 = 10 * 60;

/// Whether to hold the computer awake now (`now` in Unix seconds).
pub fn wanted(on: bool, snapshot: &Snapshot, now: u64) -> bool {
    let reviewing = snapshot.projects.iter().flat_map(|p| &p.tasks).any(|t| t.reviewing_since.is_some());
    let next = snapshot.automations.iter().filter(|a| a.enabled).filter_map(|a| a.next_run_at).min();
    rule(on, snapshot.running > 0 || reviewing, next, now)
}

fn rule(on: bool, working: bool, next_automation: Option<u64>, now: u64) -> bool {
    on && (working || next_automation.is_some_and(|at| at <= now.saturating_add(AUTOMATION_AHEAD_SECS)))
}

#[cfg(test)]
mod tests {
    use super::rule;

    #[test]
    fn holds_while_working_or_just_before_an_automation() {
        let now = 1_000_000;
        assert!(rule(true, true, None, now));
        assert!(rule(true, false, Some(now + 600), now));
        assert!(!rule(true, false, Some(now + 601), now));
        assert!(!rule(true, false, None, now));
        assert!(!rule(false, true, None, now));
        assert!(!rule(true, false, Some(now + 3600), now), "an automation in an hour can wait");
        assert!(!rule(false, true, Some(now), now), "off in settings");
    }
}

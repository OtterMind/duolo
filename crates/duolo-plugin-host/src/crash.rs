//! What to do when a plugin's program exits on its own or stops answering: start it again after a growing
//! pause (1, 2, 4, … 60 s), and turn the plugin off after [`LIMIT`] crashes within [`WINDOW`].

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Crashes within [`WINDOW`] that turn a plugin off.
pub const LIMIT: usize = 5;
pub const WINDOW: Duration = Duration::from_secs(10 * 60);
/// The longest pause before starting again, in units of the first pause.
const MAX_FACTOR: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Start again after this long.
    Retry(Duration),
    /// Too many crashes: turn the plugin off and tell the user.
    Disable,
}

#[derive(Debug, Clone, Default)]
pub struct Crashes {
    times: VecDeque<Instant>,
}

impl Crashes {
    /// Records a crash at `now`. `unit` is the first pause (one second outside tests).
    pub fn record(&mut self, now: Instant, unit: Duration) -> Decision {
        while self.times.front().is_some_and(|t| now.duration_since(*t) > WINDOW) {
            self.times.pop_front();
        }
        self.times.push_back(now);
        let recent = self.times.len();
        if recent >= LIMIT {
            return Decision::Disable;
        }
        Decision::Retry(pause(recent, unit))
    }

    /// Crashes within the window, for the plugins page.
    pub fn recent(&self, now: Instant) -> usize {
        self.times.iter().filter(|t| now.duration_since(**t) <= WINDOW).count()
    }

    /// After the user turns a plugin back on it starts with a clean slate.
    pub fn clear(&mut self) {
        self.times.clear();
    }
}

/// The pause after the `n`-th recent crash: `unit`, doubling each time, at most [`MAX_FACTOR`] units.
fn pause(n: usize, unit: Duration) -> Duration {
    let shift = u32::try_from(n.saturating_sub(1)).unwrap_or(u32::MAX);
    let factor = 1u32.checked_shl(shift).unwrap_or(MAX_FACTOR).min(MAX_FACTOR);
    unit * factor
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn pauses_grow_then_the_plugin_is_turned_off() {
        let mut crashes = Crashes::default();
        let start = Instant::now();
        let decisions: Vec<Decision> = (0..5).map(|i| crashes.record(start + SECOND * i, SECOND)).collect();
        assert_eq!(
            decisions,
            [
                Decision::Retry(SECOND),
                Decision::Retry(SECOND * 2),
                Decision::Retry(SECOND * 4),
                Decision::Retry(SECOND * 8),
                Decision::Disable
            ]
        );
        assert_eq!(crashes.recent(start + SECOND * 5), 5);
    }

    #[test]
    fn old_crashes_are_forgotten() {
        let mut crashes = Crashes::default();
        let start = Instant::now();
        for i in 0..4 {
            crashes.record(start + SECOND * i, SECOND);
        }
        // Eleven minutes later the earlier four no longer count.
        let later = start + Duration::from_secs(11 * 60);
        assert_eq!(crashes.record(later, SECOND), Decision::Retry(SECOND));
        assert_eq!(crashes.recent(later), 1);
        crashes.clear();
        assert_eq!(crashes.recent(later), 0);
    }

    #[test]
    fn the_pause_never_exceeds_a_minute() {
        assert_eq!(pause(1, SECOND), SECOND);
        assert_eq!(pause(6, SECOND), SECOND * 32);
        assert_eq!(pause(7, SECOND), SECOND * 60);
        assert_eq!(pause(100, SECOND), SECOND * 60);
    }
}

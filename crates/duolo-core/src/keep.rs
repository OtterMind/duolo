//! Background loops that outlive a panic: a thread that is gone stays gone, so a mistake in one round would stop what it
//! does (refreshing the window, handing plugins their events) until Duolo is restarted.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

const FIRST_PAUSE: Duration = Duration::from_secs(1);
/// A loop that panics every time costs one try in this long.
const MAX_PAUSE: Duration = Duration::from_secs(30);
/// After running this long the pauses start over.
const STEADY: Duration = Duration::from_secs(60);

/// Runs `run` on a thread of its own until it returns. When it panics it is called again after a pause (1, 2, 4, … 30 s)
/// and starts afresh, so what it keeps between rounds belongs inside it.
pub fn running(name: &'static str, run: impl FnMut() + Send + 'static) {
    std::thread::spawn(move || again(name, run, std::thread::sleep));
}

fn again(name: &str, mut run: impl FnMut(), mut sleep: impl FnMut(Duration)) {
    let mut pause = FIRST_PAUSE;
    loop {
        let started = Instant::now();
        // The panic hook has already written what panicked and where.
        if catch_unwind(AssertUnwindSafe(&mut run)).is_ok() {
            return;
        }
        if started.elapsed() >= STEADY {
            pause = FIRST_PAUSE;
        }
        eprintln!("{name}: panicked; starting again in {} s", pause.as_secs());
        sleep(pause);
        pause = (pause * 2).min(MAX_PAUSE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_starts_it_again_after_a_growing_pause() {
        let (mut runs, mut pauses) = (0, Vec::new());
        let run = || {
            runs += 1;
            assert!(runs > 7, "a round that fails");
        };
        again("test", run, |pause| pauses.push(pause.as_secs()));
        assert_eq!(runs, 8, "ends once it returns");
        assert_eq!(pauses, [1, 2, 4, 8, 16, 30, 30]);
    }
}

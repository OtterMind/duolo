//! The engine's lock, timed: nothing slow belongs inside it (git, waiting for a process, the network; see AGENTS.md),
//! since every key press, phone command and snapshot waits for it. A hold longer than [`SLOW_HOLD`] is logged with
//! where it was taken, to find what froze the UI.

use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::Engine;

/// Holds longer than this are logged.
pub const SLOW_HOLD: Duration = Duration::from_secs(1);

thread_local! {
    static SLOW_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ON_WINDOW_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How often this thread looked through the PATH or ran a program while it held the engine, for tests of what must
/// not: either can take 100 ms and more on a slow computer, and everything else waits meanwhile.
pub fn slow_calls() -> usize {
    SLOW_CALLS.get()
}

/// The engine, locked; see [`lock`].
#[derive(Debug)]
pub struct Held<'a> {
    guard: MutexGuard<'a, Engine>,
    since: Instant,
    /// `process::slow_calls` when it was taken.
    calls: usize,
    at: &'static Location<'static>,
}

/// This thread draws the window: whatever it waits for, the window doesn't answer. It shouldn't take the lock at all,
/// so doing it is logged with where: in a debug build every time, otherwise when it waited longer than
/// [`WINDOW_WAIT`].
pub fn watch_window_thread() {
    ON_WINDOW_THREAD.set(true);
}

/// The window is closing for good: its thread may wait for the agents to stop.
pub fn window_closing() {
    ON_WINDOW_THREAD.set(false);
}

const WINDOW_WAIT: Duration = Duration::from_millis(50);

/// Locks the engine, a poisoned lock included (a panic elsewhere leaves the state as it was saved).
#[track_caller]
pub fn lock(engine: &Mutex<Engine>) -> Held<'_> {
    let at = Location::caller();
    let asked = Instant::now();
    let guard = engine.lock().unwrap_or_else(|p| p.into_inner());
    if ON_WINDOW_THREAD.get() && (cfg!(debug_assertions) || asked.elapsed() > WINDOW_WAIT) {
        eprintln!("engine: the window waited {:?} for the lock, at {}:{}", asked.elapsed(), at.file(), at.line());
    }
    Held { guard, since: Instant::now(), calls: duolo_core::process::slow_calls(), at }
}

impl Deref for Held<'_> {
    type Target = Engine;

    fn deref(&self) -> &Engine {
        &self.guard
    }
}

impl DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut Engine {
        &mut self.guard
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        SLOW_CALLS.set(SLOW_CALLS.get() + duolo_core::process::slow_calls() - self.calls);
        let held = self.since.elapsed();
        if held > SLOW_HOLD {
            eprintln!("engine: held for {held:?}, taken at {}:{}", self.at.file(), self.at.line());
        }
    }
}

//! What a statement went through and how long each step took, for the log: the drivers say where they are with
//! [`step`], so a statement that ran out of time tells what it was waiting for. Kept per thread, as every driver but
//! Db2's works on the thread that asked.

use std::cell::RefCell;
use std::time::Instant;

thread_local! {
    static STEPS: RefCell<Vec<(&'static str, Instant)>> = const { RefCell::new(Vec::new()) };
}

/// Forgets the steps of the statement before.
pub(crate) fn start() {
    STEPS.with_borrow_mut(Vec::clear);
}

/// `name` begins, and whatever came before it is done.
pub(crate) fn step(name: &'static str) {
    STEPS.with_borrow_mut(|steps| steps.push((name, Instant::now())));
}

/// The step the statement is at, or failed in: stopping it on the server comes after that.
pub(crate) fn at() -> Option<&'static str> {
    STEPS.with_borrow(|steps| steps.iter().map(|(name, _)| *name).rfind(|name| *name != "cancel"))
}

/// `connect 120 ms, run 15001 ms`: the last one is where it ended, or failed.
pub(crate) fn finish() -> String {
    let end = Instant::now();
    let steps = STEPS.take();
    let ends = steps.iter().skip(1).map(|(_, at)| *at).chain([end]);
    let took: Vec<String> = steps
        .iter()
        .zip(ends)
        .map(|((name, from), to)| format!("{name} {} ms", to.duration_since(*from).as_millis()))
        .collect();
    took.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_the_steps_of_one_statement() {
        step("left over");
        start();
        step("connect");
        std::thread::sleep(std::time::Duration::from_millis(20));
        step("run");
        step("cancel");
        assert_eq!(at(), Some("run"));
        let text = finish();
        let (connect, run) = text.strip_suffix(", cancel 0 ms").unwrap_or(&text).split_once(", ").unwrap();
        let ms: u64 = connect.strip_prefix("connect ").unwrap().strip_suffix(" ms").unwrap().parse().unwrap();
        assert!(ms >= 20, "{text}");
        assert!(run.starts_with("run "), "{text}");
        assert_eq!(finish(), "");
    }
}

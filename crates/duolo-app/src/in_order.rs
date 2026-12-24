//! What the user types into a terminal, off the main thread. These commands wait for the engine's lock, and the main
//! thread waiting for it freezes the whole window. Async commands run on many threads, where two key presses could
//! change places: these run on one thread, in the order they came.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;

use tauri::ipc::Invoke;

/// Everything that goes into an agent's terminal, and its size: also the async ones, which start only once what was
/// typed before them is in. And what starts another session in its place: ahead of what was typed before it, those keys
/// would go to the new one.
const COMMANDS: &[&str] = &[
    "write",
    "newline",
    "resize",
    "flush_queued",
    "clear_queued",
    "send_waiting_now",
    "move_waiting",
    "insert_context",
    "send_chat_context",
    "send_text",
    "send_dictated",
    "restart_agent",
    "resume_earlier_session",
    "chat_new_session",
    "chat_sign_in",
    "set_task_account",
    "new_bot_conversation",
    "set_bot_agent",
];

/// `handler`, with [`COMMANDS`] run on a thread of their own; they answer the UI as before.
pub fn terminal_input(
    handler: impl Fn(Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    let handler = Arc::new(handler);
    let run = handler.clone();
    let queue = queue(move |invoke| {
        run(invoke);
    });
    move |invoke| {
        if !COMMANDS.contains(&invoke.message.command()) {
            return handler(invoke);
        }
        match &queue {
            Some(queue) => queue.send(invoke).map_or_else(|back| handler(back.0), |()| true),
            None => handler(invoke),
        }
    }
}

/// A thread that runs `each` on what it is sent, one after another. None when it can't be started.
fn queue<T: Send + 'static>(each: impl Fn(T) + Send + 'static) -> Option<Sender<T>> {
    let (queue, items) = channel::<T>();
    let run = move || {
        for item in items {
            // One command failing badly must not end typing for good.
            let _ = catch_unwind(AssertUnwindSafe(|| each(item)));
        }
    };
    std::thread::Builder::new().name("terminal-input".into()).spawn(run).ok().map(|_| queue)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Each is a command the UI has, by its name, and every one that types or replaces a session is here.
    #[test]
    fn the_commands_are_the_uis() {
        let registered = include_str!("main.rs");
        for command in super::COMMANDS {
            assert!(registered.contains(&format!("commands::{command},")), "{command} is not a command");
        }
        for command in ["write", "restart_agent", "chat_new_session", "resume_earlier_session"] {
            assert!(super::COMMANDS.contains(&command), "{command} must keep its place among the typed keys");
        }
    }

    /// While the engine is held, sending returns at once; what was sent goes through in order once it is free, a
    /// panic in between included.
    #[test]
    fn runs_in_order_without_making_the_sender_wait() {
        let engine = Arc::new(Mutex::new(()));
        let (done, order) = std::sync::mpsc::channel();
        let held = engine.lock().unwrap();
        let queue = super::queue({
            let engine = engine.clone();
            move |n: u32| {
                drop(engine.lock().unwrap());
                assert_ne!(n, 50, "a command that panics");
                done.send(n).unwrap();
            }
        })
        .unwrap();
        // Would never get past the first were it run here: this thread holds the lock.
        (0..100).for_each(|n| queue.send(n).unwrap());
        assert!(order.try_recv().is_err());
        drop(held);
        let ran: Vec<u32> = (0..99).map(|_| order.recv_timeout(Duration::from_secs(10)).unwrap()).collect();
        assert_eq!(ran, (0..100).filter(|n| *n != 50).collect::<Vec<_>>());
    }
}

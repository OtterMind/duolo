//! What the user types into a terminal keeps its order: on the desktop, and on a remote host (`crate::serve`), where
//! commands otherwise run at once on threads of their own and two key presses could change places. A [`Lane`] runs
//! them one after another. Only getting the input into the terminal waits its turn there; nothing waits for an answer
//! or for a plugin.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Sender};

use serde_json::Value;

/// Everything that goes into an agent's terminal, and its size. And what starts another session in its place: ahead of
/// what was typed before it, those keys would go to the new one.
pub const COMMANDS: &[&str] = &[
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
    "follow_chosen_account",
    "new_bot_conversation",
    "set_bot_agent",
    "set_surface",
    "set_task_permission",
    "set_task_model",
    "switch_writer",
];

pub fn is_input(method: &str) -> bool {
    COMMANDS.contains(&method)
}

/// Whether one of [`COMMANDS`] is over as fast as a key press, so it runs in the lane and what is typed after it comes
/// after it. The others take seconds: a message to send waits for the plugins' prompt hooks, switching the writer
/// records the code with git. They only start in the lane, once what was typed before them is in, or no terminal would
/// take a key meanwhile.
pub fn is_quick(method: &str, params: &Value) -> bool {
    is_quick_when(method, params, duolo_core::process::wait_for_shell_env(std::time::Duration::ZERO))
}

/// Those that start an agent: just after Duolo opened, they first wait for the login shell's variables (up to 5 s).
const LAUNCHES: &[&str] = &[
    "restart_agent",
    "resume_earlier_session",
    "chat_new_session",
    "chat_sign_in",
    "set_task_account",
    "follow_chosen_account",
    "set_surface",
    "set_task_model",
];

fn is_quick_when(method: &str, params: &Value, shell_env_read: bool) -> bool {
    match method {
        _ if !shell_env_read && LAUNCHES.contains(&method) => false,
        "send_dictated" | "send_chat_context" | "switch_writer" => false,
        "send_text" => params["submit"] == false,
        _ => true,
    }
}

/// A thread that runs what it is sent, one after another. It ends when the lane is dropped and all of it ran.
#[derive(Debug)]
pub struct Lane<T>(Sender<T>);

impl<T: Send + 'static> Lane<T> {
    pub fn start(run: impl Fn(T) + Send + 'static) -> std::io::Result<Self> {
        let (queue, items) = channel::<T>();
        let work = move || {
            for item in items {
                // One command failing badly must not end typing for good.
                let _ = catch_unwind(AssertUnwindSafe(|| run(item)));
            }
        };
        std::thread::Builder::new().name("terminal-input".into()).spawn(work)?;
        Ok(Self(queue))
    }

    /// Returns at once.
    pub fn send(&self, item: T) {
        // The thread only ends with the lane.
        let _ = self.0.send(item);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    #[test]
    fn what_takes_seconds_does_not_hold_up_typing() {
        assert!(is_quick("write", &json!({ "data": "x" })));
        assert!(is_quick("insert_context", &json!({})));
        assert!(is_quick("send_text", &json!({ "text": "@a.rs ", "submit": false })), "only pasted");
        assert!(!is_quick("send_text", &json!({ "text": "hi", "submit": true })));
        assert!(!is_quick("send_dictated", &json!({ "text": "hi" })));
        assert!(!is_quick("send_chat_context", &json!({ "text": "hi" })));
        assert!(!is_quick("switch_writer", &json!({ "kind": "x" })));
        for method in LAUNCHES {
            assert!(COMMANDS.contains(method));
            assert!(is_quick_when(method, &json!({}), true));
            assert!(!is_quick_when(method, &json!({}), false), "{method} waits for the login shell first");
        }
        assert!(is_quick_when("write", &json!({}), false));
        for method in [
            "write",
            "restart_agent",
            "chat_new_session",
            "resume_earlier_session",
            "set_surface",
            "set_task_permission",
            "set_task_model",
            "switch_writer",
        ] {
            assert!(is_input(method), "{method} must keep its place among the typed keys");
        }
        assert!(!is_input("create_task"));
    }

    /// While the engine is held, sending returns at once; what was sent goes through in order once it is free, a
    /// panic in between included.
    #[test]
    fn runs_in_order_without_making_the_sender_wait() {
        let engine = Arc::new(Mutex::new(()));
        let (done, order) = channel();
        let held = engine.lock().unwrap();
        let lane = Lane::start({
            let engine = engine.clone();
            move |n: u32| {
                drop(engine.lock().unwrap());
                assert_ne!(n, 50, "a command that panics");
                done.send(n).unwrap();
            }
        })
        .unwrap();
        // Would never get past the first were it run here: this thread holds the lock.
        (0..100).for_each(|n| lane.send(n));
        assert!(order.try_recv().is_err());
        drop(held);
        let ran: Vec<u32> = (0..99).map(|_| order.recv_timeout(Duration::from_secs(10)).unwrap()).collect();
        assert_eq!(ran, (0..100).filter(|n| *n != 50).collect::<Vec<_>>());
    }
}

//! The shared runner for third-party JS plugins (`sdk/runner/runner.mjs`): one Node process, one worker thread
//! per plugin. To the rest of the host each plugin in it is an ordinary [`Process`](crate::process::Process):
//! the same protocol, with a `plugin` field on every message so the runner knows which worker it is for.
//!
//! The runner reports a worker that ended with `runner/exited`, and lines a worker printed that are not
//! messages with `runner/output`; neither carries a top-level `plugin`, so plugin code cannot fake them.
//! When the runner process itself ends, every plugin in it has ended.

use std::collections::HashMap;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use duolo_core::proctree::ProcessTree;
use duolo_plugin_api::protocol::MAX_MESSAGE_BYTES;
use serde_json::{json, Value};

use crate::process::{drain_lines, read_line, Route};
use crate::rpc::{lock, write_lines, Backlog, Outgoing};

/// The runner script, shipped inside Duolo.
pub const SCRIPT: &str = include_str!("../../../sdk/runner/runner.mjs");

const KILL_WAIT: Duration = Duration::from_secs(2);

/// Writes the runner script to `dir` (when it is not there already, or is from another version) and returns
/// its path.
pub fn install_script(dir: &Path) -> io::Result<PathBuf> {
    let path = dir.join("runner.mjs");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(SCRIPT) {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("runner.mjs.{}.tmp", std::process::id()));
        std::fs::write(&tmp, SCRIPT)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(path)
}

struct Member {
    route: Arc<Route>,
    gone: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
}

impl Member {
    fn end(self) {
        self.gone.store(true, Ordering::SeqCst);
        self.route.conn.close();
        self.route.handler.exited(self.stopping.load(Ordering::SeqCst));
    }
}

pub struct Runner {
    out: Mutex<Option<Sender<Outgoing>>>,
    child: Mutex<Option<Child>>,
    tree: ProcessTree,
    members: Mutex<HashMap<String, Member>>,
    gone: AtomicBool,
    stopping: AtomicBool,
}

impl std::fmt::Debug for Runner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runner").field("plugins", &lock(&self.members).len()).finish_non_exhaustive()
    }
}

impl Runner {
    /// Starts `node script`. `output` gets lines the runner itself writes to stderr.
    pub fn spawn(node: &Path, script: &Path, output: impl Fn(&str) + Send + 'static) -> io::Result<Arc<Self>> {
        let mut cmd = duolo_core::process::command(node);
        cmd.arg(script)
            .current_dir(script.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, tree) = duolo_core::process::spawn_tree(&mut cmd)?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (tx, rx) = mpsc::channel::<Outgoing>();
        let runner = Arc::new(Self {
            out: Mutex::new(Some(tx)),
            child: Mutex::new(Some(child)),
            tree,
            members: Mutex::default(),
            gone: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
        });
        if let Some(stdin) = stdin {
            thread::spawn(move || write_lines(rx, stdin));
        }
        if let Some(stderr) = stderr {
            thread::spawn(move || drain_lines(stderr, output));
        }
        if let Some(stdout) = stdout {
            let weak = Arc::downgrade(&runner);
            thread::spawn(move || {
                let mut stdout = BufReader::new(stdout);
                while let Some(line) = read_line(&mut stdout, MAX_MESSAGE_BYTES) {
                    let Some(runner) = weak.upgrade() else { return };
                    runner.incoming(line);
                }
                if let Some(runner) = weak.upgrade() {
                    runner.ended();
                }
            });
        }
        Ok(runner)
    }

    /// A sender for messages to the runner. Plugin connections write through clones of it.
    pub(crate) fn sender(&self) -> Sender<Outgoing> {
        match lock(&self.out).as_ref() {
            Some(tx) => tx.clone(),
            // Already closed: a sender whose receiver is gone, so every send fails.
            None => mpsc::channel().0,
        }
    }

    fn send(&self, method: &str, params: Value) -> bool {
        let text = json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string();
        // The runner's own messages are not any plugin's backlog.
        let line = Outgoing { text, backlog: Arc::new(Backlog::default()) };
        lock(&self.out).as_ref().is_some_and(|tx| tx.send(line).is_ok())
    }

    pub fn alive(&self) -> bool {
        !self.gone.load(Ordering::SeqCst) && !self.stopping.load(Ordering::SeqCst)
    }

    /// Plugins running in it.
    pub fn plugins(&self) -> Vec<String> {
        lock(&self.members).keys().cloned().collect()
    }

    /// Starts a worker for `plugin`.
    pub(crate) fn load(
        &self,
        plugin: &str,
        main: &Path,
        env: &[(String, String)],
        route: Route,
        gone: Arc<AtomicBool>,
        stopping: Arc<AtomicBool>,
    ) -> io::Result<()> {
        let mut members = lock(&self.members);
        if !self.alive() {
            return Err(io::Error::other("the plugin runner has stopped"));
        }
        let env: serde_json::Map<String, Value> = env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        let params =
            json!({ "plugin": plugin, "worker": route.conn.worker, "main": main.display().to_string(), "env": env });
        let old = members.insert(plugin.to_string(), Member { route: Arc::new(route), gone, stopping });
        let sent = self.send("runner/load", params);
        drop(members);
        if let Some(old) = old {
            old.stopping.store(true, Ordering::SeqCst);
            old.end();
        }
        if !sent {
            let member = lock(&self.members).remove(plugin);
            if let Some(member) = member {
                member.end();
            }
            return Err(io::Error::other("the plugin runner has stopped"));
        }
        Ok(())
    }

    /// Ends `plugin`'s worker. Its handler hears that it exited (expectedly).
    pub(crate) fn unload(&self, plugin: &str, conn: &Arc<crate::rpc::Connection>) {
        let member = {
            let mut members = lock(&self.members);
            if !members.get(plugin).is_some_and(|m| Arc::ptr_eq(&m.route.conn, conn)) {
                return;
            }
            self.send("runner/unload", json!({ "plugin": plugin, "worker": conn.worker }));
            members.remove(plugin)
        };
        if let Some(member) = member {
            member.stopping.store(true, Ordering::SeqCst);
            member.end();
        }
    }

    /// Stops the runner when no plugin is left in it. Takes up to a few seconds.
    pub fn stop_if_empty(&self) -> bool {
        {
            let members = lock(&self.members);
            if !members.is_empty() || self.stopping.swap(true, Ordering::SeqCst) {
                return false;
            }
        }
        self.kill();
        true
    }

    /// Stops the runner and every plugin in it.
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let members: Vec<(String, Member)> = lock(&self.members).drain().collect();
        for (_, member) in members {
            member.stopping.store(true, Ordering::SeqCst);
            member.end();
        }
        self.kill();
    }

    fn kill(&self) {
        // Closing stdin asks the runner to end its workers and exit.
        lock(&self.out).take();
        let Some(mut child) = lock(&self.child).take() else { return };
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while std::time::Instant::now() < deadline {
            if !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        self.tree.kill(None, KILL_WAIT);
        let _ = child.kill();
        let _ = child.wait();
    }

    fn incoming(&self, line: Result<String, ()>) {
        let Ok(text) = &line else {
            return;
        };
        let Ok(Value::Object(message)) = serde_json::from_str::<Value>(text) else { return };
        if let Some(plugin) = message.get("plugin").and_then(Value::as_str) {
            // Routed after letting go of `members`: handling a line may take a while (a notification is handled
            // right here), and other plugins' replies and loads must not wait for it.
            let route = lock(&self.members)
                .get(plugin)
                .filter(|m| m.route.conn.worker.as_deref() == message.get("worker").and_then(Value::as_str))
                .map(|m| m.route.clone());
            if let Some(route) = route {
                route.line(line);
            }
            return;
        }
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let plugin = params.get("plugin").and_then(Value::as_str).unwrap_or_default();
        match message.get("method").and_then(Value::as_str) {
            Some("runner/output") => {
                let route = lock(&self.members).get(plugin).map(|m| m.route.clone());
                if let Some(route) = route {
                    let stream = params.get("stream").and_then(Value::as_str).unwrap_or("stdout");
                    let text = params.get("line").and_then(Value::as_str).unwrap_or_default();
                    route.handler.output(stream, text);
                }
            }
            Some("runner/exited") => {
                let member = {
                    let mut members = lock(&self.members);
                    if members.get(plugin).is_none_or(|m| m.route.conn.worker.as_deref() != params["worker"].as_str()) {
                        return;
                    }
                    members.remove(plugin)
                };
                if let Some(member) = member {
                    if let Some(error) = params.get("error").and_then(Value::as_str) {
                        for line in error.lines() {
                            member.route.handler.output("stderr", line);
                        }
                    }
                    member.end();
                }
            }
            _ => {}
        }
    }

    /// The runner process is gone: so is every plugin in it.
    fn ended(&self) {
        self.gone.store(true, Ordering::SeqCst);
        lock(&self.out).take();
        let members: Vec<(String, Member)> = lock(&self.members).drain().collect();
        for (_, member) in members {
            if self.stopping.load(Ordering::SeqCst) {
                member.end();
            } else if member.route.busy() {
                // It was working when the runner died, so it may be the cause: it gets a process of its own
                // from now on, and the crash counts against it.
                member.route.handler.runner_lost();
                member.end();
            } else {
                // A bystander: started again when needed, without counting a crash.
                member.stopping.store(true, Ordering::SeqCst);
                member.end();
            }
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        if let Some(mut child) = lock(&self.child).take() {
            self.tree.kill(None, KILL_WAIT);
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_is_written_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = install_script(dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SCRIPT);
        std::fs::write(&path, "old").unwrap();
        install_script(dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SCRIPT, "an old copy is replaced");
        assert!(SCRIPT.contains("runner/load") && SCRIPT.contains("maxOldGenerationSizeMb"));
    }
}

//! A computer for trying phones against by hand: a real link to a local server, with an overview read from a file (one
//! a phone stored, say) and a long conversation for every task. Not run with the others.
//!
//!   SOAK_SERVER=http://192.168.1.2:8797 SOAK_DIR=/tmp/soak SOAK_OVERVIEW=overview.json SOAK_PAIR=2 \
//!     cargo test -p duolo-link --test soak -- --ignored --nocapture
//!
//! SOAK_PAIR=n writes pairing links to SOAK_DIR/pair-<i>.txt one at a time. Scan each link in order. The test
//! approves the phone on the next tick before issuing the next code (the server keeps one code per computer).
//! SOAK_TRIM_LAST=1 cuts each task's last message as the desktop does; SOAK_TASKS=n makes n tasks of the
//! overview's (copies with ids of their own, older and older);
//! SOAK_NEW_EVERY=k adds a new task every k changes; SOAK_DELETE_EVERY=k deletes the oldest task every k changes;
//! SOAK_TALK=1 has every task with findings say something new each change (their findings stay as they are);
//! SOAK_WORKING=k has the k latest tasks at work, one of them saying something each change, and no task renamed;
//! SOAK_STATE_EVERY=j has the first of them stop for the user and go on, every j changes; SOAK_TICK_MS is how often
//! something changes (default 5000); SOAK_RENAME_OLD=k renames one of the oldest tasks every k changes, in turn;
//! SOAK_RENAME_ALL_AT=j renames every copy at change j, as does a file `rename-all` put in SOAK_DIR (taken away then),
//! their titles SOAK_RENAME_PAD characters longer (default none: many patches' worth to cut off); SOAK_PLANS=1 adds
//! ten recent plans with no tasks and two old ones of 150 old tasks each (read with the request history); SOAK_SECS is
//! how long it runs (default 600). The link keeps its pairing in SOAK_DIR between runs.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use duolo_core::wire::Overview;
use duolo_core::{Command, CommandResult, EventKind, Paths, Speaker, TaskEvent, TaskId};
use duolo_link::{Host, Link, Options, Status};

const CONVERSATION: u64 = 300;

struct SoakHost {
    overview: Mutex<Overview>,
}

impl Host for SoakHost {
    fn overview(&self) -> Overview {
        self.overview.lock().unwrap().clone()
    }
    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent> {
        // As far as the task's overview says: an agent at work goes past the conversation.
        let latest = self.overview.lock().unwrap().tasks.iter().find(|t| t.id == task).map_or(CONVERSATION, |t| t.seq);
        (after + 1..=latest).map(|seq| event(task, seq)).collect()
    }
    fn review(&self, _task: TaskId) -> Option<(u64, String)> {
        Some((1_796_000_000, format!("## Review\n\nThe review's whole text.\n\n{}", "- A point it made.\n".repeat(30))))
    }
    fn review_round(&self, task: TaskId, round: u32) -> duolo_link::Round {
        println!("review round {} of task {}", round, task.0);
        let overview = self.overview.lock().unwrap();
        match overview.tasks.iter().find(|t| t.id == task).and_then(|t| t.review.clone()) {
            Some(review) if review.round.max(1) == round.max(1) => {
                duolo_link::Round::Kept(Box::new(review), "## Review\n\nThe review's whole text.".into())
            }
            _ => duolo_link::Round::Gone,
        }
    }
    fn execute(&self, _id: &str, _command: Command) -> CommandResult {
        CommandResult { ok: true, task: None, error: None, ..Default::default() }
    }
}

/// The conversation's `seq`th message: the user's and the agent's in turn.
fn event(task: TaskId, seq: u64) -> TaskEvent {
    let speaker = if seq % 2 == 1 { Speaker::User } else { Speaker::Agent };
    let text = match speaker {
        Speaker::User => format!("Message {seq}: how is task {} going?", task.0),
        _ => format!("Reply {seq}.\n\n{}", "A paragraph long enough to wrap over a few lines on a phone. ".repeat(3)),
    };
    let kind = EventKind::Message { transform: None, speaker, agent: 1, text, images: Vec::new() };
    TaskEvent { task, seq, at: 1_796_000_000_000 + seq * 60_000, kind }
}

/// As the desktop sends it: from the first line of text, 200 characters at most.
fn trim_last(last: &str) -> String {
    let mut code = false;
    let mut offset = 0;
    for line in last.split_inclusive('\n') {
        let text = line.trim();
        if text.starts_with("```") {
            code = !code;
        } else if !code && !text.is_empty() {
            return last[offset..].chars().take(200).collect();
        }
        offset += line.len();
    }
    last.chars().take(200).collect()
}

#[test]
#[ignore = "by hand, against a local server"]
fn soak() {
    let env = |name: &str| std::env::var(name).ok();
    let server = env("SOAK_SERVER").expect("set SOAK_SERVER");
    let dir = std::path::PathBuf::from(env("SOAK_DIR").expect("set SOAK_DIR"));
    let text = std::fs::read_to_string(env("SOAK_OVERVIEW").expect("set SOAK_OVERVIEW")).unwrap();
    let mut overview: Overview = serde_json::from_str(&text).unwrap();
    // What this computer can do, as a real one says (a phone's stored overview may be from an older one).
    overview.features = duolo_core::wire::feature::ALL.iter().map(|f| f.to_string()).collect();
    // Each task's conversation is the one `events_since` makes.
    for task in &mut overview.tasks {
        task.seq = CONVERSATION;
    }
    if env("SOAK_TRIM_LAST").is_some() {
        for task in &mut overview.tasks {
            task.last = trim_last(&task.last);
        }
    }
    if let Some(n) = env("SOAK_TASKS").map(|n| n.parse::<usize>().unwrap()) {
        let real = overview.tasks.clone();
        let newest = real.iter().map(|t| t.updated_at).max().unwrap_or(0);
        for i in real.len()..n {
            let mut copy = real[i % real.len()].clone();
            copy.id = duolo_core::TaskId(10_000 + i as u64);
            copy.title = format!("{} (copy {i})", copy.title);
            // Older than the real ones, and settled: only the window's latest rows come from them.
            copy.updated_at = newest.saturating_sub(3_600_000 * i as u64);
            copy.state = duolo_core::wire::TaskState::Written;
            copy.prompt = None;
            copy.waiting.clear();
            overview.tasks.push(copy);
        }
    }
    // Plans for the request history: the ten latest have no tasks; two old ones, each of the 150 oldest tasks.
    if env("SOAK_PLANS").is_some() {
        let mut oldest: Vec<_> = overview.tasks.iter().map(|t| (t.updated_at, t.id.0)).collect();
        oldest.sort_unstable();
        let agent = serde_json::json!({ "kind": "writer", "name": "Writer" });
        let newest = overview.tasks.iter().map(|t| t.updated_at).max().unwrap_or(0);
        for id in 1..=12u64 {
            let items: Vec<serde_json::Value> = match id {
                1 | 2 => oldest
                    .iter()
                    .take(150)
                    .map(|(_, task)| {
                        let title = format!("Step {task}");
                        serde_json::json!({ "title": title, "writer": agent, "reviewer": agent, "created": task })
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let plan = serde_json::json!({
                "id": 900 + id, "title": format!("Plan {id}"), "createdAt": newest - 1_000 * (13 - id),
                "items": items, "status": "approved"
            });
            overview.plans.push(serde_json::from_value(plan).unwrap());
        }
    }
    // Agents at work: the latest tasks, writing.
    let working: Vec<TaskId> = match env("SOAK_WORKING").map(|k| k.parse::<usize>().unwrap()) {
        Some(k) => {
            let mut latest: Vec<_> = overview.tasks.iter().map(|t| (t.updated_at, t.id)).collect();
            latest.sort_unstable_by(|a, b| b.cmp(a));
            let ids: Vec<TaskId> = latest.into_iter().take(k).map(|(_, id)| id).collect();
            for task in overview.tasks.iter_mut().filter(|t| ids.contains(&t.id)) {
                task.state = duolo_core::wire::TaskState::Writing;
                task.prompt = None;
            }
            println!("working: {:?}", ids.iter().map(|t| t.0).collect::<Vec<_>>());
            ids
        }
        None => Vec::new(),
    };
    let size = |o: &Overview| serde_json::to_vec(o).unwrap().len();
    let window = duolo_link::window::view(&overview);
    let plain = serde_json::to_vec(&window).unwrap();
    let key = [7u8; 32];
    println!(
        "overview: {} tasks, whole {} KB; window {} tasks {} KB, sealed {} KB, deflated and sealed {} KB",
        overview.tasks.len(),
        size(&overview) / 1024,
        window.tasks.len(),
        plain.len() / 1024,
        duolo_link::crypto::seal(&key, &plain, b"").len() / 1024,
        duolo_link::crypto::seal_deflated(&key, &plain, b"").len() / 1024,
    );
    let host = std::sync::Arc::new(SoakHost { overview: Mutex::new(overview) });
    let options = Options { paths: Paths::at(&dir), server, name: "Soak Mac".into(), platform: "mac".into() };
    let link = Link::start(options, host.clone());
    let deadline = Instant::now() + Duration::from_secs(30);
    while link.status() != Status::Online {
        assert!(Instant::now() < deadline, "not connected: {:?}", link.status());
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut pairs = 1..=env("SOAK_PAIR").map_or(0, |n| n.parse::<usize>().unwrap());
    let mut issue_next = || {
        let Some(i) = pairs.next() else { return };
        let pairing = link.pair().unwrap();
        std::fs::write(dir.join(format!("pair-{i}.txt")), &pairing.link).unwrap();
        println!("pairing link {i}: {}", pairing.link);
    };
    issue_next();
    // Something changes every few seconds, as on a computer at work: phones get patches.
    let secs = env("SOAK_SECS").map_or(600, |s| s.parse().unwrap());
    let tick = Duration::from_millis(env("SOAK_TICK_MS").map_or(5000, |ms| ms.parse().unwrap()));
    let state_every = env("SOAK_STATE_EVERY").map(|j| j.parse::<usize>().unwrap());
    let start = Instant::now();
    let end = start + Duration::from_secs(secs);
    let mut n = 0;
    let mut renames = 0;
    while Instant::now() < end {
        std::thread::sleep(tick);
        if let Some(phone) = link.pending_phone() {
            link.decide_pairing(phone.approval.as_deref().unwrap(), true).unwrap();
            if link.phones().iter().any(|p| p.id == phone.id) {
                issue_next();
            }
        }
        n += 1;
        let mut events = Vec::new();
        let overview = {
            let mut overview = host.overview.lock().unwrap();
            // A new task now and then pushes the window's oldest out of it.
            if env("SOAK_NEW_EVERY").is_some_and(|k| n % k.parse::<usize>().unwrap() == 0) {
                let newest = overview.tasks.iter().map(|t| t.updated_at).max().unwrap_or(0);
                let mut task = overview.tasks[0].clone();
                task.id = duolo_core::TaskId(20_000 + n as u64);
                task.title = format!("New task {n}");
                task.updated_at = newest + 1;
                task.state = duolo_core::wire::TaskState::Written;
                task.prompt = None;
                task.waiting.clear();
                task.review = None;
                overview.tasks.insert(0, task);
                println!("new task {}", 20_000 + n);
            }
            // A task outside the window goes now and then.
            if env("SOAK_DELETE_EVERY").is_some_and(|k| n % k.parse::<usize>().unwrap() == 0) {
                let bot = overview.bot;
                let oldest = overview.tasks.iter().filter(|t| Some(t.id) != bot).min_by_key(|t| (t.updated_at, t.id.0));
                if let Some(id) = oldest.map(|t| t.id) {
                    overview.tasks.retain(|t| t.id != id);
                    println!("deleted task {}", id.0);
                }
            }
            // Old tasks renamed, in turn, or all at once: outside the window, phones that read them in pages hear of
            // it.
            if let Some(k) = env("SOAK_RENAME_OLD").map(|k| k.parse::<usize>().unwrap()).filter(|k| n % k == 0) {
                let mut oldest: Vec<_> = overview.tasks.iter().map(|t| (t.updated_at, t.id)).collect();
                oldest.sort_unstable();
                let id = oldest[(n / k) % oldest.len().min(100)].1;
                if let Some(task) = overview.tasks.iter_mut().find(|t| t.id == id) {
                    task.title = format!("Renamed at {n}");
                    println!("renamed task {} at {n}", id.0);
                }
            }
            let asked = std::fs::remove_file(dir.join("rename-all")).is_ok();
            if asked || env("SOAK_RENAME_ALL_AT").is_some_and(|j| n == j.parse::<usize>().unwrap()) {
                renames += 1;
                let pad = "·".repeat(env("SOAK_RENAME_PAD").map_or(0, |k| k.parse().unwrap()));
                for task in overview.tasks.iter_mut().filter(|t| t.id.0 >= 10_000) {
                    let name = task.title.split(" (renamed").next().unwrap_or_default().to_string();
                    task.title = format!("{name} (renamed {renames}){pad}");
                }
                println!("renamed every copy ({renames}) at {n}");
            }
            // Writers at work on what the review found: the tasks change, their findings don't.
            if env("SOAK_TALK").is_some() {
                for task in
                    overview.tasks.iter_mut().filter(|t| t.review.as_ref().is_some_and(|r| !r.findings.is_empty()))
                {
                    task.last = format!("Fixing what the review found, step {n}.");
                }
            }
            if working.is_empty() {
                let count = overview.tasks.len();
                if let Some(task) = overview.tasks.get_mut(n % count.max(1)) {
                    task.title = format!("{} ·{n}", task.title.split(" ·").next().unwrap_or_default());
                    task.updated_at += 1;
                }
            } else {
                let id = working[n % working.len()];
                let now =
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
                if let Some(task) = overview.tasks.iter_mut().find(|t| t.id == id) {
                    task.last = format!("Working on step {n} of task {}.", id.0);
                    task.updated_at = now;
                    task.seq += 1;
                    events.push(event(id, task.seq));
                }
                if state_every.is_some_and(|j| n % j == 0) {
                    if let Some(task) = overview.tasks.iter_mut().find(|t| t.id == working[0]) {
                        use duolo_core::wire::TaskState::{NeedsYou, Writing};
                        task.state = if task.state == Writing { NeedsYou } else { Writing };
                        println!("state {} -> {:?} at {now}", working[0].0, task.state);
                    }
                }
            }
            overview.clone()
        };
        link.publish(overview, &events);
        if n % 20 == 0 {
            println!("{}s {:?}", start.elapsed().as_secs(), link.status());
        }
    }
}

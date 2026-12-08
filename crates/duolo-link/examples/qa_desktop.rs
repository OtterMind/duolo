//! A computer with made-up tasks that talk like busy agents, to try a real phone against a server (docs/mobile.md).
//!
//!   cargo run -p duolo-link --example qa_desktop -- <server> <home> [tasks]
//!
//! `home` keeps the pairing between runs. With no phone paired yet it prints a pairing link. Then it reads lines on stdin:
//!
//!   burst <task> <n>             n agent messages to one task at once
//!   stream <tasks> <per_sec> <s> agent messages spread over the first `tasks` tasks, `per_sec` a second for `s` seconds
//!   churn <n>                    n overview changes in a row (tasks going between working and idle)
//!   big <task> <kb>              one long agent message
//!   new <n>                      n new tasks
//!   pause <on|off>               stop or start talking to phones, as the desktop's switch does
//!   pair                         a new pairing link
//!   phones                       the paired phones and whether they are online
//!
//! A message from the phone is logged with how long it took to come (`at` is the phone's clock) and answered by the
//! task's "agent" a moment later, quoting the time it came.

use std::io::BufRead;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use duolo_core::wire::{Overview, ProjectOverview, TaskOverview};
use duolo_core::{Command, CommandResult, Paths, TaskEvent, TaskId};
use duolo_link::{Host, Link, Options, Status};
use serde_json::json;

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

fn say(line: impl std::fmt::Display) {
    let ms = now();
    println!("[{}.{:03}] {line}", ms / 1000 % 100_000, ms % 1000);
}

struct Task {
    id: u64,
    title: String,
    working: bool,
    updated: u64,
    last: String,
    events: Vec<TaskEvent>,
}

#[derive(Default)]
struct Desk {
    tasks: Mutex<Vec<Task>>,
    link: Mutex<Option<Arc<Link>>>,
}

impl Desk {
    fn add_task(&self, title: &str) -> u64 {
        let mut tasks = self.tasks.lock().unwrap();
        let id = tasks.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        tasks.push(Task {
            id,
            title: title.into(),
            working: false,
            updated: now(),
            last: String::new(),
            events: vec![],
        });
        id
    }

    /// Adds a message to a task; the caller publishes.
    fn message(&self, task: u64, speaker: &str, text: String) -> Option<TaskEvent> {
        let mut tasks = self.tasks.lock().unwrap();
        let t = tasks.iter_mut().find(|t| t.id == task)?;
        let event: TaskEvent = serde_json::from_value(json!({
            "task": task, "seq": t.events.len() + 1, "at": now(),
            "type": "message", "speaker": speaker, "agent": 0, "text": text,
        }))
        .unwrap();
        t.events.push(event.clone());
        t.updated = now();
        t.last = text.chars().take(120).collect();
        Some(event)
    }

    fn publish(&self, events: &[TaskEvent]) {
        let link = self.link.lock().unwrap().clone();
        if let Some(link) = link {
            link.publish(self.overview(), events);
        }
    }

    fn task_ids(&self) -> Vec<u64> {
        self.tasks.lock().unwrap().iter().map(|t| t.id).collect()
    }
}

fn agent(kind: &str, name: &str) -> serde_json::Value {
    json!({ "kind": kind, "name": name })
}

impl Host for Desk {
    fn overview(&self) -> Overview {
        let tasks = self.tasks.lock().unwrap();
        let mut list: Vec<TaskOverview> = tasks
            .iter()
            .map(|t| {
                serde_json::from_value(json!({
                    "id": t.id, "project": "qa", "title": t.title, "branch": format!("qa/task-{}", t.id),
                    "status": if t.working { "working" } else { "idle" },
                    "state": if t.working { "writing" } else { "written" },
                    "writer": agent("writer", "Writer"), "reviewer": agent("reviewer", "Reviewer"),
                    "updatedAt": t.updated, "since": t.updated, "last": t.last, "seq": t.events.len(),
                }))
                .unwrap()
            })
            .collect();
        list.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
        let project = ProjectOverview {
            id: "qa".into(),
            name: "qa".into(),
            branch: "main".into(),
            branches: vec!["main".into()],
            host: None,
            missing: vec![],
            agents: None,
        };
        Overview {
            projects: vec![project],
            tasks: list,
            writer: "writer".into(),
            reviewer: "reviewer".into(),
            ..Overview::default()
        }
    }

    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent> {
        let tasks = self.tasks.lock().unwrap();
        tasks
            .iter()
            .find(|t| t.id == task.0)
            .map(|t| t.events.iter().filter(|e| e.seq > after).cloned().collect())
            .unwrap_or_default()
    }

    fn review(&self, _task: TaskId) -> Option<(u64, String)> {
        None
    }

    fn execute(&self, id: &str, command: Command) -> CommandResult {
        let ok = |task: Option<u64>| CommandResult { ok: true, task: task.map(TaskId), error: None };
        match command {
            Command::SendMessage { task, text, .. } => {
                let came = now();
                say(format!("phone → task {}: {text:?} (command {id})", task.0));
                let Some(event) = self.message(task.0, "user", text.clone()) else {
                    return CommandResult { ok: false, task: None, error: Some("taskNotFound".into()) };
                };
                self.publish(&[event]);
                std::thread::sleep(Duration::from_millis(300));
                let reply = format!("Got \"{text}\" at {}.{:03}", came / 1000 % 100_000, came % 1000);
                if let Some(event) = self.message(task.0, "agent", reply) {
                    self.publish(&[event]);
                }
                ok(Some(task.0))
            }
            Command::CreateTask { prompt, .. } => {
                let task = self.add_task(&prompt.chars().take(40).collect::<String>());
                say(format!("phone created task {task} (command {id})"));
                let events: Vec<_> = self.message(task, "user", prompt).into_iter().collect();
                self.publish(&events);
                ok(Some(task))
            }
            Command::CloseTask { task } => {
                self.tasks.lock().unwrap().retain(|t| t.id != task.0);
                say(format!("phone closed task {}", task.0));
                self.publish(&[]);
                ok(None)
            }
            other => {
                say(format!("phone sent {other:?}"));
                ok(None)
            }
        }
    }
}

const WORDS: &[&str] = &[
    "Reading", "the", "order", "export", "module", "and", "its", "tests;", "the", "CSV", "writer", "now", "quotes",
    "fields", "with", "commas,", "and", "dates", "go", "out", "as", "ISO", "8601.", "Running", "pnpm", "test", "next.",
];

fn prose(n: usize, seed: usize) -> String {
    (0..n).map(|i| WORDS[(i * 7 + seed) % WORDS.len()]).collect::<Vec<_>>().join(" ")
}

fn run(desk: &Arc<Desk>, link: &Link, line: &str) {
    let words: Vec<&str> = line.split_whitespace().collect();
    let arg = |i: usize, default: u64| words.get(i).and_then(|w| w.parse().ok()).unwrap_or(default);
    match words.first().copied() {
        Some("burst") => {
            let (task, n) = (arg(1, 1), arg(2, 50));
            let events: Vec<_> =
                (0..n).filter_map(|i| desk.message(task, "agent", format!("#{i} {}", prose(30, i as usize)))).collect();
            say(format!("burst: {} messages to task {task}", events.len()));
            desk.publish(&events);
        }
        Some("stream") => {
            let (count, per_sec, secs) = (arg(1, 5) as usize, arg(2, 10), arg(3, 30));
            let ids: Vec<u64> = desk.task_ids().into_iter().take(count).collect();
            if ids.is_empty() {
                return say("stream: no tasks");
            }
            let desk = desk.clone();
            std::thread::spawn(move || {
                say(format!("stream: {per_sec}/s over tasks {ids:?} for {secs}s"));
                let total = per_sec * secs;
                for i in 0..total {
                    let task = ids[i as usize % ids.len()];
                    let event = desk.message(task, "agent", format!("stream {i}: {}", prose(20, i as usize)));
                    desk.publish(&event.into_iter().collect::<Vec<_>>());
                    std::thread::sleep(Duration::from_millis(1000 / per_sec.max(1)));
                }
                say("stream: done");
            });
        }
        Some("churn") => {
            let n = arg(1, 100);
            if desk.task_ids().is_empty() {
                return say("churn: no tasks");
            }
            for i in 0..n {
                {
                    let mut tasks = desk.tasks.lock().unwrap();
                    let len = tasks.len();
                    let t = &mut tasks[i as usize % len];
                    t.working = !t.working;
                    t.updated = now();
                }
                desk.publish(&[]);
            }
            say(format!("churn: {n} overview changes"));
        }
        Some("big") => {
            let (task, kb) = (arg(1, 1), arg(2, 100));
            let text = prose((kb as usize * 1024) / 6, 3);
            let event = desk.message(task, "agent", text);
            say(format!("big: {kb} KB to task {task}"));
            desk.publish(&event.into_iter().collect::<Vec<_>>());
        }
        Some("new") => {
            for _ in 0..arg(1, 1) {
                let id = desk.add_task("New task");
                let event = desk.message(id, "agent", "Started.".into());
                desk.publish(&event.into_iter().collect::<Vec<_>>());
            }
            say("new: done");
        }
        Some("pause") => {
            link.set_paused(words.get(1) == Some(&"on"));
            say(format!("paused: {}", link.paused()));
        }
        Some("pair") => match link.pair() {
            Ok(pairing) => say(format!("pairing link: {}", pairing.link)),
            Err(e) => say(format!("pairing failed: {e:#}")),
        },
        Some("phones") => {
            for phone in link.phones() {
                say(format!("phone {phone:?}"));
            }
        }
        Some(other) => say(format!("unknown command {other}")),
        None => {}
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(server), Some(home)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: qa_desktop <server> <home> [tasks]");
        std::process::exit(2);
    };
    let count: usize = args.get(3).and_then(|n| n.parse().ok()).unwrap_or(30);
    let desk = Arc::new(Desk::default());
    for i in 0..count {
        let id = desk.add_task(&format!("QA task {}", i + 1));
        for j in 0..40 {
            desk.message(id, if j % 5 == 0 { "user" } else { "agent" }, prose(25, j));
        }
    }
    let options =
        Options { paths: Paths::at(home), server: server.clone(), name: "QA Mac".into(), platform: "mac".into() };
    let link = Arc::new(Link::start(options, desk.clone()));
    *desk.link.lock().unwrap() = Some(link.clone());
    while link.status() != Status::Online {
        std::thread::sleep(Duration::from_millis(100));
    }
    say(format!("online with {count} tasks"));
    if !link.has_phones() {
        run(&desk, &link, "pair");
    }
    desk.publish(&[]);
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        run(&desk, &link, &line);
    }
}

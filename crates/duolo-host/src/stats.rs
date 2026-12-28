//! Usage statistics, unless the user turns them off (Settings → General): which days Duolo was used, and how many tokens
//! the agents used in Duolo's own tasks each day. Never code, conversations, names, paths or the account.
//!
//! - **Only behind the scenes.** Everything runs on one thread; a server that can't be reached is tried again later,
//!   less and less often, and nobody is told. Days not sent yet wait in `~/.duolo/stats.json` for up to
//!   [`KEEP_DAYS`].
//! - **Sending again is harmless.** Each day is sent as its totals, never as what was added: the server keeps the
//!   biggest it was told.
//! - **"Used" is something the user did** (a message to an agent, a new task), not Duolo running: it runs in the
//!   background for days. Nor is what an automation sends to the user's task. "Opened" is its window being in front.
//! - **What it costs**: every [`TICK`] a look at each task's last message, which is in memory. The session records
//!   are read once a day, only what was added since; the first time all of the last [`KEEP_DAYS`] and more.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use duolo_core::config::DEFAULT_SERVER;
use duolo_core::store::{load_json, save_private_json};
use duolo_core::{Paths, Settings};
use duolo_engine::tokens::{DayTokens, Own, OwnDays};
use duolo_engine::{Engine, Registry};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::Runtime;

/// How often it looks whether the user did something.
const TICK: Duration = Duration::from_secs(600);
/// The first look, soon: a day Duolo was open only for a moment counts too.
const FIRST_LOOK: Duration = Duration::from_secs(60);
/// The session records aren't read while Duolo is still starting its agents.
const READ_AFTER: Duration = Duration::from_secs(300);
/// Days older than this are no longer sent (server/src/stats.ts takes a few more).
const KEEP_DAYS: i64 = 30;
/// After a failure, tried again after this long, then twice as long each time up to the longest.
const RETRY: Duration = Duration::from_secs(1800);
const LONGEST_RETRY: Duration = Duration::from_secs(12 * 3600);
/// What agents the user added themselves are called: their ids are the user's words.
const OTHER_AGENT: &str = "other";
/// The most agents a day names (server/src/stats.ts takes no more); the least used of more are sent as [`OTHER_AGENT`].
const MOST_AGENTS: usize = 24;

/// When Duolo's window was in front, for [`tick`] to note.
#[derive(Debug, Default)]
pub struct Front {
    now: bool,
    /// The times it came to the front or left it since last asked (Unix seconds).
    times: Vec<u64>,
}

impl Front {
    pub fn set(&mut self, front: bool) {
        self.set_at(front, unix_now());
    }

    fn set_at(&mut self, front: bool, at: u64) {
        // Told that it isn't in front, when it wasn't (at the start): not a time it was.
        if front || self.now {
            self.times.push(at);
        }
        self.now = front;
    }

    fn take(&mut self, at: u64) -> Vec<u64> {
        if self.now {
            self.times.push(at);
        }
        std::mem::take(&mut self.times)
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// `~/.duolo/stats.json`. Days are local ones, in days since 1970-01-01.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// Random, made when sharing is turned on: tells installations apart, and nothing else.
    install: String,
    /// The day sharing was turned on: nothing from before it is sent.
    since: i64,
    /// The computer's date is before `since`: it was ahead then or is behind now (or the time zone is an earlier one).
    /// Holds that date; what comes after it is sent, and once `since` is reached only what comes after that again.
    behind: Option<i64>,
    days: BTreeMap<i64, Day>,
    /// The sessions of Duolo's tasks and the day each was last seen: tasks get closed and start new sessions.
    sessions: BTreeMap<String, i64>,
    /// The day the tokens were last sent on; the days from the one before it aren't complete there yet.
    tokens_sent: Option<i64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Day {
    opened: bool,
    active: bool,
    sent: bool,
}

impl Saved {
    fn new(today: i64) -> Self {
        Self { install: uuid::Uuid::new_v4().to_string(), since: today, ..Self::default() }
    }

    /// The first day anything is sent of. By a date before `since`, the day after it was seen: that day may have begun
    /// before sharing was turned on.
    fn start(&self) -> i64 {
        self.behind.map_or(self.since, |day| day + 1)
    }

    fn note(&mut self, day: i64, active: bool) {
        if day < self.start() {
            return;
        }
        let had = self.days.entry(day).or_default();
        if !had.opened || (active && !had.active) {
            *had = Day { opened: true, active: active || had.active, sent: false };
        }
    }

    fn prune(&mut self, today: i64) {
        self.days.retain(|day, _| *day > today - KEEP_DAYS);
        self.sessions.retain(|_, day| *day > today - KEEP_DAYS);
    }

    /// The computer's clock was ahead and is right again (or its time zone is an earlier one): nothing happened after
    /// `today`. What was noted for later days goes, and what was sent counts as sent up to today.
    fn settle(&mut self, today: i64) {
        self.behind = (today < self.since).then(|| self.behind.map_or(today, |day| day.min(today)));
        self.days.retain(|day, _| *day <= today);
        self.sessions.values_mut().for_each(|day| *day = (*day).min(today));
        if self.tokens_sent.is_some_and(|day| day > today) {
            // How much of the real days was sent isn't known; the server keeps the biggest totals.
            self.tokens_sent = None;
        }
    }

    /// The first day whose tokens the server may not have in full.
    fn tokens_from(&self, today: i64) -> i64 {
        self.tokens_sent.map_or(self.start(), |sent| sent - 1).max(self.start()).max(today - KEEP_DAYS + 1)
    }

    /// What to send: the days not sent yet, and the days with `tokens`. None when there is nothing new.
    fn body(&self, platform: &str, tokens: &[DayTokens]) -> Option<Value> {
        let unsent = self.days.iter().filter(|(_, d)| !d.sent).map(|(day, _)| *day);
        let mut days: BTreeMap<i64, BTreeMap<&str, duolo_core::tokens::Tokens>> =
            unsent.map(|day| (day, BTreeMap::new())).collect();
        let known = Registry::builtin();
        let known: HashSet<&str> = known.iter().map(|p| p.id()).collect();
        for used in tokens {
            let agent = known.get(used.agent.as_str()).copied().unwrap_or(OTHER_AGENT);
            days.entry(used.day).or_default().entry(agent).or_default().add(&used.tokens);
        }
        let days: Vec<Value> = days
            .into_iter()
            .map(|(day, mut agents)| {
                while agents.len() > MOST_AGENTS {
                    let named = agents.iter().filter(|(agent, _)| **agent != OTHER_AGENT);
                    let Some(least) = named.min_by_key(|(_, t)| t.total()).map(|(agent, _)| *agent) else { break };
                    let tokens = agents.remove(least).unwrap_or_default();
                    agents.entry(OTHER_AGENT).or_default().add(&tokens);
                }
                let did = self.days.get(&day).copied().unwrap_or_default();
                let tokens: Vec<Value> = agents
                    .into_iter()
                    .map(|(agent, t)| {
                        json!({ "agent": agent, "input": t.input, "cacheRead": t.cache_read,
                                "cacheWrite": t.cache_write, "output": t.output })
                    })
                    .collect();
                json!({ "day": date(day), "opened": did.opened, "active": did.active, "tokens": tokens })
            })
            .collect();
        (!days.is_empty()).then(
            || json!({ "install": self.install, "version": duolo_core::build(), "platform": platform, "days": days }),
        )
    }

    /// The server has what [`Saved::body`] gave; `read`: with the tokens up to `today`.
    fn sent(&mut self, today: i64, read: bool) {
        self.days.values_mut().for_each(|day| day.sent = true);
        if read {
            self.tokens_sent = Some(today);
        }
    }
}

/// `YYYY-MM-DD`.
fn date(day: i64) -> String {
    chrono::DateTime::from_timestamp(day * 86_400, 0).map(|t| t.date_naive().to_string()).unwrap_or_default()
}

/// The local day `at` (Unix seconds) is in, `offset` minutes from UTC.
fn day_of(at: u64, offset: i32) -> i64 {
    (at as i64 + i64::from(offset) * 60).div_euclid(86_400)
}

/// Whether statistics may be sent from here at all: a release build with its usual data folder, using Duolo's own
/// server, and not told otherwise by the environment (`DO_NOT_TRACK`, `DUOLO_TELEMETRY_DISABLED`, a CI machine).
pub fn available(server: &str) -> bool {
    let set = |name: &str| duolo_core::process::var_os(name).filter(|v| !v.is_empty());
    let on = |name: &str| set(name).is_some_and(|v| v != "0" && !v.eq_ignore_ascii_case("false"));
    !cfg!(debug_assertions)
        && server.trim_end_matches('/') == DEFAULT_SERVER
        && set(duolo_core::paths::HOME_ENV).is_none()
        && !["DO_NOT_TRACK", "DUOLO_TELEMETRY_DISABLED", "CI"].into_iter().any(on)
}

/// Sharing was turned off: what waited to be sent goes, and the id with it.
pub fn forget(paths: &Paths) -> Result<()> {
    match std::fs::remove_file(paths.stats_file()) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}

/// Starts looking in the background, for as long as Duolo runs.
pub fn start(host: Arc<Runtime>, platform: &'static str) {
    let run = move || {
        let started = Instant::now();
        let mut retry: Option<(Instant, Duration)> = None;
        thread::sleep(FIRST_LOOK);
        loop {
            let waiting = retry.is_some_and(|(at, wait)| at.elapsed() < wait);
            match tick(&host, platform, !waiting, started.elapsed() >= READ_AFTER) {
                Ok(true) => retry = None,
                Ok(false) => {}
                Err(err) => {
                    let wait = retry.map_or(RETRY, |(_, wait)| (wait * 2).min(LONGEST_RETRY));
                    eprintln!("usage statistics not sent, trying again later: {err:#}");
                    retry = Some((Instant::now(), wait));
                }
            }
            thread::sleep(TICK);
        }
    };
    if let Err(err) = thread::Builder::new().name("stats".into()).spawn(run) {
        eprintln!("usage statistics: {err}");
    }
}

/// What was kept. A damaged file starts over, as a new installation; one that can't be read now is an error.
fn load(file: &Path) -> Result<Saved> {
    match load_json(file) {
        Err(err) if err.chain().any(|e| e.is::<serde_json::Error>()) => Ok(Saved::default()),
        result => result,
    }
}

/// Notes what the user did and, when `send`, sends what the server doesn't have; `read`: the session records may be
/// read. True when something was sent.
fn tick(host: &Runtime, platform: &str, send: bool, read: bool) -> Result<bool> {
    let (paths, server) = {
        let engine = host.engine();
        (engine.paths().clone(), engine.config().server.clone())
    };
    // Settings that can't be read now don't say it was turned off: that would forget the installation.
    let settings = || Settings::load(&paths.settings_file());
    let sharing = || settings().map(|s| s.shares_usage());
    let shared = sharing()?;
    let opened = host.front.lock().unwrap_or_else(|p| p.into_inner()).take(unix_now());
    if !shared {
        // Turned off while a tick was saving: the file it left goes too.
        forget(&paths)?;
        return Ok(false);
    }
    // The first-run guide has a switch for it.
    if !available(&server) || settings()?.first_run_over != Some(true) {
        return Ok(false);
    }
    let offset = chrono::Local::now().offset().local_minus_utc() / 60;
    let now = SystemTime::now();
    let today = day_of(now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(), offset);

    let file = paths.stats_file();
    let before = load(&file)?;
    let mut saved = if before.install.is_empty() { Saved::new(today) } else { before.clone() };
    saved.settle(today);
    for at in opened {
        let day = day_of(at, offset);
        if day <= today {
            saved.note(day, false);
        }
    }
    look(&mut host.engine(), &mut saved, today, offset);
    saved.prune(today);
    if saved != before {
        save_private_json(&file, &saved)?;
    }
    if !send {
        return Ok(false);
    }

    let read = read && saved.tokens_sent != Some(today) && saved.tokens_from(today) <= today;
    let tokens = if read {
        let sources = host.engine().token_sources();
        let days = (today - saved.tokens_from(today) + 1) as u32;
        host.tokens.own_days(&sources, &own(&paths, &saved), days, offset, now)
    } else {
        OwnDays::default()
    };
    // Reading may take a while: the user may have turned it off meanwhile.
    if !sharing()? {
        return Ok(false);
    }
    let body = saved.body(platform, &tokens.days);
    if let Some(body) = &body {
        duolo_link::Api::new(&server).send_stats(body)?;
    }
    // A database that couldn't be read is read again with the next try, from the same day.
    let complete = read && tokens.unread.is_none();
    if body.is_some() || complete {
        saved.sent(today, complete);
        if sharing()? {
            save_private_json(&file, &saved)?;
        }
    }
    tokens.unread.map_or(Ok(body.is_some()), Err)
}

/// Notes the days the user last did something in each task, and the tasks' sessions.
fn look(engine: &mut Engine, saved: &mut Saved, today: i64, offset: i32) {
    let tasks = &engine.state().tasks;
    let sessions = tasks.iter().flat_map(|t| t.agents.iter().chain(&t.retired)).filter_map(|a| a.session.clone());
    for session in sessions.collect::<Vec<_>>() {
        saved.sessions.insert(session, today);
    }
    // An automation's or a plan's task starts by itself, and its request is recorded like the user's words.
    let by_user = tasks.iter().filter(|t| t.automation.is_none() && t.plan.is_none());
    for task in by_user.map(|t| t.id).collect::<Vec<_>>() {
        let day = day_of(engine.used_at(task) / 1000, offset);
        if day > today - KEEP_DAYS && day <= today {
            saved.note(day, true);
        }
    }
}

/// Duolo's own sessions: in the folders it makes for tasks and reviews, and those its tasks had elsewhere.
fn own(paths: &Paths, saved: &Saved) -> Own {
    let made = [paths.worktrees(), paths.reviews()];
    // Agents may record the folder with its links resolved.
    let real: Vec<_> = made.iter().filter_map(|dir| duolo_core::paths::real(dir)).collect();
    Own { folders: made.into_iter().chain(real).collect(), sessions: saved.sessions.keys().cloned().collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_core::tokens::Tokens;

    fn used(day: i64, agent: &str, input: u64) -> DayTokens {
        DayTokens { day, agent: agent.into(), tokens: Tokens { input, ..Tokens::default() } }
    }

    #[test]
    fn a_day_is_sent_again_only_when_more_is_known() {
        let mut saved = Saved::new(100);
        saved.note(99, true);
        assert_eq!(saved.body("mac", &[]), None, "nothing from before sharing was turned on");
        saved.note(100, false);
        let body = saved.body("mac", &[]).unwrap();
        assert_eq!(body["install"], saved.install);
        assert_eq!(body["days"], json!([{ "day": "1970-04-11", "opened": true, "active": false, "tokens": [] }]));
        saved.sent(100, false);
        saved.note(100, false);
        assert_eq!(saved.body("mac", &[]), None);
        saved.note(100, true);
        assert_eq!(saved.body("mac", &[]).unwrap()["days"][0]["active"], true);
        // Opened again later the same day: still a day it was used.
        saved.sent(100, false);
        saved.note(100, false);
        assert!(saved.days[&100].active && saved.days[&100].sent);
    }

    #[test]
    fn it_is_on_unless_turned_off() {
        let settings = |share_usage| Settings { share_usage, ..Settings::default() };
        assert!(settings(None).shares_usage() && settings(Some(true)).shares_usage());
        assert!(!settings(Some(false)).shares_usage());
    }

    #[test]
    fn days_wait_while_offline_but_not_for_ever() {
        let mut saved = Saved::new(100);
        for day in 100..=140 {
            saved.note(day, true);
        }
        saved.prune(140);
        let body = saved.body("mac", &[]).unwrap();
        assert_eq!(body["days"].as_array().unwrap().len(), KEEP_DAYS as usize);
        assert_eq!(saved.tokens_from(140), 111);
        // Once sent, from the day before: it wasn't over when it was sent.
        saved.sent(140, true);
        assert_eq!(saved.tokens_from(141), 139);
        assert_eq!(Saved::new(140).tokens_from(140), 140);
    }

    #[test]
    fn the_users_own_agents_arent_named() {
        let saved = Saved::new(100);
        let body = saved.body("mac", &[used(100, "claude", 5), used(100, "acme-secret", 1), used(100, "mine", 2)]);
        let body = body.unwrap();
        let tokens = body["days"][0]["tokens"].as_array().unwrap().clone();
        let input = |agent: &str| tokens.iter().find(|t| t["agent"] == agent).map(|t| t["input"].clone());
        assert_eq!((tokens.len(), input("claude"), input("other")), (2, Some(json!(5)), Some(json!(3))));
        assert!(!body.to_string().contains("acme"));
    }

    #[test]
    fn a_clock_that_was_ahead_is_forgotten() {
        let mut saved = Saved::new(105);
        saved.note(105, true);
        saved.sessions.insert("a".into(), 105);
        saved.sent(105, true);
        saved.settle(100);
        saved.note(100, true);
        assert_eq!((saved.tokens_from(100), saved.sessions["a"]), (101, 100));
        assert!(saved.days.is_empty(), "today may have begun before sharing was turned on");
        saved.settle(101);
        saved.note(101, true);
        assert_eq!((saved.tokens_from(101), saved.days.len()), (101, 1));
        // Turned on long before: from there, within what is kept, and never from after today.
        let mut saved = Saved { since: 90, tokens_sent: Some(105), ..Saved::new(0) };
        saved.settle(100);
        assert_eq!(saved.tokens_from(100), 90);
        let before = saved.clone();
        saved.settle(100);
        assert_eq!(saved, before);
    }

    #[test]
    fn a_clock_that_was_behind_doesnt_send_what_was_before_sharing() {
        let mut saved = Saved::new(105);
        for today in [0, 104, 105] {
            saved.settle(today);
        }
        assert_eq!(saved.tokens_from(105), 105);
        saved.note(104, true);
        assert_eq!(saved.body("mac", &[]), None);
    }

    #[test]
    fn a_file_that_cant_be_read_isnt_a_new_installation() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("stats.json");
        assert_eq!(load(&file).unwrap(), Saved::default());
        std::fs::write(&file, "{ damaged").unwrap();
        assert_eq!(load(&file).unwrap(), Saved::default());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(load(&file).is_err());
    }

    #[test]
    fn the_window_counts_for_each_day_it_was_in_front() {
        let mut front = Front::default();
        front.set_at(false, 1);
        assert_eq!(front.take(2), Vec::<u64>::new());
        front.set_at(true, 10);
        front.set_at(false, 20);
        assert_eq!(front.take(30), [10, 20]);
        // Still in front since: also now.
        front.set_at(true, 40);
        assert_eq!((front.take(50), front.take(60)), (vec![40, 50], vec![60]));
    }

    #[test]
    fn the_least_used_agents_are_sent_together() {
        let known = Registry::builtin();
        let ids: Vec<&str> = known.iter().map(|p| p.id()).take(MOST_AGENTS + 2).collect();
        assert_eq!(ids.len(), MOST_AGENTS + 2);
        let tokens: Vec<_> = ids.iter().enumerate().map(|(i, id)| used(100, id, i as u64 + 1)).collect();
        let body = Saved::new(100).body("mac", &tokens).unwrap();
        let sent = body["days"][0]["tokens"].as_array().unwrap().clone();
        assert_eq!(sent.len(), MOST_AGENTS);
        let other = sent.iter().find(|t| t["agent"] == OTHER_AGENT).unwrap();
        assert_eq!(other["input"], 1 + 2 + 3);
    }

    #[test]
    fn days_are_local() {
        // 23:30 UTC is the next day in Beijing.
        assert_eq!((day_of(84_600, 0), day_of(84_600, 480), day_of(3_600, -120)), (0, 1, -1));
    }

    #[test]
    fn nothing_is_sent_from_a_development_build_or_to_another_server() {
        assert!(!available(DEFAULT_SERVER), "tests are a debug build");
        assert!(!available("https://duolo.example"));
    }
}

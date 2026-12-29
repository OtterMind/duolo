//! Wake-ups: the dispatch bot asks to be woken up later (`duolo wake add`), at a time or once a task stops this
//! round, and Duolo hands it the message it wrote for itself (docs/dispatch-bot.md, "More proactive").
//!
//! The desktop app's background loop calls [`run_due`]. A wake-up on a task only fires after the task was seen
//! working since it was set (the bot usually sets one right after sending work, and the task may not have
//! started yet); a task that never starts within [`START_GRACE_MS`] counts as stopped. An archived task fires too.

use std::sync::Mutex;

use anyhow::Result;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use duolo_core::text::now_secs;
use duolo_core::wire::TaskState;
use duolo_core::{tf, BotWake, State, TaskId, UserError};

use crate::engine::Engine;
use crate::events::now_millis;

/// Wake-ups waiting at once, so a bot stuck in a loop can't pile them up.
pub const MAX_WAKES: usize = 50;

/// How long a task may take to start on what it was sent before a wake-up on it fires anyway.
pub const START_GRACE_MS: u64 = 2 * 60 * 1000;

impl Engine {
    /// Records a wake-up: at `at` (Unix seconds), or after `after_task` stops this round. Returns its id.
    pub fn add_wake(&mut self, message: &str, at: Option<u64>, after_task: Option<TaskId>) -> Result<u64> {
        let message = message.trim();
        if message.is_empty() || at.is_some() == after_task.is_some() {
            return Err(UserError::InvalidTime { text: message.into() }.into());
        }
        if let Some(task) = after_task {
            self.state().task(task).ok_or(UserError::TaskNotFound)?;
            if self.is_bot(task) {
                return Err(UserError::BotTask.into());
            }
        }
        self.update(|state| {
            if state.bot_wakes.len() >= MAX_WAKES {
                return Err(UserError::TooManyWakes { limit: MAX_WAKES }.into());
            }
            let id = state.next_wake_id;
            state.next_wake_id += 1;
            let created_at = now_millis();
            state.bot_wakes.push(BotWake { id, created_at, message: message.into(), at, after_task, armed: false });
            Ok(id)
        })
    }

    /// Cancels a wake-up.
    pub fn remove_wake(&mut self, id: u64) -> Result<()> {
        self.update(|state| {
            let before = state.bot_wakes.len();
            state.bot_wakes.retain(|w| w.id != id);
            if state.bot_wakes.len() == before {
                return Err(UserError::WakeNotFound { wake: id }.into());
            }
            Ok(())
        })
    }
}

#[track_caller]
fn lock(engine: &Mutex<Engine>) -> crate::held::Held<'_> {
    crate::held::lock(engine)
}

/// What a task is doing now, as far as a wake-up cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doing {
    Working,
    Stopped,
    Archived,
    /// Not known (the desktop app isn't writing live states).
    Unknown,
}

fn doing(
    state: &State,
    live: Option<&std::collections::BTreeMap<TaskId, crate::task_status::LiveTask>>,
    task: TaskId,
) -> Doing {
    if state.task(task).is_none() {
        return Doing::Archived;
    }
    match live.and_then(|l| l.get(&task)) {
        None => Doing::Unknown,
        Some(l) if l.reviewing || matches!(l.state, TaskState::Writing | TaskState::Reviewing) => Doing::Working,
        Some(_) => Doing::Stopped,
    }
}

/// Called by the desktop app's background loop: arms wake-ups whose task started working, and hands the bot the
/// ones that are due, in one message. Nothing happens while the bot is off; the wake-ups wait.
pub fn run_due(engine: &Mutex<Engine>) {
    let mut engine = lock(engine);
    if !engine.dispatch_enabled() || engine.state().bot_wakes.is_empty() {
        return;
    }
    let live = crate::task_status::read_live(engine.paths());
    let (now, now_ms) = (now_secs(), now_millis());
    let fired = engine.update(|state| {
        let mut fired = Vec::new();
        let mut keep = Vec::new();
        for mut wake in std::mem::take(&mut state.bot_wakes) {
            let note = match (wake.at, wake.after_task) {
                (Some(at), _) if at <= now => Some(tf("bot.wakeTime", &[("message", &wake.message)])),
                (_, Some(task)) => match doing(state, live.as_ref(), task) {
                    Doing::Working => {
                        wake.armed = true;
                        None
                    }
                    Doing::Stopped if wake.armed || now_ms.saturating_sub(wake.created_at) >= START_GRACE_MS => {
                        let title = state.task(task).map(|t| t.title.clone()).unwrap_or_default();
                        let args =
                            [("id", &task as &dyn std::fmt::Display), ("title", &title), ("message", &wake.message)];
                        Some(tf("bot.wakeTaskStopped", &args))
                    }
                    Doing::Archived => Some(tf(
                        "bot.wakeTaskArchived",
                        &[("id", &task as &dyn std::fmt::Display), ("message", &wake.message)],
                    )),
                    Doing::Stopped | Doing::Unknown => None,
                },
                _ => None,
            };
            match note {
                Some(note) => fired.push(note),
                None => keep.push(wake),
            }
        }
        state.bot_wakes = keep;
        Ok(fired)
    });
    match fired {
        Ok(notes) if !notes.is_empty() => engine.tell_bot_later(&notes.join("\n\n")),
        Ok(_) => {}
        Err(err) => {
            eprintln!("wake: {err:#}");
            duolo_core::errors::failed("bot.wake", &err);
        }
    }
}

/// `--in`: `90s`, `30m`, `2h`, `1d`, or several together (`1h30m`). Returns seconds.
pub fn parse_duration(text: &str) -> Result<u64> {
    let invalid = || UserError::InvalidTime { text: text.into() };
    let mut total = 0u64;
    let mut number = String::new();
    for c in text.trim().chars() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        let unit = match c.to_ascii_lowercase() {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86400,
            _ => return Err(invalid().into()),
        };
        let n: u64 = std::mem::take(&mut number).parse().map_err(|_| invalid())?;
        total = total.saturating_add(n.saturating_mul(unit));
    }
    if !number.is_empty() || total == 0 {
        return Err(invalid().into());
    }
    Ok(total)
}

/// `--at`: `HH:MM` (the next time it comes, today or tomorrow), `YYYY-MM-DD HH:MM` or `YYYY-MM-DDTHH:MM` on this
/// computer's clock, or RFC 3339 with an offset. Returns Unix seconds.
pub fn parse_time<Tz: TimeZone>(text: &str, now: DateTime<Tz>) -> Result<u64> {
    let text = text.trim();
    let invalid = || UserError::InvalidTime { text: text.into() };
    if let Ok(at) = DateTime::parse_from_rfc3339(text) {
        return u64::try_from(at.timestamp()).map_err(|_| invalid().into());
    }
    let tz = now.timezone();
    let local = |naive: NaiveDateTime| tz.from_local_datetime(&naive).earliest().ok_or_else(invalid);
    let at = if let Ok(time) = NaiveTime::parse_from_str(text, "%H:%M") {
        let today = local(now.date_naive().and_time(time))?;
        if today > now {
            today
        } else {
            let tomorrow = now.date_naive().succ_opt().ok_or_else(invalid)?;
            local(tomorrow.and_time(time))?
        }
    } else {
        let naive = ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"]
            .iter()
            .find_map(|f| NaiveDateTime::parse_from_str(text, f).ok())
            .or_else(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(9, 0, 0)))
            .ok_or_else(invalid)?;
        local(naive)?
    };
    u64::try_from(at.timestamp()).map_err(|_| invalid().into())
}

/// When a wake-up fires, in a few words (bot home, `duolo wake ls`).
pub fn describe_when(state: &State, wake: &BotWake) -> String {
    match (wake.at, wake.after_task) {
        (Some(at), _) => tf("wake.at", &[("time", &format_local(at))]),
        (None, Some(task)) => {
            let title = state.task(task).map(|t| t.title.as_str()).unwrap_or_default();
            tf("wake.afterTask", &[("id", &task as &dyn std::fmt::Display), ("title", &title)])
        }
        (None, None) => String::new(),
    }
}

/// `YYYY-MM-DD HH:MM` on this computer's clock.
pub fn format_local(secs: u64) -> String {
    Local.timestamp_opt(secs as i64, 0).single().map(|t| t.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// [`parse_time`] on this computer's clock.
pub fn parse_local_time(text: &str) -> Result<u64> {
    parse_time(text, Local::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine_with_repo;
    use crate::task_status::{write_live, LiveTask};
    use chrono::FixedOffset;

    #[test]
    fn durations_and_times_parse() {
        assert_eq!(parse_duration("90s").unwrap(), 90);
        assert_eq!(parse_duration("1h30m").unwrap(), 5400);
        assert_eq!(parse_duration("2D").unwrap(), 2 * 86400);
        for bad in ["", "5", "m", "1x", "0m"] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
        let tz = FixedOffset::east_opt(8 * 3600).unwrap();
        let now = tz.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap();
        let at = |text| parse_time(text, now).unwrap() as i64;
        assert_eq!(at("11:30"), tz.with_ymd_and_hms(2026, 12, 4, 11, 30, 0).unwrap().timestamp());
        assert_eq!(
            at("09:00"),
            tz.with_ymd_and_hms(2026, 12, 5, 9, 0, 0).unwrap().timestamp(),
            "passed today: tomorrow"
        );
        assert_eq!(at("2026-12-24 18:00"), tz.with_ymd_and_hms(2026, 12, 24, 18, 0, 0).unwrap().timestamp());
        assert_eq!(at("2026-12-24"), tz.with_ymd_and_hms(2026, 12, 24, 9, 0, 0).unwrap().timestamp());
        assert_eq!(at("2026-12-24T18:00:00Z"), 1_798_135_200);
        assert!(parse_time("tomorrow", now).is_err());
    }

    #[test]
    fn wakes_fire_at_their_time_or_once_their_task_has_worked_and_stopped() {
        duolo_core::i18n::set_locale("en");
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let task = engine.create_task(&project, "Fix login").unwrap();
        let gone = engine.create_task(&project, "Old").unwrap();
        assert!(engine.add_wake("check", None, Some(bot)).is_err(), "not on the bot itself");
        assert!(engine.add_wake("both", Some(1), Some(task)).is_err());
        let soon = engine.add_wake("look at the PR", Some(now_secs() - 1), None).unwrap();
        let later = engine.add_wake("tomorrow's thing", Some(now_secs() + 3600), None).unwrap();
        let after = engine.add_wake("review #2", None, Some(task)).unwrap();
        engine.add_wake("archived one", None, Some(gone)).unwrap();
        engine
            .update(|s| {
                s.tasks.retain(|t| t.id != gone);
                Ok(())
            })
            .unwrap();
        let paths = engine.paths().clone();
        let live = |state| write_live(&paths, [(task, LiveTask { state, reviewing: false })]).unwrap();
        live(TaskState::Written);
        let engine = Mutex::new(engine);
        run_due(&engine);
        let pending = |e: &Mutex<Engine>| lock(e).state().bot_wakes.iter().map(|w| w.id).collect::<Vec<_>>();
        assert_eq!(
            pending(&engine),
            [later, after],
            "the due time and the archived task fired; the task hasn't worked yet"
        );
        let inbox = lock(&engine).state().task(bot).unwrap().inbox.join("\n");
        assert!(
            inbox.contains("look at the PR") && inbox.contains("archived one") && !inbox.contains("review #2"),
            "{inbox}"
        );
        assert!(!pending(&engine).contains(&soon));
        live(TaskState::Writing);
        run_due(&engine);
        assert!(lock(&engine).state().bot_wakes.iter().any(|w| w.id == after && w.armed));
        live(TaskState::Written);
        run_due(&engine);
        assert_eq!(pending(&engine), [later]);
        assert!(lock(&engine).state().task(bot).unwrap().inbox.join("\n").contains("review #2"));
        lock(&engine).remove_wake(later).unwrap();
        let err = lock(&engine).remove_wake(later).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("wakeNotFound"));
    }
}

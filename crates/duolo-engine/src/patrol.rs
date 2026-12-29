//! Patrols: Duolo's built-in scheduled checks that cost no tokens, see docs/dispatch-bot.md.
//!
//! They run once a day at `Settings::patrol_hour` in the desktop app's background loop, or right away (home, `duolo patrol run`).
//! Each patrol measures with fixed code and records the result in `State.patrol` for the home; only findings worth handling become a message
//! to the bot, which judges and proposes a plan. No patrols while the bot is off. Adding a patrol is one entry in [`patrols`].

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use chrono::Local;
use duolo_core::text::{format_bytes, format_elapsed, now_secs};
use duolo_core::{t, tf, PatrolReport, Settings, State, TaskId};
use serde::{Deserialize, Serialize};

use crate::engine::Engine;

/// A patrol.
pub trait Patrol: Send + Sync {
    /// The id its settings switch uses.
    fn id(&self) -> &'static str;
    /// Name and one-line description (home, settings), translated.
    fn title(&self) -> String;
    fn body(&self) -> String;
    /// The home's sentence when something needs handling; by default how many.
    fn summary(&self, report: &PatrolReport) -> String {
        tf("home.patrolItems", &[("count", &report.items)])
    }
    /// Runs once: returns the result to record and the message for the bot (None when nothing is worth handling). Slow work outside the lock.
    fn run(&self, engine: &Mutex<Engine>) -> Result<(PatrolReport, Option<String>)>;
}

/// All patrols.
pub fn patrols() -> Vec<Box<dyn Patrol>> {
    vec![Box::new(Worktrees)]
}

#[track_caller]
fn lock(engine: &Mutex<Engine>) -> crate::held::Held<'_> {
    crate::held::lock(engine)
}

/// Called by the desktop app's background loop: runs once when today's hour has come and it hasn't run today.
pub fn run_due(engine: &Mutex<Engine>) {
    let due = {
        let file = lock(engine).paths().settings_file();
        let settings = Settings::load(&file).unwrap_or_default();
        let hour =
            settings.patrol_hour.or(settings.automation_digest_hour).unwrap_or(crate::automation::DEFAULT_DIGEST_HOUR);
        let now = now_secs();
        let mut engine = lock(engine);
        if !engine.dispatch_enabled() {
            return;
        }
        // Checked every 30 s and due once a day: when it isn't, `state.json` is left alone.
        let last = engine.state().patrol.last_run_at;
        if last.is_some_and(|last| !crate::automation::digest_due(last, now, hour, &Local)) {
            return;
        }
        // The first time (just installed) only starts the clock; it runs at the next due hour, not scanning the disk before the user has seen the home.
        engine
            .update(|state| match state.patrol.last_run_at {
                None => {
                    state.patrol.last_run_at = Some(now);
                    Ok(false)
                }
                Some(last) if crate::automation::digest_due(last, now, hour, &Local) => {
                    state.patrol.last_run_at = Some(now);
                    Ok(true)
                }
                Some(_) => Ok(false),
            })
            .unwrap_or(false)
    };
    if due {
        run_now(engine);
    }
}

/// Runs the enabled patrols now and records results; findings go to the bot. Returns how many were sent.
pub fn run_now(engine: &Mutex<Engine>) -> usize {
    let settings = {
        let engine = lock(engine);
        if !engine.dispatch_enabled() {
            return 0;
        }
        Settings::load(&engine.paths().settings_file()).unwrap_or_default()
    };
    let mut told = 0;
    for patrol in patrols().into_iter().filter(|p| settings.patrol_enabled(p.id())) {
        let (report, note) = match patrol.run(engine) {
            Ok(found) => found,
            Err(err) => {
                eprintln!("patrol {}: {err:#}", patrol.id());
                duolo_core::errors::failed("patrol.run", &err);
                continue;
            }
        };
        let mut engine = lock(engine);
        let saved = engine.update(|state| {
            state.patrol.last_run_at = Some(now_secs());
            state.patrol.reports.insert(patrol.id().to_string(), report);
            Ok(())
        });
        if let Err(err) = saved {
            eprintln!("patrol {}: {err:#}", patrol.id());
            duolo_core::errors::failed("patrol.run", &err);
        }
        if let Some(note) = note {
            engine.tell_bot_later(&note);
            told += 1;
        }
    }
    told
}

/// Bytes a directory takes on disk: doesn't follow symlinks, skips what can't be read.
pub(crate) fn disk_usage(path: &Path) -> u64 {
    let Ok(meta) = path.symlink_metadata() else { return 0 };
    if !meta.is_dir() {
        return allocated(&meta);
    }
    let mut total = allocated(&meta);
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            total += allocated(&meta);
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    total
}

/// Space a file really takes (sparse and compressed files count what they use).
#[cfg(unix)]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks() * 512
}

#[cfg(not(unix))]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    meta.len()
}

/// The worktree patrol's id.
pub const WORKTREES: &str = "worktrees";

/// One task the worktree patrol recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeScan {
    pub task: TaskId,
    /// Bytes of build output.
    pub bytes: u64,
    /// Build-output directories (relative to the worktree).
    pub dirs: Vec<String>,
    /// Last activity, Unix seconds.
    pub last_active: u64,
    /// Commits not yet in the base branch.
    pub commits: u32,
    /// Uncommitted files.
    pub files: u32,
}

/// This task's result in the latest worktree patrol.
pub(crate) fn scanned(state: &State, task: TaskId) -> Option<WorktreeScan> {
    worktree_scans(state).into_iter().find(|s| s.task == task)
}

/// All results of the latest worktree patrol, oldest first.
pub fn worktree_scans(state: &State) -> Vec<WorktreeScan> {
    state.patrol.reports.get(WORKTREES).and_then(|r| serde_json::from_value(r.details.clone()).ok()).unwrap_or_default()
}

/// Drops cleaned tasks from the results so the home's numbers follow.
pub(crate) fn forget_cleaned(state: &mut State, task: TaskId) {
    let mut scans = worktree_scans(state);
    scans.retain(|s| s.task != task);
    if let Some(report) = state.patrol.reports.get_mut(WORKTREES) {
        set_scans(report, scans);
    }
}

fn set_scans(report: &mut PatrolReport, scans: Vec<WorktreeScan>) {
    report.items = scans.len() as u32;
    report.bytes = scans.iter().map(|s| s.bytes).sum();
    report.details = serde_json::to_value(scans).unwrap_or_default();
}

/// Worktree cleanup: for tasks idle a long time, how big the build output is and whether archiving would lose anything.
struct Worktrees;

/// A task to measure.
struct Candidate {
    task: TaskId,
    /// Every checkout of the task: its folder name in a multi-repo task (None for a task of one repository), its
    /// folder and its base branch.
    checkouts: Vec<(Option<String>, PathBuf, String)>,
    last_active: u64,
}

impl Patrol for Worktrees {
    fn id(&self) -> &'static str {
        WORKTREES
    }

    fn title(&self) -> String {
        t("home.patrol.worktrees")
    }

    fn body(&self) -> String {
        t("home.patrol.worktrees.body")
    }

    fn summary(&self, report: &PatrolReport) -> String {
        tf("home.patrol.worktrees.found", &[("count", &report.items), ("size", &format_bytes(report.bytes))])
    }

    fn run(&self, engine: &Mutex<Engine>) -> Result<(PatrolReport, Option<String>)> {
        let now = now_secs();
        let (candidates, settings) = {
            let mut engine = lock(engine);
            let settings = Settings::load(&engine.paths().settings_file()).unwrap_or_default();
            let idle = u64::from(settings.patrol_idle_hours.unwrap_or(24)) * 3600;
            let tasks: Vec<_> = engine
                .state()
                .tasks
                .iter()
                .filter(|t| !t.in_place && engine.state().bot != Some(t.id))
                .map(|t| {
                    let checkouts = t
                        .checkouts()
                        .into_iter()
                        .map(|c| (c.name.map(String::from), c.worktree.to_path_buf(), c.base.to_string()))
                        .collect::<Vec<_>>();
                    (t.id, t.worktree.clone(), checkouts, t.created_at)
                })
                .collect();
            let mut candidates = Vec::new();
            for (task, worktree, checkouts, created) in tasks {
                let last_active = (engine.digest(task).at / 1000).max(created);
                if now.saturating_sub(last_active) < idle || engine.task_busy(task) || !worktree.is_dir() {
                    continue;
                }
                candidates.push(Candidate { task, checkouts, last_active });
            }
            (candidates, settings)
        };
        let names = settings.build_dirs();
        let mut scans = Vec::new();
        for c in candidates {
            // Each checkout of a multi-repo task (the folder holding them is no repository): its paths under its name.
            let (mut dirs, mut bytes, mut commits, mut files) = (Vec::new(), 0, 0u32, 0u32);
            for (name, worktree, base) in &c.checkouts {
                for d in duolo_git::build_dirs(worktree, &names).unwrap_or_default() {
                    bytes += disk_usage(&worktree.join(&d));
                    let d = d.to_string_lossy().replace('\\', "/");
                    dirs.push(name.as_ref().map_or_else(|| d.clone(), |name| format!("{name}/{d}")));
                }
                let (c, f) = duolo_git::unmerged(worktree, base).unwrap_or((u32::MAX, u32::MAX));
                commits = commits.saturating_add(c);
                files = files.saturating_add(f);
            }
            if dirs.is_empty() {
                continue;
            }
            scans.push(WorktreeScan { task: c.task, bytes, dirs, last_active: c.last_active, commits, files });
        }
        scans.sort_by_key(|s| s.last_active);
        let mut report = PatrolReport { at: now, ..PatrolReport::default() };
        set_scans(&mut report, scans.clone());
        let min = settings.patrol_min_mb.unwrap_or(1024).saturating_mul(1024 * 1024);
        if scans.is_empty() || report.bytes < min {
            return Ok((report, None));
        }
        let lines = {
            let engine = lock(engine);
            scans.iter().map(|s| worktree_line(engine.state(), s, now)).collect::<Vec<_>>()
        };
        let note = tf(
            "patrol.worktreesFound",
            &[("count", &scans.len()), ("size", &format_bytes(report.bytes)), ("tasks", &lines.join("\n"))],
        );
        Ok((report, Some(note)))
    }
}

/// One line for the bot: number, title, size, directories, idle time, whether archiving loses anything.
fn worktree_line(state: &State, s: &WorktreeScan, now: u64) -> String {
    let title = state.task(s.task).map(|t| t.title.as_str()).unwrap_or_default();
    let mut line = tf(
        "patrol.worktreeLine",
        &[
            ("id", &s.task),
            ("title", &title),
            ("size", &format_bytes(s.bytes)),
            ("dirs", &s.dirs.join(", ")),
            ("idle", &format_elapsed(now.saturating_sub(s.last_active))),
        ],
    );
    // Say nothing when it can't be measured (git failed), so the bot doesn't assume archiving is safe.
    if s.commits != u32::MAX {
        line.push_str(" · ");
        line.push_str(&tf("patrol.unmerged", &[("commits", &s.commits), ("files", &s.files)]));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine_with_repo;

    #[test]
    fn idle_worktrees_with_build_output_are_reported_oldest_first() {
        duolo_core::i18n::set_locale("en");
        let (_dir, mut engine, project) = engine_with_repo();
        let old = engine.create_task(&project, "Old").unwrap();
        let fresh = engine.create_task(&project, "Fresh").unwrap();
        let bare = engine.create_task(&project, "No build output").unwrap();
        for task in [old, fresh] {
            let wt = engine.state().task(task).unwrap().worktree.clone();
            std::fs::write(wt.join(".gitignore"), "target/\n").unwrap();
            std::fs::create_dir_all(wt.join("target/debug")).unwrap();
            std::fs::write(wt.join("target/debug/app"), vec![1u8; 64 * 1024]).unwrap();
        }
        let settings = engine.paths().settings_file();
        // Freshly created tasks all count as recently active: those within 24 hours aren't measured.
        let engine = Mutex::new(engine);
        let (report, note) = Worktrees.run(&engine).unwrap();
        assert!(report.items == 0 && note.is_none());

        Settings::update(&settings, |s| {
            s.patrol_idle_hours = Some(0);
            s.patrol_min_mb = Some(0);
        })
        .unwrap();
        let (report, note) = Worktrees.run(&engine).unwrap();
        let scans: Vec<WorktreeScan> = serde_json::from_value(report.details.clone()).unwrap();
        let mut tasks: Vec<_> = scans.iter().map(|s| s.task).collect();
        assert!(scans.windows(2).all(|w| w[0].last_active <= w[1].last_active), "oldest first");
        tasks.sort();
        assert_eq!(tasks, [old, fresh], "#{bare} without build output doesn't count");
        assert_eq!(scans[0].dirs, ["target"]);
        assert!(scans[0].bytes >= 64 * 1024 && report.bytes == scans.iter().map(|s| s.bytes).sum::<u64>());
        assert_eq!((scans[0].commits, scans[0].files), (0, 1), ".gitignore isn't committed yet");
        let note = note.unwrap();
        assert!(note.contains(&format!("#{old} Old")) && note.contains("target"), "{note}");

        // Not enough to free: the result is recorded but the bot isn't bothered.
        Settings::update(&settings, |s| s.patrol_min_mb = Some(1024)).unwrap();
        let (report, note) = Worktrees.run(&engine).unwrap();
        assert!(report.items == 2 && note.is_none());

        // Cleaned tasks drop out of the results.
        let mut engine = lock(&engine);
        engine
            .update(|state| {
                state.patrol.reports.insert(WORKTREES.into(), report);
                forget_cleaned(state, old);
                Ok(())
            })
            .unwrap();
        assert_eq!(engine.state().patrol.reports[WORKTREES].items, 1);
    }
}

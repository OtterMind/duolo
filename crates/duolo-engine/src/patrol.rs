//! 巡检：Duolo 自带、不花 token 的定时检查，见 docs/dispatch-bot.md。
//!
//! 每天到点（`Settings::patrol_hour`）在桌面应用的后台循环里跑一次，也能马上跑（首页、`duolo patrol run`）。
//! 每个巡检用固定代码统计，结果记在 `State.patrol` 给首页看；发现值得处理的事才写成一条消息交给 bot，
//! 由它判断、提方案。bot 关着时不巡检。加一个巡检只在 [`patrols`] 里加一项。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use anyhow::Result;
use chrono::Local;
use duolo_core::text::{format_bytes, format_elapsed, now_secs};
use duolo_core::{t, tf, PatrolReport, Settings, State, TaskId};
use serde::{Deserialize, Serialize};

use crate::engine::Engine;

/// 一个巡检。
pub trait Patrol: Send + Sync {
    /// 设置里开关用的 id。
    fn id(&self) -> &'static str;
    /// 名字和一句说明（首页、设置页），已经翻译好。
    fn title(&self) -> String;
    fn body(&self) -> String;
    /// 发现了要处理的事时首页上的一句话；默认说有几件。
    fn summary(&self, report: &PatrolReport) -> String {
        tf("home.patrolItems", &[("count", &report.items)])
    }
    /// 跑一次：返回记下的结果，和要告诉 bot 的话（没有值得处理的事时为 None）。费时的事不拿着锁做。
    fn run(&self, engine: &Mutex<Engine>) -> Result<(PatrolReport, Option<String>)>;
}

/// 所有的巡检。
pub fn patrols() -> Vec<Box<dyn Patrol>> {
    vec![Box::new(Worktrees)]
}

fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|p| p.into_inner())
}

/// 桌面应用的后台循环调用：今天到点了、今天还没跑过就跑一次。
pub fn run_due(engine: &Mutex<Engine>) {
    let due = {
        let mut engine = lock(engine);
        if !engine.dispatch_enabled() {
            return;
        }
        let settings = Settings::load(&engine.paths().settings_file()).unwrap_or_default();
        let hour =
            settings.patrol_hour.or(settings.automation_digest_hour).unwrap_or(crate::automation::DEFAULT_DIGEST_HOUR);
        let now = now_secs();
        // 第一次（刚装好）从现在开始算，下一次到点再跑，不在用户还没看首页时就去翻磁盘。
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

/// 马上跑一遍开着的巡检，记下结果；有发现的告诉 bot。返回告诉了 bot 几件。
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
        }
        if let Some(note) = note {
            engine.tell_bot_later(&note);
            told += 1;
        }
    }
    told
}

/// 一个目录在磁盘上占了多少字节：不跟着符号链接走，读不了的跳过。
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

/// 文件实际占的空间（稀疏文件、压缩的按实际的算）。
#[cfg(unix)]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks() * 512
}

#[cfg(not(unix))]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    meta.len()
}

/// 工作目录巡检的 id。
pub const WORKTREES: &str = "worktrees";

/// 工作目录巡检记下的一个任务。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeScan {
    pub task: TaskId,
    /// 构建产物占的字节。
    pub bytes: u64,
    /// 构建产物的目录（相对工作目录）。
    pub dirs: Vec<String>,
    /// 最后一次有动静的时间，Unix 秒。
    pub last_active: u64,
    /// 还没进基准分支的提交。
    pub commits: u32,
    /// 没提交的文件。
    pub files: u32,
}

/// 最近一次工作目录巡检里这个任务的结果。
pub(crate) fn scanned(state: &State, task: TaskId) -> Option<WorktreeScan> {
    worktree_scans(state).into_iter().find(|s| s.task == task)
}

/// 最近一次工作目录巡检的全部结果，旧的在前。
pub fn worktree_scans(state: &State) -> Vec<WorktreeScan> {
    state.patrol.reports.get(WORKTREES).and_then(|r| serde_json::from_value(r.details.clone()).ok()).unwrap_or_default()
}

/// 清理过的任务从结果里去掉，首页的数字跟着变。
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

/// 工作目录清理：好久没动的任务，工作目录里的构建产物有多大、归档会不会丢东西。
struct Worktrees;

/// 要量的一个任务。
struct Candidate {
    task: TaskId,
    worktree: PathBuf,
    base: String,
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
                .map(|t| (t.id, t.worktree.clone(), t.base.clone(), t.created_at))
                .collect();
            let mut candidates = Vec::new();
            for (task, worktree, base, created) in tasks {
                let last_active = (engine.digest(task).at / 1000).max(created);
                if now.saturating_sub(last_active) < idle || engine.task_busy(task) || !worktree.is_dir() {
                    continue;
                }
                candidates.push(Candidate { task, worktree, base, last_active });
            }
            (candidates, settings)
        };
        let names = settings.build_dirs();
        let mut scans = Vec::new();
        for c in candidates {
            let dirs = duolo_git::build_dirs(&c.worktree, &names).unwrap_or_default();
            if dirs.is_empty() {
                continue;
            }
            let bytes = dirs.iter().map(|d| disk_usage(&c.worktree.join(d))).sum();
            let (commits, files) = duolo_git::unmerged(&c.worktree, &c.base).unwrap_or((u32::MAX, u32::MAX));
            let dirs = dirs.iter().map(|d| d.to_string_lossy().replace('\\', "/")).collect();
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

/// 告诉 bot 的一行：编号、标题、多大、哪些目录、多久没动、归档会不会丢东西。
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
    // 量不出来（git 出错）时不说，免得 bot 以为归档不会丢东西。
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
        // 刚建的任务都算刚动过：24 小时内的不量。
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
        assert!(scans.windows(2).all(|w| w[0].last_active <= w[1].last_active), "旧的在前");
        tasks.sort();
        assert_eq!(tasks, [old, fresh], "没有构建产物的 #{bare} 不算");
        assert_eq!(scans[0].dirs, ["target"]);
        assert!(scans[0].bytes >= 64 * 1024 && report.bytes == scans.iter().map(|s| s.bytes).sum::<u64>());
        assert_eq!((scans[0].commits, scans[0].files), (0, 1), ".gitignore 还没提交");
        let note = note.unwrap();
        assert!(note.contains(&format!("#{old} Old")) && note.contains("target"), "{note}");

        // 量出来的不够多：记下结果，但不打扰 bot。
        Settings::update(&settings, |s| s.patrol_min_mb = Some(1024)).unwrap();
        let (report, note) = Worktrees.run(&engine).unwrap();
        assert!(report.items == 2 && note.is_none());

        // 清理过的从结果里去掉。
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

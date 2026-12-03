//! 定时任务（自动运行）：按时间表交给 Agent 一个需求。每次在项目里新建一个任务，或者发进一个已有的任务
//! 接着对话；不针对哪个项目的，放在专门的项目里（[`Engine::automations_project`]）。
//!
//! 时间表是 5 段的 cron，按这台电脑的时区。桌面应用每 [`CHECK_EVERY`] 调一次 [`run_due`]：
//! 到点的先在 [`Engine::update`] 的锁里"领取"（记下这次执行、把下一次往后推），领到的再在锁外建任务、
//! 启动 Agent。桌面应用、终端界面、命令行可能同时开着，领取在锁里做，同一次只会执行一次。
//!
//! 只有桌面应用执行：Agent 进程属于启动它的进程。命令行的"立即运行"只是记下请求（`run_requested`），
//! 由桌面应用下一次检查时执行。应用没开的时候不执行；重新打开后，错过不超过宽限期
//! （`missed_grace_minutes`，默认 12 小时）的补跑一次，更早的记为错过。同一个定时任务上一次建的任务
//! 还在干活时，这次跳过，不排队。
//!
//! 结果：建的任务标题是"定时任务名 · 月-日 时:分"，Agent 做完时用 `duolo report` 报告结果（[`report_instructions`]），
//! 没报告的由桌面应用在任务停下来时按状态记（[`Engine::follow_up_automations`]）。发现问题、没做成、等你处理的
//! 马上告诉调度 bot；正常的只进每天的汇总（[`send_digest`]，默认早上 9 点），由 bot 写成一段总结给你。
//! 等你处理超过 [`REMIND_AFTER_SECS`] 还没人管的再提醒一次；连续失败 [`FAILURES_TO_PAUSE`] 次自动暂停，免得每次白跑。
//! 结果正常、没改代码、你也没再管的任务，过几天自动归档（[`archive_quiet`]），侧边栏不被一串同名任务塞满。

use std::path::Path;
use std::str::FromStr;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Local, TimeZone, Utc};
use croner::Cron;
use duolo_core::text::{derive_title, now_secs, truncate_chars};
use duolo_core::{
    t, tf, AgentKind, Automation, AutomationId, AutomationRun, Permission, ProjectId, RunOutcome, RunResult, RunStatus,
    RunTrigger, Settings, State, TaskId, UserError,
};

use crate::engine::{Engine, TaskOptions};
use crate::status::AgentStatus;

/// 桌面应用多久检查一次。时间表精确到分钟，半分钟查一次不会错过。
pub const CHECK_EVERY: Duration = Duration::from_secs(30);

/// 专门放"不针对哪个项目"的定时任务的文件夹，在 `~/DuoloProjects` 里。
pub const AUTOMATIONS_FOLDER: &str = "Automations";

/// Agent 没报告时，记下它最后一句话的前多少个字当总结。
const SUMMARY_CHARS: usize = 800;
/// 每天的汇总里，每次执行的总结带前多少个字（bot 要细节可以自己去看任务）。
const DIGEST_SUMMARY_CHARS: usize = 300;
/// 没设置过时几点汇总。
const DEFAULT_DIGEST_HOUR: u8 = 9;
/// 连续失败几次自动暂停。
pub const FAILURES_TO_PAUSE: usize = 3;
/// 等你处理多久还没人管，再提醒一次。
const REMIND_AFTER_SECS: u64 = 30 * 60;
/// 没设置过时，结果正常又没改代码的任务过几天归档。
const DEFAULT_ARCHIVE_DAYS: u32 = 3;

/// 一直停在"正在建任务"超过这么久（应用在建任务时退出了），记为中断。
const STALE_STARTING_SECS: u64 = 10 * 60;

/// 跳过的原因，对应语言包里的 `automation.skip.<reason>`。
pub mod skip {
    /// 错过了宽限期（应用没开、电脑睡着了）。
    pub const MISSED: &str = "missed";
    /// 上一次建的任务还在干活。
    pub const BUSY: &str = "busy";
    /// 建任务时应用退出了。
    pub const INTERRUPTED: &str = "interrupted";
}

/// 新建、修改定时任务时填的内容。
#[derive(Debug, Clone)]
pub struct AutomationDraft {
    /// 空的时候按需求起名。
    pub name: String,
    /// 每次在哪个项目里新建任务；None 时不针对哪个项目（见 [`Engine::automations_project`]）。
    pub project: Option<ProjectId>,
    /// 发进这个任务接着对话，不新建任务；这时不看 `project`、`agent`、`base`。
    pub task: Option<TaskId>,
    pub prompt: String,
    pub agent: Option<AgentKind>,
    pub base: Option<String>,
    pub cron: String,
}

/// 解析时间表：5 段的 cron（分 时 日 月 星期），或者 `@daily` 这样的别名。不接受精确到秒的 6 段写法。
pub fn parse_cron(expr: &str) -> Result<Cron, UserError> {
    let expr = expr.trim();
    let invalid = || UserError::InvalidSchedule { expr: expr.to_string() };
    if !expr.starts_with('@') && expr.split_whitespace().count() != 5 {
        return Err(invalid());
    }
    Cron::from_str(expr).map_err(|_| invalid())
}

/// `after` 之后（不含）下一次的时间，按 `tz` 时区。算不出来（例如 2 月 30 日）时为 None。
fn next_in<Tz: TimeZone>(cron: &Cron, after: u64, tz: &Tz) -> Option<u64> {
    let from = DateTime::<Utc>::from_timestamp(i64::try_from(after).ok()?, 0)?.with_timezone(tz);
    let next = cron.find_next_occurrence(&from, false).ok()?;
    u64::try_from(next.timestamp()).ok()
}

/// `now` 之前（含）最近一次的时间。
fn latest_in<Tz: TimeZone>(cron: &Cron, now: u64, tz: &Tz) -> Option<u64> {
    let at = DateTime::<Utc>::from_timestamp(i64::try_from(now).ok()?, 0)?.with_timezone(tz);
    let latest = cron.find_previous_occurrence(&at, true).ok()?;
    u64::try_from(latest.timestamp()).ok()
}

/// 按这台电脑的时区，`after` 之后下一次的时间。
pub fn next_run(expr: &str, after: u64) -> Option<u64> {
    next_in(&parse_cron(expr).ok()?, after, &Local)
}

/// 这台电脑时区的"月-日 时:分"，定时任务建的任务标题用。
fn short_time(secs: u64) -> String {
    local_time(secs).get(5..).unwrap_or_default().to_string()
}

/// 告诉定时任务建的 Agent 没人在旁边看着、做完时用 `duolo report` 报告结果。写给模型看的，用英文。
pub(crate) fn report_instructions(name: &str, language: &str) -> String {
    format!(
        "This was started by the Duolo automation \"{name}\", and nobody is watching it live. When you have \
         finished, run `duolo report <ok|attention|failed> \"<summary>\"`: ok when all is well and nothing needs the \
         user, attention when you found something the user should look at or decide, failed when you could not do \
         the job. Write the summary in {language}, in a few lines: what you did or checked, what you found, and what \
         the user needs to do, if anything."
    )
}

/// 这台电脑时区的"年-月-日 时:分"，命令行显示用。
pub fn local_time(secs: u64) -> String {
    i64::try_from(secs)
        .ok()
        .and_then(|s| Local.timestamp_opt(s, 0).single())
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// 一个定时任务这次检查要做的事。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    scheduled_for: u64,
    trigger: RunTrigger,
    /// 跳过时的原因；None 时去建任务。
    skip: Option<&'static str>,
}

/// 决定一个定时任务这次要不要执行，以及下一次的时间。`busy`：上一次建的任务还在干活。
/// 返回 None 表示这次什么都不做。
fn plan<Tz: TimeZone>(automation: &Automation, now: u64, tz: &Tz, busy: bool) -> Option<(Plan, Option<u64>)> {
    let skip_if_busy = |plan: Plan| Plan { skip: plan.skip.or(busy.then_some(skip::BUSY)), ..plan };
    if automation.run_requested {
        let plan = Plan { scheduled_for: now, trigger: RunTrigger::Manual, skip: None };
        return Some((skip_if_busy(plan), automation.next_run_at));
    }
    let due = automation.next_run_at.filter(|&at| at <= now)?;
    if !automation.enabled {
        return None;
    }
    let cron = parse_cron(&automation.cron).ok()?;
    // 错过了好几次（应用关了几天）只算最近一次。
    let scheduled_for = latest_in(&cron, now, tz).unwrap_or(due).max(due);
    let next = next_in(&cron, now, tz);
    let grace = u64::from(automation.missed_grace_minutes) * 60 + 2 * CHECK_EVERY.as_secs();
    let plan = Plan { scheduled_for, trigger: RunTrigger::Scheduled, skip: None };
    if now.saturating_sub(scheduled_for) > grace {
        return Some((Plan { skip: Some(skip::MISSED), ..plan }, next));
    }
    Some((skip_if_busy(plan), next))
}

/// 领到、要去建任务的一次执行。
#[derive(Debug, Clone)]
struct Launch {
    automation: Automation,
    scheduled_for: u64,
}

/// 在锁里领取到点的执行：记下这次执行（跳过的直接记结果），把下一次往后推。
fn claim<Tz: TimeZone>(state: &mut State, now: u64, tz: &Tz, busy: &[AutomationId]) -> Vec<Launch> {
    let mut launches = Vec::new();
    for automation in &mut state.automations {
        for run in &mut automation.runs {
            if run.outcome == RunOutcome::Starting && now.saturating_sub(run.at) > STALE_STARTING_SECS {
                run.outcome = RunOutcome::Skipped { reason: skip::INTERRUPTED.into() };
            }
        }
        let starting = automation.runs.iter().any(|r| r.outcome == RunOutcome::Starting);
        let Some((plan, next)) = plan(automation, now, tz, starting || busy.contains(&automation.id)) else {
            continue;
        };
        automation.next_run_at = next;
        automation.run_requested = false;
        let outcome = match plan.skip {
            Some(reason) => RunOutcome::Skipped { reason: reason.into() },
            None => RunOutcome::Starting,
        };
        if outcome == RunOutcome::Starting {
            launches.push(Launch { automation: automation.clone(), scheduled_for: plan.scheduled_for });
        }
        automation.push_run(AutomationRun {
            scheduled_for: plan.scheduled_for,
            at: now,
            trigger: plan.trigger,
            outcome,
            result: None,
        });
    }
    launches
}

fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|p| p.into_inner())
}

/// 执行到点的定时任务，返回新建的任务；到了汇总的时间顺便汇总（[`send_digest`]）。桌面应用定期调用；
/// 建任务要几秒，不拿着锁做。
pub fn run_due(engine: &Mutex<Engine>) -> Vec<TaskId> {
    let launches = {
        let mut engine = lock(engine);
        let busy = engine.busy_automations();
        let now = now_secs();
        match engine.update(|state| Ok(claim(state, now, &Local, &busy))) {
            Ok(launches) => launches,
            Err(err) => {
                eprintln!("automations: {err:#}");
                return Vec::new();
            }
        }
    };
    let mut started = Vec::new();
    for launch in launches {
        let result = launch_one(engine, &launch);
        let outcome = match &result {
            Ok(task) => RunOutcome::Started { task: *task },
            Err(err) => {
                eprintln!("automation {} failed: {err:#}", launch.automation.id);
                let user = err.chain().find_map(|e| e.downcast_ref::<UserError>());
                RunOutcome::Failed {
                    error: user.map_or("internal", UserError::code).into(),
                    params: user
                        .map(|e| e.params().into_iter().map(|(k, v)| (k.to_string(), v)).collect())
                        .unwrap_or_default(),
                }
            }
        };
        let id = launch.automation.id;
        let mut guard = lock(engine);
        let recorded = guard.update(|state| {
            if let Some(run) = state
                .automation_mut(id)
                .and_then(|a| a.runs.iter_mut().rev().find(|r| r.scheduled_for == launch.scheduled_for))
            {
                run.outcome = outcome;
            }
            Ok(pause_if_failing(state, id))
        });
        match recorded {
            Ok(Some(name)) => guard.tell_bot_paused(&name),
            Ok(None) => {}
            Err(err) => eprintln!("automation {id}: {err:#}"),
        }
        drop(guard);
        started.extend(result.ok());
    }
    lock(engine).remind_waiting();
    send_digest(engine);
    archive_quiet(engine);
    started
}

/// 可以自动归档的任务（只看状态）：定时任务建的、这次结果正常、结果出来已经过了 `days` 天。
/// 还要看有没有改动、你有没有再管它，见 [`archive_quiet`]。
fn quiet_tasks(state: &State, now: u64, days: u32) -> Vec<(TaskId, u64)> {
    if days == 0 {
        return Vec::new();
    }
    let age = u64::from(days) * 24 * 3600;
    state
        .tasks
        .iter()
        .filter(|t| t.automation.is_some() && state.bot != Some(t.id) && !t.in_place)
        .filter_map(|t| {
            let (_, run) = run_of(state, t.id)?;
            let result = run.result.as_ref()?;
            (result.status == RunStatus::Ok && now.saturating_sub(result.at) >= age).then_some((t.id, result.at))
        })
        .collect()
}

/// 把结果正常、没改代码、之后你也没再跟它说话、Agent 也没在干活的定时任务的任务归档（设置里的
/// `automation_archive_days`，没设置过时 3 天）。改动统计在后台算，还没算好的下次再看。归档要几秒，不拿着锁做。
pub fn archive_quiet(engine: &Mutex<Engine>) {
    let quiet: Vec<TaskId> = {
        let mut engine = lock(engine);
        let days = Settings::load(&engine.paths().settings_file())
            .unwrap_or_default()
            .automation_archive_days
            .unwrap_or(DEFAULT_ARCHIVE_DAYS);
        let candidates = quiet_tasks(engine.state(), now_secs(), days);
        candidates
            .into_iter()
            .filter(|&(task, at)| {
                let busy = engine.writer_key(task).is_ok_and(|key| {
                    matches!(engine.agent_status(key), AgentStatus::Running | AgentStatus::NeedsInput)
                });
                let touched = engine.digest(task).user_at > at * 1000;
                let unchanged = engine.diff_stat(task).is_some_and(|stat| stat.files == 0);
                !busy && !touched && unchanged
            })
            .map(|(task, _)| task)
            .collect()
    };
    for task in quiet {
        if let Err(err) = crate::ops::close_task(engine, task) {
            eprintln!("automation: cannot archive task {task}: {err:#}");
        }
    }
}

/// 建任务、启动写代码的 Agent（第一次启动带着需求）；发进已有任务的，像用户发消息一样发过去
/// （Agent 没在运行时接着上次的会话启动）。
fn launch_one(engine: &Mutex<Engine>, launch: &Launch) -> Result<TaskId> {
    let automation = &launch.automation;
    if let Some(task) = automation.task {
        // 已有的任务启动时没带定时任务的说明，报告结果的要求跟着需求一起发过去。
        let mut engine = lock(engine);
        let report = report_instructions(&automation.name, engine.reply_language());
        engine.send_message(task, &format!("{}\n\n{report}", automation.prompt))?;
        return Ok(task);
    }
    // 定时任务没人守着回答，什么都不问。标题带上时间，一个定时任务建的一串任务分得清是哪一次。
    let opts = TaskOptions {
        title: Some(format!("{} · {}", automation.name, short_time(launch.scheduled_for))),
        writer: automation.agent.clone(),
        base: automation.base.clone(),
        permission: Some(Permission::Full),
        ..TaskOptions::default()
    };
    let task = crate::ops::create_task(engine, &automation.project, &automation.prompt, &opts)?;
    let mut engine = lock(engine);
    engine.update(|state| {
        if let Some(task) = state.task_mut(task) {
            task.automation = Some(automation.id);
        }
        Ok(())
    })?;
    let key = engine.writer_key(task)?;
    engine.start_agent(key)?;
    // 初始化命令没跑起来不影响 Agent 干活，打开任务时还能在终端里看到、重新运行。
    let _ = engine.start_setup(task);
    Ok(task)
}

impl Engine {
    /// 上一次建的任务（发进已有任务的：那个任务）还在干活（在跑、或在等用户回答）的定时任务。
    fn busy_automations(&mut self) -> Vec<AutomationId> {
        let last: Vec<(AutomationId, TaskId)> =
            self.state.automations.iter().filter_map(|a| Some((a.id, a.task.or_else(|| a.last_task())?))).collect();
        last.into_iter()
            .filter(|&(_, task)| {
                self.writer_key(task)
                    .is_ok_and(|key| matches!(self.agent_status(key), AgentStatus::Running | AgentStatus::NeedsInput))
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// 专门放"不针对哪个项目"的定时任务的项目：`~/DuoloProjects/Automations`，第一次用时新建。
    /// 它在侧边栏里和别的项目一样，这些定时任务建的任务都在这里，不混进用户的代码项目。
    pub fn automations_project(&mut self) -> Result<ProjectId> {
        self.automations_project_in(&duolo_core::process::projects_dir())
    }

    fn automations_project_in(&mut self, parent: &Path) -> Result<ProjectId> {
        if let Some(id) = self.state.automations_project.clone().filter(|id| self.state.project(id).is_some()) {
            return Ok(id);
        }
        let dir = parent.join(AUTOMATIONS_FOLDER);
        let id = if dir.is_dir() {
            // 用户移除过这个项目，文件夹还在：接着用。
            if !duolo_git::is_repo_root(&dir) {
                duolo_git::init_repo(&dir)?;
            }
            self.add_project(&dir)?
        } else {
            self.create_project_folder(parent, AUTOMATIONS_FOLDER)?
        };
        self.update(|state| {
            state.automations_project = Some(id.clone());
            Ok(())
        })?;
        Ok(id)
    }

    /// 检查填的内容，补上默认的名字，定下在哪个项目。
    pub(crate) fn check_draft(&mut self, draft: &AutomationDraft) -> Result<(String, Cron, ProjectId)> {
        if let Some(agent) = &draft.agent {
            self.agents.get(agent)?;
        }
        let cron = parse_cron(&draft.cron)?;
        let name = match draft.name.trim() {
            "" => derive_title(&draft.prompt),
            name => name.to_string(),
        };
        let project = match (draft.task, &draft.project) {
            (Some(task), _) => self.state.task(task).ok_or(UserError::TaskNotFound)?.project.clone(),
            (None, Some(project)) => {
                self.state.project(project).ok_or(UserError::ProjectNotFound)?;
                project.clone()
            }
            (None, None) => self.automations_project()?,
        };
        Ok((name, cron, project))
    }

    /// 新建定时任务。
    pub fn add_automation(&mut self, draft: AutomationDraft) -> Result<AutomationId> {
        let (name, cron, project) = self.check_draft(&draft)?;
        let now = now_secs();
        let in_task = draft.task.is_some();
        self.update(|state| {
            let id = state.allocate_automation_id();
            state.automations.push(Automation {
                id,
                name,
                project,
                prompt: draft.prompt.trim().to_string(),
                task: draft.task,
                agent: draft.agent.filter(|_| !in_task),
                base: draft.base.filter(|b| !in_task && !b.trim().is_empty()),
                cron: draft.cron.trim().to_string(),
                enabled: true,
                auto_paused: false,
                next_run_at: next_in(&cron, now, &Local),
                missed_grace_minutes: Automation::default_grace(),
                run_requested: false,
                created_at: now,
                runs: Vec::new(),
            });
            Ok(id)
        })
    }

    /// 修改定时任务。执行记录保留，下一次的时间按新的时间表重新算。
    pub fn update_automation(&mut self, id: AutomationId, draft: AutomationDraft) -> Result<()> {
        self.state.automation(id).ok_or(UserError::AutomationNotFound)?;
        let (name, cron, project) = self.check_draft(&draft)?;
        let next = next_in(&cron, now_secs(), &Local);
        let in_task = draft.task.is_some();
        self.update(|state| {
            let automation = state.automation_mut(id).ok_or(UserError::AutomationNotFound)?;
            automation.name = name;
            automation.project = project;
            automation.prompt = draft.prompt.trim().to_string();
            automation.task = draft.task;
            automation.agent = draft.agent.filter(|_| !in_task);
            automation.base = draft.base.filter(|b| !in_task && !b.trim().is_empty());
            automation.cron = draft.cron.trim().to_string();
            automation.next_run_at = next;
            Ok(())
        })
    }

    /// 删除定时任务。它建过的任务留着。
    pub fn remove_automation(&mut self, id: AutomationId) -> Result<()> {
        self.update(|state| {
            state.automation(id).ok_or(UserError::AutomationNotFound)?;
            state.automations.retain(|a| a.id != id);
            Ok(())
        })
    }

    /// 暂停或恢复。恢复时从现在起算下一次，暂停期间的不补跑。
    pub fn set_automation_enabled(&mut self, id: AutomationId, enabled: bool) -> Result<()> {
        let now = now_secs();
        self.update(|state| {
            let automation = state.automation_mut(id).ok_or(UserError::AutomationNotFound)?;
            if enabled && !automation.enabled {
                automation.next_run_at = parse_cron(&automation.cron).ok().and_then(|c| next_in(&c, now, &Local));
            }
            automation.enabled = enabled;
            automation.auto_paused = false;
            Ok(())
        })
    }

    /// 要求立即运行一次，由桌面应用下一次检查时执行（桌面应用里点的会马上检查）。
    pub fn request_automation_run(&mut self, id: AutomationId) -> Result<()> {
        self.update(|state| {
            state.automation_mut(id).ok_or(UserError::AutomationNotFound)?.run_requested = true;
            Ok(())
        })
    }
}

/// 定时任务的一次执行在状态里的位置：哪个定时任务、它的第几条执行记录。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RunRef {
    pub automation: AutomationId,
    /// 执行记录在 `runs` 里的位置（锁外拿到的，写之前按 `at` 再认一次）。
    pub at: u64,
}

/// 这个任务是哪个定时任务哪一次建的（发进已有任务的：最近一次发给它的）。
fn run_of(state: &State, task: TaskId) -> Option<(RunRef, &AutomationRun)> {
    state
        .automations
        .iter()
        .flat_map(|a| a.runs.iter().map(move |r| (a.id, r)))
        .filter(|(_, r)| r.outcome == RunOutcome::Started { task })
        .max_by_key(|(_, r)| r.at)
        .map(|(automation, run)| (RunRef { automation, at: run.at }, run))
}

/// 把结果记到这次执行上。
fn set_result(state: &mut State, run: RunRef, result: RunResult) {
    if let Some(r) = state.automation_mut(run.automation).and_then(|a| a.runs.iter_mut().find(|r| r.at == run.at)) {
        r.result = Some(result);
    }
}

/// 连续失败到 [`FAILURES_TO_PAUSE`] 次就自动暂停，返回刚暂停的定时任务的名字（要告诉 bot）。
fn pause_if_failing(state: &mut State, id: AutomationId) -> Option<String> {
    let automation = state.automation_mut(id)?;
    if !automation.enabled || automation.failures_in_a_row() < FAILURES_TO_PAUSE {
        return None;
    }
    automation.enabled = false;
    automation.auto_paused = true;
    Some(automation.name.clone())
}

/// 一次执行现在怎么样，给 bot 看的一句话：有结果的说结果，没有的说执行到哪了。
fn run_status_text(run: &AutomationRun) -> String {
    match (&run.result, &run.outcome) {
        (Some(result), _) => t(&format!("automation.result.{}", result.status.code())),
        (None, RunOutcome::Started { .. } | RunOutcome::Starting) => t("automation.result.running"),
        (None, RunOutcome::Skipped { reason }) => t(&format!("automation.skip.{reason}")),
        (None, RunOutcome::Failed { .. }) => t("automation.runFailedUnknown"),
    }
}

/// 该汇总了吗：到了今天（按 `tz`）的 `hour` 点、上次汇总（`last`）在那之前时为 true。
fn digest_due<Tz: TimeZone>(last: u64, now: u64, hour: u8, tz: &Tz) -> bool {
    let target = DateTime::<Utc>::from_timestamp(i64::try_from(now).unwrap_or(i64::MAX), 0)
        .map(|local| local.with_timezone(tz).date_naive())
        .and_then(|day| day.and_hms_opt(u32::from(hour.min(23)), 0, 0))
        .and_then(|at| tz.from_local_datetime(&at).earliest())
        .and_then(|at| u64::try_from(at.timestamp()).ok());
    target.is_some_and(|target| now >= target && last < target)
}

/// 汇总里的每一行：`since` 之后（不含）开始的每次执行。
fn digest_lines(state: &State, since: u64) -> Vec<String> {
    let mut runs: Vec<(&Automation, &AutomationRun)> = state
        .automations
        .iter()
        .flat_map(|a| a.runs.iter().map(move |r| (a, r)))
        .filter(|(_, r)| r.at > since && r.outcome != RunOutcome::Starting)
        .collect();
    runs.sort_by_key(|(_, r)| r.scheduled_for);
    runs.into_iter()
        .map(|(a, r)| {
            let task = match r.outcome {
                RunOutcome::Started { task } => format!(" #{task}"),
                _ => String::new(),
            };
            let summary = r.result.as_ref().map(|x| truncate_chars(x.summary.trim(), DIGEST_SUMMARY_CHARS));
            let mut line = tf(
                "bot.digestLine",
                &[
                    ("name", &a.name),
                    ("when", &short_time(r.scheduled_for)),
                    ("task", &task),
                    ("status", &run_status_text(r)),
                ],
            );
            if let Some(summary) = summary.filter(|s| !s.is_empty()) {
                line.push_str("\n  ");
                line.push_str(&summary.replace('\n', "\n  "));
            }
            line
        })
        .collect()
}

/// 每天到点（设置里的 `automation_digest_hour`，没设置过时 9 点）把上次汇总以来定时任务的执行发给 bot，
/// 由它写成一段总结。这段时间没有执行的不打扰 bot。桌面应用检查定时任务时顺便调用。
pub fn send_digest(engine: &Mutex<Engine>) {
    let mut engine = lock(engine);
    let hour = Settings::load(&engine.paths().settings_file())
        .unwrap_or_default()
        .automation_digest_hour
        .unwrap_or(DEFAULT_DIGEST_HOUR);
    let now = now_secs();
    let lines = engine.update(|state| match state.automation_digest_at {
        // 第一次：从现在开始算，下一次到点再汇总。
        None => {
            state.automation_digest_at = Some(now);
            Ok(None)
        }
        Some(since) if digest_due(since, now, hour, &Local) => {
            state.automation_digest_at = Some(now);
            Ok(Some(digest_lines(state, since)))
        }
        Some(_) => Ok(None),
    });
    match lines {
        Ok(Some(lines)) if !lines.is_empty() => {
            let note = tf("bot.automationDigest", &[("count", &lines.len()), ("runs", &lines.join("\n"))]);
            engine.tell_bot_later(&note);
        }
        Ok(_) => {}
        Err(err) => eprintln!("automation digest: {err:#}"),
    }
}

impl Engine {
    /// Agent 报告定时任务这次执行的结果（`duolo report`）。发现问题、没做成的马上告诉 bot。
    pub fn report_run(&mut self, task: TaskId, status: RunStatus, summary: &str) -> Result<AutomationId> {
        let (run, name) = {
            let (run, _) = run_of(self.state(), task).ok_or(UserError::NotAutomationRun)?;
            let name = self.state().automation(run.automation).map(|a| a.name.clone()).unwrap_or_default();
            (run, name)
        };
        let result =
            RunResult { status, summary: summary.trim().to_string(), at: now_secs(), reported: true, reminded: false };
        let paused = self.update(|state| {
            set_result(state, run, result.clone());
            Ok(pause_if_failing(state, run.automation))
        })?;
        if status.urgent() {
            self.tell_bot_about_run(&name, task, &result);
        }
        if let Some(name) = paused {
            self.tell_bot_paused(&name);
        }
        Ok(run.automation)
    }

    /// 这个任务有没有在等结果的定时任务执行：还没有结果，或者 Duolo 替它记了"等你处理"（答完会接着做）。
    pub(crate) fn awaits_run_result(&self, task: TaskId) -> bool {
        run_of(self.state(), task).is_some_and(|(_, run)| match &run.result {
            None => true,
            Some(r) => !r.reported && r.status == RunStatus::Waiting,
        })
    }

    /// 定时任务建的任务这一轮停下来了，Agent 没有报告结果：按停下来时的状态记，最后一句话（等你处理的：问题）
    /// 当总结。等你处理、出错的马上告诉 bot；做完的只进每天的汇总。
    pub(crate) fn follow_up_automations(&mut self) {
        for (key, code) in std::mem::take(&mut self.live.run_stops) {
            if self.writer_key(key.task).ok() != Some(key) || !self.awaits_run_result(key.task) {
                continue;
            }
            let Some((run, _)) = run_of(self.state(), key.task) else { continue };
            let digest = self.digest(key.task);
            // 需求还没送到就停下来了（Agent 刚启动，先空闲一下才接需求）：不算这一轮做完。
            if matches!(code, "idle" | "exited") && digest.user_at < run.at * 1000 {
                continue;
            }
            let (status, summary) = match code {
                "needs_input" => (RunStatus::Waiting, crate::dispatch::prompt_text(&digest)),
                "idle" => (RunStatus::Ok, truncate_chars(digest.last.trim(), SUMMARY_CHARS)),
                _ => (RunStatus::Failed, truncate_chars(digest.last.trim(), SUMMARY_CHARS)),
            };
            let result = RunResult { status, summary, at: now_secs(), reported: false, reminded: false };
            let name = self.state().automation(run.automation).map(|a| a.name.clone()).unwrap_or_default();
            let paused = match self.update(|state| {
                set_result(state, run, result.clone());
                Ok(pause_if_failing(state, run.automation))
            }) {
                Ok(paused) => paused,
                Err(err) => {
                    eprintln!("automation {}: {err:#}", run.automation);
                    continue;
                }
            };
            if status.urgent() {
                self.tell_bot_about_run(&name, key.task, &result);
            }
            if let Some(name) = paused {
                self.tell_bot_paused(&name);
            }
        }
    }

    /// 等你处理超过 [`REMIND_AFTER_SECS`]、Agent 还停在那里的，再告诉 bot 一次（每次执行只提醒一次）。
    pub(crate) fn remind_waiting(&mut self) {
        let now = now_secs();
        let due: Vec<(RunRef, TaskId, String, u64)> = self
            .state()
            .automations
            .iter()
            .flat_map(|a| a.runs.iter().map(move |r| (a, r)))
            .filter_map(|(a, r)| {
                let RunOutcome::Started { task } = r.outcome else { return None };
                let result = r.result.as_ref()?;
                let stale = now.saturating_sub(result.at) >= REMIND_AFTER_SECS;
                (result.status == RunStatus::Waiting && !result.reported && !result.reminded && stale)
                    .then(|| (RunRef { automation: a.id, at: r.at }, task, a.name.clone(), result.at))
            })
            .collect();
        for (run, task, name, since) in due {
            let still = self.writer_key(task).is_ok_and(|key| self.agent_status(key) == AgentStatus::NeedsInput);
            if !still {
                continue;
            }
            let marked = self.update(|state| {
                if let Some(r) =
                    state.automation_mut(run.automation).and_then(|a| a.runs.iter_mut().find(|r| r.at == run.at))
                {
                    if let Some(result) = r.result.as_mut() {
                        result.reminded = true;
                    }
                }
                Ok(())
            });
            if marked.is_ok() {
                let minutes = now.saturating_sub(since) / 60;
                self.tell_bot_later(&tf(
                    "bot.automationStillWaiting",
                    &[("name", &name), ("task", &task), ("minutes", &minutes)],
                ));
            }
        }
    }

    fn tell_bot_paused(&mut self, name: &str) {
        self.tell_bot_later(&tf("bot.automationPaused", &[("name", &name), ("count", &FAILURES_TO_PAUSE)]));
    }

    fn tell_bot_about_run(&mut self, name: &str, task: TaskId, result: &RunResult) {
        let note = tf(
            "bot.automationResult",
            &[
                ("name", &name),
                ("task", &task),
                ("status", &t(&format!("automation.result.{}", result.status.code()))),
                ("summary", &result.summary),
            ],
        );
        self.tell_bot_later(&note);
    }
}

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;

    use super::*;

    /// 东八区。
    fn tz() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    /// 东八区的某个时间对应的 Unix 秒。
    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> u64 {
        tz().with_ymd_and_hms(y, m, d, h, min, 0).unwrap().timestamp() as u64
    }

    fn automation(cron: &str, next: u64) -> Automation {
        Automation {
            id: AutomationId(1),
            name: "Nightly".into(),
            project: ProjectId("shop".into()),
            prompt: "Fix flaky tests".into(),
            task: None,
            agent: None,
            base: None,
            cron: cron.into(),
            enabled: true,
            auto_paused: false,
            next_run_at: Some(next),
            missed_grace_minutes: Automation::default_grace(),
            run_requested: false,
            created_at: 0,
            runs: Vec::new(),
        }
    }

    #[test]
    fn parses_five_fields_and_aliases_only() {
        assert!(parse_cron("0 9 * * 1-5").is_ok());
        assert!(parse_cron(" @daily ").is_ok());
        for bad in ["", "0 9 * *", "0 0 9 * * *", "61 9 * * *", "every day"] {
            assert!(matches!(parse_cron(bad), Err(UserError::InvalidSchedule { .. })), "{bad}");
        }
    }

    #[test]
    fn next_time_follows_the_time_zone() {
        let cron = parse_cron("0 9 * * 1-5").unwrap();
        // 2026-11-27 是星期五。
        assert_eq!(next_in(&cron, at(2026, 11, 27, 8, 0), &tz()), Some(at(2026, 11, 27, 9, 0)));
        assert_eq!(next_in(&cron, at(2026, 11, 27, 9, 0), &tz()), Some(at(2026, 11, 30, 9, 0)), "跳过周末，不含当前");
        assert_eq!(latest_in(&cron, at(2026, 11, 29, 12, 0), &tz()), Some(at(2026, 11, 27, 9, 0)));
    }

    #[test]
    fn runs_when_due_and_moves_on() {
        let a = automation("0 9 * * *", at(2026, 11, 27, 9, 0));
        assert_eq!(plan(&a, at(2026, 11, 27, 8, 59), &tz(), false), None, "还没到");
        let (plan_, next) = plan(&a, at(2026, 11, 27, 9, 0) + 20, &tz(), false).unwrap();
        assert_eq!(plan_, Plan { scheduled_for: at(2026, 11, 27, 9, 0), trigger: RunTrigger::Scheduled, skip: None });
        assert_eq!(next, Some(at(2026, 11, 28, 9, 0)));
    }

    #[test]
    fn catches_up_once_within_grace_and_skips_older() {
        // 应用关了三天，12 点打开：只补最近一次（当天 9 点）。
        let a = automation("0 9 * * *", at(2026, 11, 24, 9, 0));
        let (p, next) = plan(&a, at(2026, 11, 27, 12, 0), &tz(), false).unwrap();
        assert_eq!((p.scheduled_for, p.skip), (at(2026, 11, 27, 9, 0), None));
        assert_eq!(next, Some(at(2026, 11, 28, 9, 0)));
        // 每周一次，错过了 3 天：超过 12 小时宽限，记为错过。
        let weekly = automation("0 9 * * 1", at(2026, 11, 23, 9, 0));
        let (p, next) = plan(&weekly, at(2026, 11, 26, 9, 0), &tz(), false).unwrap();
        assert_eq!(p.skip, Some(skip::MISSED));
        assert_eq!(next, Some(at(2026, 11, 30, 9, 0)));
    }

    #[test]
    fn busy_and_paused() {
        let a = automation("0 9 * * *", at(2026, 11, 27, 9, 0));
        let (p, _) = plan(&a, at(2026, 11, 27, 9, 1), &tz(), true).unwrap();
        assert_eq!(p.skip, Some(skip::BUSY));
        let paused = Automation { enabled: false, ..a.clone() };
        assert_eq!(plan(&paused, at(2026, 11, 27, 9, 1), &tz(), false), None);
        // 暂停了也能手动运行，下一次的时间不变。
        let manual = Automation { run_requested: true, ..paused };
        let (p, next) = plan(&manual, at(2026, 11, 27, 9, 1), &tz(), false).unwrap();
        assert_eq!((p.trigger, p.skip, next), (RunTrigger::Manual, None, Some(at(2026, 11, 27, 9, 0))));
    }

    #[test]
    fn claims_once_and_records_runs() {
        let mut state = State::default();
        state.automations.push(automation("0 9 * * *", at(2026, 11, 27, 9, 0)));
        let now = at(2026, 11, 27, 9, 0) + 5;
        let launches = claim(&mut state, now, &tz(), &[]);
        assert_eq!(launches.len(), 1);
        let a = &state.automations[0];
        assert_eq!(a.runs.last().map(|r| &r.outcome), Some(&RunOutcome::Starting));
        assert_eq!(a.next_run_at, Some(at(2026, 11, 28, 9, 0)));
        assert!(claim(&mut state, now + 30, &tz(), &[]).is_empty(), "同一次不会领两遍");
        // 一直停在"正在建任务"（应用退出了）：过一阵记为中断，之后照常执行。
        let later = at(2026, 11, 28, 9, 0) + 5;
        assert_eq!(claim(&mut state, later, &tz(), &[]).len(), 1);
        let runs = &state.automations[0].runs;
        assert_eq!(runs[0].outcome, RunOutcome::Skipped { reason: skip::INTERRUPTED.into() });
        assert_eq!(runs[1].outcome, RunOutcome::Starting);
    }

    #[test]
    fn keeps_recent_runs_only() {
        let mut a = automation("@hourly", 0);
        for i in 0..(Automation::KEEP_RUNS as u64 + 5) {
            let outcome = RunOutcome::Skipped { reason: skip::BUSY.into() };
            a.push_run(AutomationRun {
                scheduled_for: i,
                at: i,
                trigger: RunTrigger::Scheduled,
                outcome,
                result: None,
            });
        }
        assert_eq!(a.runs.len(), Automation::KEEP_RUNS);
        assert_eq!(a.runs[0].scheduled_for, 5);
    }

    /// 用真的引擎走一遍：立即运行建出任务、记在执行记录里；没到点的不动。
    #[cfg(unix)]
    #[test]
    fn run_now_creates_a_task() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        duolo_git::init_repo(&repo).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(
            home.join("config.toml"),
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n",
        )
        .unwrap();
        let mut opened = Engine::open(duolo_core::Paths::at(&home)).unwrap();
        let project = opened.add_project(&repo).unwrap();
        let draft = AutomationDraft {
            name: String::new(),
            project: Some(project.clone()),
            task: None,
            prompt: "Fix flaky tests".into(),
            agent: None,
            base: None,
            cron: "0 9 1 1 *".into(),
        };
        let id = opened.add_automation(draft).unwrap();
        assert_eq!(opened.state().automation(id).unwrap().name, "Fix flaky tests", "没填名字时按需求起名");
        let engine = Mutex::new(opened);
        assert!(run_due(&engine).is_empty(), "没到点");

        lock(&engine).request_automation_run(id).unwrap();
        let started = run_due(&engine);
        assert_eq!(started.len(), 1);
        let (existing, in_task, tasks) = {
            let mut guard = lock(&engine);
            let task = guard.state().task(started[0]).unwrap().clone();
            assert_eq!((task.automation, task.prompt.as_str()), (Some(id), "Fix flaky tests"));
            assert!(task.title.starts_with("Fix flaky tests · "), "标题带上时间：{}", task.title);
            assert!(guard.instructions(task.id).is_none_or(|i| i.contains("duolo report")));
            assert_eq!(task.permission, Some(Permission::Full), "定时任务没人回答，都不问");
            let automation = guard.state().automation(id).unwrap();
            assert!(!automation.run_requested);
            let run = automation.runs.last().unwrap();
            assert_eq!((run.trigger, &run.outcome), (RunTrigger::Manual, &RunOutcome::Started { task: task.id }));

            // 发进已有的任务：项目跟着那个任务，不看 Agent 和分支。
            let existing = guard.create_task_with(&project, "Keep the docs in sync", &TaskOptions::default()).unwrap();
            let draft = AutomationDraft {
                name: "Docs".into(),
                project: None,
                task: Some(existing),
                prompt: "Check the docs again".into(),
                agent: Some(AgentKind("claude".into())),
                base: Some("main".into()),
                cron: "@daily".into(),
            };
            let in_task = guard.add_automation(draft).unwrap();
            let saved = guard.state().automation(in_task).unwrap();
            assert_eq!(
                (&saved.project, saved.task, &saved.agent, &saved.base),
                (&project, Some(existing), &None, &None)
            );
            guard.request_automation_run(in_task).unwrap();
            (existing, in_task, guard.state().tasks.len())
        };
        // 不新建任务，记下发进去的那个。
        assert_eq!(run_due(&engine), vec![existing]);
        let mut guard = lock(&engine);
        assert_eq!(guard.state().tasks.len(), tasks);
        let run = guard.state().automation(in_task).unwrap().runs.last().unwrap();
        assert_eq!(run.outcome, RunOutcome::Started { task: existing });
        guard.shutdown();
    }

    #[test]
    fn digest_once_a_day_after_the_hour() {
        let nine = at(2026, 12, 3, 9, 0);
        assert!(!digest_due(at(2026, 12, 2, 9, 1), at(2026, 12, 3, 8, 59), 9, &tz()), "还没到点");
        assert!(digest_due(at(2026, 12, 2, 9, 1), nine, 9, &tz()));
        assert!(digest_due(at(2026, 12, 1, 9, 0), at(2026, 12, 3, 15, 0), 9, &tz()), "电脑睡了一上午，醒来补发");
        assert!(!digest_due(nine + 30, at(2026, 12, 3, 23, 0), 9, &tz()), "今天发过了");
        assert!(digest_due(at(2026, 12, 3, 9, 0), at(2026, 12, 3, 18, 0), 18, &tz()), "改成晚上 6 点");
    }

    /// 连续失败（建任务失败、或任务没做成）到 3 次自动暂停；跳过的不算也不打断，成功一次就重新数。
    #[test]
    fn pauses_after_failures_in_a_row() {
        let failed = |status| RunResult { status, summary: String::new(), at: 0, reported: true, reminded: false };
        let run = |outcome: RunOutcome, result: Option<RunResult>| AutomationRun {
            scheduled_for: 0,
            at: 0,
            trigger: RunTrigger::Scheduled,
            outcome,
            result,
        };
        let started = || RunOutcome::Started { task: TaskId(1) };
        let mut state = State::default();
        let mut a = automation("0 9 * * *", 0);
        a.push_run(run(RunOutcome::Failed { error: "internal".into(), params: Default::default() }, None));
        a.push_run(run(started(), Some(failed(RunStatus::Ok))));
        a.push_run(run(started(), Some(failed(RunStatus::Failed))));
        a.push_run(run(RunOutcome::Skipped { reason: skip::MISSED.into() }, None));
        a.push_run(run(RunOutcome::Failed { error: "internal".into(), params: Default::default() }, None));
        assert_eq!(a.failures_in_a_row(), 2, "成功之前的不算，跳过的不打断");
        state.automations.push(a);
        assert_eq!(pause_if_failing(&mut state, AutomationId(1)), None);

        state.automations[0].push_run(run(started(), Some(failed(RunStatus::Failed))));
        assert_eq!(pause_if_failing(&mut state, AutomationId(1)).as_deref(), Some("Nightly"));
        let a = &state.automations[0];
        assert!(!a.enabled && a.auto_paused);
        assert_eq!(pause_if_failing(&mut state, AutomationId(1)), None, "已经停了，不再告诉 bot");

        // 还在做、在等你的不算失败。
        let mut b = automation("0 9 * * *", 0);
        b.push_run(run(started(), Some(failed(RunStatus::Failed))));
        b.push_run(run(started(), None));
        assert_eq!(b.failures_in_a_row(), 0);
    }

    /// 只归档定时任务建的、结果正常、出结果满了天数的；设成 0 天不归档。
    #[test]
    fn quiet_tasks_are_old_ok_runs() {
        use duolo_core::Task;
        let mut state = State::default();
        let day = 24 * 3600;
        let task = |id: u64, automation: Option<AutomationId>| {
            let mut task: Task = serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": "t", "prompt": "", "branch": "b", "base": "main",
                "worktree": "/tmp/x", "created_at": 0, "agents": []
            }))
            .unwrap();
            task.automation = automation;
            task
        };
        let result =
            |status, at| Some(RunResult { status, summary: String::new(), at, reported: true, reminded: false });
        let mut a = automation("0 9 * * *", 0);
        for (id, status, at) in [(1, RunStatus::Ok, 0), (2, RunStatus::Attention, 0), (3, RunStatus::Ok, 3 * day)] {
            state.tasks.push(task(id, Some(a.id)));
            a.push_run(AutomationRun {
                scheduled_for: id,
                at: id,
                trigger: RunTrigger::Scheduled,
                outcome: RunOutcome::Started { task: TaskId(id) },
                result: result(status, at),
            });
        }
        state.tasks.push(task(4, None));
        state.automations.push(a);
        let now = 4 * day;
        assert_eq!(quiet_tasks(&state, now, 3), vec![(TaskId(1), 0)], "有问题的、刚出结果的、不是定时任务建的都留着");
        assert!(quiet_tasks(&state, now, 0).is_empty());
    }

    #[test]
    fn digest_lists_runs_since_the_last_one() {
        let mut state = State::default();
        let mut a = automation("0 9 * * *", 0);
        let run = |at: u64, outcome: RunOutcome, result: Option<RunResult>| AutomationRun {
            scheduled_for: at,
            at,
            trigger: RunTrigger::Scheduled,
            outcome,
            result,
        };
        let ok = RunResult {
            status: RunStatus::Ok,
            summary: "No flaky tests\ntoday".into(),
            at: 0,
            reported: true,
            reminded: false,
        };
        a.push_run(run(100, RunOutcome::Started { task: TaskId(7) }, None));
        a.push_run(run(200, RunOutcome::Started { task: TaskId(8) }, Some(ok)));
        a.push_run(run(300, RunOutcome::Skipped { reason: skip::BUSY.into() }, None));
        a.push_run(run(400, RunOutcome::Starting, None));
        state.automations.push(a);
        let lines = digest_lines(&state, 100);
        assert_eq!(lines.len(), 2, "上次之前的、正在建任务的不算：{lines:?}");
        assert!(lines[0].contains("Nightly") && lines[0].contains("#8"), "{}", lines[0]);
        assert!(lines[0].contains(&t("automation.result.ok")));
        assert!(lines[0].ends_with("No flaky tests\n  today"), "总结缩进在下面：{}", lines[0]);
        assert!(lines[1].contains(&t("automation.skip.busy")));
    }

    /// 不针对哪个项目的定时任务：第一次用时建专门的项目，之后接着用；被移除了再用时重新加回来。
    #[cfg(unix)]
    #[test]
    fn makes_a_project_for_automations() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let mut engine = Engine::open(duolo_core::Paths::at(&home)).unwrap();
        let parent = dir.path().join("DuoloProjects");
        let id = engine.automations_project_in(&parent).unwrap();
        assert!(duolo_git::is_repo_root(&parent.join(AUTOMATIONS_FOLDER)));
        assert_eq!(engine.state().automations_project.as_ref(), Some(&id));
        assert_eq!(engine.automations_project_in(&parent).unwrap(), id);
        engine.remove_project(&id).unwrap();
        assert_eq!(engine.automations_project_in(&parent).unwrap(), id, "文件夹还在，加回来");
        assert_eq!(engine.state().projects.len(), 1);
    }
}

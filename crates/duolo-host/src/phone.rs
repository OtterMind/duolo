//! What phones see of a host (`duolo_core::wire::Overview`): its projects, tasks, agents, plans and automations, as
//! the desktop sends them. A remote host computes its own (the `phone_overview` command) and the desktop merges them
//! with this computer's (docs/design/wsl-host.md, section 9). Reminders stay on the desktop. Appearance stays on the phone.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use duolo_core::text::truncate_chars;
use duolo_core::wire::{feature, Notice, NoticeReason};
use duolo_core::wire::{
    AgentOption, AutomationOverview, AutomationRunOverview, BotAskOverview, BotEntryOverview, BotGroupOverview,
    BotHomeOverview, BotWakeOverview, DiffOverview, FindingOverview, Overview, PlanActionOverview,
    PlanAutomationOverview, PlanItemOverview, PlanOverview, ProjectOverview, PromptOverview, ReviewOverview,
    TaskOverview, TaskState, UnreadMessage, VoiceOverview,
};
use duolo_core::{
    AgentKind, AgentRole, AutomationRun, Command, CommandResult, RunOutcome, RunTrigger, TaskEvent, TaskId,
};
use duolo_engine::automation::LatestRuns;
use duolo_engine::Engine;

use serde_json::json;

use crate::hosts::Hosts;
use crate::view::{ReviewView, Snapshot};
use crate::HostState;

const PLAN_PROMPT_CHARS: usize = 2_000;
/// How much of a task's last message phones get: they show its first sentence, so a long report needn't go whole.
const LAST_CHARS: usize = 200;
/// Phones get every run an automation keeps, for its run history; the newest ones come with their summary, older
/// ones only say when, what they came to and their task, so the overview stays small.
const AUTOMATION_SUMMARIES: usize = 5;

/// 项目的分支列表多久重新读一次（要跑 git，不放进 250 毫秒一次的快照里）。
const BRANCHES_TTL: Duration = Duration::from_secs(60);

/// How long phones are shown a project that couldn't be added.
const ADDING_FAILED_SHOWN: Duration = Duration::from_secs(600);

/// What was read for one key, when (none yet: never), and whether it is being read again in the background.
#[derive(Debug, Default)]
struct Cached<T> {
    at: Option<Instant>,
    value: T,
    reading: bool,
}

/// What the overview reads off the disk, by key (a project's folder). The caller holds the engine's lock, so it
/// gets what was read last and a stale entry is read again on a thread of its own (git, a folder walk); the next
/// overview has it.
#[derive(Debug)]
struct BgCache<T>(Arc<Mutex<HashMap<String, Cached<T>>>>);

impl<T> Default for BgCache<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T> Clone for BgCache<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

/// The projects' current branch and all their branches.
type BranchCache = BgCache<(String, Vec<String>)>;

/// The most branches a project lists to phones: the overview has to stay small, and phones search what they get.
const PHONE_BRANCHES: usize = 200;

/// The local branches, then the remote ones with no local branch of the same name (`duolo_git::base_branches`).
/// The branches of repository `repo` (as phones name it) of `project`, as phones are sent them.
pub(crate) fn repo_branches(
    engine: &Mutex<duolo_engine::Engine>,
    project: &str,
    repo: &str,
) -> Option<(String, Vec<String>)> {
    let id = duolo_core::ProjectId(project.to_string());
    let path = duolo_engine::dispatch::repos_named(engine, &id, &[repo.to_string()]).ok()?.pop()?;
    Some(read_branches(&path))
}

/// How many folders a phone is shown of one folder: the rest are left out (it browses into one instead).
const PHONE_FOLDERS: usize = 500;

/// The folders in `path` on this computer, for a phone adding one as a project ([`duolo_core::wire::PhoneMessage::Folders`]):
/// the folder's own path, the one above it, and those in it by name (hidden ones left out), each marked when it is a
/// repository. None: the home folder. `Err` is an error code.
pub(crate) fn list_folders(
    path: Option<&str>,
) -> Result<(String, Option<String>, Vec<duolo_core::wire::FolderEntry>), String> {
    let root = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => duolo_core::process::home_dir(),
    };
    let not_a_folder = || duolo_core::UserError::NotAFolder { path: root.display().to_string() }.code().to_string();
    if !root.is_absolute() {
        return Err(not_a_folder());
    }
    let entries = std::fs::read_dir(&root).map_err(|_| not_a_folder())?;
    let mut folders: Vec<duolo_core::wire::FolderEntry> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            // A link to a folder counts as one (`is_dir` follows it).
            (!name.starts_with('.') && path.is_dir()).then(|| duolo_core::wire::FolderEntry {
                repo: path.join(".git").exists(),
                path: path.display().to_string(),
                name,
            })
        })
        .collect();
    folders.sort_by_key(|f| f.name.to_lowercase());
    folders.truncate(PHONE_FOLDERS);
    let parent = root.parent().map(|p| p.display().to_string());
    Ok((root.display().to_string(), parent, folders))
}

/// The branch new tasks start from in some of a project's repositories (project settings), by the names phones know
/// them by ([`ProjectOverview::repos`]).
fn repo_bases(project: &duolo_core::Project) -> std::collections::BTreeMap<String, String> {
    project.repo_bases.iter().map(|(repo, base)| (duolo_engine::repo_name(&project.root, repo), base.clone())).collect()
}

/// Only agents with account support expose a switcher. Even agents without it record a default account at launch.
fn writer_account(
    engine: &Engine,
    kind: &AgentKind,
    started: Option<String>,
    pinned: Option<TaskId>,
    chosen: &mut HashMap<AgentKind, String>,
) -> Option<String> {
    engine.available_agent(kind).ok()?.account_env()?;
    if let Some(account) = started.or_else(|| pinned.and_then(|id| engine.next_writer_account(id))) {
        return Some(account);
    }
    Some(chosen.entry(kind.clone()).or_insert_with(|| engine.chosen_account(kind).id()).clone())
}

fn read_branches(root: &Path) -> (String, Vec<String>) {
    let list = duolo_git::base_branches(root).unwrap_or_default();
    (
        duolo_git::current_branch(root).unwrap_or_default(),
        list.into_iter().take(PHONE_BRANCHES).map(|b| b.name).collect(),
    )
}

/// A task's last message as phones read it: from its first line of text (as `Excerpt.first` on the phone finds it, past
/// blank lines and code blocks), at most [`LAST_CHARS`]. Phones show only its first sentence.
fn last_preview(last: &str) -> String {
    let mut code = false;
    let mut offset = 0;
    for line in last.split_inclusive('\n') {
        let text = line.trim();
        if text.starts_with("```") {
            code = !code;
        } else if !code && !text.is_empty() {
            return truncate_chars(&last[offset..], LAST_CHARS);
        }
        offset += line.len();
    }
    truncate_chars(last, LAST_CHARS)
}

impl<T: Clone + Default + Send + 'static> BgCache<T> {
    /// What is kept for `key` now, if it was ever read.
    #[cfg(test)]
    fn peek(&self, key: &str) -> Option<T> {
        let cache = self.0.lock().unwrap_or_else(|e| e.into_inner());
        cache.get(key).filter(|entry| entry.at.is_some()).map(|entry| entry.value.clone())
    }

    fn get(&self, key: &str, ttl: Duration, read: impl FnOnce() -> T + Send + 'static) -> T {
        self.get_then(key, ttl, read, |_, _| {})
    }

    /// [`Self::get`], and once a new value is kept, `changed` is told (when it differs from the one kept before):
    /// told after it is kept, so one who reads it then gets the new value.
    fn get_raising(
        &self,
        key: &str,
        ttl: Duration,
        read: impl FnOnce() -> T + Send + 'static,
        changed: Option<Arc<duolo_core::wake::Signal>>,
    ) -> T
    where
        T: PartialEq,
    {
        self.get_then(key, ttl, read, move |had, now| {
            if had.is_none_or(|had| had != *now) {
                changed.inspect(|c| c.raise());
            }
        })
    }

    /// [`Self::get`], `then` given the value kept before (None: never read) and the new one, once that is kept.
    fn get_then(
        &self,
        key: &str,
        ttl: Duration,
        read: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(Option<T>, &T) + Send + 'static,
    ) -> T {
        let mut cache = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let entry = cache.entry(key.to_string()).or_default();
        let stale = entry.at.is_none_or(|at| at.elapsed() >= ttl);
        if stale && !entry.reading {
            entry.reading = true;
            let cache = self.clone();
            let key = key.to_string();
            let spawned = std::thread::Builder::new().name("duolo-phone-read".into()).spawn(move || {
                let value = read();
                let had = {
                    let mut cache = cache.0.lock().unwrap_or_else(|e| e.into_inner());
                    let kept = Cached { at: Some(Instant::now()), value: value.clone(), reading: false };
                    cache.insert(key, kept).filter(|had| had.at.is_some()).map(|had| had.value)
                };
                // Kept first: one told reads the new value.
                then(had, &value);
            });
            if spawned.is_err() {
                entry.reading = false;
            }
        }
        entry.value.clone()
    }
}

/// A project's repositories as phones name them ([`ProjectOverview::repos`]): by their folder in it, one from
/// elsewhere by its own name. None when it holds one or none: a task there needs no choice.
fn repo_names(project: &duolo_core::Project) -> Vec<String> {
    let repos = duolo_engine::project_repos(project);
    if repos.len() < 2 {
        return Vec::new();
    }
    repos.iter().map(|r| duolo_engine::repo_name(&project.root, r)).collect()
}

/// One run of an automation as phones get it; `stopped` as [`LatestRuns::stopped`] tells, `summary` false leaves its
/// result's summary out.
fn run_overview(stopped: bool, r: &AutomationRun, summary: bool) -> AutomationRunOverview {
    let (status, reason, task) = match (&r.result, &r.outcome) {
        (Some(result), RunOutcome::Started { task }) => (result.status.code(), None, Some(*task)),
        (None, RunOutcome::Started { task }) if stopped => ("stopped", None, Some(*task)),
        (None, RunOutcome::Started { task }) => ("running", None, Some(*task)),
        (_, RunOutcome::Starting) => ("running", None, None),
        (_, RunOutcome::Skipped { reason }) => ("skipped", Some(reason.clone()), None),
        (_, RunOutcome::Failed { .. }) => ("error", None, None),
    };
    let at = if r.trigger == RunTrigger::Manual { r.at } else { r.scheduled_for };
    AutomationRunOverview {
        at: at * 1000,
        task,
        status: status.into(),
        reason,
        summary: r
            .result
            .as_ref()
            .filter(|_| summary)
            .map(|x| truncate_chars(x.summary.trim(), PLAN_PROMPT_CHARS))
            .unwrap_or_default(),
    }
}

/// 给 `duolo_link` 用的电脑端。
/// Builds the phones' overview; keeps the projects' branches, read in the background.
#[derive(Debug, Default)]
pub struct PhoneView {
    branches: BranchCache,
    /// Each project's repositories, by its folder (a walk of the folder: read like the branches).
    repos: BgCache<Vec<String>>,
    /// Projects being added from a phone ([`Overview::adding`]), with when a failed one gave up.
    adding: Mutex<Vec<(duolo_core::wire::AddingProject, Option<Instant>)>>,
    /// The token usage plugin is on: phones may ask for the tokens used ([`feature::TOKEN_USAGE`]).
    tokens: AtomicBool,
    /// Raised when a read in the background found something new, for the snapshot loop to push it to phones.
    changes: std::sync::OnceLock<Arc<duolo_core::wake::Signal>>,
}

impl PhoneView {
    /// What to raise when a project's repositories, read in the background, came out different: phones see them
    /// without waiting for something else to change.
    pub fn raise_on_change(&self, changes: Arc<duolo_core::wake::Signal>) {
        let _ = self.changes.set(changes);
    }

    /// The token usage plugin was turned on or off.
    pub fn set_token_usage(&self, on: bool) {
        self.tokens.store(on, Ordering::Relaxed);
    }

    pub fn token_usage(&self) -> bool {
        self.tokens.load(Ordering::Relaxed)
    }

    fn branches_of(&self, root: &str) -> (String, Vec<String>) {
        let at = root.to_string();
        self.branches.get(root, BRANCHES_TTL, move || read_branches(Path::new(&at)))
    }

    fn repos_of(&self, project: &duolo_core::Project) -> Vec<String> {
        let found = project.clone();
        let key = project.root.display().to_string();
        self.repos.get_raising(&key, BRANCHES_TTL, move || repo_names(&found), self.changes.get().cloned())
    }

    /// Projects being added from a phone; failures shown for a while, then left out.
    fn adding(&self) -> Vec<duolo_core::wire::AddingProject> {
        let mut adding = self.adding.lock().unwrap_or_else(|e| e.into_inner());
        adding.retain(|(_, failed)| failed.is_none_or(|at| at.elapsed() < ADDING_FAILED_SHOWN));
        adding.iter().map(|(a, _)| a.clone()).collect()
    }

    /// Sets how the project being added to folder `name` goes: `None` takes it off the list (it was added).
    fn set_adding(&self, name: &str, now: Option<duolo_core::wire::AddingProject>) {
        let mut adding = self.adding.lock().unwrap_or_else(|e| e.into_inner());
        adding.retain(|(a, _)| a.name != name);
        if let Some(a) = now {
            let failed = a.error.is_some().then(Instant::now);
            adding.push((a, failed));
        }
    }

    fn automations_overview(engine: &Engine) -> Vec<AutomationOverview> {
        let state = engine.state();
        let latest = LatestRuns::new(state);
        state
            .automations
            .iter()
            .map(|a| AutomationOverview {
                id: a.id.0,
                name: a.name.clone(),
                cron: a.cron.clone(),
                enabled: a.enabled,
                auto_paused: a.auto_paused,
                next_run_at: a.next_run_at.filter(|_| a.enabled).map(|s| s * 1000),
                project: Some(&a.project)
                    .filter(|p| state.automations_project.as_ref() != Some(*p))
                    .and_then(|p| state.project(p))
                    .map(|p| p.name.clone()),
                task: a.task,
                prompt: a.prompt.clone(),
                runs: a
                    .runs
                    .iter()
                    .rev()
                    .enumerate()
                    .map(|(i, r)| run_overview(latest.stopped(state, a.id, r), r, i < AUTOMATION_SUMMARIES))
                    .collect(),
            })
            .collect()
    }

    /// Combine the snapshot with event summaries for previews, pending prompts and changes. Call [`look_up_agents`]
    /// before taking the engine's lock for it.
    pub fn overview(&self, engine: &mut Engine, snapshot: &Snapshot) -> Overview {
        let option = agent_option;
        let automations = snapshot.automations_project.clone();
        let mut projects = Vec::new();
        let mut tasks = Vec::new();
        // Each agent's chosen account, read from its folders once per overview.
        let mut chosen = HashMap::new();
        for project in &snapshot.projects {
            // 定时任务专用的项目不给手机看（里面的任务照样显示在各自的列表里）。
            if automations.as_deref() == Some(project.id.as_str()) && project.tasks.is_empty() {
                continue;
            }
            // 调度 bot 所在的项目也不算项目：bot 置顶，见 `Overview::bot`。
            let scratch = snapshot.scratch_project.as_deref() == Some(project.id.as_str());
            if snapshot.bot_project.as_deref() != Some(project.id.as_str()) {
                // Quick tasks' folder isn't a repository: no branches to read.
                let (branch, branches) = if scratch { Default::default() } else { self.branches_of(&project.root) };
                let (repos, repo_bases) = match engine.state().project(&duolo_core::ProjectId(project.id.clone())) {
                    Some(found) if !scratch => (self.repos_of(found), repo_bases(found)),
                    _ => Default::default(),
                };
                projects.push(ProjectOverview {
                    id: project.id.clone(),
                    name: project.name.clone(),
                    branch,
                    branches,
                    host: None,
                    missing: Vec::new(),
                    agents: None,
                    repos,
                    repo_bases,
                    quick: scratch,
                });
            }
            for task in &project.tasks {
                let id = TaskId(task.id);
                let digest = engine.digest(id);
                let Some(model) = engine.state().task(id).cloned() else { continue };
                let writer = model.agent_with_role(AgentRole::Writer);
                let writer_kind = writer.map_or_else(|| engine.config().writer.clone(), |a| a.kind.clone());
                let status = writer.map_or("not_started", |a| engine.agent_status(model.key(a.id)).code());
                let since = writer.and_then(|a| engine.status_since(model.key(a.id))).unwrap_or(0);
                let turn = writer.map_or(0, |a| engine.turn(model.key(a.id)));
                let reviewer = AgentKind(task.reviewer.kind.clone());
                // Running: the one it started with. Otherwise the one it starts with next: its task's own, else the
                // one chosen for its kind.
                let pinned = task.account.as_deref();
                let account =
                    writer_account(engine, &writer_kind, task.started_account.clone(), pinned.map(|_| id), &mut chosen);
                tasks.push(TaskOverview {
                    id,
                    host: None,
                    project: project.id.clone(),
                    title: task.title.clone(),
                    untitled: task.untitled,
                    branch: task.branch.clone(),
                    status: status.to_string(),
                    state: task.state,
                    // A multi-repo task: its main repository and how many more, as phones show the repository.
                    repo: match task.checkouts.as_slice() {
                        [main, more @ ..] if !more.is_empty() => format!("{} +{}", main.name, more.len()),
                        _ => task.repo.clone(),
                    },
                    writer: option(engine, &writer_kind),
                    reviewer: option(engine, &reviewer),
                    updated_at: digest.at.max(task.created_at * 1000),
                    since,
                    turn,
                    last: last_preview(&digest.last),
                    prompt: digest
                        .prompt
                        .clone()
                        // Not once the screen shows something else: the phone then answers from the screen.
                        .filter(|_| task.state == TaskState::NeedsYou && engine.prompt_open(id))
                        .map(|p| PromptOverview {
                            seq: p.seq,
                            question: p.question,
                            detail: p.detail,
                            options: p.options,
                            questions: p.questions,
                        }),
                    reviewing_since: task.reviewing_since.map(|s| s * 1000),
                    review: task.review.as_ref().map(|r| ReviewOverview {
                        earlier: {
                            let mut rounds: Vec<u32> = task.earlier_reviews.iter().map(|r| r.round).collect();
                            rounds.sort_unstable();
                            rounds
                        },
                        ..review_overview(r)
                    }),
                    review_run: engine.review_run(id),
                    diff: digest.diff.map(|(files, insertions, deletions)| DiffOverview {
                        files,
                        insertions,
                        deletions,
                    }),
                    seq: digest.seq,
                    // 认不出要选什么时，手机照着画面按键回答。
                    screen: (task.state == TaskState::NeedsYou).then(|| engine.waiting_screen(id)).flatten(),
                    automation: model.automation.and_then(|a| engine.state().automation(a)).map(|a| a.name.clone()),
                    in_place: task.in_place,
                    resumable: task.resumable.clone(),
                    account: account.map(|id| duolo_engine::account_token(&id)),
                    account_pinned: pinned.is_some(),
                    pinned_account: pinned.map(duolo_engine::account_token),
                    waiting: crate::reminders::phone_waiting(snapshot, task),
                    replies_unseen: !engine.reads_conversation(id),
                    unread: writer.map(|a| unread(engine, model.key(a.id))).unwrap_or_default(),
                    v: String::new(),
                });
            }
        }
        // Quick tasks before the first: phones start one in the scratch project, made when it is (see
        // `QUICK_PROJECT`). Listed after the others, as the desktop does.
        if snapshot.scratch_project.is_none() {
            projects.push(ProjectOverview {
                id: duolo_engine::QUICK_PROJECT.to_string(),
                name: duolo_core::t("quick.project"),
                branch: String::new(),
                branches: Vec::new(),
                host: None,
                missing: Vec::new(),
                agents: None,
                repos: Vec::new(),
                repo_bases: Default::default(),
                quick: true,
            });
        }
        let agents = engine
            .available_agents()
            .iter()
            .filter(|p| p.known_installed())
            .map(|p| option(engine, &AgentKind(p.id().to_string())))
            .collect();
        let available_id = |kind: AgentKind| engine.available_agent(&kind).map(|_| kind.0).unwrap_or_default();
        Overview {
            rev: 0,
            // Counted with the remote hosts' tasks once they are in (`duolo_host::spawn_snapshot_loop`).
            badge: None,
            badge_at: 0,
            notice_at: 0,
            // Phones that read windows get them cut from this whole one (`duolo_link::window`).
            older: None,
            older_plans: 0,
            adding: self.adding(),
            projects,
            tasks,
            agents,
            writer: available_id(engine.default_writer()),
            reviewer: available_id(engine.default_reviewer()),
            voice: voice_overview(engine),
            bot: snapshot.bot.map(TaskId),
            plans: snapshot
                .plans
                .iter()
                .map(|p| {
                    // 需求全文只在等批准时要看，批准后方案卡变成进度，不再带。
                    let proposed = p.status == duolo_core::PlanStatus::Proposed;
                    PlanOverview {
                        id: p.id,
                        title: p.title.clone(),
                        created_at: p.created_at,
                        items: p
                            .items
                            .iter()
                            .map(|i| PlanItemOverview {
                                title: i.title.clone(),
                                project: i.project.clone(),
                                task: i.task.map(TaskId),
                                writer: option(engine, &AgentKind(i.writer.kind.clone())),
                                reviewer: option(engine, &AgentKind(i.reviewer.kind.clone())),
                                review: i.review,
                                files: i.files.clone(),
                                created: i.created.map(TaskId),
                                prompt: proposed.then(|| truncate_chars(&i.prompt, PLAN_PROMPT_CHARS)),
                                review_note: i.review_note.clone().filter(|_| proposed),
                                skipped: i.skipped,
                            })
                            .collect(),
                        automations: p
                            .automations
                            .iter()
                            .map(|a| PlanAutomationOverview {
                                remove: a.remove.is_some(),
                                name: a.name.clone(),
                                cron: a.cron.clone(),
                                project: a.project.clone(),
                                task: a.task.map(TaskId),
                                next_runs: a.next_runs.iter().map(|s| s * 1000).collect(),
                                prompt: proposed.then(|| truncate_chars(&a.prompt, PLAN_PROMPT_CHARS)),
                                created: a.created,
                                skipped: a.skipped,
                            })
                            .collect(),
                        actions: p
                            .actions
                            .iter()
                            .map(|a| PlanActionOverview {
                                kind: a.kind.clone(),
                                title: a.title.clone(),
                                detail: a.detail.clone(),
                                task: a.task.map(TaskId),
                                risk: a.risk.map(|r| r.name().to_string()),
                                reason: a.reason.clone(),
                                status: a
                                    .status
                                    .and_then(|s| serde_json::to_value(s).ok())
                                    .and_then(|v| v.as_str().map(String::from)),
                                note: a.note.clone(),
                            })
                            .collect(),
                        direct: p.direct,
                        auto: p.auto,
                        agreement: p.agreement.clone(),
                        conflicts: p.conflicts.clone(),
                        status: serde_json::to_value(p.status)
                            .ok()
                            .and_then(|v| v.as_str().map(String::from))
                            .unwrap_or_default(),
                    }
                })
                .collect(),
            dispatch_disabled: !engine.dispatch_enabled(),
            automations_disabled: false,
            automations: Self::automations_overview(engine),
            bot_home: (engine.dispatch_enabled() && snapshot.bot.is_some()).then(|| bot_home_overview(engine)),
            bot_ask: snapshot.bot_ask.as_ref().map(|a| BotAskOverview {
                at: a.at,
                question: a.question.clone(),
                options: a.options.clone(),
            }),
            theme: None,
            // Reviews are Duolo's own and always there; kept for phones that read it.
            reviews_disabled: false,
            features: feature::ALL
                .iter()
                .chain(self.token_usage().then_some(&feature::TOKEN_USAGE))
                .map(|f| f.to_string())
                .collect(),
        }
    }
}

/// 设置 → 语音：没设置过整理时用 `config.toml` 的（和 `commands::voice_config` 一样）。
fn voice_overview(engine: &Engine) -> VoiceOverview {
    let settings = duolo_core::Settings::load(&engine.paths().settings_file()).unwrap_or_default();
    if !engine.voice_enabled() {
        return VoiceOverview { disabled: true, ..Default::default() };
    }
    VoiceOverview {
        disabled: false,
        // Phones send what was heard as soon as recognition ends, without the server cleaning it up.
        organize: false,
        words: settings.voice_words,
    }
}

/// The bot's home for the phone's + (see [`BotHomeOverview`]): the desktop's content, already translated.
fn bot_home_overview(engine: &Engine) -> BotHomeOverview {
    let home = engine.bot_home();
    BotHomeOverview {
        groups: home
            .groups
            .into_iter()
            .map(|g| BotGroupOverview {
                id: g.id,
                title: g.title,
                entries: g
                    .entries
                    .into_iter()
                    .map(|e| BotEntryOverview {
                        id: e.id,
                        icon: e.icon,
                        title: e.title,
                        body: e.body,
                        say: e.say,
                        send: e.send,
                    })
                    .collect(),
            })
            .collect(),
        quick: home.quick,
        wakes: home.wakes.into_iter().map(|w| BotWakeOverview { id: w.id, message: w.message, when: w.when }).collect(),
    }
}

/// Adds a host's agents to the phones' list, once each: a WSL host often has agents this computer doesn't, and a
/// phone creating a task on it picks from this list. Those this computer doesn't have are marked
/// [`AgentOption::elsewhere`].
pub fn add_agents(into: &mut Vec<AgentOption>, agents: Vec<AgentOption>) {
    for agent in agents {
        if !into.iter().any(|a| a.kind == agent.kind) {
            into.push(AgentOption { elsewhere: true, ..agent });
        }
    }
}

/// A remote host's share of the phones' overview: its projects, tasks and automations numbered the desktop's way
/// (`hosts::remote_task`, `hosts::remote_project`, the same as the UI) and labelled with the host's name, and the
/// agents installed there.
#[derive(Debug, Clone, Default)]
pub struct RemotePart {
    pub projects: Vec<ProjectOverview>,
    pub tasks: Vec<TaskOverview>,
    pub agents: Vec<AgentOption>,
    pub automations: Vec<AutomationOverview>,
}

impl RemotePart {
    pub fn merge(&mut self, other: RemotePart) {
        self.projects.extend(other.projects);
        self.tasks.extend(other.tasks);
        add_agents(&mut self.agents, other.agents);
        self.automations.extend(other.automations);
    }

    /// Adds it to this computer's overview.
    pub fn add_to(self, overview: &mut Overview) {
        overview.projects.extend(self.projects);
        overview.tasks.extend(self.tasks);
        add_agents(&mut overview.agents, self.agents);
        overview.automations.extend(self.automations);
    }
}

pub fn remote_part(host: &str, name: &str, overview: Overview) -> RemotePart {
    let task = |t: Option<TaskId>| t.map(|t| TaskId(crate::hosts::remote_task(host, t.0)));
    // What this computer can do and the host can't yet: phones grey it out on the host's tasks.
    let missing: Vec<String> =
        feature::ALL.iter().filter(|f| !overview.features.iter().any(|h| h == *f)).map(|f| f.to_string()).collect();
    let projects = overview
        .projects
        .into_iter()
        // Quick tasks are started on this computer: one entry for them, not one more per host.
        .filter(|p| p.id != duolo_engine::QUICK_PROJECT)
        .map(|p| ProjectOverview {
            id: crate::hosts::remote_project(host, &p.id),
            host: Some(name.to_string()),
            missing: missing.clone(),
            agents: Some(overview.agents.clone()),
            ..p
        })
        .collect();
    let tasks = overview
        .tasks
        .into_iter()
        .map(|t| TaskOverview {
            id: TaskId(crate::hosts::remote_task(host, t.id.0)),
            project: crate::hosts::remote_project(host, &t.project),
            host: Some(name.to_string()),
            // Its accounts are the host's: phones show and switch this computer's only, for now (docs/design/
            // mobile-architecture-rules.md, rule 3).
            account: None,
            account_pinned: false,
            pinned_account: None,
            ..t
        })
        .collect();
    let automations = overview
        .automations
        .into_iter()
        .map(|a| AutomationOverview {
            id: crate::hosts::remote_task(host, a.id),
            // A name to show: which host it runs on too.
            project: Some(a.project.map_or_else(|| name.to_string(), |p| format!("{p} · {name}"))),
            task: task(a.task),
            runs: a.runs.into_iter().map(|r| AutomationRunOverview { task: task(r.task), ..r }).collect(),
            ..a
        })
        .collect();
    RemotePart { projects, tasks, agents: overview.agents, automations }
}

/// What `key`'s agent has not read yet, as phones show it.
fn unread(engine: &Engine, key: duolo_core::AgentKey) -> Vec<UnreadMessage> {
    let waiting = engine.waiting_messages(key).into_iter().take(UnreadMessage::MOST);
    waiting
        .filter_map(|w| {
            Some(UnreadMessage {
                id: w.message.delivery?,
                text: w.message.text.chars().take(UnreadMessage::CHARS).collect(),
                images: u32::try_from(w.message.images.len()).unwrap_or(u32::MAX),
                held: w.message.held,
                removable: w.removable,
            })
        })
        .collect()
}

/// A remote host's event in the desktop's numbering.
pub fn remote_event(host: &str, event: duolo_core::TaskEvent) -> duolo_core::TaskEvent {
    duolo_core::TaskEvent { task: TaskId(crate::hosts::remote_task(host, event.task.0)), ..event }
}

/// Where a phone's command runs: on the remote host its task or project is on (with the host's own numbers), or
/// `None` for this computer. `task_on` finds a remote task's host (`Hosts::task_on`).
pub fn command_on(
    command: &duolo_core::Command,
    task_on: impl Fn(u64) -> Option<(String, u64)>,
) -> Option<(String, duolo_core::Command)> {
    let mut value = serde_json::to_value(command).ok()?;
    let fields = value.as_object_mut()?;
    let host = if let Some(automation) = fields.get("automation").and_then(serde_json::Value::as_u64) {
        // A remote automation is numbered like a remote task.
        let (host, id) = task_on(automation)?;
        fields.insert("automation".into(), id.into());
        host
    } else if let Some(task) = fields.get("task").and_then(serde_json::Value::as_u64) {
        let (host, id) = task_on(task)?;
        fields.insert("task".into(), id.into());
        host
    } else if let Some((host, id)) = fields.get("project").and_then(|p| p.as_str()).and_then(crate::hosts::project_on) {
        let (host, id) = (host.to_string(), id.to_string());
        fields.insert("project".into(), id.into());
        host
    } else {
        return None;
    };
    Some((host, serde_json::from_value(value).ok()?))
}

/// Starts cloning for a phone ([`Command::CreateProject`]): `url` into the projects folder, or `urls` one after
/// another into the folder `name` there, one project. Checked first (a bad URL, a folder already there are answered at
/// once), then cloned on a thread of its own, its progress in the overview's `adding`, and added as a project once in.
fn start_clone(state: &Arc<HostState>, name: Option<&str>, url: Option<&str>, urls: &[String]) -> CommandResult {
    let refused = |err: anyhow::Error| CommandResult {
        ok: false,
        task: None,
        error: Some(error_code(err)),
        ..Default::default()
    };
    let planned = if urls.is_empty() {
        let url = url.unwrap_or_default().trim().to_string();
        duolo_engine::ops::clone_name(&url, name).map(|folder| {
            let dest = duolo_core::process::projects_dir().join(&folder);
            (dest.clone(), vec![(url, dest)])
        })
    } else {
        duolo_engine::ops::clone_group(name, urls)
    };
    let (project_dir, clones) = match planned {
        Ok(planned) => planned,
        Err(err) => return refused(err),
    };
    let folder = project_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let busy = state.phone.adding().iter().any(|a| a.name == folder && a.error.is_none());
    // A repository cloned already by a try that stopped at a later one is used as it is; anything else there is kept.
    let taken = duolo_engine::ops::taken_clone(&clones);
    let whole_taken = clones.len() == 1 && project_dir.exists();
    if let Some(dest) = taken.filter(|_| !busy).or(whole_taken.then(|| &clones[0].1)) {
        return refused(duolo_core::UserError::PathExists { path: dest.display().to_string() }.into());
    }
    if busy {
        return refused(duolo_core::UserError::PathExists { path: project_dir.display().to_string() }.into());
    }
    let first_url = clones.first().map(|(u, _)| u.clone());
    let adding = move |folder: &str, percent: Option<u8>, error: Option<String>| duolo_core::wire::AddingProject {
        name: folder.to_string(),
        url: first_url.clone(),
        percent,
        error,
    };
    state.phone.set_adding(&folder, Some(adding(&folder, None, None)));
    let shared = state.clone();
    let worker_folder = folder.clone();
    let spawned = std::thread::Builder::new().name("duolo-phone-clone".into()).spawn(move || {
        let (state, folder) = (shared, worker_folder);
        let never = AtomicBool::new(false);
        let count = clones.len() as u32;
        let mut last = None;
        let mut cloned: anyhow::Result<()> = Ok(());
        for (at, (url, dest)) in clones.iter().enumerate() {
            if dest.exists() {
                continue;
            }
            if let Some(parent) = dest.parent() {
                if let Err(err) = duolo_core::storage::make_dir(parent) {
                    cloned = Err(err);
                    break;
                }
            }
            cloned = duolo_git::clone_with_progress(url, dest, &never, |p| {
                // The whole of it, each repository an equal part. Only a new percentage is news: git reports many
                // times a second.
                let whole = p.percent.map(|x| ((at as u32 * 100 + u32::from(x.min(100))) / count) as u8);
                if whole.is_some() && whole != last {
                    last = whole;
                    state.phone.set_adding(&folder, Some(adding(&folder, whole, None)));
                    state.changed();
                }
            });
            if cloned.is_err() {
                break;
            }
        }
        let added = cloned.and_then(|()| state.engine().add_project(&project_dir));
        let now = added.err().map(|err| {
            // Anything the user can act on in the computer's language; a git failure as git's first reason (a
            // phone's line has no room for the command and the rest of what git said).
            let reason = match err.downcast_ref::<duolo_core::UserError>() {
                Some(duolo_core::UserError::GitFailed { detail, .. }) => git_reason(detail),
                Some(e) => e.localized(),
                None => git_reason(&format!("{err:#}")),
            };
            adding(&folder, None, Some(reason))
        });
        state.phone.set_adding(&folder, now);
        state.changed();
    });
    match spawned {
        Ok(_) => CommandResult { ok: true, task: None, error: None, ..Default::default() },
        Err(err) => {
            state.phone.set_adding(&folder, None);
            refused(err.into())
        }
    }
}

/// The reason a git command gave, for a phone's line: its first `fatal:` line (git's own words, the command and the
/// rest left out), else the first line.
fn git_reason(message: &str) -> String {
    let fatal = message.find("fatal: ").map(|at| &message[at + "fatal: ".len()..]);
    fatal.unwrap_or(message).lines().next().unwrap_or_default().trim().to_string()
}

/// 给 `duolo_link` 用的电脑端：这台电脑的总览和连着的主机的（各自算好，桌面合并）。
pub struct AppHost {
    state: Arc<HostState>,
    paired: Box<dyn Fn() + Send + Sync>,
    /// 设置 → 手机 → 打开电脑上的网页。网页的每个请求都要看，放在内存里，不每次读设置文件、拿引擎的锁。
    localhost: AtomicBool,
    /// The accounts' sign-ins as last checked for phones.
    known: crate::accounts::KnownStatuses,
    terminals: Arc<PhoneTerminals>,
}

/// This computer's terminals as phones mirror them ([`duolo_link::terminal`]): the writer of a task, watched beside
/// the desktop's view; typing from the phone is the user's typing (it takes over from Duolo, as on the desktop).
struct PhoneTerminals {
    state: Arc<HostState>,
    /// Settings → Phone → Terminal on the phone; kept here, as `localhost`, not read from the file for every key.
    on: AtomicBool,
}

impl duolo_link::terminal::Terminals for PhoneTerminals {
    fn terminal_enabled(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    fn watch(
        &self,
        task: TaskId,
        sink: duolo_link::terminal::Sink,
    ) -> Result<(duolo_link::terminal::Watched, duolo_link::terminal::Snapshot), String> {
        if self.state.hosts.get().is_some_and(|hosts| hosts.task_on(task.0).is_some()) {
            return Err(duolo_link::terminal::code::REMOTE.into());
        }
        let (key, watch, mirror) = self.state.engine().watch_terminal(task, sink).map_err(error_code)?;
        let watched = duolo_link::terminal::Watched { task, agent: key.agent, watch };
        let snapshot =
            duolo_link::terminal::Snapshot { bytes: mirror.bytes, cols: mirror.size.cols, rows: mirror.size.rows };
        Ok((watched, snapshot))
    }

    fn unwatch(&self, watched: duolo_link::terminal::Watched) {
        self.state.engine().unwatch_terminal(watched_key(watched), watched.watch);
    }

    fn size(&self, watched: duolo_link::terminal::Watched) -> Option<(u16, u16)> {
        let size = self.state.engine().watched_terminal(watched_key(watched), watched.watch)?;
        Some((size.cols, size.rows))
    }

    fn write(&self, watched: duolo_link::terminal::Watched, bytes: &[u8], scroll: bool) -> Result<(), String> {
        let mut engine = self.state.engine();
        let key = watched_key(watched);
        if engine.watched_terminal(key, watched.watch).is_none() {
            return Err(duolo_link::terminal::code::ENDED.into());
        }
        if scroll { engine.write_scroll(key, bytes) } else { engine.write(key, bytes) }.map_err(error_code)
    }

    fn fit(&self, watched: duolo_link::terminal::Watched, size: Option<(u16, u16)>) {
        let size = size.map(|(cols, rows)| duolo_engine::Size::new(rows, cols));
        self.state.engine().fit_to_phone(watched_key(watched), watched.watch, size);
    }

    fn fitted(&self, watched: duolo_link::terminal::Watched) -> bool {
        self.state.engine().fitted_by(watched_key(watched), watched.watch)
    }
}

fn watched_key(watched: duolo_link::terminal::Watched) -> duolo_core::AgentKey {
    duolo_core::AgentKey { task: watched.task, agent: watched.agent }
}

impl std::fmt::Debug for AppHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppHost")
    }
}

impl AppHost {
    pub fn new(
        state: Arc<HostState>,
        settings: &duolo_core::Settings,
        paired: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let localhost = AtomicBool::new(localhost_enabled(settings));
        let terminals =
            Arc::new(PhoneTerminals { state: state.clone(), on: AtomicBool::new(settings.phone_terminal()) });
        Self { state, paired: Box::new(paired), localhost, known: Default::default(), terminals }
    }

    /// 设置里改了"在手机上打开本机网页"。
    pub fn set_localhost(&self, on: bool) {
        self.localhost.store(on, Ordering::Relaxed);
    }

    /// Settings → Phone → Terminal on the phone changed.
    pub fn set_terminal(&self, on: bool) {
        self.terminals.on.store(on, Ordering::Relaxed);
    }

    /// Omit the legacy theme even for older phones that still follow the desktop.
    pub fn overview(&self, engine: &mut Engine, snapshot: &Snapshot) -> Overview {
        self.state.phone.overview(engine, snapshot)
    }
}

/// Looks for the agents' commands before the engine's lock is taken for an overview, which tells the installed ones.
pub fn look_up_agents(host: &HostState) {
    let agents = host.engine().agents().clone();
    agents.look_up_commands();
}

/// An agent as phones show it.
pub fn agent_option(engine: &Engine, kind: &AgentKind) -> AgentOption {
    AgentOption {
        kind: kind.0.clone(),
        name: engine.agents().name(kind),
        color: engine.agents().get(kind).ok().and_then(|p| p.icon_color()).map(str::to_string),
        reviews: Some(engine.reviews_in_background(kind)),
        elsewhere: false,
        icon: engine.agents().get(kind).ok().and_then(|p| p.phone_icon()).map(|icon| icon.icon.clone()),
    }
}

/// A review as phones show it (without the earlier rounds, which only the latest carries).
pub fn review_overview(r: &ReviewView) -> ReviewOverview {
    ReviewOverview {
        truncated: false,
        finished_at: r.finished_at * 1000,
        ok: r.ok,
        verdict: r.verdict.to_string(),
        issues: r.issues,
        summary: r.summary.clone(),
        round: r.round,
        reviewer: r.reviewer.as_ref().map(|r| r.kind.clone()),
        reason: r.reason.clone(),
        findings: r
            .findings
            .iter()
            .map(|f| FindingOverview {
                revision: f.revision,
                id: f.id,
                severity: f.severity.to_string(),
                location: f.location.clone(),
                text: f.text.clone(),
                fixed: f.reply.as_ref().map(|r| r.fixed),
                note: f.reply.as_ref().map(|r| r.note.clone()).unwrap_or_default(),
                decision: f.decision.map(str::to_string),
                open: f.open,
                sent: f.sent,
                queued: f.queued,
                blocking: Some(f.blocking),
                looked: f.looked,
            })
            .collect(),
        focus: r.focus.clone(),
        earlier: Vec::new(),
        stale_base: r.stale_base.clone(),
        brief: None,
    }
}

/// Round `round` of a task's review on this computer, as phones show it, with its full text.
pub fn review_round(engine: &Engine, task: TaskId, round: u32) -> Option<(ReviewOverview, String)> {
    let model = engine.state().task(task)?;
    let review = model.review.iter().chain(&model.earlier_reviews).find(|r| r.round.max(1) == round.max(1))?;
    let view = crate::view::review_view(engine, task, review, &model.base);
    Some((review_overview(&view), review.output.clone()))
}

/// A task to remind phones of, as a notification: the prompt it waits on, a new plan, review findings for you to decide,
/// the review's verdict, or the last thing it said.
pub fn notices(engine: &mut Engine, snapshot: &Snapshot, due: &[crate::reminders::Notice]) -> Vec<Notice> {
    let mut out = Vec::new();
    for project in &snapshot.projects {
        for task in &project.tasks {
            let id = TaskId(task.id);
            let Some(notice) = due.iter().find(|n| n.task == task.id) else { continue };
            let state = notice.state;
            let review = task.review.as_ref();
            let base = Notice {
                task: id,
                project: project.id.clone(),
                title: task.title.clone(),
                untitled: task.untitled,
                state,
                issues: review.map_or(0, |r| r.issues),
                ..Notice::default()
            };
            // Something new to confirm: a question, a plan, a review to decide on (see `reminders::word`).
            if let Some(worded) = crate::reminders::word(snapshot, task, &notice.keys) {
                out.push(Notice {
                    untitled: base.untitled && worded.title.is_none(),
                    title: worded.title.unwrap_or(base.title.clone()),
                    text: worded.text,
                    reason: worded.reason.code().into(),
                    plan: worded.plan,
                    plan_safe: worded.plan_safe,
                    round: worded.round,
                    keys: worded.keys,
                    ..base
                });
                continue;
            }
            // Duolo Bot reminds you of a plan to approve or its question (see `reminders::bot_waiting`).
            let bot = (snapshot.bot == Some(task.id) && state == TaskState::NeedsYou)
                .then(|| crate::reminders::bot_waiting(snapshot))
                .flatten();
            if let Some(text) = bot {
                out.push(Notice {
                    title: duolo_core::t("bot.name"),
                    untitled: false,
                    issues: 0,
                    text,
                    reason: NoticeReason::Plan.code().into(),
                    // Withdrawn once these are dealt with, whatever the bot itself is doing.
                    keys: crate::reminders::waiting(snapshot, task),
                    ..base
                });
                continue;
            }
            let digest = engine.digest(id);
            let reviewed =
                matches!(state, TaskState::Issues | TaskState::ReviewFailed | TaskState::Passed | TaskState::Reviewed);
            let text = match state {
                TaskState::NeedsYou => digest.prompt.as_ref().map(|p| p.question.clone()),
                _ if reviewed => review.map(|r| r.summary.clone()).filter(|s| !s.is_empty()),
                _ => None,
            }
            .unwrap_or(digest.last);
            out.push(Notice {
                text,
                reason: NoticeReason::of_state(state).code().into(),
                round: if reviewed { review.map_or(0, |r| r.round) } else { 0 },
                ..base
            });
        }
    }
    out
}

/// A remote host's answer, read as `T`; `None` when it isn't connected or answered something else (logged).
fn ask<T: serde::de::DeserializeOwned>(hosts: &Hosts, host: &str, method: &str, args: serde_json::Value) -> Option<T> {
    // Phones and plugins wait for this: a host that hangs is given up on.
    match hosts.call_within(host, method, args, crate::remote::ASK_TIMEOUT).map(serde_json::from_value) {
        Ok(Ok(value)) => Some(value),
        Ok(Err(err)) => {
            eprintln!("phone: {host} {method}: {err}");
            None
        }
        Err(err) => {
            eprintln!("phone: {host} {method}: {err}");
            None
        }
    }
}

/// A remote task's events after `after`, from its host; `None` for this computer's tasks. Phones and plugins ask.
pub fn remote_events(state: &HostState, task: TaskId, after: u64) -> Option<Vec<TaskEvent>> {
    let hosts = state.hosts.get()?;
    let (host, id) = hosts.task_on(task.0)?;
    let events: Vec<TaskEvent> =
        ask(hosts, &host, "phone_events", json!({ "task": id, "after": after })).unwrap_or_default();
    Some(events.into_iter().map(|e| remote_event(&host, e)).collect())
}

/// A command for a remote task or project, run on its host (`id` keeps a retry from creating a second task), with
/// the task it creates in the desktop's numbering; `None` for this computer's. Phones and plugins send them.
pub fn remote_execute(state: &HostState, id: &str, command: &Command) -> Option<CommandResult> {
    let hosts = state.hosts.get()?;
    let (host, remote) = command_on(command, |t| hosts.task_on(t))?;
    let failed =
        |code: &str| CommandResult { ok: false, task: None, error: Some(code.to_string()), ..Default::default() };
    // The images were received here (`duolo_link`); the task's agent reads them on its host.
    if let Command::SendMessage { images, .. } | Command::CreateTask { images, .. } = command {
        let paths = state.paths().clone();
        if let Err(err) = hosts.send_images(&host, &paths, images) {
            eprintln!("phone: {host} put_image: {err}");
            return Some(failed(&remote_error(&err, command, hosts.entry(&host).map_or(host.clone(), |e| e.name))));
        }
    }
    let answer = hosts
        .call_within(&host, "phone_execute", json!({ "id": id, "command": remote }), crate::remote::ASK_TIMEOUT)
        .map(serde_json::from_value::<CommandResult>);
    Some(match answer {
        Ok(Ok(result)) => {
            CommandResult { task: result.task.map(|t| TaskId(crate::hosts::remote_task(&host, t.0))), ..result }
        }
        Ok(Err(err)) => {
            eprintln!("phone: {host} phone_execute: {err}");
            failed("internal")
        }
        Err(err) => {
            eprintln!("phone: {host} phone_execute: {err}");
            failed(&remote_error(&err, command, hosts.entry(&host).map_or(host.clone(), |e| e.name)))
        }
    })
}

/// What a phone hears when a host didn't run its command: why it couldn't be reached, or — when the host answered with
/// an error to a command it may not know yet — that it is too old for it (a host older than the command can't read it
/// and says only that something went wrong); any other error as the host said it. A decision the host got and then
/// didn't answer in time (a fork checking out a large repository) may have been done: unsure, not to just try again.
fn remote_error(err: &crate::error::Error, command: &Command, name: String) -> String {
    const UNREACHABLE: &[&str] = &["hostNotConnected", "hostDisconnected", "hostNotResponding"];
    if command.is_live() && matches!(err.code(), "hostDisconnected" | "sshDisconnected" | "hostNotResponding") {
        return duolo_core::UserError::CommandUnconfirmed.code().to_string();
    }
    // Phones know the codes of their own release only.
    if err.code() == "sshDisconnected" {
        return "hostNotConnected".to_string();
    }
    if UNREACHABLE.contains(&err.code()) {
        return err.code().to_string();
    }
    if command.feature().is_some() && err.code() == "internal" {
        return duolo_core::UserError::HostTooOld { host: name }.code().to_string();
    }
    err.code().to_string()
}

/// Whether a task or project id is a remote host's (`crate::hosts`): a plugin can't touch its folder yet.
pub fn is_remote(task: Option<u64>, project: Option<&str>) -> bool {
    task.is_some_and(|t| t >= crate::hosts::REMOTE_BASE)
        || project.is_some_and(|p| crate::hosts::project_on(p).is_some())
}

/// Phones see this computer's projects and tasks and the connected hosts' (a WSL distro's), numbered the desktop's
/// way; what a phone asks about a remote task goes to its host (docs/design/wsl-host.md, section 9).
impl duolo_link::Host for AppHost {
    fn first_phone_paired(&self) {
        let path = self.state.paths().settings_file();
        match duolo_core::Settings::update(&path, |s| s.login_offer_pending = !s.login_asked.unwrap_or(false)) {
            Ok(()) => (self.paired)(),
            Err(err) => {
                eprintln!("cannot save first pairing for login offer: {err:#}");
                duolo_core::errors::failed("settings.save", &err);
            }
        }
    }

    fn overview(&self) -> Overview {
        let state = &self.state;
        look_up_agents(state);
        let mut overview = {
            let mut engine = state.engine();
            let snapshot = state.snapshot(&mut engine);
            self.overview(&mut engine, &snapshot)
        };
        // The hosts' share, as kept for the snapshot loop (asked here only for a host nothing is known of yet).
        if let Some(hosts) = state.hosts.get() {
            state.remote.phone_parts(hosts, true).add_to(&mut overview);
        }
        overview
    }

    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent> {
        if let Some(events) = remote_events(&self.state, task, after) {
            return events;
        }
        // From the file, not through the engine: its lock is for running tasks, and reading takes a while for a long one.
        let dir = self.state.paths().events();
        duolo_engine::events_since(&dir, task, after).unwrap_or_default()
    }

    fn review(&self, task: TaskId) -> Option<(u64, String)> {
        let state = &self.state;
        if let Some((hosts, (host, id))) = state.hosts.get().and_then(|h| h.task_on(task.0).map(|on| (h, on))) {
            return ask::<Option<(u64, String)>>(hosts, &host, "phone_review", json!({ "task": id })).flatten();
        }
        let engine = state.engine();
        let review = engine.state().task(task)?.review.clone()?;
        Some((review.finished_at * 1000, review.output))
    }

    fn execute(&self, id: &str, command: Command) -> CommandResult {
        // A clone takes a while: in the background, its progress in the overview.
        // A new empty folder and a folder on the computer are added at once, below.
        if let Command::CreateProject { name, url, urls, path: None } = &command {
            if url.is_some() || !urls.is_empty() {
                let result = start_clone(&self.state, name.as_deref(), url.as_deref(), urls);
                self.state.changed();
                return result;
            }
        }
        // It may start an agent: with the user's variables (on the link's own thread, not holding the engine).
        duolo_core::process::await_shell_env();
        let result = remote_execute(&self.state, id, &command)
            .unwrap_or_else(|| duolo_engine::ops::execute_from(&self.state.engine, Some(id), command));
        // The phone sees what it did in the next overview now, not at the idle pace.
        self.state.changed();
        result
    }

    fn created_by(&self, id: &str, command: &Command) -> Option<CommandResult> {
        let hosts = self.state.hosts.get();
        if let Some((host, _)) = command_on(command, |t| hosts?.task_on(t)) {
            let found = hosts
                .and_then(|h| ask::<Option<CommandResult>>(h, &host, "phone_creation_result", json!({ "id": id })));
            return match found {
                Some(result) => result.map(|r| CommandResult {
                    task: r.task.map(|t| TaskId(crate::hosts::remote_task(&host, t.0))),
                    ..r
                }),
                None => Some(CommandResult {
                    ok: false,
                    task: None,
                    error: Some("commandUnconfirmed".into()),
                    ..Default::default()
                }),
            };
        }
        if matches!(command, Command::Handoff { task, .. } if is_remote(Some(task.0), None)) {
            return Some(CommandResult {
                ok: false,
                task: None,
                error: Some("hostNotConnected".into()),
                ..Default::default()
            });
        }
        duolo_engine::ops::created_by(&self.state.engine, id)
    }

    fn localhost_enabled(&self) -> bool {
        self.localhost.load(Ordering::Relaxed)
    }

    fn terminals(&self) -> Option<Arc<dyn duolo_link::terminal::Terminals>> {
        Some(self.terminals.clone())
    }

    fn accounts(&self, force: bool, checked: bool) -> Option<duolo_core::wire::AccountsOverview> {
        Some(crate::accounts::phone_accounts(&self.state, force, checked, &self.known))
    }

    fn agent_icon(&self, kind: &str, icon: Option<&str>) -> Option<duolo_core::wire::AgentIconOverview> {
        // The one wanted: an agent of the same id may be added on a remote host with another icon.
        let wanted = |found: &duolo_core::wire::AgentIconOverview| icon.is_none_or(|hash| found.icon == hash);
        let here = self.state.engine().agents().get(&AgentKind(kind.into())).ok().and_then(|p| p.phone_icon().cloned());
        here.filter(wanted).or_else(|| {
            let hosts = self.state.hosts.get()?;
            hosts.connected().iter().find_map(|h| {
                ask::<Option<duolo_core::wire::AgentIconOverview>>(hosts, &h.id, "agent_icon", json!({ "kind": kind }))
                    .flatten()
                    .filter(wanted)
            })
        })
    }

    fn repo_branches(&self, project: &str, repo: &str) -> Option<(String, Vec<String>)> {
        // A host's project: its repositories are on that host.
        if let Some((host, id)) = crate::hosts::project_on(project) {
            let params = json!({ "project": id, "repo": repo });
            return ask::<Option<(String, Vec<String>)>>(self.state.hosts.get()?, host, "phone_repo_branches", params)
                .flatten();
        }
        repo_branches(&self.state.engine, project, repo)
    }

    fn folders(
        &self,
        path: Option<&str>,
    ) -> Result<(String, Option<String>, Vec<duolo_core::wire::FolderEntry>), String> {
        list_folders(path)
    }

    fn models(&self, agent: &str) -> Vec<duolo_core::wire::ModelOverview> {
        let kind = AgentKind(agent.to_string());
        let Some((cache, target)) = ({
            let engine = self.state.engine();
            engine.model_target(&kind, None).ok().map(|target| (engine.model_cache().clone(), target))
        }) else {
            return Vec::new();
        };
        let list = cache.list(&target, duolo_engine::models::Refresh::Never);
        list.map(|l| l.models)
            .unwrap_or_default()
            .into_iter()
            .filter(|m| !m.hidden)
            .map(|m| duolo_core::wire::ModelOverview {
                id: m.id,
                name: m.name,
                description: m.description,
                default: m.default,
            })
            .collect()
    }

    fn token_usage(&self, days: u32, offset: i32) -> Option<duolo_core::tokens::TokenReport> {
        self.state.phone.token_usage().then(|| crate::tokens::report(&self.state, days, offset))
    }

    fn changes(&self, task: TaskId) -> Result<duolo_core::wire::ChangesOverview, String> {
        if let Some(found) = self.on_host(task, "task_changes", json!({ "task": task.0 })) {
            return found;
        }
        let changes = duolo_engine::ops::task_changes(&self.state.engine, task).map_err(error_code)?;
        reshape(crate::view::ChangesView::from(changes))
    }

    fn file_diff(
        &self,
        task: TaskId,
        from: &str,
        to: &str,
        path: &str,
        old_path: Option<&str>,
    ) -> Result<duolo_core::wire::FileDiffOverview, String> {
        let args = json!({ "task": task.0, "from": from, "to": to, "path": path, "oldPath": old_path });
        if let Some(found) = self.on_host(task, "file_diff", args) {
            return found;
        }
        let diff = duolo_engine::ops::task_file_diff(&self.state.engine, task, from, to, path, old_path)
            .map_err(error_code)?;
        reshape(crate::view::FileDiffView::from(diff))
    }

    fn review_round(&self, task: TaskId, round: u32) -> duolo_link::Round {
        let state = &self.state;
        let found = if let Some((hosts, (host, id))) =
            state.hosts.get().and_then(|h| h.task_on(task.0).map(|on| (h, on)))
        {
            let args = json!({ "task": id, "round": round });
            // Not asked (not connected, not answering) isn't gone: a phone would keep that for good.
            let Some(found) = ask::<Option<(ReviewOverview, String)>>(hosts, &host, "phone_review_round", args) else {
                return duolo_link::Round::Unreachable;
            };
            found
        } else if is_remote(Some(task.0), None) {
            return duolo_link::Round::Unreachable;
        } else {
            review_round(&state.engine(), task, round)
        };
        found.map_or(duolo_link::Round::Gone, |(review, output)| duolo_link::Round::Kept(Box::new(review), output))
    }
}

impl AppHost {
    /// A remote task's answer from its host, with `args`' `task` changed to the host's numbering; `None` for this
    /// computer's tasks. The host answers what the desktop's UI asks it, shaped as the phone reads it.
    fn on_host<T: serde::de::DeserializeOwned>(
        &self,
        task: TaskId,
        method: &str,
        mut args: serde_json::Value,
    ) -> Option<Result<T, String>> {
        let Some((hosts, (host, id))) = self.state.hosts.get().and_then(|h| h.task_on(task.0).map(|on| (h, on))) else {
            return is_remote(Some(task.0), None)
                .then(|| Err(duolo_core::UserError::HostNotConnected { host: String::new() }.code().into()));
        };
        args["task"] = json!(id);
        Some(match hosts.call_within(&host, method, args, crate::remote::ASK_TIMEOUT) {
            Ok(value) => serde_json::from_value(value).map_err(|err| {
                eprintln!("phone: {host} {method}: {err}");
                duolo_core::errors::failed("phone.answer", &err.into());
                "internal".to_string()
            }),
            Err(err) => Err(err.code().to_string()),
        })
    }
}

/// An error's code, as phones word it (`error.<code>`).
fn error_code(err: anyhow::Error) -> String {
    crate::error::Error::from(err).code().to_string()
}

/// The desktop's view of something, read as the phone's message of the same shape.
fn reshape<T: serde::de::DeserializeOwned>(view: impl serde::Serialize) -> Result<T, String> {
    serde_json::to_value(view).and_then(serde_json::from_value).map_err(|err| {
        eprintln!("phone: {err}");
        duolo_core::errors::failed("phone.reshape", &err.into());
        "internal".to_string()
    })
}

/// 设置 → 手机 → 打开电脑上的网页：没设置过时开着（能配对的手机本来就能让 Agent 在这台电脑上运行命令，
/// 这个开关不多给权限，只是省得在手机上看不了开发服务器）。
pub fn localhost_enabled(settings: &duolo_core::Settings) -> bool {
    settings.phone_localhost()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `work` looks for no program while it holds the engine. Where programs are is known to the whole process, which
    /// forgets it when another test opens an engine meanwhile: tried again then. One that looks does so every time.
    fn looks_for_nothing(state: &HostState, work: impl Fn()) {
        let quiet = (0..20).any(|_| {
            look_up_agents(state);
            let calls = duolo_engine::held::slow_calls();
            work();
            duolo_engine::held::slow_calls() == calls
        });
        assert!(quiet, "looked for a program under the engine's lock");
    }

    #[test]
    fn bot_overview_separates_the_running_account_from_the_saved_pin_and_preserves_waits() {
        use crate::view::AccountNoteView;
        let dir = tempfile::tempdir().unwrap();
        let mut engine = Engine::open(duolo_core::Paths::at(dir.path().join(".duolo"))).unwrap();
        let folder = dir.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        let project = engine.add_project(&folder).unwrap();
        let kind = engine.agents().iter().find(|p| p.account_env().is_some()).unwrap().kind();
        let opts = duolo_engine::TaskOptions { writer: Some(kind), ..Default::default() };
        let id = engine.create_task_with(&project, "", &opts).unwrap();
        let state = HostState::new(engine);
        looks_for_nothing(&state, || {
            let mut engine = state.engine();
            engine.set_agent_packages(|_| true);
            let mut snapshot = state.snapshot(&mut engine);
            snapshot.bot = Some(id.0);
            let row = &mut snapshot.projects[0].tasks[0];
            row.started_account = Some("running".into());
            row.account = Some(String::new());
            row.account_note = Some(AccountNoteView::Waiting {
                seq: 18,
                agent: "Test".into(),
                until: None,
                choose: false,
                signed_out: false,
            });
            let overview = state.phone.overview(&mut engine, &snapshot);
            let task = &overview.tasks[0];
            assert_eq!(task.account, Some(duolo_engine::account_token("running")));
            assert!(task.account_pinned);
            assert_eq!(task.pinned_account.as_deref(), Some(""));
            assert_eq!(task.waiting, ["quota-18"]);
            let said = |note: AccountNoteView| {
                let row = crate::view::TaskView { account_note: Some(note), ..snapshot.projects[0].tasks[0].clone() };
                crate::reminders::word(&snapshot, &row, &["quota-18".into()]).unwrap().text
            };
            let waits = |choose, signed_out| {
                said(AccountNoteView::Waiting { seq: 18, agent: "Test".into(), until: None, choose, signed_out })
            };
            assert!(waits(false, false).contains("on every account"));
            assert!(waits(false, true).contains("sign in again"), "{}", waits(false, true));
            assert!(waits(true, true).contains("choose an account"), "{}", waits(true, true));
            let row = &mut snapshot.projects[0].tasks[0];
            row.account = Some("next".into());
            row.account_note = Some(AccountNoteView::Failed { seq: 19, agent: "Test".into(), to: "next".into() });
            let overview = state.phone.overview(&mut engine, &snapshot);
            assert_eq!(overview.tasks[0].pinned_account, Some(duolo_engine::account_token("next")));
            assert_eq!(overview.tasks[0].waiting, ["restart-19"]);
            engine.set_agent_packages(|_| false);
            assert_eq!(state.phone.overview(&mut engine, &snapshot).tasks[0].account, None);
        });
    }

    #[test]
    fn running_writers_only_offer_accounts_when_supported() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(duolo_core::Paths::at(dir.path().join(".duolo"))).unwrap();
        let state = HostState::new(engine);
        let calls = duolo_engine::held::slow_calls();
        {
            let engine = state.engine();
            let mut chosen = HashMap::new();
            for agent in engine.agents().iter() {
                let started = Some(String::new());
                let account = writer_account(&engine, &agent.kind(), started.clone(), None, &mut chosen);
                assert_eq!(account, started.filter(|_| agent.account_env().is_some()));
            }
            assert!(chosen.is_empty());
        }
        assert_eq!(duolo_engine::held::slow_calls(), calls);
    }

    #[test]
    fn desktop_appearance_stays_out_of_phone_overviews() {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path().join(".duolo"));
        let engine = Engine::open(paths.clone()).unwrap();
        let settings =
            duolo_core::Settings { theme: Some(duolo_plugin_host::themes::DEFAULT_LIGHT.into()), ..Default::default() };
        settings.save(&paths.settings_file()).unwrap();
        let builtins = duolo_plugin_host::Builtins::new(duolo_builtins::manifests());
        crate::phone_theme::refresh(&paths, &duolo_plugin_host::Registry::load(&paths, &builtins));
        assert_eq!(crate::phone_theme::window_background(true), Some([255, 255, 255]));

        let host = AppHost::new(Arc::new(HostState::new(engine)), &settings, || {});
        let overview = duolo_link::Host::overview(&host);
        assert!(serde_json::to_value(overview).unwrap().get("theme").is_none());
    }

    /// The folders a phone browses: by name, hidden ones left out, repositories marked, the one above it given.
    #[test]
    fn a_phone_browses_the_folders_of_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["web", "Api", ".cache", "notes"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        std::fs::create_dir(dir.path().join("web/.git")).unwrap();
        std::fs::write(dir.path().join("readme.md"), "").unwrap();
        let (path, parent, folders) = list_folders(dir.path().to_str()).unwrap();
        assert_eq!(path, dir.path().display().to_string());
        assert_eq!(parent, dir.path().parent().map(|p| p.display().to_string()));
        assert_eq!(folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Api", "notes", "web"]);
        assert_eq!(folders.iter().map(|f| f.repo).collect::<Vec<_>>(), [false, false, true]);
        assert_eq!(folders[2].path, dir.path().join("web").display().to_string());
        assert_eq!(list_folders(Some("relative/path")).unwrap_err(), "notAFolder");
        assert_eq!(list_folders(dir.path().join("gone").to_str()).unwrap_err(), "notAFolder");
        assert_eq!(list_folders(None).unwrap().0, duolo_core::process::home_dir().display().to_string());
    }

    /// A new value is kept before anyone is told of it: who reads it then gets it, not the one before.
    #[test]
    fn a_read_in_the_background_is_kept_before_it_is_told() {
        let cache: BgCache<Vec<String>> = BgCache::default();
        let signal = Arc::new(duolo_core::wake::Signal::new());
        let read = || vec!["api".to_string(), "web".to_string()];
        assert!(cache.get_raising("shop", Duration::ZERO, read, Some(signal.clone())).is_empty());
        assert!(signal.wait(Duration::from_secs(5)), "told");
        let (seen, check) = (Arc::new(Mutex::new(None)), cache.clone());
        let at = seen.clone();
        cache.get_then("shop", Duration::ZERO, read, move |_, _| *at.lock().unwrap() = check.peek("shop"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while seen.lock().unwrap().is_none() {
            assert!(Instant::now() < deadline, "never told");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(seen.lock().unwrap().clone().unwrap(), read());
        // The same again: nobody told.
        cache.get_raising("shop", Duration::ZERO, read, Some(signal.clone()));
        assert!(!signal.wait(Duration::from_millis(300)), "nothing changed");
    }

    /// A fork the host got and didn't answer in time may have been made: unsure, so the phone doesn't just send it
    /// again. One that never reached the host, and a message (an intent, sent again with its id), say why.
    #[test]
    fn a_decision_the_host_did_not_answer_is_unsure() {
        let fork = Command::Handoff {
            task: TaskId(3),
            to: "claude".into(),
            mode: duolo_core::HandoffMode::Fork,
            request: String::new(),
            seen: None,
        };
        use duolo_core::UserError;
        let error = |err: UserError, command: &Command| remote_error(&err.into(), command, "Ubuntu".into());
        let late = UserError::HostNotResponding { host: "Ubuntu".into() };
        assert_eq!(error(late.clone(), &fork), "commandUnconfirmed");
        assert_eq!(error(UserError::HostNotConnected { host: "Ubuntu".into() }, &fork), "hostNotConnected");
        let message = Command::SendMessage { task: TaskId(3), text: "hi".into(), images: Vec::new() };
        assert_eq!(error(late, &message), "hostNotResponding");
    }

    /// A long last message goes from its first line of text, cut: what the phone shows of it (the first sentence) is
    /// the same, and the overview stays small.
    #[test]
    fn phones_get_the_start_of_a_last_message() {
        let report = format!("**Daily report**\n\nAll fine. {}", "More. ".repeat(500));
        let sent = last_preview(&report);
        assert!(sent.starts_with("**Daily report**\n\nAll fine.") && sent.chars().count() == LAST_CHARS);
        let code = format!("\n```\n{}```\nDone. Then more.", "let x = 1;\n".repeat(100));
        assert_eq!(last_preview(&code), "Done. Then more.");
        assert_eq!(last_preview("Short."), "Short.");
        assert_eq!(last_preview(""), "");
    }

    /// Phones get every run the engine keeps; only the newest few carry their summary.
    #[test]
    fn older_runs_go_to_phones_without_their_summary() {
        use duolo_core::{RunResult, RunStatus};
        let r = AutomationRun {
            scheduled_for: 100,
            at: 101,
            trigger: RunTrigger::Scheduled,
            outcome: RunOutcome::Started { task: TaskId(7) },
            result: Some(RunResult {
                status: RunStatus::Ok,
                summary: " All good. ".into(),
                at: 160,
                reported: true,
                reminded: false,
            }),
        };
        let full = run_overview(false, &r, true);
        assert_eq!(
            (full.at, full.task, full.status.as_str(), full.summary.as_str()),
            (100_000, Some(TaskId(7)), "ok", "All good.")
        );
        let short = run_overview(false, &r, false);
        assert_eq!((short.status.as_str(), short.summary.as_str()), ("ok", ""));
        // Its task closed before a result came, or a later run went into it.
        let stopped = run_overview(true, &AutomationRun { result: None, ..r }, true);
        assert_eq!(stopped.status, "stopped");
    }

    /// What a plugin may not do yet is told apart by the task's or project's id alone.
    #[test]
    fn remote_tasks_and_projects_are_told_apart() {
        let task = crate::hosts::remote_task("wsl:Ubuntu", 3);
        let project = crate::hosts::remote_project("wsl:Ubuntu", "shop");
        assert!(is_remote(Some(task), None));
        assert!(is_remote(None, Some(&project)));
        assert!(!is_remote(Some(3), Some("shop")));
        assert!(!is_remote(None, None));
    }
    use duolo_core::Command;

    fn ubuntu(task: u64) -> Option<(String, u64)> {
        (task >= crate::hosts::REMOTE_BASE).then(|| ("wsl:Ubuntu".to_string(), task % crate::hosts::REMOTE_BASE))
    }

    /// A phone's command for a remote task or project goes to its host with the host's numbers; the rest stays.
    #[test]
    fn commands_go_where_their_task_is() {
        let remote = crate::hosts::remote_task("wsl:Ubuntu", 5);
        let send = Command::SendMessage { task: TaskId(remote), text: "go on".into(), images: Vec::new() };
        let (host, routed) = command_on(&send, ubuntu).unwrap();
        assert_eq!(host, "wsl:Ubuntu");
        assert_eq!(routed, Command::SendMessage { task: TaskId(5), text: "go on".into(), images: Vec::new() });
        assert_eq!(
            command_on(&Command::SendMessage { task: TaskId(5), text: "x".into(), images: Vec::new() }, ubuntu),
            None
        );
        let create: Command = serde_json::from_value(serde_json::json!({
            "type": "create_task", "project": crate::hosts::remote_project("wsl:Ubuntu", "shop"), "prompt": "fix it"
        }))
        .unwrap();
        let (host, routed) = command_on(&create, ubuntu).unwrap();
        assert_eq!(host, "wsl:Ubuntu");
        assert_eq!(serde_json::to_value(&routed).unwrap()["project"], "shop");
        // The bot and plans are this computer's; so are its own automations.
        assert_eq!(command_on(&Command::OpenBot, ubuntu), None);
        let run: Command =
            serde_json::from_value(serde_json::json!({ "type": "run_automation", "automation": 2 })).unwrap();
        assert_eq!(command_on(&run, ubuntu), None);
        let remote = crate::hosts::remote_task("wsl:Ubuntu", 2);
        let run: Command =
            serde_json::from_value(serde_json::json!({ "type": "run_automation", "automation": remote })).unwrap();
        let (host, routed) = command_on(&run, ubuntu).unwrap();
        assert_eq!(
            (host.as_str(), serde_json::to_value(&routed).unwrap()["automation"].as_u64()),
            ("wsl:Ubuntu", Some(2))
        );
    }

    #[test]
    fn a_hosts_agents_join_the_list_once() {
        let option = |kind: &str| AgentOption {
            kind: kind.into(),
            name: kind.to_uppercase(),
            color: None,
            reviews: None,
            elsewhere: false,
            icon: None,
        };
        let mut list = vec![option("a")];
        add_agents(&mut list, vec![option("a"), option("b")]);
        assert_eq!(list.iter().map(|a| a.kind.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(list.iter().map(|a| a.elsewhere).collect::<Vec<_>>(), [false, true], "b is only on the host");
    }

    #[test]
    fn a_remote_overview_is_numbered_and_labelled() {
        let overview: Overview = serde_json::from_value(serde_json::json!({
            "rev": 0,
            "projects": [{ "id": "shop", "name": "shop" }],
            "tasks": [{
                "id": 3, "project": "shop", "title": "Fix", "status": "idle", "state": "writing",
                "writer": { "kind": "k", "name": "K" }, "reviewer": { "kind": "k", "name": "K" }, "updatedAt": 1
            }]
        }))
        .unwrap();
        let RemotePart { projects, tasks, .. } = remote_part("wsl:Ubuntu", "Ubuntu", overview);
        assert_eq!(projects[0].id, crate::hosts::remote_project("wsl:Ubuntu", "shop"));
        assert_eq!(projects[0].host.as_deref(), Some("Ubuntu"));
        assert_eq!(tasks[0].id.0, crate::hosts::remote_task("wsl:Ubuntu", 3));
        assert_eq!(tasks[0].project, projects[0].id);
        assert_eq!(tasks[0].host.as_deref(), Some("Ubuntu"));
    }

    /// 读分支要 300 毫秒的项目：拿分支列表不等它（调用方拿着引擎的锁），读完以后才有；读的期间不重复读。
    #[test]
    fn a_failed_clone_says_gits_first_reason() {
        let message = "Cloning into '/p/x'...\nfatal: '/x.git' does not appear to be a git repository\nfatal: Could not read from remote repository.";
        assert_eq!(git_reason(message), "'/x.git' does not appear to be a git repository");
        assert_eq!(git_reason("no such thing\nmore"), "no such thing");
    }

    #[test]
    fn branches_are_read_in_the_background() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static READS: AtomicUsize = AtomicUsize::new(0);
        fn slow() -> (String, Vec<String>) {
            READS.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(300));
            ("main".into(), vec!["dev".into(), "main".into()])
        }
        let cache = BranchCache::default();
        let asked = Instant::now();
        assert_eq!(cache.get("/p", Duration::from_secs(60), slow), (String::new(), vec![]));
        assert_eq!(cache.get("/p", Duration::from_secs(60), slow), (String::new(), vec![]));
        assert!(asked.elapsed() < Duration::from_millis(100), "没等 git");
        std::thread::sleep(Duration::from_millis(500));
        let got = cache.get("/p", Duration::from_secs(60), slow);
        assert_eq!(got, ("main".to_string(), vec!["dev".to_string(), "main".to_string()]));
        assert_eq!(READS.load(Ordering::SeqCst), 1, "读的期间、没过期时都不重读");
        // 过期了：先回旧的，后台再读一次。
        assert_eq!(cache.get("/p", Duration::ZERO, slow).0, "main");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(READS.load(Ordering::SeqCst), 2);
    }
}

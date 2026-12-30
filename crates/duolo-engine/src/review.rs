//! Background reviews: the task's changes are checked out to a throwaway copy, the reviewer runs there, and its
//! conclusion is read.
//!
//! A declared review command is read-only itself (the plugin's sandbox or tool list) and the copy backs that up; an
//! agent without one, or whose command `may_write`, reviews in the copy with its own tools, told not to change anything
//! and checked afterwards ([`crate::reviewer`], [`changed_in_copy`]). What a reviewer changes in the copy never
//! reaches the worktree the writer and the user see, and what the writer changes meanwhile doesn't reach the review.
//! It takes no agent window; its conclusion is kept on the task, to hand to the writer in one click.

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_agent::{Entry, Plugin, Stream};
use duolo_core::config::{REVIEW_FILE, SINCE_IN_FILE, SINCE_UNKNOWN};
use duolo_core::process::{self, OneShot, Prompted};
use duolo_core::proctree::ProcessTree;
use duolo_core::{t, tf, AgentKind, Finding, UserError};

use crate::reviewer::{Interactive, Live, Step, CONCLUSION_FILE};

/// 审阅最长运行时间，超过就结束它。
const TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// 结束审阅命令时，最长等它消失多久。
const KILL_WAIT: Duration = Duration::from_secs(2);

/// What the reviewer did lately, shown while it runs: this many lines, each cut to [`PROGRESS_CHARS`].
const PROGRESS_LINES: usize = 40;
const PROGRESS_CHARS: usize = 240;

/// A review that didn't come to a conclusion: why, as the reviewer said it, and the error it reported (one of its
/// plugin's `account.limit_errors` when the account ran out, of its `sign_in_errors` when it was signed out).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failed {
    pub(crate) text: String,
    /// Why, in a word for the error records.
    pub(crate) why: &'static str,
    pub(crate) error: Option<String>,
    /// What is known of the agent, told here as it takes a look at files.
    pub(crate) facts: Vec<duolo_core::errors::Fact>,
}

impl Failed {
    fn said(why: &'static str, text: String) -> Self {
        Self { text, why, error: None, facts: Vec::new() }
    }
}

/// [`Failed::why`] of a review the user or Duolo ended.
pub(crate) const STOPPED: &str = "stopped";

/// Only the final answer gets persisted. Bound the live preview sent in every snapshot.
const PREVIEW_LIMIT: usize = 50;
const PREVIEW_LINE_BYTES: usize = 4096;

#[derive(Debug, Default)]
struct LiveReview {
    lines: VecDeque<String>,
    findings: Vec<Finding>,
}

type Progress = Arc<Mutex<LiveReview>>;

fn relative(line: &str, prefixes: &[String]) -> String {
    prefixes.iter().fold(line.to_string(), |line, prefix| line.replace(prefix, ""))
}

fn preview(progress: &Progress, line: &str, prefixes: &[String]) -> bool {
    if line.len() > PREVIEW_LINE_BYTES {
        return false;
    }
    let Some(finding) = duolo_core::model::parse_findings(&relative(line, prefixes)).pop() else {
        return false;
    };
    let mut live = progress.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(existing) = live.findings.iter_mut().find(|f| f.id == finding.id) {
        *existing = finding;
    } else if live.findings.len() < PREVIEW_LIMIT {
        live.findings.push(finding);
    }
    true
}

fn note(progress: &Progress, line: &str) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    let line = match line.char_indices().nth(PROGRESS_CHARS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    };
    let lines = &mut progress.lock().unwrap_or_else(|p| p.into_inner()).lines;
    if lines.len() == PROGRESS_LINES {
        lines.pop_front();
    }
    lines.push_back(line);
}

#[derive(Debug)]
enum Running {
    Command { child: Child, tree: ProcessTree },
    Interactive(Box<Live>),
}

/// What reviews: a read-only command, or an agent that has none (see [`crate::reviewer`]).
#[derive(Debug, Clone)]
pub(crate) enum Reviewer {
    /// `stream`: it reports as it goes in this format (`[review] stream`); otherwise its standard error is what it
    /// does and its standard output the conclusion. `may_write`: it is not read-only (`[review] may_write`), so what
    /// it changed is checked.
    Command {
        command: Box<OneShot>,
        stream: Option<Stream>,
        may_write: bool,
    },
    Interactive(Box<Interactive>),
}

impl Reviewer {
    /// It may change things: it is told not to, and what it changed is checked afterwards.
    pub(crate) fn may_write(&self) -> bool {
        match self {
            Self::Command { may_write, .. } => *may_write,
            Self::Interactive(_) => true,
        }
    }

    /// What it runs, to ask which release that is.
    fn asked(&self) -> OneShot {
        match self {
            Self::Command { command, .. } => (**command).clone(),
            Self::Interactive(agent) => agent.asked(),
        }
    }
}

/// One way a review can run, with what the reviewer is told then.
pub(crate) struct Way {
    pub(crate) reviewer: Reviewer,
    pub(crate) told: Instructions,
}

/// How a review runs. Which release reviews is only known once it is asked in the copy (a project may ask for one of
/// its own), and that takes a moment: both ways are put together under the engine's lock, and the review picks one
/// where it runs. So it doesn't matter who starts it, or whether anything asked for the version before.
pub(crate) struct Ways {
    /// The agent that reviews; None for a command of the user's own (`review_command`, for all agents or for this
    /// one), which isn't asked anything: it may not know the arguments, and its version isn't the agent's.
    pub(crate) plugin: Option<Plugin>,
    pub(crate) way: Way,
    /// For a release too old for `way`.
    pub(crate) older: Option<Older>,
}

pub(crate) struct Older {
    /// The first version `way` is for.
    pub(crate) minimum: String,
    /// None: it can't review then.
    pub(crate) way: Option<Way>,
}

impl Ways {
    fn pick(self, copy: &Path) -> Result<Way, Failed> {
        let Some(plugin) = self.plugin else { return Ok(self.way) };
        // The first copy that runs, as an environment check finds it: this may be a process where none came before.
        plugin.learn_version();
        // A program of its own for reviews has versions of its own.
        let own = plugin.review_program().filter(|_| matches!(self.way.reviewer, Reviewer::Command { .. }));
        let ask = plugin.version_args_of(own.unwrap_or(plugin.command()));
        let version = process::version_in_folder(&self.way.reviewer.asked(), &ask, copy);
        // One that doesn't say is taken for a current one, as everywhere.
        let older_than = |min: &str| version.as_ref().filter(|version| duolo_core::text::is_older(version, min));
        let minimum = plugin.minimum_version().filter(|_| own.is_none());
        if let Some((minimum, version)) = minimum.and_then(|min| Some((min, older_than(min)?))) {
            return Err(Failed::said("too_old", tf("env.tooOld", &[("version", version), ("minimum", &minimum)])));
        }
        let mut way = match self.older {
            Some(older) if older_than(&older.minimum).is_some() => {
                let way = older
                    .way
                    .ok_or_else(|| Failed::said("not_configured", UserError::ReviewNotConfigured.localized()))?;
                if own.is_some() {
                    // The terminal's program, not asked yet.
                    return Self { plugin: Some(plugin), way, older: None }.pick(copy);
                }
                way
            }
            _ => self.way,
        };
        if let Reviewer::Interactive(agent) = &mut way.reviewer {
            agent.plugin = plugin.at_release(version);
        }
        Ok(way)
    }
}

/// 一个正在运行的审阅。
#[derive(Debug)]
pub(crate) struct ReviewJob {
    /// Unix 秒。
    started_at: u64,
    /// Set once the outcome is stored. Until then — preparing the copy, the reviewer running, cleaning up after
    /// it — quitting would lose the review's work.
    done: Arc<AtomicBool>,
    /// The child while running; empty both before launch and after exit.
    running: Arc<Mutex<Option<Running>>>,
    /// 取消了：还在准备副本时取消的，准备好也不再启动。
    cancelled: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Result<String, Failed>>>>,
    /// The snapshot commit it reviews, once the copy is made.
    commit: Arc<Mutex<Option<String>>>,
    /// Its reviewer may write in the copy; set once it is picked ([`Ways::pick`]).
    may_write: Arc<OnceLock<bool>>,
    /// What a reviewer that may write was found to have done (see [`changed_in_copy`]), for the user to see.
    overstepped: Arc<Mutex<Vec<String>>>,
    progress: Progress,
    /// 谁在审，为什么审：审完记在结论上。
    pub(crate) reviewer: Option<AgentKind>,
    pub(crate) self_review: bool,
    pub(crate) reason: Option<String>,
    pub(crate) focus: Option<String>,
    /// The task's base branch when it started.
    pub(crate) base: Option<String>,
    /// The number of its `review_started` event, which names this run to phones.
    pub(crate) run: Option<u64>,
    /// The account it runs as ([`duolo_agent::Account::id`]), to move on from when it runs out.
    pub(crate) account: Option<String>,
}

/// Another repository a multi-repo task changes, reviewed with it: checked out next to the main one in the copy.
pub(crate) struct Companion {
    pub name: String,
    pub worktree: PathBuf,
    /// Its base branch: its changes since it forked from there are written for the reviewer.
    pub base: String,
}

/// How a multi-repo task's copy is laid out, as its folder is: a folder holding each repository's checkout by name,
/// the reviewer running in it.
pub(crate) struct Layout {
    /// The main repository's folder name in it.
    pub main: String,
    /// The task's folder: paths in the copy are said back as paths there.
    pub root: PathBuf,
    pub companions: Vec<Companion>,
}

/// What the reviewer is told.
pub(crate) struct Instructions {
    /// `{commit}` in it is where the task forked from its base.
    pub prompt: String,
    /// Follows it as it is: the user and earlier rounds may say `{commit}` in it.
    pub more: String,
}

impl ReviewJob {
    /// Checks `worktree` out into `copy` in the background, picks how to review there, runs that and removes `copy` once
    /// it ends. The changes since the task forked from `base` are written into the copy for the reviewer. All git runs
    /// in the background: this is called with the engine's lock held.
    /// `since` is the snapshot the previous round reviewed: what changed after it is written into the copy too, and
    /// `{since}` in what it is told says whether it could be.
    pub(crate) fn spawn(
        ways: Ways,
        worktree: PathBuf,
        copy: PathBuf,
        base: String,
        since: Option<String>,
        layout: Option<Layout>,
    ) -> Result<Self> {
        let program = match &ways.way.reviewer {
            Reviewer::Command { command, .. } if command.argv.is_empty() => {
                return Err(UserError::ReviewNotConfigured.into());
            }
            Reviewer::Command { command, .. } => command.program(),
            Reviewer::Interactive(agent) => agent.program(),
        };
        // Say that the command is missing first, rather than make a copy for nothing.
        // Under the engine's lock: searched for only when it isn't where it was last seen (`ops::find_reviewer`).
        if process::find_known(program).or_else(|| process::find_to_run(program)).is_none() {
            return Err(UserError::CommandNotFound { program: program.into() }.into());
        }
        let done = Arc::new(AtomicBool::new(false));
        let running = Arc::new(Mutex::new(None));
        let cancelled = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));
        let commit = Arc::new(Mutex::new(None));
        let overstepped = Arc::new(Mutex::new(Vec::new()));
        let may_write = Arc::new(OnceLock::new());
        let progress = Progress::default();
        let job = Self {
            started_at: duolo_core::text::now_secs(),
            done: Arc::clone(&done),
            running: Arc::clone(&running),
            cancelled: Arc::clone(&cancelled),
            result: Arc::clone(&result),
            commit: Arc::clone(&commit),
            may_write: Arc::clone(&may_write),
            overstepped: Arc::clone(&overstepped),
            progress: Arc::clone(&progress),
            reviewer: None,
            self_review: false,
            reason: None,
            focus: None,
            base: None,
            run: None,
            account: None,
        };
        thread::Builder::new().name("duolo-review".into()).spawn(move || {
            let (mut before, mut interactive) = (None, None);
            let agent = ways.plugin.clone();
            let fork = fork_of(&worktree, &base);
            let prepared = match &layout {
                Some(layout) => prepare_layout(&worktree, &copy, &fork, since.as_deref(), layout),
                None => prepare(&worktree, &copy, &fork, since.as_deref()),
            };
            // Paths in the copy are said back as the task's own: its folder for a multi-repo task.
            let own = layout.as_ref().map_or_else(|| worktree.clone(), |l| l.root.clone());
            let prepared = prepared
                .map_err(|err| Failed::said("copy_failed", tf("review.copyFailed", &[("detail", &format!("{err:#}"))])))
                .and_then(|(snapshot, known)| {
                    *commit.lock().unwrap_or_else(|p| p.into_inner()) = Some(snapshot);
                    Ok((ways.pick(&copy)?, known))
                });
            let outcome = match prepared {
                Ok((Way { reviewer, told }, known)) => {
                    let prompt = told.prompt.replace("{commit}", &fork) + &told.more;
                    let prompt = prompt.replace("{since}", if known { SINCE_IN_FILE } else { SINCE_UNKNOWN });
                    let _ = may_write.set(reviewer.may_write());
                    before = reviewer.may_write().then(|| files_in(&copy));
                    match reviewer {
                        Reviewer::Command { command, stream, .. } => {
                            // Here, as it is first asked which features are on (see `FeatureGate`): in the copy, as
                            // the account it runs as, the way it then runs.
                            let mut review =
                                Prompted::new_in(&command, Some(&prompt), Some(&copy)).expect("argv is not empty");
                            review.cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
                            run(review, stream, &progress, &copy, &running, &cancelled)
                        }
                        Reviewer::Interactive(agent) => {
                            let agent = interactive.insert(agent);
                            run_interactive(agent, &prompt, &copy, &running, &cancelled)
                        }
                    }
                    .map(|out| own_paths(out, &copy, &own))
                }
                Err(failed) => Err(failed),
            };
            if let Some(before) = &before {
                let changed = changed_in_copy(&copy, before);
                if !changed.is_empty() {
                    let found = tf("review.changedCopy", &[("files", &changed.join(", "))]);
                    *overstepped.lock().unwrap_or_else(|p| p.into_inner()) = vec![found];
                }
            }
            // 删不掉的下次启动时再删（remove_leftovers）。
            let _ = duolo_git::remove_snapshot(&copy);
            if let Some(agent) = &interactive {
                agent.finished(&copy);
            }
            let outcome = outcome.map_err(|failed| {
                let facts = agent.as_ref().map(|plugin| crate::hidden_cmd::plugin_facts(plugin, plugin.command()));
                Failed { facts: facts.unwrap_or_default(), ..failed }
            });
            *result.lock().unwrap_or_else(|p| p.into_inner()) = Some(outcome);
            done.store(true, Ordering::SeqCst);
        })?;
        Ok(job)
    }

    /// Whether quitting now would lose the review's work: from preparing the copy until its outcome is stored
    /// (`poll_reviews` saves it; quitting saves a stored one too, see `Engine::take_shutdown`). Takes no lock, so
    /// counting reviews never waits on one.
    pub(crate) fn is_running(&self) -> bool {
        !self.cancelled.load(Ordering::SeqCst) && !self.done.load(Ordering::SeqCst)
    }

    pub(crate) fn only_reads(&self) -> Option<bool> {
        self.may_write.get().map(|may| !may)
    }

    pub(crate) fn started_at(&self) -> u64 {
        self.started_at
    }

    /// 结束后返回结论或错误说明；还在运行时返回 None。
    pub(crate) fn take_result(&self) -> Option<Result<String, Failed>> {
        self.result.lock().unwrap_or_else(|p| p.into_inner()).take()
    }

    /// The snapshot commit it reviews, once the copy is made.
    pub(crate) fn commit(&self) -> Option<String> {
        self.commit.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// What a reviewer that may write was found to have done, once it is over.
    pub(crate) fn overstepped(&self) -> Vec<String> {
        self.overstepped.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// What the reviewer did lately, oldest first.
    pub(crate) fn progress(&self) -> Vec<String> {
        self.progress.lock().unwrap_or_else(|p| p.into_inner()).lines.iter().cloned().collect()
    }

    pub(crate) fn preview(&self) -> Vec<Finding> {
        self.progress.lock().unwrap_or_else(|p| p.into_inner()).findings.clone()
    }

    /// 结束审阅，等它的进程都消失（退出应用时用）。
    pub(crate) fn stop(self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let running = self.running.lock().unwrap_or_else(|p| p.into_inner()).take();
        stop(running);
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let running = self.running.lock().unwrap_or_else(|p| p.into_inner()).take();
        // 等它消失要一会儿，不让调用方（拿着引擎的锁）等。
        if running.is_some() {
            thread::spawn(move || stop(running));
        }
    }
}

impl Drop for ReviewJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The commit where the branch in `worktree` forked from `base`; the name of `base` when that can't be told.
pub(crate) fn fork_of(worktree: &Path, base: &str) -> String {
    duolo_git::fork_point(worktree, base).unwrap_or_else(|_| base.to_string())
}

/// 把任务现在的样子检出到副本，写好给审阅者看的改动: the snapshot commit, and whether what changed since `since` (the
/// previous round's snapshot) could be written too.
fn prepare(worktree: &Path, copy: &Path, fork: &str, since: Option<&str>) -> Result<(String, bool)> {
    let commit = duolo_git::snapshot(worktree, copy)?;
    let mut report = duolo_git::changes_report(worktree, fork, &commit)?;
    let later = match since {
        Some(since) => duolo_git::changes_since_report(worktree, since, &commit)?,
        None => None,
    };
    if let Some(later) = &later {
        report = format!("{later}\n{report}");
    }
    std::fs::write(copy.join(REVIEW_FILE), report)?;
    // 不让它出现在副本的 `git status` 里，免得审阅者把它当成改动。
    let exclude = copy.join(".git/info/exclude");
    std::fs::create_dir_all(exclude.parent().unwrap_or(copy))?;
    std::fs::write(exclude, format!("/{REVIEW_FILE}\n/{CONCLUSION_FILE}\n"))?;
    Ok((commit, later.is_some()))
}

/// A multi-repo task's copy: each repository checked out in a folder of its own in `copy`, and one file of changes
/// for them all at the top, a section per repository. What changed since the last round is known for the main one.
fn prepare_layout(
    worktree: &Path,
    copy: &Path,
    fork: &str,
    since: Option<&str>,
    layout: &Layout,
) -> Result<(String, bool)> {
    std::fs::create_dir_all(copy)?;
    let main = copy.join(&layout.main);
    let (commit, known) = prepare(worktree, &main, fork, since)?;
    let main_report = std::fs::read_to_string(main.join(REVIEW_FILE))?;
    std::fs::remove_file(main.join(REVIEW_FILE))?;
    let mut report = format!("# Repository `{}` (the main one)\n\n{main_report}", layout.main);
    for c in &layout.companions {
        let snapshot = duolo_git::snapshot(&c.worktree, &copy.join(&c.name))?;
        let changes = duolo_git::changes_report(&c.worktree, &fork_of(&c.worktree, &c.base), &snapshot)?;
        report.push_str(&format!("\n\n# Repository `{}`\n\n{changes}", c.name));
    }
    std::fs::write(copy.join(REVIEW_FILE), report)?;
    Ok((commit, known))
}

/// At most this many of the files a reviewer changed are named.
const CHANGED_SHOWN: usize = 10;

/// Each file in the copy, by its path there: its size, when it was written, what it is (a file or a link) and its
/// permissions (a script made runnable changes neither of the others). Not followed: a link may lead out of the copy.
/// Left out: `.git` and what Duolo writes for the reviewer.
type Files = BTreeMap<String, (u64, Option<std::time::SystemTime>, std::fs::FileType, std::fs::Permissions)>;

fn files_in(copy: &Path) -> Files {
    let mut files = Files::new();
    let mut folders = vec![copy.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            // `.git` anywhere: a multi-repo task's copy holds a repository in each folder.
            if name == ".git" || (folder == copy && [REVIEW_FILE, CONCLUSION_FILE].contains(&name.as_str())) {
                continue;
            }
            let Ok(meta) = path.symlink_metadata() else { continue };
            if meta.is_dir() {
                folders.push(path);
            } else {
                let relative = path.strip_prefix(copy).unwrap_or(&path);
                let file = (meta.len(), meta.modified().ok(), meta.file_type(), meta.permissions());
                files.insert(relative.to_string_lossy().replace('\\', "/"), file);
            }
        }
    }
    files
}

/// What a reviewer that may write changed in the copy since `before` (as it started): files added, changed or
/// removed (a rename is both). Without running git there, where it could have set git to run something. Left out:
/// what is in a folder or file whose name starts with a dot at the top and that it created, where agents keep their
/// own records (Aider's `.aider*`); one that came with the code (`.github`, `.env`) counts.
fn changed_in_copy(copy: &Path, before: &Files) -> Vec<String> {
    let after = files_in(copy);
    let top = |path: &str| path.split('/').next().unwrap_or_default().to_string();
    let came = |path: &str| !path.starts_with('.') || before.keys().any(|p| top(p) == top(path));
    let mut changed: Vec<String> = after
        .iter()
        .filter(|(path, file)| before.get(*path) != Some(*file) && came(path))
        .map(|(path, _)| path.clone())
        .chain(before.keys().filter(|path| !after.contains_key(*path)).cloned())
        .collect();
    changed.sort();
    if changed.len() > CHANGED_SHOWN {
        let more = changed.len() - CHANGED_SHOWN;
        changed.truncate(CHANGED_SHOWN);
        changed.push(format!("+{more}"));
    }
    changed
}

/// [`run`] for an agent without a review command.
fn run_interactive(
    agent: &Interactive,
    prompt: &str,
    copy: &Path,
    running: &Mutex<Option<Running>>,
    cancelled: &AtomicBool,
) -> Result<String, Failed> {
    let lock = || running.lock().unwrap_or_else(|p| p.into_inner());
    if cancelled.load(Ordering::SeqCst) {
        return Err(Failed::said(STOPPED, t("review.didNotFinish")));
    }
    // Started without the lock, which cancelling takes (holding the engine's): it writes files and starts processes.
    let live =
        agent.start(copy, prompt).map_err(|err| Failed::said("not_started", failure_text(&format!("{err:#}"))))?;
    {
        let mut slot = lock();
        if cancelled.load(Ordering::SeqCst) {
            drop(slot);
            stop(Some(Running::Interactive(Box::new(live))));
            return Err(Failed::said(STOPPED, t("review.didNotFinish")));
        }
        *slot = Some(Running::Interactive(Box::new(live)));
    }
    let started = Instant::now();
    loop {
        let mut slot = lock();
        // Cancelled.
        let Some(Running::Interactive(live)) = slot.as_mut() else {
            return Err(Failed::said(STOPPED, t("review.didNotFinish")));
        };
        let outcome = match live.step() {
            Step::Working if started.elapsed() > TIMEOUT => Err(Failed::said("timed_out", t("review.didNotFinish"))),
            Step::Working => {
                drop(slot);
                thread::sleep(Duration::from_millis(200));
                continue;
            }
            Step::Done(answer) if answer.is_empty() => Err(Failed::said("no_output", t("review.noOutput"))),
            Step::Done(answer) => Ok(answer),
            Step::Failed(said) => Err(Failed::said("agent_failed", failure_text(&said))),
        };
        let done = slot.take();
        drop(slot);
        stop(done);
        return outcome;
    }
}

/// Run the reviewer in the prepared copy and collect its conclusion, noting what it does as it goes.
fn run(
    review: Prompted,
    stream: Option<Stream>,
    progress: &Progress,
    copy: &Path,
    running: &Mutex<Option<Running>>,
    cancelled: &AtomicBool,
) -> Result<String, Failed> {
    // The copy as the reviewer may name it, to leave out of what it did (some agents resolve links, see own_paths).
    // On Windows it may go on with `/` as well as `\`, or name it as Git's shell does.
    let mut prefixes: Vec<String> = copy
        .canonicalize()
        .ok()
        .into_iter()
        .chain([copy.to_path_buf()])
        .flat_map(|p| [std::path::MAIN_SEPARATOR, '/'].map(|sep| format!("{}{sep}", p.display())))
        .chain(shell_names(copy).into_iter().map(|name| format!("{name}/")))
        .collect();
    prefixes.dedup();
    let mut slot = running.lock().unwrap_or_else(|p| p.into_inner());
    if cancelled.load(Ordering::SeqCst) {
        return Err(Failed::said(STOPPED, t("review.didNotFinish")));
    }
    let (mut child, tree) = review.spawn().map_err(|err| {
        // Refused before it started (the files it needs could not be written): say why, in the user's language.
        Failed::said(
            "not_started",
            match err.get_ref().and_then(|e| e.downcast_ref::<duolo_core::UserError>()) {
                Some(user) => format!("{}\n{}", t("review.didNotFinish"), user.localized()),
                None => failure_text(&err.to_string()),
            },
        )
    })?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        drop(slot);
        stop(Some(Running::Command { child, tree }));
        return Err(Failed::said(STOPPED, t("review.didNotFinish")));
    };
    *slot = Some(Running::Command { child, tree });
    drop(slot);

    let out_reader = {
        let progress = Arc::clone(progress);
        let prefixes = prefixes.clone();
        thread::spawn(move || read_output(stdout, stream, &progress, &prefixes))
    };
    let err_reader = {
        // Standard error may include echoed prompts or tool output. Never parse it as findings.
        let progress = Arc::clone(progress);
        thread::spawn(move || {
            let mut all = String::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if stream.is_none() {
                    note(&progress, &relative(&line, &prefixes));
                }
                all.push_str(&line);
                all.push('\n');
            }
            all
        })
    };
    let started = Instant::now();
    let status = loop {
        let mut slot = running.lock().unwrap_or_else(|p| p.into_inner());
        // Cancelled.
        let Some(Running::Command { child, .. }) = slot.as_mut() else { break None };
        match child.try_wait() {
            Ok(Some(status)) => {
                // Release the slot before waiting on descendants that may still own output pipes.
                let done = slot.take();
                drop(slot);
                if let Some(Running::Command { tree, .. }) = done {
                    tree.kill(None, KILL_WAIT);
                }
                break Some(status);
            }
            Ok(None) if started.elapsed() > TIMEOUT => {
                let timed_out = slot.take();
                drop(slot);
                stop(timed_out);
                break None;
            }
            Ok(None) => {}
            Err(_) => break None,
        }
        drop(slot);
        thread::sleep(Duration::from_millis(100));
    };
    let out = out_reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();
    // Why it failed: what it said in the end, else the end of standard error, else of standard output (a reviewer
    // that ran out of usage may say so there).
    let failed = |said: Option<String>| Failed {
        text: said.filter(|s| !s.is_empty()).map_or_else(
            || failure_text(if err.trim().is_empty() { &out.text } else { &err }),
            |s| format!("{}\n{s}", t("review.didNotFinish")),
        ),
        why: match (&status, &out.error) {
            (None, _) if cancelled.load(Ordering::SeqCst) => STOPPED,
            (None, _) if started.elapsed() > TIMEOUT => "timed_out",
            (None, _) => STOPPED,
            (_, Some(_)) => "agent_error",
            (Some(_), None) => "agent_failed",
        },
        error: out.error.clone(),
        facts: Vec::new(),
    };
    match (status, out.answer.clone()) {
        (Some(status), Some(Ok(answer))) if status.success() && !answer.is_empty() => Ok(answer),
        (_, Some(Err(said))) => Err(failed(Some(said))),
        // A stream's output is a log of what it did, not a conclusion: one that ends without an answer didn't finish.
        (Some(status), None) if stream.is_none() && status.success() && !out.text.trim().is_empty() => {
            Ok(out.text.trim().to_string())
        }
        (Some(status), None) if stream.is_some() && status.success() && out.error.is_none() => {
            Err(Failed::said("no_answer", t("review.didNotFinish")))
        }
        (Some(status), _) if status.success() && out.error.is_none() => {
            Err(Failed::said("no_output", t("review.noOutput")))
        }
        _ => Err(failed(None)),
    }
}

/// The reviewer's standard output, read as it comes.
#[derive(Debug, Default)]
struct Output {
    /// Plain stdout only. Structured logs can contain whole files or partial reasoning.
    text: String,
    /// From a stream: its answer on the last line, and the error it reported on the way.
    answer: Option<Result<String, String>>,
    error: Option<String>,
}

fn read_output(stdout: impl Read, stream: Option<Stream>, progress: &Progress, prefixes: &[String]) -> Output {
    let mut out = Output::default();
    let mut partial = String::new();
    let mut last_message = None;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(stream) = stream {
            let read = stream.read(&line);
            if let Some(delta) = read.delta {
                for chunk in delta.split_inclusive('\n') {
                    if partial.len() <= PREVIEW_LINE_BYTES {
                        partial.push_str(chunk);
                    }
                    if chunk.ends_with('\n') {
                        preview(progress, partial.trim_end_matches(['\r', '\n']), prefixes);
                        partial.clear();
                    }
                }
            }
            for entry in read.entries {
                match entry {
                    Entry::Agent(text) => {
                        partial.clear();
                        let mut logged = false;
                        for line in text.lines().filter(|l| !l.trim().is_empty()) {
                            if !preview(progress, line, prefixes) && !logged {
                                note(progress, &relative(line, prefixes));
                                logged = true;
                            }
                        }
                        last_message = (!read.progress_only).then_some(text);
                    }
                    Entry::Tool { tool, target } => note(progress, &relative(&format!("{tool} {target}"), prefixes)),
                    Entry::User(_) => {}
                }
            }
            if read.confirm_last {
                out.answer = last_message.take().map(Ok);
            }
            out.answer = read.answer.or(out.answer);
            out.error = read.error.or(out.error);
        } else {
            preview(progress, &line, prefixes);
            out.text.push_str(&line);
            out.text.push('\n');
        }
    }
    out
}

/// Paths in the copy, as the conclusion names them, written as the task's own. Some agents write the real path, links
/// resolved; on Windows, Git's shell has its own way to write one.
fn own_paths(text: String, copy: &Path, worktree: &Path) -> String {
    let mut text = text;
    let real = copy.canonicalize().ok().filter(|real| real != copy);
    let plain = duolo_core::paths::real(copy).filter(|plain| plain != copy && Some(plain) != real.as_ref());
    let to = worktree.to_string_lossy();
    for from in real.iter().chain(&plain).map(PathBuf::as_path).chain([copy]) {
        text = replace_path(&text, &from.to_string_lossy(), &to, cfg!(windows));
    }
    for from in shell_names(copy) {
        text = replace_path(&text, &from, &to, true);
    }
    text
}

/// `folder` as the shell of Git for Windows, which agents run their commands in, writes it (`/c/Users/me/x`,
/// `/tmp/x`). Empty elsewhere.
fn shell_names(folder: &Path) -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let temp = std::env::temp_dir();
    let real = |path: &Path| duolo_core::paths::real(path).unwrap_or_else(|| path.to_path_buf());
    let mut names = shell_names_of(&folder.to_string_lossy(), &temp.to_string_lossy());
    names.extend(shell_names_of(&real(folder).to_string_lossy(), &real(&temp).to_string_lossy()));
    names.sort();
    names.dedup();
    names
}

/// `C:\a\b` as `/c/a/b`, and as `/tmp/b` when `temp` is `C:\a`: the shell shows the user's temporary folder as `/tmp`.
fn shell_names_of(folder: &str, temp: &str) -> Vec<String> {
    let slashed = |path: &str| path.replace('\\', "/").trim_end_matches('/').to_string();
    let (folder, temp) = (slashed(folder), slashed(temp));
    let mut names = Vec::new();
    if let Some((drive, rest)) = folder.split_once(":/").filter(|(drive, _)| drive.len() == 1) {
        names.push(format!("/{}/{rest}", drive.to_ascii_lowercase()));
    }
    let inside = folder.get(..temp.len()).filter(|start| !temp.is_empty() && start.eq_ignore_ascii_case(&temp));
    if let Some(rest) = inside.map(|_| &folder[temp.len()..]).filter(|rest| rest.starts_with('/')) {
        names.push(format!("/tmp{rest}"));
    }
    names
}

/// `text` with the path `from` written as `to`. `loose` (Windows): a program may write the path with `/` as well as
/// `\` (a shell from Git for Windows does), and in any letter case.
fn replace_path(text: &str, from: &str, to: &str, loose: bool) -> String {
    if !loose || from.is_empty() {
        return text.replace(from, to);
    }
    let same = |a: char, b: char| a.eq_ignore_ascii_case(&b) || (matches!(a, '/' | '\\') && matches!(b, '/' | '\\'));
    let from: Vec<char> = from.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let mut chars = rest.char_indices();
        let matched = from.iter().all(|&f| chars.next().is_some_and(|(_, c)| same(c, f)));
        if matched {
            out.push_str(to);
            rest = &rest[chars.next().map_or(rest.len(), |(i, _)| i)..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// 结束审阅命令和它启动的所有进程。
fn stop(running: Option<Running>) {
    match running {
        Some(Running::Command { mut child, tree }) => {
            tree.kill(None, KILL_WAIT);
            let _ = child.kill();
            let _ = child.wait();
        }
        Some(Running::Interactive(mut live)) => live.stop(),
        None => {}
    }
}

/// 失败时取 stderr 最后几行作为说明。
fn failure_text(stderr: &str) -> String {
    let tail: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let tail = tail[tail.len().saturating_sub(4)..].join("\n");
    if tail.is_empty() {
        t("review.didNotFinish")
    } else {
        format!("{}\n{tail}", t("review.didNotFinish"))
    }
}

/// 审阅用的临时副本放在哪里：`<目录>/<开始时间>-<任务>-<序号>`，名字里的时间用来清理上次没删掉的。
pub(crate) fn copy_dir(dir: &Path, task: u64) -> PathBuf {
    let now = duolo_core::text::now_secs();
    (1..).map(|n| dir.join(format!("{now}-{task}-{n}"))).find(|p| !p.exists()).expect("a free name always exists")
}

/// 删掉上次没删掉的副本（应用中途退出时会留下）。还可能在用的（比审阅最长时间还新的）不动：别的进程可能正在审阅。
pub(crate) fn remove_leftovers(dir: &Path) {
    let stale: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let started: Option<u64> = name.split('-').next().and_then(|s| s.parse().ok());
            started.is_some_and(|at| duolo_core::text::now_secs().saturating_sub(at) > TIMEOUT.as_secs() + 600)
        })
        .collect();
    if !stale.is_empty() {
        thread::spawn(move || {
            for copy in stale {
                let _ = duolo_git::remove_snapshot(&copy);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_is_said_back_however_a_windows_program_writes_it() {
        let copy = r"C:\Users\RUNNER~1\Temp\home\review\1-1";
        let said = r"in C:\Users/RUNNER~1/Temp/home/review/1-1, c:\users\runner~1\temp\HOME\review\1-1\a.txt and élan";
        assert_eq!(replace_path(said, copy, r"D:\shop", true), r"in D:\shop, D:\shop\a.txt and élan");
        // Elsewhere `\` is part of a name and letter case tells names apart.
        assert_eq!(replace_path("/w/Copy /w/copy", "/w/copy", "/shop", false), "/w/Copy /shop");
        assert_eq!(replace_path(r"C:\x/y", r"C:\x\y\z", "D:", true), r"C:\x/y");
    }

    #[test]
    fn the_copy_is_known_by_the_names_gits_shell_gives_it() {
        let temp = r"C:\Users\me\Temp\";
        assert_eq!(shell_names_of(r"D:\duolo\review\1-1", temp), ["/d/duolo/review/1-1"]);
        assert_eq!(shell_names_of(r"c:\users\me\temp\r\1-1", temp), ["/c/users/me/temp/r/1-1", "/tmp/r/1-1"]);
        // Next to the temporary folder, not in it; a network share has no drive.
        assert_eq!(shell_names_of(r"C:\Users\me\Temp2\1-1", temp), ["/c/Users/me/Temp2/1-1"]);
        assert!(shell_names_of(r"\\nas\work\1-1", temp).is_empty());
        let said = "see /d/duolo/review/1-1/src/a.rs:3";
        assert_eq!(replace_path(said, "/d/duolo/review/1-1", r"D:\shop", true), r"see D:\shop/src/a.rs:3");
    }

    /// Added, changed, removed and renamed files count, also in a dot folder that came with the code, and permissions
    /// changed alone; not what an agent keeps in one it created, nor `.git` or what Duolo writes.
    #[test]
    fn what_a_reviewer_changed_in_its_copy() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path();
        for path in ["src/a.rs", "src/b.rs", "src/c.rs", "src/d.rs", ".github/ci.yml", ".git/config"] {
            std::fs::create_dir_all(copy.join(path).parent().unwrap()).unwrap();
            std::fs::write(copy.join(path), "old").unwrap();
        }
        let before = files_in(copy);
        std::fs::write(copy.join("src/a.rs"), "changed").unwrap();
        std::fs::remove_file(copy.join("src/b.rs")).unwrap();
        std::fs::rename(copy.join("src/c.rs"), copy.join("src/e.rs")).unwrap();
        std::fs::write(copy.join("new.rs"), "").unwrap();
        std::fs::write(copy.join(".github/ci.yml"), "changed").unwrap();
        let mut permissions = std::fs::metadata(copy.join("src/d.rs")).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(copy.join("src/d.rs"), permissions).unwrap();
        std::fs::create_dir(copy.join(".aider")).unwrap();
        std::fs::write(copy.join(".aider/history"), "").unwrap();
        std::fs::write(copy.join(".git/config"), "changed").unwrap();
        std::fs::write(copy.join(CONCLUSION_FILE), "[PASS]").unwrap();
        let changed = changed_in_copy(copy, &before);
        assert_eq!(changed, [".github/ci.yml", "new.rs", "src/a.rs", "src/b.rs", "src/c.rs", "src/d.rs", "src/e.rs"]);
    }

    #[test]
    fn failed_preparation_stops_counting_without_consuming_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let command = OneShot::from(vec!["git".into()]);
        let job = ReviewJob::spawn(
            Ways {
                way: Way {
                    reviewer: Reviewer::Command { command: Box::new(command), stream: None, may_write: false },
                    told: Instructions { prompt: "Review changes".into(), more: String::new() },
                },
                older: None,
                plugin: None,
            },
            dir.path().join("missing"),
            dir.path().join("copy"),
            "HEAD".into(),
            None,
            None,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while job.result.lock().unwrap().is_none() {
            assert!(Instant::now() < deadline, "preparation did not finish");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!job.is_running());
        assert!(job.take_result().unwrap().is_err());
    }

    fn run_script(script: &str, stream: Option<Stream>) -> (Result<String, Failed>, Vec<String>) {
        let command = OneShot::from(vec!["sh".into(), "-c".into(), script.into()]);
        let mut review = Prompted::new(&command, None).unwrap();
        review.cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let progress = Progress::default();
        let copy = std::env::temp_dir().join("duolo-review-copy");
        let result = run(review, stream, &progress, &copy, &Mutex::new(None), &AtomicBool::new(false));
        let lines = progress.lock().unwrap().lines.iter().cloned().collect();
        (result, lines)
    }

    #[test]
    fn live_findings_wait_for_complete_lines_and_replace_corrections_by_number() {
        let progress = Progress::default();
        let stream = Stream::named("claude");
        let deltas = r#"
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"1. [P1] copy/src/order.rs:1 — Missing "}}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"check\n2. [P1] Partial"}}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","text":"\n3. [P1] Thought\n"}}}
{"type":"stream_event","parent_tool_use_id":"child","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"\n4. [P1] Nested\n"}}}
{"type":"user","message":{"content":"5. [P1] Example"}}
{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"6. [P1] Example"}}]}}
"#;
        let out = read_output(deltas.as_bytes(), stream, &progress, &["copy/".into()]);
        assert!(out.answer.is_none());
        {
            let live = progress.lock().unwrap();
            assert_eq!(live.findings.len(), 1);
            assert_eq!(live.findings[0].location.as_deref(), Some("src/order.rs:1"));
            assert_eq!(live.findings[0].text, "Missing check");
        }
        let corrections = r#"
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"2. [P2] Rename"}}}
{"type":"stream_event","event":{"type":"content_block_stop"}}
{"type":"assistant","message":{"content":[{"type":"text","text":"1. [P0] Verified\n2. [P2] Rename"}]}}
{"type":"result","result":"[PASS] Withdrawn"}
"#;
        let out = read_output(corrections.as_bytes(), stream, &progress, &[]);
        assert_eq!(out.answer, Some(Ok("[PASS] Withdrawn".into())));
        let live = progress.lock().unwrap();
        assert_eq!(live.findings.len(), 2);
        assert_eq!(live.findings[0].text, "Verified");
        assert_eq!(live.findings[0].severity.priority(), "P0");
        assert!(live.lines.iter().all(|l| !l.contains("Verified")));
    }

    #[test]
    fn only_a_completed_turn_confirms_the_last_message() {
        let stream = Stream::named("codex");
        let progress = Progress::default();
        let events = r#"
{"type":"item.completed","item":{"type":"reasoning","text":"1. [P0] Internal"}}
{"type":"item.completed","item":{"type":"command_execution","aggregated_output":"2. [P1] Example"}}
{"type":"item.completed","item":{"type":"agent_message","phase":"commentary","text":"3. [P1] Initial"}}
"#;
        let out = read_output(events.as_bytes(), stream, &progress, &[]);
        assert!(out.answer.is_none());
        assert!(out.text.is_empty(), "raw events do not become a failure message");
        let no_final = format!("{events}{}", r#"{"type":"turn.completed"}"#);
        assert!(read_output(no_final.as_bytes(), stream, &progress, &[]).answer.is_none());
        let end = r#"
{"type":"item.completed","item":{"type":"agent_message","text":"[PASS] No issues"}}
{"type":"turn.completed"}
"#;
        let out = read_output(format!("{events}{end}").as_bytes(), stream, &progress, &[]);
        assert_eq!(out.answer, Some(Ok("[PASS] No issues".into())));
        let failure = r#"{"type":"turn.failed","error":{"message":"Interrupted"}}"#;
        let out = read_output(format!("{events}{failure}").as_bytes(), stream, &progress, &[]);
        assert_eq!(out.answer, Some(Err("Interrupted".into())));
        let live = progress.lock().unwrap();
        assert_eq!(live.findings.len(), 1);
        assert_eq!(live.findings[0].id, 3);
    }

    #[test]
    fn a_stream_error_survives_an_early_exit_but_not_a_successful_retry() {
        let error = r#"echo '{"type":"error","message":"Lost connection","detail":"private"}'"#;
        let stream = Stream::named("codex");
        let (result, _) = run_script(&format!("{error}; exit 1"), stream);
        let failed = result.unwrap_err();
        assert!(failed.text.contains("Lost connection"), "{}", failed.text);
        assert!(!failed.text.contains("private"));

        let retry = r#"
            echo '{"type":"item.completed","item":{"type":"agent_message","text":"[PASS] Recovered"}}'
            echo '{"type":"turn.completed"}'
        "#;
        let (result, _) = run_script(&format!("{error}\n{retry}"), stream);
        assert_eq!(result.unwrap(), "[PASS] Recovered");
    }

    #[test]
    fn plain_stdout_previews_are_bounded_without_truncating_the_answer() {
        let progress = Progress::default();
        let lines: String = (1..=PREVIEW_LIMIT + 1).map(|id| format!("{id}. [P1] Issue\n")).collect();
        let out = read_output(lines.as_bytes(), None, &progress, &[]);
        assert_eq!(out.text, lines);
        assert_eq!(progress.lock().unwrap().findings.len(), PREVIEW_LIMIT);
    }

    /// A reviewer that reports as it goes: what it says and reads shows while it runs, its answer is the last line.
    #[test]
    fn a_streaming_reviewer_shows_what_it_does_and_answers_last() {
        let script = r#"
            printf '%s\n' '{"type":"system","subtype":"init"}'
            printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"Reading the diff first.\nThen the files."}]}}'
            printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"src/order.rs"}}]}}'
            printf '%s\n' '{"type":"result","is_error":false,"result":"[PASS] No issues found."}'
        "#;
        let (result, progress) = run_script(script, Stream::named("claude"));
        assert_eq!(result.unwrap(), "[PASS] No issues found.");
        assert_eq!(progress.len(), 2, "{progress:?}");
        assert_eq!(progress[0], "Reading the diff first.");
        assert!(progress[1].starts_with("Read ") && progress[1].contains("order.rs"), "{progress:?}");
    }

    /// A stream that ends without its answer didn't finish: what it did on the way isn't a conclusion.
    #[test]
    fn a_stream_without_an_answer_did_not_finish() {
        let script = r#"
            printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"Reading the diff."}]}}'
        "#;
        let (result, _) = run_script(script, Stream::named("claude"));
        let failed = result.unwrap_err();
        assert!(!failed.text.contains("assistant"), "{}", failed.text);
    }

    /// An account that ran out says so, with the error type its plugin knows, and what it said for the user.
    #[test]
    fn a_reviewer_that_ran_out_says_so() {
        let script = r#"
            printf '%s\n' '{"type":"assistant","error":"rate_limit","message":{"content":[{"type":"text","text":"You have hit your weekly limit"}]}}'
            printf '%s\n' '{"type":"result","is_error":true,"result":"You have hit your weekly limit, resets Dec 9"}'
            exit 1
        "#;
        let (result, _) = run_script(script, Stream::named("claude"));
        let failed = result.unwrap_err();
        assert_eq!(failed.error.as_deref(), Some("rate_limit"));
        assert!(failed.text.contains("weekly limit"), "{}", failed.text);
    }

    /// Without a stream: standard error is what it does, standard output the conclusion; when it fails with
    /// nothing on standard error, the end of standard output says why.
    #[test]
    fn a_plain_reviewer_shows_its_standard_error() {
        let copy = std::env::temp_dir().join("duolo-review-copy");
        let script = format!("echo 'exec cat {}/src/a.rs' >&2; echo '[PASS] Fine.'", copy.display());
        let (result, progress) = run_script(&script, None);
        assert_eq!(result.unwrap(), "[PASS] Fine.");
        assert_eq!(progress, vec!["exec cat src/a.rs".to_string()], "paths as in the repository");
        let (result, _) = run_script("echo 'Usage limit reached, try later'; exit 1", None);
        assert!(result.unwrap_err().text.contains("Usage limit reached"));
    }
}

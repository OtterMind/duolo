//! 后台审阅：把任务现在的改动检出到一份临时副本，在副本里以只读方式运行审阅 Agent 的命令，读取它的结论。
//!
//! 审阅命令本身是只读的（插件声明的沙箱、工具白名单），副本再兜一层：用户自己的设置放开了权限时，
//! 审阅者改了什么也只改在副本里，写代码的 Agent 和用户看到的 worktree 不受影响；审阅期间写代码的 Agent
//! 继续改，审阅看到的也是开始时的样子。审阅不占用界面上的 Agent 窗口，结束后结论保存在任务上，
//! 可以一键交给写代码的 Agent 修改。

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_agent::{Entry, Stream};
use duolo_core::config::{REVIEW_FILE, SINCE_IN_FILE, SINCE_UNKNOWN};
use duolo_core::process::{self, OneShot, Prompted};
use duolo_core::proctree::ProcessTree;
use duolo_core::{t, tf, AgentKind, Finding, UserError};

/// 审阅最长运行时间，超过就结束它。
const TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// 结束审阅命令时，最长等它消失多久。
const KILL_WAIT: Duration = Duration::from_secs(2);

/// What the reviewer did lately, shown while it runs: this many lines, each cut to [`PROGRESS_CHARS`].
const PROGRESS_LINES: usize = 40;
const PROGRESS_CHARS: usize = 240;

/// A review that didn't come to a conclusion: why, as the reviewer said it, and the error it reported (one of its
/// plugin's `account.limit_errors` when the account ran out).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failed {
    pub(crate) text: String,
    pub(crate) error: Option<String>,
}

impl Failed {
    fn said(text: String) -> Self {
        Self { text, error: None }
    }
}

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
struct Running {
    child: Child,
    tree: ProcessTree,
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

impl ReviewJob {
    /// 在后台把 `worktree` 检出到 `copy`，在那里运行审阅命令，结束后删掉 `copy`。
    /// `fork` 是任务从基准分支分出来的提交，副本里写一份从它开始的改动给审阅者看。
    /// `stream`: the reviewer reports as it goes in this format (`[review] stream`); otherwise its standard error is
    /// what it does and its standard output the conclusion. `since` is the snapshot the previous round reviewed: what
    /// changed after it is written into the copy too, and `{since}` in the prompt says whether it could be.
    pub(crate) fn spawn(
        command: &OneShot,
        stream: Option<Stream>,
        prompt: &str,
        worktree: PathBuf,
        copy: PathBuf,
        fork: String,
        since: Option<String>,
    ) -> Result<Self> {
        if command.argv.is_empty() {
            return Err(UserError::ReviewNotConfigured.into());
        }
        // 先说找不到命令，免得白做一份副本。
        if process::find(command.program()).is_none() {
            return Err(UserError::CommandNotFound { program: command.program().into() }.into());
        }
        let (command, prompt) = (command.clone(), prompt.to_string());
        let done = Arc::new(AtomicBool::new(false));
        let running = Arc::new(Mutex::new(None));
        let cancelled = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));
        let commit = Arc::new(Mutex::new(None));
        let progress = Progress::default();
        let job = Self {
            started_at: duolo_core::text::now_secs(),
            done: Arc::clone(&done),
            running: Arc::clone(&running),
            cancelled: Arc::clone(&cancelled),
            result: Arc::clone(&result),
            commit: Arc::clone(&commit),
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
            let outcome = match prepare(&worktree, &copy, &fork, since.as_deref()) {
                Ok((snapshot, known)) => {
                    *commit.lock().unwrap_or_else(|p| p.into_inner()) = Some(snapshot);
                    let prompt = prompt.replace("{since}", if known { SINCE_IN_FILE } else { SINCE_UNKNOWN });
                    // 要先问它开着哪些功能（见 FeatureGate），所以也在这里做。
                    // In the copy, as the account it runs as: what to turn off is asked the same way.
                    let mut review = Prompted::new_in(&command, Some(&prompt), Some(&copy)).expect("argv is not empty");
                    review.cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
                    run(review, stream, &progress, &copy, &running, &cancelled)
                        .map(|out| own_paths(out, &copy, &worktree))
                }
                Err(err) => Err(Failed::said(tf("review.copyFailed", &[("detail", &format!("{err:#}"))]))),
            };
            // 删不掉的下次启动时再删（remove_leftovers）。
            let _ = duolo_git::remove_snapshot(&copy);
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
    std::fs::write(exclude, format!("/{REVIEW_FILE}\n"))?;
    Ok((commit, later.is_some()))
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
    // On Windows it may go on with `/` as well as `\`.
    let mut prefixes: Vec<String> = copy
        .canonicalize()
        .ok()
        .into_iter()
        .chain([copy.to_path_buf()])
        .flat_map(|p| [std::path::MAIN_SEPARATOR, '/'].map(|sep| format!("{}{sep}", p.display())))
        .collect();
    prefixes.dedup();
    let mut slot = running.lock().unwrap_or_else(|p| p.into_inner());
    if cancelled.load(Ordering::SeqCst) {
        return Err(Failed::said(t("review.didNotFinish")));
    }
    let (mut child, tree) = review.spawn().map_err(|err| {
        // Refused before it started (the files it needs could not be written): say why, in the user's language.
        Failed::said(match err.get_ref().and_then(|e| e.downcast_ref::<duolo_core::UserError>()) {
            Some(user) => format!("{}\n{}", t("review.didNotFinish"), user.localized()),
            None => failure_text(&err.to_string()),
        })
    })?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        drop(slot);
        stop(Some(Running { child, tree }));
        return Err(Failed::said(t("review.didNotFinish")));
    };
    *slot = Some(Running { child, tree });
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
        // 被取消了。
        let Some(current) = slot.as_mut() else { break None };
        match current.child.try_wait() {
            Ok(Some(status)) => {
                // Release the slot before waiting on descendants that may still own output pipes.
                let done = slot.take();
                drop(slot);
                if let Some(done) = done {
                    done.tree.kill(None, KILL_WAIT);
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
        error: out.error.clone(),
    };
    match (status, out.answer.clone()) {
        (Some(status), Some(Ok(answer))) if status.success() && !answer.is_empty() => Ok(answer),
        (_, Some(Err(said))) => Err(failed(Some(said))),
        // A stream's output is a log of what it did, not a conclusion: one that ends without an answer didn't finish.
        (Some(status), None) if stream.is_none() && status.success() && !out.text.trim().is_empty() => {
            Ok(out.text.trim().to_string())
        }
        (Some(status), None) if stream.is_some() && status.success() && out.error.is_none() => {
            Err(Failed::said(t("review.didNotFinish")))
        }
        (Some(status), _) if status.success() && out.error.is_none() => Err(Failed::said(t("review.noOutput"))),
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

/// 结论里提到的副本路径换回任务的 worktree（有的 Agent 写的是解析过链接的真实路径）。
fn own_paths(text: String, copy: &Path, worktree: &Path) -> String {
    let mut text = text;
    let real = copy.canonicalize().ok().filter(|real| real != copy);
    for from in real.iter().map(PathBuf::as_path).chain([copy]) {
        text = text.replace(&*from.to_string_lossy(), &worktree.to_string_lossy());
    }
    text
}

/// 结束审阅命令和它启动的所有进程。
fn stop(running: Option<Running>) {
    if let Some(Running { mut child, tree }) = running {
        tree.kill(None, KILL_WAIT);
        let _ = child.kill();
        let _ = child.wait();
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
    fn failed_preparation_stops_counting_without_consuming_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let command = OneShot::from(vec!["git".into()]);
        let job = ReviewJob::spawn(
            &command,
            None,
            "Review changes",
            dir.path().join("missing"),
            dir.path().join("copy"),
            "HEAD".into(),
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

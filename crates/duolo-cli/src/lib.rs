//! `duolo` 命令行。
//!
//! 独立的 `duolo` 程序和桌面应用共用这些命令：桌面应用启动 Agent 时，把一个叫 `duolo` 的小脚本放进它的 PATH，
//! 脚本带上 [`CLI_ARG`] 运行桌面应用自己，Agent 不用另外装命令行就能建定时任务、开新任务。

mod bot;
pub mod host_actions;
mod hosts;
mod plugin;
mod status;
mod theme;
mod tool;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use duolo_core::text::{format_elapsed, now_secs};
use duolo_core::{
    i18n, t, tf, AgentKind, AutomationId, Paths, ProjectId, RunOutcome, RunStatus, Settings, TaskId, UserError,
};
use duolo_engine::{check_environment, Engine, TaskOptions};

#[derive(Debug, Parser)]
#[command(
    name = "duolo",
    // Not `duolo.exe` on Windows: help shows the command as you type it.
    bin_name = "duolo",
    version,
    args_conflicts_with_subcommands = true,
    disable_help_flag = true,
    disable_version_flag = true,
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
    path: Option<PathBuf>,
    /// Start the desktop app with only the built-in plugins.
    #[arg(long)]
    safe: bool,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    Tui {
        path: Option<PathBuf>,
    },
    Add {
        path: PathBuf,
    },
    New {
        #[arg(required_unless_present = "issue")]
        prompt: Vec<String>,
        #[arg(short, long)]
        project: Option<String>,
        #[arg(short, long)]
        issue: Option<String>,
        #[arg(short, long)]
        writer: Option<String>,
        #[arg(short, long)]
        reviewer: Option<String>,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        model: Option<String>,
    },
    Switch {
        task: u64,
        #[arg(short, long)]
        writer: Option<String>,
        #[arg(short, long)]
        reviewer: Option<String>,
    },
    Handoff {
        task: u64,
        #[arg(short, long)]
        to: String,
        #[arg(long, conflicts_with = "review")]
        fork: bool,
        #[arg(long, conflicts_with = "request")]
        review: bool,
        request: Vec<String>,
    },
    Remove {
        project: String,
        #[arg(short, long)]
        yes: bool,
    },
    Setup {
        command: Vec<String>,
        #[arg(short, long)]
        project: Option<String>,
        #[arg(long, conflicts_with = "command")]
        clear: bool,
    },
    Ls,
    Status {
        #[arg(long)]
        json: bool,
    },
    Send {
        task: u64,
        #[arg(required = true)]
        message: Vec<String>,
    },
    Answer {
        task: u64,
        option: usize,
    },
    Close {
        task: u64,
    },
    Rename {
        task: u64,
        #[arg(required = true)]
        title: Vec<String>,
    },
    Report {
        status: ReportStatus,
        #[arg(required = true)]
        summary: Vec<String>,
        #[arg(short, long)]
        task: Option<u64>,
    },
    #[command(subcommand, disable_help_subcommand = true, disable_help_flag = true)]
    Plan(PlanCmd),
    #[command(subcommand, disable_help_subcommand = true, disable_help_flag = true)]
    Action(bot::ActionCmd),
    #[command(subcommand, disable_help_subcommand = true, disable_help_flag = true)]
    Patrol(bot::PatrolCmd),
    #[command(subcommand, disable_help_subcommand = true, disable_help_flag = true)]
    Wake(bot::WakeCmd),
    Diff {
        task: Option<u64>,
        #[arg(long)]
        stat: bool,
    },
    Log {
        task: Option<u64>,
        #[arg(long)]
        before: Option<u64>,
        #[arg(short = 'n', long)]
        limit: Option<usize>,
        #[arg(long)]
        full: bool,
    },
    Merge {
        task: Option<u64>,
        #[arg(short, long)]
        message: Option<String>,
        #[arg(long)]
        merge_commit: bool,
    },
    Pr {
        task: Option<u64>,
        #[arg(short, long)]
        title: Option<String>,
        #[arg(short, long)]
        body: Option<String>,
        #[arg(short, long)]
        message: Option<String>,
        #[arg(long)]
        base: Option<String>,
    },
    #[command(args_conflicts_with_subcommands = true, disable_help_subcommand = true, disable_help_flag = true)]
    Review {
        #[command(subcommand)]
        action: Option<ReviewCmd>,
        task: Option<u64>,
        #[arg(short, long)]
        reviewer: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    #[command(subcommand, disable_help_subcommand = true, disable_help_flag = true)]
    Tool(tool::ToolCmd),
    Doctor,
    #[command(subcommand, disable_help_subcommand = true, disable_help_flag = true)]
    Automation(AutomationCmd),
    #[command(subcommand, disable_help_subcommand = true, disable_help_flag = true)]
    Plugin(plugin::PluginCmd),
    #[command(subcommand, disable_help_subcommand = true, disable_help_flag = true)]
    Theme(theme::ThemeCmd),
    /// Runs a persistent headless Duolo server over WebSocket (`--listen` / `--config`, optionally detached with
    /// `--daemon`), manages a running background server (`status` / `stop`), or serves a single-client parent bridge
    /// over standard input and output (`--stdio`, used by WSL).
    #[command(args_conflicts_with_subcommands = true, disable_help_subcommand = true, disable_help_flag = true)]
    Serve {
        #[command(subcommand)]
        action: Option<ServeCmd>,
        #[arg(long, hide = true, conflicts_with_all = ["listen", "config", "token", "token_file", "workspace", "data_dir", "daemon", "relay"])]
        stdio: bool,
        #[arg(long)]
        listen: Option<String>,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long, conflicts_with_all = ["config", "token_file"])]
        token: Option<String>,
        #[arg(long, hide = true, conflicts_with_all = ["config", "token"])]
        token_file: Option<PathBuf>,
        #[arg(long, conflicts_with = "config")]
        workspace: Option<PathBuf>,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long, num_args = 0..=1, default_missing_value = "", require_equals = true, value_name = "URL")]
        relay: Option<String>,
        #[arg(short = 'd', long)]
        daemon: bool,
    },
}

/// Management subcommands for a background `duolo serve` daemon.
#[derive(Debug, Subcommand)]
enum ServeCmd {
    Status {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    Stop {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    Link {
        #[arg(short, long)]
        user: Option<String>,
        #[arg(short, long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    Clients {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    Revoke {
        device: String,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
}

/// `duolo plan`：调度 bot 提方案，等用户在 Duolo 里批准。
#[derive(Debug, Subcommand)]
enum PlanCmd {
    Propose { file: PathBuf },
    Ls,
}

/// `duolo review reply`：写代码的 Agent 逐条回应审阅。
#[derive(Debug, Subcommand)]
enum ReviewCmd {
    Reply {
        item: u32,
        outcome: ReplyOutcome,
        note: Vec<String>,
        #[arg(short, long)]
        task: Option<u64>,
    },
    /// Hands the latest review's findings back to be fixed: its open P0 and unverified ones, or `items`.
    Send {
        task: Option<u64>,
        #[arg(long, value_delimiter = ',')]
        items: Vec<u32>,
        #[arg(long)]
        to: Option<String>,
    },
}

/// `duolo report` 的结果：定时任务建的 Agent 做完时报告（见 `duolo_engine::automation`）。
#[derive(Debug, Clone, Copy, ValueEnum)]
enum ReportStatus {
    Ok,
    Attention,
    Failed,
}

impl From<ReportStatus> for RunStatus {
    fn from(status: ReportStatus) -> Self {
        match status {
            ReportStatus::Ok => RunStatus::Ok,
            ReportStatus::Attention => RunStatus::Attention,
            ReportStatus::Failed => RunStatus::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ReplyOutcome {
    Fixed,
    Declined,
}

/// `duolo automation`：定时任务。命令行只改设置，到点由桌面应用执行（见 `duolo_engine::automation`）。
#[derive(Debug, Subcommand)]
enum AutomationCmd {
    Ls,
    Add {
        #[arg(required = true)]
        prompt: Vec<String>,
        #[arg(short, long)]
        cron: String,
        #[arg(short, long, conflicts_with_all = ["here", "no_project"])]
        project: Option<String>,
        #[arg(long, conflicts_with_all = ["no_project", "agent"])]
        here: bool,
        #[arg(long)]
        no_project: bool,
        #[arg(short, long)]
        agent: Option<String>,
        #[arg(short, long)]
        name: Option<String>,
        #[arg(long, conflicts_with = "here")]
        account: Option<String>,
    },
    Edit {
        id: u64,
        #[arg(short, long)]
        cron: Option<String>,
        #[arg(short, long)]
        name: Option<String>,
        #[arg(short, long)]
        agent: Option<String>,
        #[arg(long)]
        prompt: Option<String>,
        #[arg(short, long, conflicts_with = "no_project")]
        project: Option<String>,
        #[arg(long)]
        no_project: bool,
        #[arg(long)]
        account: Option<String>,
        #[arg(long, conflicts_with = "account")]
        no_account: bool,
    },
    Show {
        id: u64,
        #[arg(long)]
        json: bool,
    },
    Rm {
        id: u64,
    },
    Run {
        id: u64,
    },
    Pause {
        id: u64,
    },
    Resume {
        id: u64,
    },
}

/// 桌面应用带上这个参数（作为第一个参数）运行时，当命令行用，后面的参数照常解析。
pub const CLI_ARG: &str = "__cli";

/// The desktop app this command line runs in (with [`CLI_ARG`]), wherever it is installed: what a bare `duolo`
/// opens on Windows and Linux. Unset in the standalone `duolo` binary, which looks for the app where installers put it.
static APP: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Called by the desktop app before [`main`] when it acts as the command line.
pub fn set_app(program: PathBuf) {
    let _ = APP.set(program);
}

/// 运行命令。`args` 和 `std::env::args_os()` 一样，第一个是程序名。
pub fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args: Vec<OsString> = args.into_iter().collect();
    // Agent 运行钩子时用的就是这个程序（见 duolo_core::hook）：写下事件就退出。
    if args.get(1).is_some_and(|arg| arg == duolo_core::hook::HOOK_ARG) {
        duolo_core::hook::run();
        return ExitCode::SUCCESS;
    }
    // 命令行和终端界面跟随用户在 Duolo 里选的语言，没选过时跟随系统语言。
    if let Ok(paths) = Paths::discover() {
        i18n::apply_preference(&Settings::load(&paths.settings_file()).unwrap_or_default().language);
    }
    // A command for a task on one of the desktop's WSL hosts (`wsl:Ubuntu/12`) runs there.
    if let Some((distro, rest)) = hosts::forwarded(&args) {
        return hosts::run_in(&distro, &rest).unwrap_or_else(|err| {
            eprintln!("duolo: {}", duolo_core::error::describe(&err));
            ExitCode::FAILURE
        });
    }
    let parsed = localized_command().try_get_matches_from(spaced(args)).and_then(|m| Cli::from_arg_matches(&m));
    let cli = match parsed {
        Ok(cli) => cli,
        Err(err) => exit_with(err),
    };
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if let Some(Plain(message)) = err.downcast_ref::<Plain>() {
                eprintln!("duolo: {message}");
            } else if let Some(message) = err.downcast_ref::<duolo_host::Error>().and_then(duolo_host::Error::localized)
            {
                eprintln!("duolo: {message}");
            } else {
                eprintln!("duolo: {}", duolo_core::error::describe(&err));
            }
            ExitCode::FAILURE
        }
    }
}

/// What `args` print on each WSL host, under its name, with its tasks written `#wsl:<distro>/<number>`.
fn print_hosts(distros: &[String], args: &[&str]) {
    for distro in distros {
        let host = format!("wsl:{distro}");
        println!("\n{}", tf("cli.onHost", &[("host", &host)]));
        match hosts::output_of(distro, args) {
            Ok(text) => print!("{}", hosts::remote_text(distro, &text)),
            Err(detail) => println!("  {}", tf("cli.hostUnreachable", &[("host", &host), ("detail", &detail)])),
        }
    }
}

/// 已经翻译好、原样给用户看的错误（不是程序出了问题）。
#[derive(Debug)]
struct Plain(String);

impl std::fmt::Display for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Plain {}

/// 命令行参数。需求可以是列表（`duolo new "- …"`），前面加个空格，不让 clap 当成选项。
fn spaced(args: Vec<OsString>) -> impl Iterator<Item = OsString> {
    args.into_iter().map(|arg| match arg.to_str() {
        Some(text) if text.starts_with("- ") => format!(" {text}").into(),
        _ => arg,
    })
}

/// 命令行参数有误：clap 自己的报错只有英文，这里换成当前语言。帮助和版本照常输出。
fn exit_with(err: clap::Error) -> ! {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    if matches!(err.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
        err.exit();
    }
    let context = |kind| match err.get(kind) {
        Some(ContextValue::String(s)) => s.clone(),
        Some(ContextValue::Strings(list)) => list.join(", "),
        _ => String::new(),
    };
    let message = match err.kind() {
        ErrorKind::MissingRequiredArgument | ErrorKind::MissingSubcommand => {
            tf("cli.missingArgs", &[("arg", &context(ContextKind::InvalidArg))])
        }
        ErrorKind::ArgumentConflict => tf(
            "cli.conflictingArgs",
            &[("arg", &context(ContextKind::InvalidArg)), ("other", &context(ContextKind::PriorArg))],
        ),
        _ => {
            let arg = [ContextKind::InvalidArg, ContextKind::InvalidSubcommand, ContextKind::InvalidValue]
                .into_iter()
                .map(context)
                .find(|s| !s.is_empty())
                .unwrap_or_default();
            tf("cli.badArgs", &[("arg", &arg)])
        }
    };
    eprintln!("duolo: {message}");
    std::process::exit(2);
}

/// `--help` 里的说明按当前语言显示。
fn localized_command() -> clap::Command {
    let cmd = Cli::command()
        .about(t("cli.about"))
        .mut_arg("path", |a| a.help(t("cli.help.path")))
        .mut_arg("safe", |a| a.help(t("cli.help.safe")))
        .mut_subcommand("tui", |c| c.about(t("cli.help.tui")).mut_arg("path", |a| a.help(t("cli.help.path"))))
        .mut_subcommand("add", |c| c.about(t("cli.help.add")))
        .mut_subcommand("new", |c| {
            c.about(t("cli.help.new"))
                .mut_arg("prompt", |a| a.help(t("cli.help.prompt")))
                .mut_arg("project", |a| a.help(t("cli.help.project")))
                .mut_arg("issue", |a| a.help(t("cli.help.issue")))
                .mut_arg("writer", |a| a.help(t("cli.help.writer")))
                .mut_arg("reviewer", |a| a.help(t("cli.help.reviewer")))
                .mut_arg("account", |a| a.help(t("cli.help.account")))
                .mut_arg("model", |a| a.help(t("cli.help.model")))
        })
        .mut_subcommand("switch", |c| {
            c.about(t("cli.help.switch"))
                .mut_arg("task", |a| a.help(t("cli.help.task")))
                .mut_arg("writer", |a| a.help(t("cli.help.switchWriter")))
                .mut_arg("reviewer", |a| a.help(t("cli.help.switchReviewer")))
        })
        .mut_subcommand("handoff", |c| {
            c.about(t("cli.help.handoff"))
                .mut_arg("task", |a| a.help(t("cli.help.task")))
                .mut_arg("to", |a| a.help(t("cli.help.handoffTo")))
                .mut_arg("fork", |a| a.help(t("cli.help.handoffFork")))
                .mut_arg("review", |a| a.help(t("cli.help.handoffReview")))
                .mut_arg("request", |a| a.help(t("cli.help.handoffRequest")))
        })
        .mut_subcommand("remove", |c| {
            c.about(t("cli.help.remove"))
                .mut_arg("project", |a| a.help(t("cli.help.removeProject")))
                .mut_arg("yes", |a| a.help(t("cli.help.yes")))
        })
        .mut_subcommand("setup", |c| {
            c.about(t("cli.help.setup"))
                .mut_arg("command", |a| a.help(t("cli.help.setupCommand")))
                .mut_arg("project", |a| a.help(t("cli.help.project")))
                .mut_arg("clear", |a| a.help(t("cli.help.setupClear")))
        })
        .mut_subcommand("ls", |c| c.about(t("cli.help.ls")))
        .mut_subcommand("status", |c| c.about(t("cli.help.status")).mut_arg("json", |a| a.help(t("cli.help.json"))))
        .mut_subcommand("answer", |c| {
            c.about(t("cli.help.answer"))
                .mut_arg("task", |a| a.help(t("cli.help.task")))
                .mut_arg("option", |a| a.help(t("cli.help.answerOption")))
        })
        .mut_subcommand("send", |c| {
            c.about(t("cli.help.send"))
                .mut_arg("task", |a| a.help(t("cli.help.task")))
                .mut_arg("message", |a| a.help(t("cli.help.sendMessage")))
        })
        .mut_subcommand("close", |c| c.about(t("cli.help.close")).mut_arg("task", |a| a.help(t("cli.help.task"))))
        .mut_subcommand("rename", |c| {
            c.about(t("cli.help.rename"))
                .mut_arg("task", |a| a.help(t("cli.help.task")))
                .mut_arg("title", |a| a.help(t("cli.help.renameTitle")))
        })
        .mut_subcommand("report", |c| {
            c.about(t("cli.help.report"))
                .mut_arg("status", |a| a.help(t("cli.help.reportStatus")))
                .mut_arg("summary", |a| a.help(t("cli.help.reportSummary")))
                .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
        })
        .mut_subcommand("plan", |c| {
            c.about(t("cli.help.plan"))
                .mut_subcommand("propose", |c| {
                    c.about(t("cli.help.planPropose")).mut_arg("file", |a| a.help(t("cli.help.planFile")))
                })
                .mut_subcommand("ls", |c| c.about(t("cli.help.planLs")))
        })
        .mut_subcommand("action", bot::action_help)
        .mut_subcommand("patrol", bot::patrol_help)
        .mut_subcommand("wake", bot::wake_help)
        .mut_subcommand("diff", |c| {
            c.about(t("cli.help.diff"))
                .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                .mut_arg("stat", |a| a.help(t("cli.help.diffStat")))
        })
        .mut_subcommand("log", |c| {
            c.about(t("cli.help.log"))
                .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                .mut_arg("before", |a| a.help(t("cli.help.logBefore")))
                .mut_arg("limit", |a| a.help(tf("cli.help.logLimit", &[("count", &duolo_engine::LOG_LIMIT)])))
                .mut_arg("full", |a| a.help(tf("cli.help.logFull", &[("count", &duolo_engine::LOG_MESSAGE_CHARS)])))
        })
        .mut_subcommand("merge", |c| {
            c.about(t("cli.help.merge"))
                .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                .mut_arg("message", |a| a.help(t("cli.help.commitMessage")))
                .mut_arg("merge_commit", |a| a.help(t("cli.help.mergeCommit")))
        })
        .mut_subcommand("pr", |c| {
            c.about(t("cli.help.pr"))
                .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                .mut_arg("title", |a| a.help(t("cli.help.prTitle")))
                .mut_arg("body", |a| a.help(t("cli.help.prBody")))
                .mut_arg("message", |a| a.help(t("cli.help.commitMessage")))
                .mut_arg("base", |a| a.help(t("cli.help.prBase")))
        })
        .mut_subcommand("review", |c| {
            c.about(t("cli.help.review"))
                .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                .mut_arg("reviewer", |a| a.help(t("cli.help.reviewReviewer")))
                .mut_arg("reason", |a| a.help(t("cli.help.reviewReason")))
                .mut_subcommand("reply", |c| {
                    c.about(t("cli.help.reviewReply"))
                        .mut_arg("item", |a| a.help(t("cli.help.reviewItem")))
                        .mut_arg("outcome", |a| a.help(t("cli.help.reviewOutcome")))
                        .mut_arg("note", |a| a.help(t("cli.help.reviewNote")))
                        .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                })
                .mut_subcommand("send", |c| {
                    c.about(t("cli.help.reviewSend"))
                        .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                        .mut_arg("items", |a| a.help(t("cli.help.reviewItems")))
                        .mut_arg("to", |a| a.help(t("cli.help.reviewTo")))
                })
        })
        .mut_subcommand("tool", tool::help)
        .mut_subcommand("plugin", plugin::help)
        .mut_subcommand("theme", theme::help)
        .mut_subcommand("doctor", |c| c.about(t("cli.help.doctor")))
        .mut_subcommand("automation", |c| {
            let id = |c: clap::Command| c.mut_arg("id", |a| a.help(t("cli.help.automationId")));
            c.about(t("cli.help.automation"))
                .mut_subcommand("ls", |c| c.about(t("cli.help.automationLs")))
                .mut_subcommand("add", |c| {
                    c.about(t("cli.help.automationAdd"))
                        .mut_arg("prompt", |a| a.help(t("cli.help.prompt")))
                        .mut_arg("cron", |a| a.help(t("cli.help.automationCron")))
                        .mut_arg("project", |a| a.help(t("cli.help.automationProject")))
                        .mut_arg("here", |a| a.help(t("cli.help.automationHere")))
                        .mut_arg("no_project", |a| a.help(t("cli.help.automationNoProject")))
                        .mut_arg("agent", |a| a.help(t("cli.help.automationAgent")))
                        .mut_arg("name", |a| a.help(t("cli.help.automationName")))
                        .mut_arg("account", |a| a.help(t("cli.help.account")))
                })
                .mut_subcommand("edit", |c| {
                    id(c.about(t("cli.help.automationEdit")))
                        .mut_arg("cron", |a| a.help(t("cli.help.automationCron")))
                        .mut_arg("name", |a| a.help(t("cli.help.automationName")))
                        .mut_arg("agent", |a| a.help(t("cli.help.automationAgent")))
                        .mut_arg("prompt", |a| a.help(t("cli.help.automationEditPrompt")))
                        .mut_arg("project", |a| a.help(t("cli.help.automationProject")))
                        .mut_arg("no_project", |a| a.help(t("cli.help.automationNoProject")))
                        .mut_arg("account", |a| a.help(t("cli.help.account")))
                        .mut_arg("no_account", |a| a.help(t("cli.help.noAccount")))
                })
                .mut_subcommand("show", |c| {
                    id(c.about(t("cli.help.automationShow"))).mut_arg("json", |a| a.help(t("cli.help.json")))
                })
                .mut_subcommand("rm", |c| id(c.about(t("cli.help.automationRm"))))
                .mut_subcommand("run", |c| id(c.about(t("cli.help.automationRun"))))
                .mut_subcommand("pause", |c| id(c.about(t("cli.help.automationPause"))))
                .mut_subcommand("resume", |c| id(c.about(t("cli.help.automationResume"))))
        })
        .mut_subcommand("serve", |c| {
            c.about(t("cli.help.serve"))
                .mut_arg("listen", |a| a.help(t("cli.help.serveListen")))
                .mut_arg("config", |a| a.help(t("cli.help.serveConfig")))
                .mut_arg("token", |a| a.help(t("cli.help.serveToken")))
                .mut_arg("workspace", |a| a.help(t("cli.help.serveWorkspace")))
                .mut_arg("data_dir", |a| a.help(t("cli.help.serveDataDir")))
                .mut_arg("relay", |a| a.help(t("cli.help.serveRelay")))
                .mut_arg("daemon", |a| a.help(t("cli.help.serveDaemon")))
                .mut_subcommand("status", |c| {
                    c.about(t("cli.help.serveStatus"))
                        .mut_arg("config", |a| a.help(t("cli.help.serveConfig")))
                        .mut_arg("data_dir", |a| a.help(t("cli.help.serveDataDir")))
                        .mut_arg("json", |a| a.help(t("cli.help.json")))
                })
                .mut_subcommand("stop", |c| {
                    c.about(t("cli.help.serveStop"))
                        .mut_arg("config", |a| a.help(t("cli.help.serveConfig")))
                        .mut_arg("data_dir", |a| a.help(t("cli.help.serveDataDir")))
                })
                .mut_subcommand("link", |c| {
                    c.about(t("cli.help.serveLink"))
                        .mut_arg("user", |a| a.help(t("cli.help.serveLinkUser")))
                        .mut_arg("workspace", |a| a.help(t("cli.help.serveWorkspace")))
                        .mut_arg("config", |a| a.help(t("cli.help.serveConfig")))
                        .mut_arg("data_dir", |a| a.help(t("cli.help.serveDataDir")))
                        .mut_arg("json", |a| a.help(t("cli.help.json")))
                })
                .mut_subcommand("clients", |c| {
                    c.about(t("cli.help.serveClients"))
                        .mut_arg("config", |a| a.help(t("cli.help.serveConfig")))
                        .mut_arg("data_dir", |a| a.help(t("cli.help.serveDataDir")))
                        .mut_arg("json", |a| a.help(t("cli.help.json")))
                })
                .mut_subcommand("revoke", |c| {
                    c.about(t("cli.help.serveRevoke"))
                        .mut_arg("device", |a| a.help(t("cli.help.serveRevokeDevice")))
                        .mut_arg("config", |a| a.help(t("cli.help.serveConfig")))
                        .mut_arg("data_dir", |a| a.help(t("cli.help.serveDataDir")))
                })
        })
        .arg(clap::Arg::new("version").short('V').long("version").action(clap::ArgAction::Version))
        .mut_arg("version", |a| a.help(t("cli.help.version")));
    localize_chrome(cmd)
}

/// clap 自带的标题（用法、命令、参数、选项）和 `-h` 的说明换成当前语言。子命令一并处理。
fn localize_chrome(mut cmd: clap::Command) -> clap::Command {
    let ids: Vec<(clap::Id, bool)> = cmd.get_arguments().map(|a| (a.get_id().clone(), a.is_positional())).collect();
    for (id, positional) in ids {
        let heading = if positional { t("cli.arguments") } else { t("cli.options") };
        cmd = cmd.mut_arg(id, |a| a.help_heading(heading));
    }
    let help = clap::Arg::new("help").short('h').long("help").action(clap::ArgAction::Help).help(t("cli.help.help"));
    cmd = cmd
        .arg(help.help_heading(t("cli.options")))
        .subcommand_help_heading(t("cli.commands"))
        .help_template(format!("{{about-with-newline}}\n{}: {{usage}}\n\n{{all-args}}{{after-help}}", t("cli.usage")));
    let names: Vec<String> = cmd.get_subcommands().map(|c| c.get_name().to_string()).collect();
    for name in names {
        cmd = cmd.mut_subcommand(name, localize_chrome);
    }
    cmd
}

/// The account `--account` names among the writer's (`agent`, the default writer when None): `default`, its number
/// as Settings → AI accounts shows it ("Account 2" is 2), or its email (each account's sign-in is read: a few seconds).
fn account_named(engine: &Engine, agent: Option<&AgentKind>, given: &str) -> Result<String> {
    let kind = agent.cloned().unwrap_or_else(|| engine.default_writer());
    let accounts = engine.accounts_of(&kind)?;
    let given = given.trim();
    let found = if given.eq_ignore_ascii_case("default") {
        accounts.first().map(duolo_engine::Account::id)
    } else if let Ok(n) = given.parse::<usize>() {
        accounts.get(n).map(duolo_engine::Account::id)
    } else {
        accounts
            .iter()
            .find(|a| {
                let email = duolo_engine::account_status_in(engine.agents(), &kind, a, engine.home()).email;
                email.is_some_and(|e| e.eq_ignore_ascii_case(given))
            })
            .map(duolo_engine::Account::id)
    };
    Ok(found.ok_or(UserError::AccountNotFound)?)
}

/// The project the user gave by its number; an error when there is no such project.
fn known_project(engine: &Engine, id: String) -> Result<ProjectId> {
    let id = ProjectId(id);
    if engine.state().project(&id).is_none() {
        bail!(Plain(tf("cli.noSuchProject", &[("id", &id)])));
    }
    Ok(id)
}

/// The task a command runs in: agents start with `DUOLO_TASK_ID`; without it, the task whose working directory holds the
/// current directory. Tasks run in a project's own folder don't count (one folder may have several), except the bot's:
/// its folder is its alone.
pub(crate) fn current_task(engine: &Engine, cwd: &Path) -> Option<TaskId> {
    let state = engine.state();
    std::env::var("DUOLO_TASK_ID")
        .ok()
        .and_then(|id| id.trim().parse().ok())
        .map(TaskId)
        .filter(|&id| state.task(id).is_some())
        .or_else(|| {
            let own = |t: &&duolo_core::Task| !t.in_place || state.bot == Some(t.id);
            state.tasks.iter().filter(own).find(|t| duolo_core::paths::is_within(cwd, &t.worktree)).map(|t| t.id)
        })
}

/// Whether the command runs in the dispatch bot's task: then the bot's limits apply (the autonomy level, approvals), and
/// what it sends is work it dispatched.
pub(crate) fn run_by_bot(engine: &Engine, cwd: &Path) -> bool {
    current_task(engine, cwd).is_some_and(|task| engine.is_bot(task))
}

/// 命令针对的任务：给了编号就是它，没给时是当前所在的任务。
fn task_arg(engine: &Engine, cwd: &Path, task: Option<u64>) -> Result<TaskId> {
    match task {
        Some(id) if engine.state().task(TaskId(id)).is_some() => Ok(TaskId(id)),
        Some(_) => Err(UserError::TaskNotFound.into()),
        None => current_task(engine, cwd).ok_or_else(|| Plain(t("cli.noTaskHere")).into()),
    }
}

/// 命令针对的项目：在任务里运行时是任务所在的项目（不把任务的工作目录当成新项目），
/// 否则是当前目录所在的项目；都不是时把当前目录加为项目。
fn current_project(engine: &mut Engine, cwd: &Path) -> Result<ProjectId> {
    if let Some(task) = current_task(engine, cwd).and_then(|id| engine.state().task(id)) {
        return Ok(task.project.clone());
    }
    let inside = engine
        .state()
        .projects
        .iter()
        .filter(|p| duolo_core::paths::is_within(cwd, &p.root))
        .max_by_key(|p| p.root.as_os_str().len());
    match inside {
        Some(project) => Ok(project.id.clone()),
        None => engine.add_project(cwd),
    }
}

/// 叫 `kind` 审阅任务的改动，等它审完，把结论打出来。审阅失败时报错。
fn review_now(engine: &mut Engine, id: TaskId, kind: AgentKind) -> Result<()> {
    engine.set_reviewer(id, kind.clone())?;
    engine.set_default_reviewer(kind)?;
    review_and_print(engine, id, None)
}

/// 审阅任务的改动，等它审完，把结论打出来；有逐条问题时提示怎么回应。审阅失败时报错。
fn review_and_print(engine: &mut Engine, id: TaskId, reason: Option<String>) -> Result<()> {
    let name = engine.agents().name(&engine.reviewer_of(id)?);
    engine.start_review_for(id, reason)?;
    eprintln!("{}", tf("cli.reviewing", &[("id", &id), ("agent", &name)]));
    while !engine.poll_reviews().contains(&id) {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let review = engine.state().task(id).and_then(|t| t.review.clone()).ok_or(UserError::TaskNotFound)?;
    if !review.ok {
        bail!(Plain(review.output));
    }
    // What a reviewer that may write changed comes first, so that a `[PASS]` it gave isn't read as the verdict.
    for overstepped in &review.overstepped {
        println!("{overstepped}\n");
    }
    println!("{}", review.output.trim_end());
    if review.findings.iter().any(|f| f.open()) {
        println!("\n{}", t("cli.reviewReplyHint"));
    }
    Ok(())
}

/// Duolo's built-in plugins (`duolo-builtins`), checked once.
pub(crate) fn builtins() -> &'static duolo_plugin_host::Builtins {
    static BUILTINS: std::sync::LazyLock<duolo_plugin_host::Builtins> =
        std::sync::LazyLock::new(|| duolo_plugin_host::Builtins::new(duolo_builtins::manifests()));
    &BUILTINS
}

/// CLI and TUI processes resolve native contributions from the same registry as the desktop host.
fn engine_with_plugins(paths: Paths) -> Result<Engine> {
    let mut engine = Engine::open(paths.clone())?;
    host_actions::register(&mut engine);
    host_actions::register_cli_tools(&mut engine, &paths);
    let state_file = paths.plugin_state_file();
    let plugin_dir = paths.plugins();
    let modified = |path: &Path| std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
    let stamps = move || (modified(&state_file), modified(&plugin_dir));
    let cache = Mutex::new((stamps(), enabled_builtins(&paths)));
    let registry_paths = paths.clone();
    engine.set_agent_packages(move |id| {
        let current = stamps();
        let mut cache = cache.lock().unwrap_or_else(|p| p.into_inner());
        if cache.0 != current {
            *cache = (current, enabled_builtins(&registry_paths));
        }
        cache.1.contains(id)
    });
    Ok(engine)
}

/// Ids of the built-in plugins that are on, as the desktop app knows them (`plugins::enabled_builtins`).
fn enabled_builtins(paths: &Paths) -> std::collections::HashSet<String> {
    let registry = duolo_plugin_host::Registry::load(paths, crate::builtins());
    let builtin = registry.active().filter(|p| p.origin == duolo_plugin_host::Origin::Builtin);
    builtin.map(|p| p.id()).collect()
}

/// `duolo serve --stdio`: a host for the desktop app (docs/design/wsl-host.md). Agents get this program for their
/// hooks and as `duolo`; the host stops them when the desktop goes away.
fn serve_stdio(paths: Paths) -> Result<()> {
    // Started with `wsl.exe --exec`, which reads no profile: take the login shell's PATH and variables.
    #[cfg(unix)]
    duolo_host::shell_env::load();
    let mut engine = engine_with_hooks(paths)?;
    let agents = engine.available_agents();
    std::thread::scope(|scope| {
        for plugin in agents.iter() {
            scope.spawn(move || plugin.probe_hook_version());
        }
    });
    for notice in engine.take_notices() {
        eprintln!("duolo: {}", notice.localized());
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        engine.set_cli_dir(dir);
    }
    let host = std::sync::Arc::new(duolo_host::HostState::new(engine));
    host.set_branch_suggester(plugin::suggest_branch);
    let stop_tools = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    if let Err(err) = duolo_host::tools::listen_headless(&host, stop_tools.clone()) {
        eprintln!("tool listener: {err}");
    }
    // Images of tasks closed since, as the desktop does for its own.
    let sweeping = host.clone();
    std::thread::spawn(move || duolo_engine::ops::sweep_attachments(&sweeping.engine));
    duolo_host::serve::serve(std::io::stdin().lock(), std::io::stdout(), host);
    stop_tools.store(true, std::sync::atomic::Ordering::Release);
    Ok(())
}

/// Installs the `duolo` CLI wrapper script (and Windows `duolo.cmd` / `duolo.exe` console shim when available) into
/// `dir` pointing at `exe` so spawned agents can run `duolo` commands regardless of whether Duolo was started from the
/// standalone CLI or the desktop application binary.
pub fn install_cli_wrapper(dir: &Path, exe: &Path) -> std::io::Result<()> {
    const CONSOLE_PROGRAM: &str = "duolo-console.exe";

    fn sh_script(exe: &str) -> String {
        let exe = if cfg!(windows) { exe.replace('\\', "/") } else { exe.to_string() };
        let quoted = format!("'{}'", exe.replace('\'', "'\\''"));
        format!("#!/bin/sh\n# Duolo's command line, written by Duolo.\nexec {quoted} {CLI_ARG} \"$@\"\n")
    }

    fn write_if_changed(file: &Path, text: &str) -> std::io::Result<()> {
        if std::fs::read_to_string(file).is_ok_and(|old| old == text) {
            return Ok(());
        }
        std::fs::write(file, text)
    }

    fn copy_if_changed(from: &Path, to: &Path) -> std::io::Result<()> {
        let bytes = std::fs::read(from)?;
        if std::fs::read(to).is_ok_and(|old| old == bytes) {
            return Ok(());
        }
        let tmp = to.with_extension("new");
        std::fs::write(&tmp, &bytes)?;
        if let Err(err) = duolo_core::store::replace_file(&tmp, to) {
            let _ = std::fs::remove_file(&tmp);
            eprintln!("cannot update {}: {err}", to.display());
        }
        Ok(())
    }

    std::fs::create_dir_all(dir)?;
    let console = exe.with_file_name(CONSOLE_PROGRAM);
    let exe_str = exe.display().to_string();
    if cfg!(windows) {
        let script = format!("@\"{}\" {CLI_ARG} %*\r\n@exit /b %ERRORLEVEL%\r\n", exe_str.replace('%', "%%"));
        write_if_changed(&dir.join("duolo.cmd"), &script)?;
        if console.is_file() {
            write_if_changed(&dir.join("duolo.target"), &exe_str)?;
            copy_if_changed(&console, &dir.join("duolo.exe"))?;
        }
    }
    let file = dir.join("duolo");
    write_if_changed(&file, &sh_script(&exe_str))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Writes a one-time `0600` startup token file under `data_dir` so background daemon spawns never expose `--token`
/// secrets in world-readable process argument lists (`ps aux`).
pub fn write_startup_token_file(data_dir: &Path, token: &str) -> Result<PathBuf> {
    let path = data_dir.join(format!(".startup-token.{}.{}", std::process::id(), uuid_nonce()));
    duolo_core::store::save_private_bytes(&path, token.as_bytes())?;
    Ok(path)
}

fn uuid_nonce() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
}

fn consume_token_file(path: &Path) -> Result<String> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read startup token file {}", path.display()))?;
    if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".startup-token.")) {
        let _ = std::fs::remove_file(path);
    }
    Ok(text.trim().to_string())
}

#[derive(Default)]
struct CliHostFactory {
    probed: Mutex<std::collections::HashSet<String>>,
}

impl duolo_host::server::HostFactory for CliHostFactory {
    fn open(
        &self,
        user: &duolo_host::server::UserConfig,
        paths: Paths,
        agent_home: PathBuf,
    ) -> Result<duolo_host::HostState> {
        duolo_core::store::ensure_private_dir(paths.root())?;
        paths.ensure()?;
        let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
        let mut engine = engine_with_hooks(paths.clone())?;
        if user.isolated_home || user.id != "default" || user.agent_home.is_some() {
            duolo_core::store::ensure_private_dir(&agent_home)?;
            engine.set_tenant_home(agent_home);
        }
        let unprobed: Vec<_> = {
            let agents = engine.available_agents();
            let mut seen = self.probed.lock().unwrap_or_else(|p| p.into_inner());
            agents.iter().filter(|p| seen.insert(p.command().to_string())).cloned().collect()
        };
        if !unprobed.is_empty() {
            std::thread::scope(|scope| {
                for plugin in &unprobed {
                    scope.spawn(move || plugin.probe_hook_version());
                }
            });
        }
        for notice in engine.take_notices() {
            eprintln!("duolo ({}): {}", user.id, notice.localized());
        }
        if let Some(app_exe) = APP.get() {
            let bin = paths.bin();
            match install_cli_wrapper(&bin, app_exe) {
                Ok(()) => engine.set_cli_dir(bin),
                Err(err) => eprintln!("cannot install the duolo command wrapper: {err}"),
            }
            engine.set_hook_program(app_exe.clone());
        } else if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
            engine.set_cli_dir(dir);
        }
        let mut host = duolo_host::HostState::with_settings(engine, &settings);
        host.set_branch_suggester(plugin::suggest_branch);
        let initial_locale = if settings.language.is_empty() || settings.language == duolo_core::settings::LANGUAGE_AUTO
        {
            i18n::locale()
        } else {
            settings.language.as_str()
        };
        host.isolate_locale(initial_locale);
        if let Some(workspace) = &user.workspace {
            host.set_workspace(workspace.clone());
        } else if user.id != "default" {
            let default_ws = paths.root().parent().unwrap_or_else(|| paths.root()).join("workspace");
            let _ = std::fs::create_dir_all(&default_ws);
            host.set_workspace(default_ws);
        }
        Ok(host)
    }
}

fn resolve_relay_flag(paths: &Paths, relay: Option<String>) -> Option<String> {
    relay.map(|raw| {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
        let configured = duolo_core::Config::load(&paths.config_file()).unwrap_or_default().server;
        let configured = configured.trim();
        if configured.is_empty() {
            duolo_core::config::DEFAULT_SERVER.to_string()
        } else {
            configured.to_string()
        }
    })
}

fn machine_hostname() -> String {
    #[cfg(target_os = "macos")]
    if let Some(friendly) = duolo_core::process::command("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| duolo_core::text::decode_local(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return friendly;
    }
    duolo_core::process::command("hostname")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| duolo_core::text::decode_local(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Duolo Server".to_string())
}

struct ServeRunOpts {
    config: Option<PathBuf>,
    listen: Option<String>,
    token: Option<String>,
    token_file: Option<PathBuf>,
    workspace: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    relay: Option<String>,
}

/// `duolo serve` daemon mode: runs a persistent single- or multi-user WebSocket server sharing this machine's OS
/// toolchain environment while isolating each user's projects, worktrees and default workspace.
fn serve_daemon(paths: Paths, opts: ServeRunOpts) -> Result<()> {
    use std::io::Write as _;
    let ServeRunOpts { config, listen, token, token_file, workspace, data_dir, relay } = opts;
    let token = match token_file {
        Some(file) => Some(consume_token_file(&file)?),
        None => token,
    };
    #[cfg(unix)]
    duolo_host::shell_env::load();
    duolo_host::agent_path::start();
    let relay = resolve_relay_flag(&paths, relay);
    let resolved = duolo_host::server::resolve_server_with_options(
        paths.root(),
        config.as_deref(),
        listen,
        token,
        workspace,
        relay,
        data_dir.as_deref(),
    )?;
    let Some(lock) = duolo_host::server::DaemonLock::acquire(&resolved.data_dir)? else {
        return Err(UserError::ServerAlreadyRunning { dir: resolved.data_dir.display().to_string() }.into());
    };
    let control_token = duolo_host::server::daemon::generate_control_token();
    let log_file = std::env::var_os(duolo_host::server::daemon::ENV_SERVER_LOG).map(PathBuf::from);
    let launch_id = std::env::var(duolo_host::server::daemon::ENV_SERVER_LAUNCH).ok().filter(|s| !s.is_empty());
    let factory = CliHostFactory::default();
    let server = duolo_host::server::Server::new(resolved.data_dir.clone(), resolved.auth, factory);
    let mut ws = duolo_host::server::WsServer::bind(&resolved.listen, server.clone())?
        .with_control(control_token.clone(), log_file.clone());
    if let Some(relay_url) = resolved.relay {
        let bridge =
            duolo_host::server::RelayBridge::start(relay_url, resolved.data_dir.clone(), machine_hostname(), server)?;
        ws = ws.with_relay(bridge, resolved.default_user, resolved.users);
    }
    let ws = std::sync::Arc::new(ws);
    let state = duolo_host::server::DaemonState {
        pid: std::process::id(),
        addr: ws.local_addr().to_string(),
        url: duolo_host::server::daemon::connectable_ws_url(ws.local_addr()),
        started_at: ws.started_at(),
        control_token,
        log_file: log_file.map(|p| p.display().to_string()),
        launch_id,
    };
    let guard =
        duolo_host::server::DaemonGuard::enter(lock, &resolved.data_dir, &state)?.track_active_root(paths.root());
    let ws_sig = ws.clone();
    duolo_core::proctree::on_termination_signal(move || {
        ws_sig.request_shutdown();
    });
    println!("{}", tf("cli.serveListening", &[("addr", &ws.local_addr())]));
    let _ = std::io::stdout().flush();
    ws.run();
    drop(guard);
    duolo_core::proctree::notify_shutdown_complete();
    Ok(())
}

/// Spawns `duolo serve` detached in the background and waits until it binds and answers `/admin/status`.
fn serve_spawn_background(paths: Paths, opts: ServeRunOpts) -> Result<()> {
    let ServeRunOpts { config, listen, token, token_file, workspace, data_dir, relay } = opts;
    let token = match token_file {
        Some(file) => Some(consume_token_file(&file)?),
        None => token,
    };
    let relay = resolve_relay_flag(&paths, relay);
    // Validate configuration and network exposure rules before spawning a detached child so errors print immediately.
    let resolved = duolo_host::server::resolve_server_with_options(
        paths.root(),
        config.as_deref(),
        listen.clone(),
        token.clone(),
        workspace.clone(),
        relay.clone(),
        data_dir.as_deref(),
    )?;
    if duolo_host::server::DaemonLock::is_locked(&resolved.data_dir) {
        return Err(UserError::ServerAlreadyRunning { dir: resolved.data_dir.display().to_string() }.into());
    }

    let exe = APP
        .get()
        .cloned()
        .or_else(|| std::env::current_exe().ok())
        .context("cannot locate current duolo executable")?;
    let mut args: Vec<OsString> = Vec::new();
    if APP.get().is_some() {
        args.push(OsString::from(CLI_ARG));
    }
    args.push(OsString::from("serve"));
    if let Some(cfg) = config {
        let abs = std::path::absolute(&cfg).unwrap_or(cfg);
        args.push(OsString::from("--config"));
        args.push(abs.into_os_string());
    }
    if let Some(addr) = listen {
        args.push(OsString::from("--listen"));
        args.push(OsString::from(addr));
    }
    let startup_token_path = match token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(tok) => {
            let file = write_startup_token_file(&resolved.data_dir, tok)?;
            args.push(OsString::from("--token-file"));
            args.push(file.clone().into_os_string());
            Some(file)
        }
        None => None,
    };
    if let Some(ws) = workspace {
        let abs = std::path::absolute(&ws).unwrap_or(ws);
        args.push(OsString::from("--workspace"));
        args.push(abs.into_os_string());
    }
    if let Some(dir) = data_dir {
        let abs = std::path::absolute(&dir).unwrap_or(dir);
        args.push(OsString::from("--data-dir"));
        args.push(abs.into_os_string());
    }
    if let Some(relay_url) = relay {
        args.push(OsString::from(format!("--relay={relay_url}")));
    }

    let res = duolo_host::server::daemon::spawn_background(
        &exe,
        &args,
        &resolved.data_dir,
        std::time::Duration::from_secs(10),
    );
    if let Some(file) = startup_token_path {
        let _ = std::fs::remove_file(file);
    }
    let status = res?;
    println!("{}", tf("cli.serveStartedBackground", &[("pid", &status.pid), ("url", &status.url)]));
    if let Some(dir) = &status.data_dir {
        println!("{}", tf("cli.serveDataDir", &[("path", dir)]));
    }
    if let Some(log) = &status.log_file {
        println!("{}", tf("cli.serveLogFile", &[("path", log)]));
    }
    Ok(())
}

/// `duolo serve status`
fn serve_status(paths: &Paths, config: Option<PathBuf>, data_dir: Option<PathBuf>, json: bool) -> Result<()> {
    let data_dir =
        duolo_host::server::daemon::active_or_resolved_data_dir(paths.root(), config.as_deref(), data_dir.as_deref())?;
    let status = duolo_host::server::daemon::query_status(&data_dir)?;
    if json {
        let value = match status {
            Some(s) => serde_json::json!({ "running": true, "server": s }),
            None => serde_json::json!({ "running": false }),
        };
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    match status {
        Some(s) => {
            println!("{}", tf("cli.serveStatusRunning", &[("pid", &s.pid), ("url", &s.url)]));
            let uptime = format_elapsed(s.uptime_secs);
            println!(
                "{}",
                tf(
                    "cli.serveStatusDetails",
                    &[("uptime", &uptime), ("users", &s.active_users.len()), ("agents", &s.live_agents)]
                )
            );
            if let Some(relay) = &s.relay {
                let state = t(if relay.connected { "cli.serveRelayConnected" } else { "cli.serveRelayConnecting" });
                println!(
                    "{}",
                    tf(
                        "cli.serveRelayStatus",
                        &[("relay", &relay.relay), ("state", &state), ("clients", &relay.clients)]
                    )
                );
            }
            if let Some(dir) = &s.data_dir {
                println!("{}", tf("cli.serveDataDir", &[("path", dir)]));
            }
            if let Some(log) = &s.log_file {
                println!("{}", tf("cli.serveLogFile", &[("path", log)]));
            }
        }
        None => {
            println!("{}", t("cli.serveStatusStopped"));
        }
    }
    Ok(())
}

/// `duolo serve stop`
fn serve_stop(paths: &Paths, config: Option<PathBuf>, data_dir: Option<PathBuf>) -> Result<()> {
    let data_dir =
        duolo_host::server::daemon::active_or_resolved_data_dir(paths.root(), config.as_deref(), data_dir.as_deref())?;
    let stopped = duolo_host::server::daemon::stop_daemon(&data_dir, std::time::Duration::from_secs(10))?;
    duolo_host::server::daemon::clear_active_server_dir_for(paths.root(), &data_dir);
    if stopped {
        println!("{}", t("cli.serveStopped"));
    } else {
        println!("{}", t("cli.serveNotRunning"));
    }
    Ok(())
}

/// `duolo serve link`
fn serve_link(
    paths: &Paths,
    user: Option<String>,
    workspace: Option<PathBuf>,
    config: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    json: bool,
) -> Result<()> {
    let data_dir =
        duolo_host::server::daemon::active_or_resolved_data_dir(paths.root(), config.as_deref(), data_dir.as_deref())?;
    let ws = workspace.map(|p| std::path::absolute(&p).unwrap_or(p).display().to_string());
    let invite = duolo_host::server::daemon::create_relay_invite(&data_dir, user.as_deref(), ws.as_deref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&invite)?);
    } else {
        println!("{}", tf("cli.serveLinkReady", &[("user", &invite.user_id)]));
        println!("{}", invite.link);
    }
    Ok(())
}

/// `duolo serve clients`
fn serve_clients(paths: &Paths, config: Option<PathBuf>, data_dir: Option<PathBuf>, json: bool) -> Result<()> {
    let data_dir =
        duolo_host::server::daemon::active_or_resolved_data_dir(paths.root(), config.as_deref(), data_dir.as_deref())?;
    let clients = duolo_host::server::daemon::list_relay_clients(&data_dir)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&clients)?);
        return Ok(());
    }
    if clients.is_empty() {
        println!("{}", t("cli.serveNoClients"));
        return Ok(());
    }
    for c in clients {
        let dot = if c.online { "●" } else { "○" };
        let ws = c.workspace.as_deref().unwrap_or("-");
        println!(
            "{}",
            tf(
                "cli.serveClientLine",
                &[("dot", &dot), ("id", &c.device_id), ("name", &c.name), ("user", &c.user_id), ("workspace", &ws)]
            )
        );
    }
    Ok(())
}

/// `duolo serve revoke`
fn serve_revoke(paths: &Paths, device: String, config: Option<PathBuf>, data_dir: Option<PathBuf>) -> Result<()> {
    let data_dir =
        duolo_host::server::daemon::active_or_resolved_data_dir(paths.root(), config.as_deref(), data_dir.as_deref())?;
    let removed = duolo_host::server::daemon::revoke_relay_client(&data_dir, &device)?;
    if removed {
        println!("{}", tf("cli.serveClientRevoked", &[("device", &device)]));
        Ok(())
    } else {
        bail!(Plain(tf("cli.serveClientNotFound", &[("device", &device)])))
    }
}

/// 终端界面用的引擎：Agent 的钩子交给这个程序（`duolo __hook`）。
fn engine_with_hooks(paths: Paths) -> Result<Engine> {
    let mut engine = engine_with_plugins(paths)?;
    if let Ok(exe) = std::env::current_exe() {
        engine.set_hook_program(exe);
    }
    Ok(engine)
}

/// 打开引擎，启动时发现的问题写到 stderr。
pub(crate) fn open_engine(paths: Paths) -> Result<Engine> {
    let mut engine = engine_with_plugins(paths)?;
    for notice in engine.take_notices() {
        eprintln!("duolo: {}", notice.localized());
    }
    Ok(engine)
}

fn run(cli: Cli) -> Result<()> {
    let paths = Paths::discover()?;
    let cwd = std::env::current_dir().context("cannot read the current directory")?;
    match cli.command {
        None => {
            let dir = cli.path.unwrap_or(cwd);
            if open_app(&dir, cli.safe)? {
                return Ok(());
            }
            eprintln!("{}", t("cli.appNotFound"));
            duolo_tui::run(engine_with_hooks(paths)?, &dir)
        }
        Some(Cmd::Tui { path }) => duolo_tui::run(engine_with_hooks(paths)?, &path.unwrap_or(cwd)),
        Some(Cmd::Serve { action, stdio, listen, config, token, token_file, workspace, data_dir, relay, daemon }) => {
            match action {
                Some(ServeCmd::Status { config, data_dir, json }) => serve_status(&paths, config, data_dir, json),
                Some(ServeCmd::Stop { config, data_dir }) => serve_stop(&paths, config, data_dir),
                Some(ServeCmd::Link { user, workspace, config, data_dir, json }) => {
                    serve_link(&paths, user, workspace, config, data_dir, json)
                }
                Some(ServeCmd::Clients { config, data_dir, json }) => serve_clients(&paths, config, data_dir, json),
                Some(ServeCmd::Revoke { device, config, data_dir }) => serve_revoke(&paths, device, config, data_dir),
                None if stdio => serve_stdio(paths),
                None if daemon => serve_spawn_background(
                    paths,
                    ServeRunOpts { config, listen, token, token_file, workspace, data_dir, relay },
                ),
                None => {
                    serve_daemon(paths, ServeRunOpts { config, listen, token, token_file, workspace, data_dir, relay })
                }
            }
        }
        Some(Cmd::Add { path }) => {
            let mut engine = open_engine(paths)?;
            let id = engine.add_project(&path)?;
            println!("{}", tf("cli.projectAdded", &[("id", &id)]));
            Ok(())
        }
        Some(Cmd::New { prompt, project, issue, writer, reviewer, account, model }) => {
            let mut engine = open_engine(paths)?;
            let project = match project {
                Some(id) => known_project(&engine, id)?,
                None => current_project(&mut engine, &cwd)?,
            };
            let writer = writer.map(AgentKind);
            let account = account.map(|given| account_named(&engine, writer.as_ref(), &given)).transpose()?;
            let mut opts =
                TaskOptions { writer, reviewer: reviewer.map(AgentKind), account, model, ..Default::default() };
            let mut prompt = prompt.join(" ");
            if let Some(input) = issue {
                // 从 issue 建：issue 的内容是需求，命令行上另外写的话接在后面。
                let repo = engine.repos_of(&project)?.into_iter().next().ok_or(UserError::NoRepository)?;
                let draft = plugin::fetch_from_task_source(&engine.paths().clone(), &repo, &input, &prompt)?;
                prompt = draft.prompt;
                opts.repo = Some(repo);
                opts.issue = Some(duolo_core::IssueRef { number: draft.number, url: draft.url, title: draft.title });
            }
            let id = engine.create_task_with(&project, &prompt, &opts)?;
            let task = engine.state().task(id).expect("task was just created");
            println!("{}", tf("cli.taskCreated", &[("id", &id), ("title", &task.title)]));
            if task.in_place {
                println!("  {}", tf("cli.taskInPlace", &[("folder", &task.worktree.display())]));
            } else {
                println!("  {}", tf("cli.taskBranch", &[("branch", &task.branch)]));
            }
            println!("  {}", t("cli.taskHint"));
            Ok(())
        }
        Some(Cmd::Switch { task, writer, reviewer }) => {
            if writer.is_none() && reviewer.is_none() {
                bail!(Plain(t("cli.switchWhat")));
            }
            let mut engine = open_engine(paths)?;
            let id = TaskId(task);
            // 只改状态：Agent 在桌面应用里跑的话，由它停掉原来的、在打开任务时启动新的。
            if let Some(kind) = writer.map(AgentKind) {
                engine.switch_writer(id, kind.clone())?;
                println!("{}", tf("cli.writerSwitched", &[("id", &id), ("agent", &engine.agents().name(&kind))]));
            }
            if let Some(kind) = reviewer.map(AgentKind) {
                engine.set_reviewer(id, kind.clone())?;
                println!("{}", tf("cli.reviewerSwitched", &[("id", &id), ("agent", &engine.agents().name(&kind))]));
            }
            Ok(())
        }
        Some(Cmd::Handoff { task, to, fork, review, request }) => {
            let mut engine = open_engine(paths)?;
            let (id, kind, request) = (TaskId(task), AgentKind(to), request.join(" "));
            let name = engine.agents().name(&kind);
            if review {
                return review_now(&mut engine, id, kind);
            }
            if fork {
                let new = engine.fork_task(id, kind, &request)?;
                let task = engine.state().task(new).expect("task was just created");
                println!(
                    "{}",
                    tf("cli.taskForked", &[("id", &new), ("title", &task.title), ("from", &id), ("agent", &name)])
                );
                println!("  {}", tf("cli.taskBranch", &[("branch", &task.branch)]));
                println!("  {}", t("cli.taskHint"));
            } else {
                // 只改状态：Agent 在桌面应用里跑的话，由它停掉原来的、在打开任务时启动新的。
                engine.switch_writer_with(id, kind, &request)?;
                println!("{}", tf("cli.writerSwitched", &[("id", &id), ("agent", &name)]));
            }
            Ok(())
        }
        Some(Cmd::Remove { project, yes }) => {
            let engine = Mutex::new(open_engine(paths)?);
            let id = ProjectId(project);
            let (name, count) = {
                let engine = engine.lock().unwrap_or_else(|p| p.into_inner());
                let Some(found) = engine.state().project(&id) else {
                    bail!(Plain(tf("cli.noSuchProject", &[("id", &id)])));
                };
                (found.name.clone(), engine.state().tasks_of(&id).count())
            };
            // 有任务时要关掉它们，先说清楚，加上 --yes 才做。
            if count > 0 && !yes {
                bail!(Plain(tf("cli.removeNeedsYes", &[("project", &name), ("count", &count)])));
            }
            for closed in duolo_engine::ops::remove_project(&engine, &id)? {
                if let Some(branch) = closed.saved_to {
                    println!("  {}", tf("task.savedTo", &[("branch", &branch)]));
                }
            }
            println!("{}", tf("cli.projectRemoved", &[("project", &name)]));
            Ok(())
        }
        Some(Cmd::Setup { command, project, clear }) => {
            let mut engine = open_engine(paths)?;
            let id = match project {
                Some(id) => known_project(&engine, id)?,
                None => current_project(&mut engine, &cwd)?,
            };
            let command = command.join(" ");
            if clear || !command.trim().is_empty() {
                engine.set_project_setup(&id, (!clear).then_some(command.as_str()))?;
            }
            let found = engine.state().project(&id).ok_or(UserError::ProjectNotFound)?;
            match &found.setup {
                Some(setup) => println!("{}", tf("cli.setupCommand", &[("project", &found.name), ("command", setup)])),
                None => println!("{}", tf("cli.setupNone", &[("project", &found.name)])),
            }
            let repo = duolo_engine::repos_in(&found.root).into_iter().next();
            let include = repo.is_some_and(|r| r.join(duolo_git::INCLUDE_FILE).is_file());
            println!("  {}", t(if include { "cli.setupFilesInclude" } else { "cli.setupFilesDefault" }));
            Ok(())
        }
        Some(Cmd::Ls) => {
            let remote = hosts::wsl_hosts(&paths);
            let engine = open_engine(paths)?;
            let state = engine.state();
            if state.tasks.is_empty() {
                println!("{}", t("cli.noTasks"));
            }
            let now = now_secs();
            for project in &state.projects {
                println!("{}  {}", project.id, project.root.display());
                for task in state.tasks_of(&project.id) {
                    let agents: Vec<String> =
                        task.agents.iter().map(|a| a.role.label(&engine.agents().name(&a.kind))).collect();
                    println!(
                        // Padded by display width: a CJK title is twice as wide as its characters count.
                        "  #{:<4} {}{:<8} {}  {}",
                        task.id.0,
                        pad(&clip(&task.title, 30), 31),
                        format_elapsed(now.saturating_sub(task.created_at)),
                        agents.join(" · "),
                        task.branch
                    );
                }
            }
            print_hosts(&remote, &["ls"]);
            Ok(())
        }
        Some(Cmd::Status { json }) => {
            let remote = hosts::wsl_hosts(&paths);
            let engine = open_engine(paths)?;
            let live = duolo_engine::dispatch::read_live(engine.paths());
            if json {
                let mut value = status::json(&engine, live.as_ref());
                // The WSL hosts' projects and tasks next to this computer's, named `wsl:<distro>/…`.
                let mut unreachable = Vec::new();
                for distro in &remote {
                    match hosts::output_of(distro, &["status", "--json"])
                        .and_then(|out| serde_json::from_str::<serde_json::Value>(&out).map_err(|e| e.to_string()))
                    {
                        Ok(status) => {
                            if let Some(projects) = value["projects"].as_array_mut() {
                                projects.extend(hosts::remote_projects(distro, &status));
                            }
                        }
                        Err(error) => {
                            unreachable.push(serde_json::json!({ "host": format!("wsl:{distro}"), "error": error }))
                        }
                    }
                }
                if !unreachable.is_empty() {
                    value["unreachable_hosts"] = unreachable.into();
                }
                println!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                status::print(&engine, live.as_ref());
                print_hosts(&remote, &["status"]);
            }
            Ok(())
        }
        Some(Cmd::Send { task, message }) => {
            let mut engine = open_engine(paths)?;
            let id = TaskId(task);
            if engine.is_bot(id) {
                bail!(UserError::BotTask);
            }
            let by_bot = run_by_bot(&engine, &cwd);
            engine.post_message(id, &message.join(" "), by_bot)?;
            let open = duolo_engine::dispatch::read_live(engine.paths()).is_some();
            println!("{}", tf(if open { "cli.sent" } else { "cli.sentLater" }, &[("id", &id)]));
            Ok(())
        }
        Some(Cmd::Answer { task, option }) => {
            let mut engine = open_engine(paths)?;
            let id = TaskId(task);
            let options = engine.digest(id).prompt.map(|(_, _, _, options)| options).unwrap_or_default();
            let picked = option.checked_sub(1).and_then(|n| options.get(n).cloned()).ok_or(UserError::PromptChanged)?;
            engine.queue_answer(id, option - 1)?;
            println!("{}", tf("cli.answerQueued", &[("id", &id), ("option", &picked)]));
            Ok(())
        }
        Some(Cmd::Rename { task, title }) => {
            let mut engine = open_engine(paths)?;
            let id = TaskId(task);
            if engine.is_bot(id) {
                bail!(UserError::BotTask);
            }
            let title = title.join(" ");
            engine.rename_task(id, &title)?;
            println!("{}", tf("cli.taskRenamed", &[("id", &id), ("title", &title.trim())]));
            Ok(())
        }
        Some(Cmd::Report { status, summary, task }) => {
            let mut engine = open_engine(paths)?;
            let id = task_arg(&engine, &cwd, task)?;
            let automation = engine.report_run(id, status.into(), &summary.join(" "))?;
            let name = engine.state().automation(automation).map(|a| a.name.clone()).unwrap_or_default();
            println!("{}", tf("cli.reported", &[("name", &name)]));
            Ok(())
        }
        Some(Cmd::Close { task }) => {
            let engine = open_engine(paths)?;
            let id = TaskId(task);
            if engine.is_bot(id) {
                bail!(UserError::BotTask);
            }
            // The bot archiving a task follows the same approval setting as the task.archive action; what was done is recorded in the chat.
            if run_by_bot(&engine, &cwd) {
                let params = serde_json::json!({ "task": task });
                let note = duolo_engine::actions::run_direct(&Mutex::new(engine), "task.archive", params, None, true)?;
                println!("{note}");
                return Ok(());
            }
            let title = engine.state().task(id).ok_or(UserError::TaskNotFound)?.title.clone();
            let closed = duolo_engine::ops::close_task(&Mutex::new(engine), id)?;
            println!("{}", tf("cli.taskClosed", &[("id", &id), ("title", &title)]));
            if let Some(branch) = closed.saved_to {
                println!("  {}", tf("task.savedTo", &[("branch", &branch)]));
            }
            Ok(())
        }
        Some(Cmd::Plan(PlanCmd::Propose { file })) => {
            let mut engine = open_engine(paths)?;
            let text = if file.as_os_str() == "-" {
                std::io::read_to_string(std::io::stdin())?
            } else {
                std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?
            };
            // Plans start work on this computer only, for now: say so for a WSL host's project or task, rather than
            // "no such project" (docs/design/wsl-host.md, section 10).
            if let Some(on) = hosts::plan_item_on_host(&text) {
                bail!(Plain(tf("cli.planOnHost", &[("item", &on)])));
            }
            let draft: duolo_engine::dispatch::PlanDraft =
                serde_json::from_str(&text).map_err(|e| Plain(tf("cli.planInvalid", &[("error", &e)])))?;
            // Only the bot's plans start by the autonomy level; anyone else's waits in "Waiting for you".
            let by_bot = run_by_bot(&engine, &cwd);
            let submitted = engine.submit_plan(draft, by_bot)?;
            if let Some(id) = submitted.started {
                println!("{}", tf("cli.planStarted", &[("plan", &id)]));
            }
            match (submitted.started, submitted.waiting) {
                (Some(_), Some(id)) => println!("{}", tf("cli.planActionsWaiting", &[("plan", &id)])),
                (None, Some(id)) if by_bot => println!("{}", tf("cli.planProposed", &[("plan", &id)])),
                (None, Some(id)) => println!("{}", tf("cli.planWaitsNotBot", &[("plan", &id)])),
                _ => {}
            }
            Ok(())
        }
        Some(Cmd::Plan(PlanCmd::Ls)) => {
            let engine = open_engine(paths)?;
            engine.require_dispatch()?;
            status::print_plans(&engine, false);
            Ok(())
        }
        Some(Cmd::Diff { task, stat }) => {
            let engine = open_engine(paths)?;
            let id = task_arg(&engine, &cwd, task)?;
            let engine = Mutex::new(engine);
            if !stat {
                print!("{}", duolo_engine::ops::task_diff_text(&engine, id)?);
                return Ok(());
            }
            let changes = duolo_engine::ops::task_changes(&engine, id)?;
            if changes.files.is_empty() {
                println!("{}", t("cli.diffNone"));
            }
            for f in &changes.files {
                let mark = match f.kind {
                    duolo_git::ChangeKind::Added => "A",
                    duolo_git::ChangeKind::Modified => "M",
                    duolo_git::ChangeKind::Deleted => "D",
                    duolo_git::ChangeKind::Renamed => "R",
                };
                let path = f.old_path.as_ref().map_or_else(|| f.path.clone(), |old| format!("{old} → {}", f.path));
                let counts = if f.binary { "bin".to_string() } else { format!("+{} −{}", f.insertions, f.deletions) };
                println!("{mark} {:<12} {path}", counts);
            }
            if changes.more > 0 {
                println!("{}", tf("cli.diffMore", &[("count", &changes.more)]));
            }
            Ok(())
        }
        Some(Cmd::Log { task, before, limit, full }) => {
            let engine = open_engine(paths)?;
            let id = task_arg(&engine, &cwd, task)?;
            let (lines, older) = engine.log(id, before, limit.unwrap_or(duolo_engine::LOG_LIMIT).max(1), full)?;
            if lines.is_empty() {
                println!("{}", t("cli.logEmpty"));
            }
            for line in &lines {
                println!("{line}\n");
            }
            if let Some(older) = older {
                eprintln!("{}", tf("cli.logOlder", &[("command", &format!("duolo log {id} --before {older}"))]));
            }
            Ok(())
        }
        Some(Cmd::Merge { task, message, merge_commit }) => {
            let engine = open_engine(paths)?;
            let id = task_arg(&engine, &cwd, task)?;
            let engine = Mutex::new(engine);
            let message = match message {
                Some(m) => m,
                None => duolo_engine::changes::default_commit_message(&engine, id)?,
            };
            let result = match duolo_engine::ops::merge_task(&engine, id, &message, merge_commit, None) {
                Err(err) => match err.downcast_ref::<UserError>() {
                    Some(UserError::MergeNotFastForward { base }) => {
                        bail!(Plain(tf("cli.mergeNeedsFlag", &[("base", base)])))
                    }
                    _ => return Err(err),
                },
                Ok(result) => result,
            };
            if result.committed {
                println!("{}", tf("cli.committed", &[("message", &message)]));
            }
            let key = if result.merged.fast_forward { "cli.mergedFastForward" } else { "cli.mergedCommit" };
            println!("{}", tf(key, &[("id", &id), ("base", &result.merged.base)]));
            println!("  {}", tf("cli.mergedHint", &[("id", &id)]));
            Ok(())
        }
        Some(Cmd::Pr { task, title, body, message, base }) => {
            let engine = open_engine(paths)?;
            let id = task_arg(&engine, &cwd, task)?;
            let engine = Mutex::new(engine);
            let (default_title, default_body) = duolo_engine::changes::default_pr_text(&engine, id)?;
            let message = match message {
                Some(m) => m,
                None => duolo_engine::changes::default_commit_message(&engine, id)?,
            };
            let pr = duolo_engine::ops::pull_request(
                &engine,
                id,
                &message,
                &title.unwrap_or(default_title),
                &body.unwrap_or(default_body),
                base.as_deref(),
            )?;
            let key = if pr.existed { "cli.prExisted" } else { "cli.prCreated" };
            println!("{}", tf(key, &[("url", &pr.url)]));
            Ok(())
        }
        Some(Cmd::Review { action: None, task, reviewer, reason }) => {
            let mut engine = open_engine(paths)?;
            let id = task_arg(&engine, &cwd, task)?;
            if let Some(kind) = reviewer.map(AgentKind) {
                engine.set_reviewer(id, kind)?;
            }
            review_and_print(&mut engine, id, reason)
        }
        Some(Cmd::Review { action: Some(ReviewCmd::Reply { item, outcome, note, task }), .. }) => {
            let mut engine = open_engine(paths)?;
            let id = task_arg(&engine, &cwd, task)?;
            let fixed = matches!(outcome, ReplyOutcome::Fixed);
            engine.reply_finding(id, item, fixed, &note.join(" "))?;
            let key = if fixed { "cli.reviewReplyFixed" } else { "cli.reviewReplyDeclined" };
            println!("{}", tf(key, &[("item", &item), ("id", &id)]));
            Ok(())
        }
        Some(Cmd::Review { action: Some(ReviewCmd::Send { task, items, to }), .. }) => {
            let mut engine = open_engine(paths)?;
            let id = task_arg(&engine, &cwd, task)?;
            let round = engine.state().task(id).and_then(|t| t.review.as_ref()).map_or(0, |r| r.round);
            let items = (!items.is_empty()).then_some(items);
            let (text, sent) = engine.findings_to_send(id, round, items.as_deref())?;
            let name = |kind: &AgentKind, engine: &Engine| engine.agents().name(kind);
            let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
            let current = task.agent_with_role(duolo_core::AgentRole::Writer).map(|a| a.kind.clone());
            let current = current.ok_or(UserError::AgentNotRunning)?;
            let agent = match to.map(AgentKind) {
                Some(kind) if kind != current => {
                    let agent = name(&kind, &engine);
                    let engine = Mutex::new(engine);
                    duolo_engine::ops::switch_writer(&engine, id, kind, &text)?;
                    engine.lock().unwrap_or_else(|p| p.into_inner()).mark_findings_sent(id, round, &sent)?;
                    agent
                }
                _ => {
                    let by_bot = run_by_bot(&engine, &cwd);
                    engine.post_message(id, &text, by_bot)?;
                    engine.mark_findings_sent(id, round, &sent)?;
                    name(&current, &engine)
                }
            };
            println!("{}", tf("cli.reviewSent", &[("id", &id), ("agent", &agent)]));
            Ok(())
        }
        Some(Cmd::Tool(cmd)) => tool::run(cmd),
        Some(Cmd::Doctor) => doctor(&paths),
        Some(Cmd::Automation(cmd)) => automation(paths, &cwd, cmd),
        Some(Cmd::Action(cmd)) => bot::action(open_engine(paths)?, &cwd, cmd),
        Some(Cmd::Patrol(cmd)) => bot::patrol(paths, cmd),
        Some(Cmd::Wake(cmd)) => bot::wake(open_engine(paths)?, cmd),
        Some(Cmd::Plugin(cmd)) => plugin::run(&paths, &cwd, cmd),
        Some(Cmd::Theme(cmd)) => theme::run(&paths, &cwd, cmd),
    }
}

/// `duolo automation ...`。
fn automation(paths: Paths, cwd: &Path, cmd: AutomationCmd) -> Result<()> {
    let mut engine = open_engine(paths)?;
    let when = |at: Option<u64>| at.map_or_else(|| t("automation.never"), duolo_engine::automation::local_time);
    match cmd {
        AutomationCmd::Ls => {
            let state = engine.state();
            if state.automations.is_empty() {
                println!("{}", t("cli.noAutomations"));
            }
            for a in &state.automations {
                let next = if a.enabled {
                    tf("automation.next", &[("when", &when(a.next_run_at))])
                } else {
                    t("automation.paused")
                };
                // 在哪里做：发进已有任务的写任务编号，否则写项目。
                let place = a.task.map_or_else(|| a.project.0.clone(), |task| format!("#{task}"));
                println!("#{:<4} {}{}{:<16} {}", a.id.0, pad(&clip(&a.name, 30), 31), pad(&place, 13), a.cron, next);
                if let Some(run) = a.runs.last() {
                    let at = duolo_engine::automation::local_time(run.scheduled_for);
                    println!("      {}", tf("cli.automationLast", &[("when", &at), ("what", &run_text(&run.outcome))]));
                }
            }
        }
        AutomationCmd::Add { prompt, cron, project, here, no_project, agent, name, account } => {
            refuse_bot(&engine, cwd)?;
            let task = if here {
                Some(current_task(&engine, cwd).ok_or_else(|| Plain(t("cli.automationNotInTask")))?)
            } else {
                None
            };
            let project = match (project, here || no_project) {
                (Some(id), _) => Some(known_project(&engine, id)?),
                (None, true) => None,
                (None, false) => Some(current_project(&mut engine, cwd)?),
            };
            let agent = agent.map(AgentKind);
            let account = account.map(|given| account_named(&engine, agent.as_ref(), &given)).transpose()?;
            let draft = duolo_engine::AutomationDraft {
                account,
                name: name.unwrap_or_default(),
                project,
                task,
                prompt: prompt.join(" "),
                agent,
                base: None,
                cron,
            };
            let id = engine.add_automation(draft)?;
            let a = engine.state().automation(id).expect("automation was just added");
            println!(
                "{}",
                tf("cli.automationAdded", &[("id", &id), ("name", &a.name), ("when", &when(a.next_run_at))])
            );
            println!("  {}", t("automation.note"));
        }
        AutomationCmd::Edit { id, cron, name, agent, prompt, project, no_project, account, no_account } => {
            let a = engine.state().automation(AutomationId(id)).ok_or(UserError::AutomationNotFound)?.clone();
            let project = match (project, no_project) {
                (Some(p), _) => Some(known_project(&engine, p)?),
                (None, true) => None,
                (None, false) => {
                    Some(a.project.clone()).filter(|p| engine.state().automations_project.as_ref() != Some(p))
                }
            };
            let writer = |agent: Option<&AgentKind>| agent.cloned().unwrap_or_else(|| engine.default_writer());
            let old_kind = writer(a.agent.as_ref());
            let agent = agent.map(AgentKind).or(a.agent);
            let same_kind = writer(agent.as_ref()) == old_kind;
            let account = match account {
                Some(given) => Some(account_named(&engine, agent.as_ref(), &given)?),
                // Another kind of agent: the old account isn't one of its.
                None => a.account.filter(|_| !no_account && same_kind),
            };
            let draft = duolo_engine::AutomationDraft {
                account,
                name: name.unwrap_or(a.name),
                project,
                task: a.task,
                prompt: prompt.unwrap_or(a.prompt),
                agent,
                base: a.base,
                cron: cron.unwrap_or(a.cron),
            };
            engine.update_automation(AutomationId(id), draft)?;
            let next = engine.state().automation(AutomationId(id)).and_then(|a| a.next_run_at);
            println!("{}", tf("cli.automationEdited", &[("id", &id), ("when", &when(next))]));
        }
        AutomationCmd::Show { id, json } => {
            let a = engine.state().automation(AutomationId(id)).ok_or(UserError::AutomationNotFound)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status::automation_json(a))?);
                return Ok(());
            }
            println!("#{} {}  ·  {}", a.id.0, a.name, a.cron);
            println!(
                "  {}",
                if a.enabled {
                    tf("automation.next", &[("when", &when(a.next_run_at))])
                } else {
                    t("automation.paused")
                }
            );
            println!("  {}", a.prompt);
            for run in a.runs.iter().rev() {
                let at = duolo_engine::automation::local_time(run.scheduled_for);
                let what = match &run.result {
                    Some(r) => t(&format!("automation.result.{}", r.status.code())),
                    None => run_text(&run.outcome),
                };
                println!("  {at}  {what}");
                if let Some(summary) = run.result.as_ref().map(|r| r.summary.trim()).filter(|s| !s.is_empty()) {
                    println!("      {}", summary.replace('\n', "\n      "));
                }
            }
        }
        AutomationCmd::Rm { id } => {
            refuse_bot(&engine, cwd)?;
            engine.remove_automation(AutomationId(id))?;
            println!("{}", tf("cli.automationRemoved", &[("id", &id)]));
        }
        AutomationCmd::Run { id } => {
            engine.request_automation_run(AutomationId(id))?;
            println!("{}", tf("cli.automationRunRequested", &[("id", &id)]));
        }
        AutomationCmd::Pause { id } => {
            engine.set_automation_enabled(AutomationId(id), false)?;
            println!("{}", tf("cli.automationPaused", &[("id", &id)]));
        }
        AutomationCmd::Resume { id } => {
            engine.set_automation_enabled(AutomationId(id), true)?;
            let next = engine.state().automation(AutomationId(id)).and_then(|a| a.next_run_at);
            println!("{}", tf("cli.automationResumed", &[("id", &id), ("when", &when(next))]));
        }
    }
    Ok(())
}

/// 调度 bot 新建、删除定时任务要放进方案等你批准，不直接改。
fn refuse_bot(engine: &Engine, cwd: &Path) -> Result<()> {
    if run_by_bot(engine, cwd) {
        bail!(UserError::BotProposesAutomations);
    }
    Ok(())
}

/// 一次执行的结果，用和桌面应用一样的说法。
fn run_text(outcome: &RunOutcome) -> String {
    match outcome {
        RunOutcome::Starting => t("automation.runStarting"),
        RunOutcome::Started { task } => tf("automation.runStartedTask", &[("task", task)]),
        RunOutcome::Skipped { reason } => t(&format!("automation.skip.{reason}")),
        RunOutcome::Failed { error, params } if error != "internal" => {
            let pairs: Vec<(&str, &dyn std::fmt::Display)> =
                params.iter().map(|(k, v)| (k.as_str(), v as &dyn std::fmt::Display)).collect();
            tf("automation.runFailed", &[("reason", &tf(&format!("error.{error}"), &pairs))])
        }
        RunOutcome::Failed { .. } => t("automation.runFailedUnknown"),
    }
}

/// macOS 上桌面应用的 Bundle ID，与 crates/duolo-app/tauri.macos.conf.json 一致。
const APP_BUNDLE_ID: &str = "io.duolo.desktop";

/// 打开桌面应用；`dir` 是 git 仓库时交给应用加入项目。没有安装应用时返回 false。
/// The argument that starts the desktop app in safe mode (only built-in plugins). It only takes effect when
/// Duolo is not running yet.
pub const SAFE_ARG: &str = "--safe";

fn open_app(dir: &std::path::Path, safe: bool) -> Result<bool> {
    if !cfg!(target_os = "macos") {
        // Windows / Linux：直接启动应用程序；已经在运行时，新实例会把目录转交给它后退出。
        let Some(app) = installed_app() else { return Ok(false) };
        let mut cmd = std::process::Command::new(app);
        if safe {
            cmd.arg(SAFE_ARG);
        }
        if let Ok(root) = duolo_git::repo_root(dir) {
            cmd.arg(root);
        }
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("cannot start Duolo")?;
        return Ok(true);
    }
    let mut cmd = std::process::Command::new("open");
    let safe: &[&str] = if safe { &[SAFE_ARG] } else { &[] };
    match duolo_git::repo_root(dir) {
        // -n 启动新实例，新实例会把目录转交给已经在运行的 Duolo 后退出。
        Ok(root) => cmd.args(["-n", "-b", APP_BUNDLE_ID, "--args"]).args(safe).arg(root),
        Err(_) if safe.is_empty() => cmd.args(["-b", APP_BUNDLE_ID]),
        Err(_) => cmd.args(["-b", APP_BUNDLE_ID, "--args"]).args(safe),
    };
    let status = cmd.stderr(std::process::Stdio::null()).status().context("cannot run open")?;
    Ok(status.success())
}

/// The installed desktop app on Windows / Linux: the one running this command line ([`set_app`]), or else where
/// installers put it: the Windows installer in `%LOCALAPPDATA%\Duolo` (current user only) or `%ProgramFiles%\Duolo`,
/// the Linux deb on PATH. Inside an AppImage the command line is run by the AppImage itself (`APPIMAGE`), so open that.
fn installed_app() -> Option<std::path::PathBuf> {
    if let Some(app) = APP.get() {
        return Some(app.clone());
    }
    if let Some(appimage) = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from).filter(|p| p.is_file()) {
        return Some(appimage);
    }
    if cfg!(windows) {
        return ["LOCALAPPDATA", "ProgramFiles"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(|dir| std::path::PathBuf::from(dir).join("Duolo").join("Duolo.exe"))
            .find(|exe| exe.exists());
    }
    which::which("Duolo").ok()
}

fn doctor(paths: &Paths) -> Result<()> {
    let engine = open_engine(paths.clone())?;
    let (config, agents) = (engine.config(), engine.available_agents());
    let voice = engine.voice_enabled();
    let checks: Vec<_> = check_environment(config, &agents)
        .into_iter()
        .filter(|c| voice || c.kind != duolo_engine::CheckKind::Voice)
        .collect();
    // The longest name sets the column, so a long agent name doesn't push its detail out of line.
    let width = {
        use unicode_width::UnicodeWidthStr;
        checks.iter().map(|c| c.name.width() + 1).max().unwrap_or(0).max(10)
    };
    println!("{}{}", pad(&t("cli.doctor.data"), width + 2), paths.root().display());
    for check in checks {
        println!("{} {}{}", if check.ok { "✓" } else { "✕" }, pad(&check.name, width), check.detail);
    }
    println!("{}{}", pad(&t("cli.doctor.writer"), width + 2), agents.name(&engine.default_writer()));
    println!("{}{}", pad(&t("cli.doctor.reviewer"), width + 2), agents.name(&engine.default_reviewer()));
    if voice && config.server.is_empty() {
        println!("{}", tf("cli.doctor.voiceHint", &[("path", &paths.config_file().display())]));
    }
    Ok(())
}

/// 按显示宽度补空格（中日韩文字占两格）。
fn pad(text: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    format!("{text}{}", " ".repeat(width.saturating_sub(text.width()).max(1)))
}

/// `text` cut to at most `width` columns, ending in `…` when cut, so the next column stays in line.
fn clip(text: &str, width: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if text.width() <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.trim_end_matches('…').chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use unicode_width::UnicodeWidthStr;

    use super::{clip, pad};

    /// A title wider than its column (a CJK one) is cut to it, so the columns after it stay in line.
    #[test]
    fn wide_titles_keep_the_columns_in_line() {
        assert_eq!(clip("say hi", 30), "say hi");
        let title = "读一下 src/main.js，用一句话说明 tota…";
        let cut = clip(title, 30);
        assert!(cut.ends_with('…') && cut.width() <= 30, "{cut}");
        assert_eq!(pad(&cut, 31).width(), 31);
        assert_eq!(pad(&clip("New task", 30), 31).width(), 31);
    }
}

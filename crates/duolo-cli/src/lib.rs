//! `duolo` 命令行。
//!
//! 独立的 `duolo` 程序和桌面应用共用这些命令：桌面应用启动 Agent 时，把一个叫 `duolo` 的小脚本放进它的 PATH，
//! 脚本带上 [`CLI_ARG`] 运行桌面应用自己，Agent 不用另外装命令行就能建定时任务、开新任务。

// First: its `println!` and the like take the standard ones' place in the modules below.
#[macro_use]
mod output;

mod bot;
pub mod host_actions;
mod hosts;
mod plugin;
mod status;
mod theme;
mod tool;
mod web;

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
use duolo_engine::{check_environment, Account, Engine, TaskOptions};

#[derive(Debug, Parser)]
#[command(
    name = "duolo",
    // Not `duolo.exe` on Windows: help shows the command as you type it.
    bin_name = "duolo",
    // Not Cargo's version, which releases don't change: they are built with their tag.
    version = duolo_core::build(),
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
        #[arg(short, long, conflicts_with = "no_project")]
        project: Option<String>,
        #[arg(short, long, conflicts_with = "no_project")]
        issue: Option<String>,
        #[arg(long, conflicts_with = "repos")]
        no_project: bool,
        #[arg(long, requires = "no_project")]
        dir: Option<PathBuf>,
        #[arg(long = "repo")]
        repos: Vec<String>,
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
    #[command(args_conflicts_with_subcommands = true, disable_help_subcommand = true, disable_help_flag = true)]
    Pr {
        #[command(subcommand)]
        action: Option<PrCmd>,
        task: Option<u64>,
        #[arg(short, long)]
        title: Option<String>,
        #[arg(short, long)]
        body: Option<String>,
        #[arg(short, long)]
        message: Option<String>,
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        draft: bool,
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
    /// Runs this computer as a host: with `--web` for the user's browser, else for a Duolo desktop on another system (a
    /// WSL distro over standard input and output, a server over SSH as a daemon with `--attach` connecting to it). The
    /// desktop app starts the latter by itself, so those options aren't in the help.
    #[command(override_usage = "duolo serve --web [OPTIONS]")]
    #[command(group(clap::ArgGroup::new("how").required(true).args(["stdio", "daemon", "attach", "web"])))]
    Serve {
        #[arg(long, hide = true)]
        stdio: bool,
        #[arg(long, hide = true)]
        daemon: bool,
        #[arg(long, hide = true)]
        attach: bool,
        /// Replaces a daemon of an older build though agents run in it.
        #[arg(long, requires = "attach", hide = true)]
        replace: bool,
        #[arg(long)]
        web: bool,
        #[arg(long, requires = "web")]
        bind: Option<std::net::IpAddr>,
        #[arg(long, requires = "web")]
        port: Option<u16>,
        #[arg(long = "origin", requires = "web")]
        origins: Vec<String>,
    },
    #[command(subcommand, disable_help_subcommand = true, disable_help_flag = true)]
    Web(web::WebCmd),
}

/// `duolo plan`：调度 bot 提方案，等用户在 Duolo 里批准。
#[derive(Debug, Subcommand)]
enum PlanCmd {
    Propose { file: PathBuf },
    Ls,
}

#[derive(Debug, Subcommand)]
enum PrCmd {
    Status {
        task: Option<u64>,
    },
    Doctor {
        task: Option<u64>,
    },
    Fix {
        task: Option<u64>,
        #[arg(long)]
        repo: Option<String>,
    },
    Merge {
        task: Option<u64>,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        auto: bool,
    },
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

/// Runs the command. `args` is as `std::env::args_os()`, the program's name first.
pub fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let code = run_main(args);
    // The process ends next, and with it whatever `host_state` left to save on another thread.
    duolo_core::errors::settle();
    code
}

fn run_main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args: Vec<OsString> = args.into_iter().collect();
    // `ssh` runs this program to ask for a password.
    if let Some(code) = duolo_ssh::askpass::run_if_asked() {
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    // Agent 运行钩子时用的就是这个程序（见 duolo_core::hook）：写下事件就退出。
    if args.get(1).is_some_and(|arg| arg == duolo_core::hook::HOOK_ARG) {
        duolo_core::hook::run();
        return ExitCode::SUCCESS;
    }
    // A built-in plugin's own process, started by the plugin host.
    if let Some(code) = duolo_plugin_host::native_program::run_if_asked(
        &args,
        duolo_core::errors::Program::Cli,
        duolo_builtins::natives,
    ) {
        return code;
    }
    // 命令行和终端界面跟随用户在 Duolo 里选的语言，没选过时跟随系统语言。
    if let Ok(paths) = Paths::discover() {
        let serve = args.get(1).is_some_and(|arg| arg == "serve");
        let program = if serve { duolo_core::errors::Program::Serve } else { duolo_core::errors::Program::Cli };
        duolo_core::errors::install(&paths, program);
        i18n::apply_preference(&Settings::load(&paths.settings_file()).unwrap_or_default().language);
    }
    // A command for a task on one of the desktop's hosts (`wsl:Ubuntu/12`, `ssh:devbox/3`) runs there.
    if let Some((host, rest)) = hosts::forwarded(&args) {
        duolo_core::errors::action("cli.on_host");
        let code = hosts::run_in(&host, &rest).and_then(|code| Ok(output::finish().map(|()| code)?));
        return code.unwrap_or_else(|err| {
            eprintln!("duolo: {}", duolo_core::error::describe(&err));
            ExitCode::FAILURE
        });
    }
    let mut name = String::from("cli");
    let parsed = localized_command().try_get_matches_from(spaced(args)).and_then(|m| {
        name = command_name(&m);
        duolo_core::errors::action(&name);
        Cli::from_arg_matches(&m)
    });
    let cli = match parsed {
        Ok(cli) => cli,
        Err(err) => exit_with(err),
    };
    match run(cli).and_then(|()| Ok(output::finish()?)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            match err.downcast_ref::<Plain>() {
                Some(Plain(message)) => eprintln!("duolo: {message}"),
                None => {
                    eprintln!("duolo: {}", duolo_core::error::describe(&err));
                    // A task that doesn't exist and the like are the caller's mistakes, not worth a record.
                    if !err.chain().any(|e| e.is::<UserError>()) {
                        duolo_core::errors::failed(&name, &err);
                    }
                }
            }
            ExitCode::FAILURE
        }
    }
}

/// `cli.automation.ls`, for the records of errors: the names of the subcommands, never what they were given.
fn command_name(matches: &clap::ArgMatches) -> String {
    let mut name = String::from("cli");
    let mut at = matches;
    while let Some((sub, matches)) = at.subcommand() {
        name = format!("{name}.{sub}");
        at = matches;
    }
    name
}

/// What `args` print on each remote host, under its name, with its tasks written `#<host>/<number>`.
fn print_hosts(hosts: &[String], args: &[&str]) {
    // Nobody reads on (`duolo ls | head -1`): don't wait for servers to answer.
    if output::closed() {
        return;
    }
    for (host, answer) in hosts.iter().zip(hosts::ask_all(hosts, args)) {
        println!("\n{}", tf("cli.onHost", &[("host", host)]));
        match answer {
            Ok(text) => print!("{}", hosts::remote_text(host, &text)),
            Err(detail) => println!("  {}", tf("cli.hostUnreachable", &[("host", host), ("detail", &detail)])),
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
                .mut_arg("no_project", |a| a.help(t("cli.help.newNoProject")))
                .mut_arg("dir", |a| a.help(t("cli.help.newDir")))
                .mut_arg("repos", |a| a.help(t("cli.help.newRepo")))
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
        .mut_subcommand("serve", |c| {
            c.about(t("cli.help.serve"))
                .mut_arg("web", |a| a.help(t("cli.help.serveWeb")))
                .mut_arg("bind", |a| a.help(t("cli.help.serveBind")))
                .mut_arg("port", |a| a.help(t("cli.help.servePort")))
                .mut_arg("origins", |a| a.help(t("cli.help.serveOrigin")))
        })
        .mut_subcommand("web", |c| {
            c.about(t("cli.help.web"))
                .mut_subcommand("link", |c| c.about(t("cli.help.webLink")))
                .mut_subcommand("status", |c| c.about(t("cli.help.webStatus")))
                .mut_subcommand("revoke", |c| {
                    c.about(t("cli.help.webRevoke")).mut_arg("id", |a| a.help(t("cli.help.webRevokeId")))
                })
                .mut_subcommand("off", |c| c.about(t("cli.help.webOff")))
        })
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
                .mut_arg("draft", |a| a.help(t("cli.help.prDraft")))
                .mut_subcommand("status", |c| {
                    c.about(t("cli.help.prStatus")).mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                })
                .mut_subcommand("doctor", |c| {
                    c.about(t("cli.help.prDoctor")).mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                })
                .mut_subcommand("fix", |c| {
                    c.about(t("cli.help.prFix"))
                        .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                        .mut_arg("repo", |a| a.help(t("cli.choosePrRepo")))
                })
                .mut_subcommand("merge", |c| {
                    c.about(t("plan.merge"))
                        .mut_arg("task", |a| a.help(t("cli.help.taskOrHere")))
                        .mut_arg("repo", |a| a.help(t("cli.choosePrRepo")))
                        .mut_arg("auto", |a| a.help(t("hosted.auto")))
                })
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

/// The account `--account` names among the writer's (`agent`, the default writer when None): `default` (the one new
/// tasks use), its number as Settings → AI accounts shows it ("Account 2" is 2), the name the user gave it, or its
/// email (each account's sign-in is read: a few seconds). In that order: a name may be a number too.
fn account_named(engine: &Engine, agent: Option<&AgentKind>, given: &str) -> Result<String> {
    let kind = agent.cloned().unwrap_or_else(|| engine.default_writer());
    let list = engine.account_reader(&kind)?.read();
    let accounts = &list.accounts;
    let given = given.trim();
    if given.eq_ignore_ascii_case("default") {
        return Ok(list.chosen(engine.chosen_account_id(&kind)));
    }
    let numbered = |a: &&Account| given.parse() == Ok(list.number(&a.id()));
    let named = |a: &&Account| {
        let name = engine.account_note(&kind, &a.id()).name;
        !name.is_empty() && name.to_lowercase() == given.to_lowercase()
    };
    let signed_in = |a: &&Account| {
        let email = duolo_engine::account_status(engine.agents(), &kind, a, &list.set).email;
        email.is_some_and(|e| e.eq_ignore_ascii_case(given))
    };
    let found = accounts.iter().find(numbered);
    let found = found.or_else(|| accounts.iter().find(named)).or_else(|| accounts.iter().find(signed_in));
    Ok(found.ok_or(UserError::AccountNotFound)?.id())
}

/// The project's repositories named on the command line (`--repo`), by folder name or path, in the order given.
fn repos_named(engine: &Engine, project: &ProjectId, names: &[String]) -> Result<Vec<PathBuf>> {
    let repos = engine.repos_of(project)?;
    let root = engine.state().project(project).map(|p| p.root.clone()).unwrap_or_default();
    names
        .iter()
        .map(|name| {
            let wanted = Path::new(name);
            // As `duolo status --json` names it (its folder in the project), by its own name, or a path to it.
            let named = name.trim().trim_end_matches(['/', '\\']);
            repos
                .iter()
                .find(|r| {
                    duolo_engine::repo_name(&root, r) == named
                        || r.file_name().is_some_and(|f| f == wanted.as_os_str())
                        || wanted.canonicalize().ok().zip(r.canonicalize().ok()).is_some_and(|(a, b)| a == b)
                })
                .cloned()
                .ok_or_else(|| UserError::NoRepository.into())
        })
        .collect()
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
            state.tasks.iter().filter(own).find(|t| duolo_core::paths::is_within(cwd, t.folder())).map(|t| t.id)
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

/// The project a command is for: the one the current directory is in; in a task's own folder (or anywhere else outside
/// the projects) the task's project, so its working folder isn't added as a new project; otherwise the current directory
/// is added as one. An agent that went into another project's folder makes its task there, as `--help` says.
fn current_project(engine: &mut Engine, cwd: &Path) -> Result<ProjectId> {
    let task = current_task(engine, cwd);
    project_at(engine, cwd, task)
}

fn project_at(engine: &mut Engine, cwd: &Path, task: Option<TaskId>) -> Result<ProjectId> {
    let state = engine.state();
    let task = task.and_then(|id| state.task(id));
    let inside = state
        .projects
        .iter()
        .filter(|p| duolo_core::paths::is_within(cwd, &p.root))
        .max_by_key(|p| p.root.as_os_str().len())
        .map(|p| p.id.clone());
    match (task, inside) {
        (Some(task), _) if duolo_core::paths::is_within(cwd, task.folder()) => Ok(task.project.clone()),
        (_, Some(project)) => Ok(project),
        (Some(task), None) => Ok(task.project.clone()),
        (None, None) => engine.add_project(cwd),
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
    let (engine, _) = engine_with_plugins_refresher(paths)?;
    Ok(engine)
}

fn engine_with_plugins_refresher(paths: Paths) -> Result<(Engine, std::sync::Arc<dyn Fn() + Send + Sync>)> {
    // Agents are looked for where the desktop app does, whatever the command: one would find an agent that another
    // can't start otherwise.
    duolo_host::agent_path::refresh_quick();
    let mut engine = Engine::open(paths.clone())?;
    host_actions::register(&mut engine);
    host_actions::register_cli_tools(&mut engine, &paths);
    let state_file = paths.plugin_state_file();
    let plugin_dir = paths.plugins();
    let modified = |path: &Path| std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
    let stamps = move || (modified(&state_file), modified(&plugin_dir));
    let initial_stamps = stamps();
    let bundled = std::sync::Arc::new(std::sync::RwLock::new(enabled_builtins(&paths)));
    let predicate_bundled = bundled.clone();
    // Strictly memory-only inside `Engine` lock (matching desktop) so `available_agents()` never touches disk.
    engine.set_agent_packages(move |id| predicate_bundled.read().unwrap_or_else(|p| p.into_inner()).contains(id));

    let last_stamps = Mutex::new(initial_stamps);
    let registry_paths = paths.clone();
    let refresh: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(move || {
        let current = stamps();
        let mut last = last_stamps.lock().unwrap_or_else(|p| p.into_inner());
        if *last != current {
            let next = enabled_builtins(&registry_paths);
            *bundled.write().unwrap_or_else(|p| p.into_inner()) = next;
            *last = current;
        }
    });
    Ok((engine, refresh))
}

/// Ids of the built-in plugins that are on, as the desktop app knows them (`plugins::enabled_builtins`).
fn enabled_builtins(paths: &Paths) -> std::collections::HashSet<String> {
    let registry = duolo_plugin_host::Registry::load(paths, crate::builtins());
    let builtin = registry.active().filter(|p| p.origin == duolo_plugin_host::Origin::Builtin);
    builtin.map(|p| p.id()).collect()
}

/// What `duolo serve` serves: a host for the desktop app (docs/design/wsl-host.md, docs/design/ssh-host.md). Agents
/// get this program for their hooks and as `duolo`.
fn host_state(paths: Paths) -> Result<std::sync::Arc<duolo_host::HostState>> {
    // Started with `wsl.exe --exec` or `ssh`, which read no profile: take the login shell's PATH and variables.
    #[cfg(unix)]
    duolo_host::shell_env::load();
    // Only now: it starts a thread, and none may run while the line above sets variables.
    duolo_core::errors::write_behind();
    let (mut engine, refresh) = engine_with_hooks_refresher(paths)?;
    let agents = engine.available_agents();
    std::thread::scope(|scope| {
        for plugin in agents.iter() {
            scope.spawn(move || plugin.learn_version());
        }
    });
    for notice in engine.take_notices() {
        eprintln!("duolo: {}", notice.localized());
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        engine.set_cli_dir(dir);
    }
    let host = std::sync::Arc::new(duolo_host::HostState::new(engine));
    host.set_package_refresher(refresh);
    let _ = host.builtins.set(builtins());
    // Images of tasks closed since, as the desktop does for its own.
    let sweeping = host.clone();
    std::thread::spawn(move || duolo_engine::ops::sweep_attachments(&sweeping.engine));
    Ok(host)
}

/// 终端界面用的引擎：Agent 的钩子交给这个程序（`duolo __hook`）。
fn run_tui(paths: Paths, dir: &Path) -> Result<()> {
    let (engine, refresher) = engine_with_hooks_refresher(paths)?;
    duolo_tui::run_with_refresher(engine, dir, Some(refresher))
}

fn engine_with_hooks_refresher(paths: Paths) -> Result<(Engine, std::sync::Arc<dyn Fn() + Send + Sync>)> {
    let (mut engine, refresh) = engine_with_plugins_refresher(paths)?;
    if let Ok(exe) = std::env::current_exe() {
        engine.set_hook_program(exe);
    }
    Ok((engine, refresh))
}

/// 打开引擎，启动时发现的问题写到 stderr。
pub(crate) fn open_engine(paths: Paths) -> Result<Engine> {
    let mut engine = engine_with_plugins(paths)?;
    for notice in engine.take_notices() {
        eprintln!("duolo: {}", notice.localized());
    }
    Ok(engine)
}

/// `duolo pr doctor`: one block per repository, each line a step, the first that failed last.
fn print_diagnosis(name: &str, d: &duolo_git::Diagnosis) {
    let unknown = || t("doctor.unknown");
    if !name.is_empty() {
        println!("{name}");
    }
    let forge = match d.forge {
        Some(duolo_git::Forge::GitHub) => "GitHub".to_string(),
        Some(duolo_git::Forge::GitLab) => "GitLab".to_string(),
        None => t("doctor.pushOnly"),
    };
    println!("  {}  {}", t("doctor.remote"), if d.remote.is_empty() { unknown() } else { d.remote.clone() });
    println!("  {}  {} · {}", t("doctor.host"), d.host, forge);
    if d.forge.is_some() {
        println!("  {}  {}", t("doctor.cli"), d.cli.clone().unwrap_or_else(|| t("doctor.missing")));
        println!("  {}  {}", t("doctor.account"), d.account.clone().unwrap_or_else(unknown));
    }
    if let Some(server) = &d.server {
        println!("  {}  {server}", t("doctor.server"));
    }
    if let Some(rate) = d.rate {
        println!("  {}  {}/{}", t("doctor.rate"), rate.remaining, rate.limit);
    }
    match &d.problem {
        Some(problem) => println!("  {}  {problem}", t("doctor.problem")),
        None => println!("  {}", t("doctor.ok")),
    }
}

fn hosted_action(engine: Engine, id: TaskId, action: PrCmd, by_bot: bool) -> Result<()> {
    use duolo_engine::hosted;
    use duolo_git::{Checks, ReviewState};
    let engine = Mutex::new(engine);
    if let PrCmd::Doctor { .. } = action {
        for (name, d) in hosted::diagnose(&engine, id)? {
            print_diagnosis(&name, &d);
        }
        return Ok(());
    }
    let repos = duolo_engine::changes::task_pull_requests(&engine, id)?;
    let repo = match &action {
        PrCmd::Status { .. } => {
            for r in repos {
                let Some(pr) = r.pr else {
                    println!("{}  {}", r.branch, r.error.unwrap_or_else(|| t("changes.noPr")));
                    continue;
                };
                let state = match pr.state {
                    ReviewState::Merged => t("changes.prMerged"),
                    ReviewState::Closed => t("changes.prClosed"),
                    ReviewState::Open if pr.draft => t("changes.prDraftShort"),
                    ReviewState::Open => t("hosted.ready"),
                };
                let checks = match pr.checks {
                    Checks::Failure => "sidebar.reviewFailed",
                    Checks::Pending => "hosted.pending",
                    Checks::Success => "hosted.success",
                    Checks::Neutral => "hosted.neutral",
                };
                let ci = tf("hosted.ci", &[("status", &t(checks))]);
                println!("{}  {}  {}  {}  {}", r.name, pr.url, state, ci, pr.head);
            }
            return Ok(());
        }
        PrCmd::Fix { repo, .. } | PrCmd::Merge { repo, .. } => repo,
        PrCmd::Doctor { .. } => unreachable!("answered above"),
    };
    let row = repos
        .iter()
        .find(|r| repo.as_ref().map_or(repos.len() == 1, |name| name == &r.name))
        .ok_or_else(|| Plain(t("cli.choosePrRepo")))?;
    if let Some(error) = &row.error {
        bail!(Plain(error.clone()));
    }
    let pr = row
        .pr
        .as_ref()
        .filter(|p| p.state == ReviewState::Open)
        .ok_or_else(|| UserError::NoPullRequest { branch: row.branch.clone() })?;
    if let PrCmd::Merge { auto, .. } = action {
        if by_bot {
            bail!(UserError::ActionNeedsApproval { kind: "pr merge".into() });
        }
        let target = hosted::Target::of(&row.name, pr);
        let result =
            hosted::run(&engine, id, &target, hosted::Action::Merge { how: duolo_git::MergeHow::Merge, auto })?;
        println!("{}  {}", pr.url, t(if result.merged == Some(true) { "changes.prMerged" } else { "hosted.pending" }));
        if result.merged == Some(true) {
            duolo_engine::changes::merged_now(&engine, id, &target);
        }
    } else {
        let mut engine = engine.into_inner().unwrap_or_else(|p| p.into_inner());
        let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
        let work = task
            .checkouts()
            .into_iter()
            .find(|c| c.name.unwrap_or_default() == row.name)
            .ok_or(UserError::RefreshPr)?;
        let host = duolo_git::hosting(work.worktree, work.branch)?;
        let threads: Vec<_> =
            host.threads(pr)?.into_iter().filter(|t| !t.resolved && !t.outdated).map(|t| t.id).collect();
        let text = hosted::fix_prompt(host.as_ref(), pr, &row.name, pr.checks == Checks::Failure, &threads, true)?;
        engine.post_message(id, &text, by_bot)?;
        let open = duolo_engine::dispatch::read_live(engine.paths()).is_some();
        println!("{}", tf(if open { "cli.sent" } else { "cli.sentLater" }, &[("id", &id)]));
    }
    Ok(())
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
            run_tui(paths, &dir)
        }
        Some(Cmd::Tui { path }) => run_tui(paths, &path.unwrap_or(cwd)),
        #[cfg(unix)]
        Some(Cmd::Serve { daemon: true, .. }) => {
            duolo_core::process::new_session();
            let host_paths = paths.clone();
            duolo_host::daemon::run(&paths, || host_state(host_paths))
        }
        #[cfg(unix)]
        Some(Cmd::Serve { attach: true, replace, .. }) => Ok(duolo_host::daemon::attach(&paths, replace)?),
        Some(Cmd::Serve { web: true, bind, port, origins, .. }) => web::serve(paths, bind, port, &origins),
        Some(Cmd::Web(cmd)) => web::run(&paths, cmd),
        #[cfg(not(unix))]
        Some(Cmd::Serve { stdio: false, .. }) => bail!("{}", t("cli.serveUnsupported")),
        Some(Cmd::Serve { .. }) => {
            duolo_host::serve::serve(std::io::stdin().lock(), std::io::stdout(), host_state(paths)?);
            Ok(())
        }
        Some(Cmd::Add { path }) => {
            let mut engine = open_engine(paths)?;
            let id = engine.add_project(&path)?;
            println!("{}", tf("cli.projectAdded", &[("id", &id)]));
            Ok(())
        }
        Some(Cmd::New { prompt, project, issue, no_project, dir, repos, writer, reviewer, account, model }) => {
            let mut engine = open_engine(paths)?;
            let project = match project {
                _ if no_project => engine.scratch_project()?,
                Some(id) => known_project(&engine, id)?,
                None => current_project(&mut engine, &cwd)?,
            };
            let writer = writer.map(AgentKind);
            let account = account.map(|given| account_named(&engine, writer.as_ref(), &given)).transpose()?;
            let dir = dir.map(|d| if d.is_absolute() { d } else { cwd.join(d) });
            let mut opts =
                TaskOptions { writer, reviewer: reviewer.map(AgentKind), account, model, dir, ..Default::default() };
            if !repos.is_empty() {
                // `--repo` names repositories of the project: by folder name or path. The first is the main one.
                let mut chosen = repos_named(&engine, &project, &repos)?.into_iter();
                opts.repo = chosen.next();
                opts.repos = chosen.collect();
            }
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
                engine.learn_release(id, &kind);
                engine.switch_writer(id, kind.clone())?;
                println!("{}", tf("cli.writerSwitched", &[("id", &id), ("agent", &engine.agents().name(&kind))]));
            }
            if let Some(kind) = reviewer.map(AgentKind) {
                engine.set_reviewer(id, kind.clone())?;
                println!("{}", tf("cli.reviewerSwitched", &[("id", &id), ("agent", &engine.agents().name(&kind))]));
            }
            duolo_engine::kept::end_replaced(&Mutex::new(engine));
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
                // Only changes the state: with the agents in the desktop app, it stops the old one, and starts the new
                // one when the task is opened.
                engine.learn_release(id, &kind);
                engine.switch_writer_with(id, kind, &request)?;
                println!("{}", tf("cli.writerSwitched", &[("id", &id), ("agent", &name)]));
                duolo_engine::kept::end_replaced(&Mutex::new(engine));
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
            let remote = hosts::remote_hosts(&paths);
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
            let remote = hosts::remote_hosts(&paths);
            let engine = open_engine(paths)?;
            let live = duolo_engine::dispatch::read_live(engine.paths());
            if json {
                let mut value = status::json(&engine, live.as_ref());
                // The remote hosts' projects and tasks next to this computer's, named `<host>/…`.
                let mut unreachable = Vec::new();
                for (host, answer) in remote.iter().zip(hosts::ask_all(&remote, &["status", "--json"])) {
                    match answer
                        .and_then(|out| serde_json::from_str::<serde_json::Value>(&out).map_err(|e| e.to_string()))
                    {
                        Ok(status) => {
                            if let Some(projects) = value["projects"].as_array_mut() {
                                projects.extend(hosts::remote_projects(host, &status));
                            }
                        }
                        Err(error) => unreachable.push(serde_json::json!({ "host": host, "error": error })),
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
            let options = engine.digest(id).prompt.map(|p| p.options).unwrap_or_default();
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
            // Plans start work on this computer only, for now: say so for a remote host's project or task, rather than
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
            let result = match duolo_engine::ops::merge_task(&engine, id, &message, merge_commit, None, None, false) {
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
        Some(Cmd::Pr { action: Some(action), .. }) => {
            let engine = open_engine(paths)?;
            let task = match &action {
                PrCmd::Status { task }
                | PrCmd::Doctor { task }
                | PrCmd::Fix { task, .. }
                | PrCmd::Merge { task, .. } => *task,
            };
            let id = task_arg(&engine, &cwd, task)?;
            let by_bot = run_by_bot(&engine, &cwd);
            hosted_action(engine, id, action, by_bot)
        }
        Some(Cmd::Pr { action: None, task, title, body, message, base, draft }) => {
            let engine = open_engine(paths)?;
            let id = task_arg(&engine, &cwd, task)?;
            let engine = Mutex::new(engine);
            let (default_title, default_body) = duolo_engine::changes::default_pr_text(&engine, id)?;
            let message = match message {
                Some(m) => m,
                None => duolo_engine::changes::default_commit_message(&engine, id)?,
            };
            let prs = duolo_engine::ops::pull_request(
                &engine,
                id,
                &message,
                &title.unwrap_or(default_title),
                &body.unwrap_or(default_body),
                base.as_deref(),
                draft,
            )?;
            // One line for each repository's pull request, the main one's first.
            for pr in prs {
                let gitlab = pr.forge == Some(duolo_git::Forge::GitLab);
                let key = match &pr.pushed_only {
                    Some(_) if pr.url.is_empty() => "cli.prPushedNoLink",
                    Some(_) => "cli.prPushed",
                    None if pr.existed && gitlab => "cli.mrExisted",
                    None if pr.existed => "cli.prExisted",
                    None if gitlab => "cli.mrCreated",
                    None => "cli.prCreated",
                };
                let host = pr.pushed_only.as_deref().unwrap_or_default();
                println!("{}", tf(key, &[("url", &pr.url), ("host", &host)]));
            }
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
                    duolo_engine::kept::end_replaced(&engine);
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
    let checks: Vec<_> = check_environment(config, &agents, &engine.chosen_accounts().read())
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

    use super::{clip, command_name, localized_command, pad};

    #[test]
    fn error_records_name_the_command_without_what_it_was_given() {
        let name = |args: &[&str]| command_name(&localized_command().try_get_matches_from(args).unwrap());
        assert_eq!(name(&["duolo", "automation", "ls"]), "cli.automation.ls");
        assert_eq!(name(&["duolo", "new", "a secret"]), "cli.new");
        assert_eq!(name(&["duolo"]), "cli");
    }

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

    /// In a task, a command run in another project's folder is for that project; in the task's own folder, or outside
    /// every project, for the task's.
    #[test]
    fn a_command_is_for_the_project_its_folder_is_in() {
        let dir = tempfile::tempdir().unwrap();
        // As the shell gives it: the real path written the plain way (projects are kept by it). On Windows,
        // `canonicalize` alone gives a `\\?\C:\…` path that never matches a project's `C:\…` root.
        let home = duolo_core::paths::real(dir.path()).unwrap();
        let (api, web) = (home.join("api"), home.join("web"));
        for repo in [&api, &web] {
            std::fs::create_dir_all(repo).unwrap();
            for args in [
                &["init", "-q"][..],
                &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"],
            ] {
                assert!(std::process::Command::new("git").arg("-C").arg(repo).args(args).status().unwrap().success());
            }
        }
        let mut engine = duolo_engine::Engine::open(duolo_core::Paths::at(dir.path().join(".duolo"))).unwrap();
        let (a, b) = (engine.add_project(&api).unwrap(), engine.add_project(&web).unwrap());
        let task = engine.create_task(&a, "Export orders").unwrap();
        let folder = engine.state().task(task).unwrap().folder().to_path_buf();
        assert_eq!(super::project_at(&mut engine, &web, Some(task)).unwrap(), b);
        assert_eq!(super::project_at(&mut engine, &folder, Some(task)).unwrap(), a);
        assert_eq!(super::project_at(&mut engine, &home, Some(task)).unwrap(), a);
        assert_eq!(super::project_at(&mut engine, &web.join("src"), None).unwrap(), b);
    }

    /// A repository is named as `duolo status --json` names it: by its folder in the project (wherever the command
    /// runs), the project's own by its name, one from elsewhere by its name.
    #[test]
    fn repositories_are_named_as_status_names_them() {
        let dir = tempfile::tempdir().unwrap();
        let git = |repo: &std::path::Path| {
            std::fs::create_dir_all(repo).unwrap();
            for args in [
                &["init", "-q"][..],
                &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"],
            ] {
                assert!(std::process::Command::new("git").arg("-C").arg(repo).args(args).status().unwrap().success());
            }
        };
        let (api, web) = (dir.path().join("api"), dir.path().join("web"));
        let plain = dir.path().join("plain");
        for repo in [&api, &web, &plain.join("services/pay"), &plain.join("docs")] {
            git(repo);
        }
        let mut engine = duolo_engine::Engine::open(duolo_core::Paths::at(dir.path().join(".duolo"))).unwrap();
        // A project that is a repository, one added from elsewhere; a folder with one in a folder of its own.
        let own = engine.add_project(&api).unwrap();
        engine.add_existing_repo(&own, &web).unwrap();
        let folder = engine.add_project(&plain).unwrap();
        let status = super::status::json(&engine, None);
        for (project, root, wanted) in [(&own, &api, ["api", "web"]), (&folder, &plain, ["docs", "services/pay"])] {
            let found = status["projects"].as_array().unwrap().iter().find(|p| p["id"] == project.0.as_str()).unwrap();
            let mut names: Vec<String> = serde_json::from_value(found["repos"].clone()).unwrap();
            names.sort();
            assert_eq!(names, wanted.map(String::from).to_vec());
            for name in &names {
                let picked = super::repos_named(&engine, project, std::slice::from_ref(name)).unwrap();
                assert_eq!(duolo_engine::repo_name(root, &picked[0]), *name);
            }
        }
    }

    /// `--account`: a number is the account's in Settings; one no account has may still be a name.
    #[test]
    fn an_account_may_be_named_with_a_number() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = duolo_engine::Engine::open(duolo_core::Paths::at(dir.path().join(".duolo"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let kind = duolo_core::AgentKind("claude".into());
        let ids: Vec<String> = (0..2).map(|_| engine.new_account_dir(&kind).unwrap().display().to_string()).collect();
        let list = engine.account_reader(&kind).unwrap().read();
        let (first, second) = (list.number(&ids[0]), list.number(&ids[1]));
        engine.rename_account(&kind, &ids[0], "2026", &list.accounts).unwrap();
        engine.rename_account(&kind, &ids[1], &first.to_string(), &list.accounts).unwrap();
        let named = |given: &str| super::account_named(&engine, Some(&kind), given).ok();
        assert_eq!(named("2026"), Some(ids[0].clone()));
        assert_eq!(named(&first.to_string()), Some(ids[0].clone()), "the number goes before a name");
        assert_eq!(named(&second.to_string()), Some(ids[1].clone()));
        assert_eq!(named("default"), Some(String::new()));
        assert_eq!(named("2027"), None);
    }

    #[test]
    fn host_package_snapshot_is_memory_only_under_engine_lock_and_refreshes_outside() {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path().join(".duolo"));
        let host = super::host_state(paths.clone()).unwrap();
        let first_builtin = super::enabled_builtins(&paths).into_iter().next().expect("builtin exists");

        // While holding the Engine lock, modifying plugins.json on disk must NOT be read by the predicate.
        assert!(host.engine().package_enabled(&first_builtin));
        std::fs::write(
            paths.plugin_state_file(),
            serde_json::json!({ "plugins": { &first_builtin: { "enabled": false } } }).to_string(),
        )
        .unwrap();
        assert!(
            host.engine().package_enabled(&first_builtin),
            "predicate under Engine lock must stay memory-only without FS I/O"
        );

        // Refreshing outside the Engine lock updates the in-memory snapshot.
        host.refresh_packages();
        assert!(!host.engine().package_enabled(&first_builtin));
    }

    #[test]
    fn cli_host_dispatch_and_tui_refresher_update_package_cache_without_lan_triage() {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path().join(".duolo"));
        let host = super::host_state(paths.clone()).unwrap();
        let first_builtin = super::enabled_builtins(&paths).into_iter().next().expect("builtin exists");
        assert!(host.engine().package_enabled(&first_builtin));

        // Disabling a builtin package on disk must be picked up at ordinary CLI host dispatch boundaries.
        std::fs::write(
            paths.plugin_state_file(),
            serde_json::json!({ "plugins": { &first_builtin: { "enabled": false } } }).to_string(),
        )
        .unwrap();
        let _ = duolo_host::commands::dispatch(&host, "agent_plugins", serde_json::Value::Null)
            .expect("agent_plugins registered")
            .expect("agent_plugins succeeds");
        assert!(!host.engine().package_enabled(&first_builtin));

        // TUI refresher returned by `engine_with_hooks_refresher` updates its Engine predicate when invoked.
        let (tui_engine, tui_refresh) = super::engine_with_hooks_refresher(paths.clone()).unwrap();
        assert!(!tui_engine.package_enabled(&first_builtin));
        std::fs::write(
            paths.plugin_state_file(),
            serde_json::json!({ "plugins": { &first_builtin: { "enabled": true } } }).to_string(),
        )
        .unwrap();
        tui_refresh();
        assert!(tui_engine.package_enabled(&first_builtin));
    }
}

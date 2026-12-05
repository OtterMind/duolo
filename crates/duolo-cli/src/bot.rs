//! `duolo action`, `duolo patrol`: the dispatch bot's actions and patrols (docs/dispatch-bot.md).
//!
//! Actions run right here in the CLI process; when the bot runs them the risk-level settings apply (`duolo_engine::actions::run_direct`).

use std::path::Path;
use std::sync::Mutex;

use anyhow::Result;
use clap::Subcommand;
use duolo_core::text::{format_bytes, format_elapsed, now_secs};
use duolo_core::{t, tf, Paths, Risk};
use duolo_engine::Engine;
use serde_json::{json, Value};

use crate::Plain;

#[derive(Debug, Subcommand)]
pub(crate) enum ActionCmd {
    Ls {
        #[arg(long)]
        json: bool,
    },
    Run {
        kind: String,
        /// A JSON object.
        params: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum PatrolCmd {
    Ls,
    Run,
}

pub(crate) fn action_help(cmd: clap::Command) -> clap::Command {
    cmd.about(t("cli.help.action"))
        .mut_subcommand("ls", |c| c.about(t("cli.help.actionLs")).mut_arg("json", |a| a.help(t("cli.help.json"))))
        .mut_subcommand("run", |c| {
            c.about(t("cli.help.actionRun"))
                .mut_arg("kind", |a| a.help(t("cli.help.actionKind")))
                .mut_arg("params", |a| a.help(t("cli.help.actionParams")))
                .mut_arg("reason", |a| a.help(t("cli.help.actionReason")))
        })
}

pub(crate) fn patrol_help(cmd: clap::Command) -> clap::Command {
    cmd.about(t("cli.help.patrol"))
        .mut_subcommand("ls", |c| c.about(t("cli.help.patrolLs")))
        .mut_subcommand("run", |c| c.about(t("cli.help.patrolRun")))
}

/// The risk level's name, as in settings.
fn risk_text(risk: Risk) -> String {
    t(match risk {
        Risk::Read => "bot.risk.read",
        Risk::Reversible => "bot.risk.reversible",
        Risk::Hard => "bot.risk.hard",
        Risk::External => "bot.risk.external",
    })
}

pub(crate) fn action(engine: Engine, cwd: &Path, cmd: ActionCmd) -> Result<()> {
    match cmd {
        ActionCmd::Ls { json } => {
            let actions = engine.actions();
            if json {
                let list: Vec<Value> = actions
                    .iter()
                    .map(|a| {
                        json!({
                            "kind": a.kind(),
                            "risk": a.risk().name(),
                            "needs_approval": engine.action_needs_approval(a.as_ref()),
                            "guide": a.guide(),
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&list)?);
                return Ok(());
            }
            for a in &actions {
                let approval = if engine.action_needs_approval(a.as_ref()) {
                    t("cli.actionNeedsApproval")
                } else {
                    t("cli.actionDirect")
                };
                println!("{:<18} {} · {approval}", a.kind(), risk_text(a.risk()));
            }
            Ok(())
        }
        ActionCmd::Run { kind, params, reason } => {
            let params = match params {
                Some(text) => {
                    serde_json::from_str(&text).map_err(|e| Plain(tf("cli.actionParamsInvalid", &[("error", &e)])))?
                }
                None => json!({}),
            };
            let by_bot = crate::current_task(&engine, cwd).is_some_and(|task| engine.is_bot(task));
            let engine = Mutex::new(engine);
            let note = duolo_engine::actions::run_direct(&engine, &kind, params, reason, by_bot)?;
            println!("{note}");
            Ok(())
        }
    }
}

pub(crate) fn patrol(paths: Paths, cmd: PatrolCmd) -> Result<()> {
    let engine = crate::open_engine(paths)?;
    engine.require_dispatch()?;
    let engine = Mutex::new(engine);
    if let PatrolCmd::Run = cmd {
        duolo_engine::patrol::run_now(&engine);
    }
    let engine = engine.lock().unwrap_or_else(|p| p.into_inner());
    let state = engine.state();
    let now = now_secs();
    let scans = duolo_engine::patrol::worktree_scans(state);
    match state.patrol.reports.get(duolo_engine::patrol::WORKTREES) {
        None => println!("{}", t("cli.patrolNever")),
        Some(report) if scans.is_empty() => {
            println!("{}", tf("cli.patrolNothing", &[("ago", &format_elapsed(now.saturating_sub(report.at)))]));
        }
        Some(report) => {
            println!(
                "{}",
                tf(
                    "cli.patrolFound",
                    &[
                        ("ago", &format_elapsed(now.saturating_sub(report.at))),
                        ("count", &scans.len()),
                        ("size", &format_bytes(report.bytes)),
                    ]
                )
            );
            for s in scans {
                let title = state.task(s.task).map(|t| t.title.as_str()).unwrap_or_default();
                println!(
                    "  #{:<5} {:>8}  {:>4}  {}  ({})",
                    s.task,
                    format_bytes(s.bytes),
                    format_elapsed(now.saturating_sub(s.last_active)),
                    title,
                    s.dirs.join(", ")
                );
            }
        }
    }
    Ok(())
}

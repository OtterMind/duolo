//! `duolo plugin`: list installed plugins and check a plugin folder (docs/plugin-p0.md, "Command line").

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Subcommand;
use duolo_core::{t, tf, Paths};
use duolo_plugin_api::{check, Checked, Problem, MANIFEST_FILE};

use crate::{pad, Plain};

#[derive(Debug, Subcommand)]
pub(crate) enum PluginCmd {
    Ls,
    Check { dir: PathBuf },
}

pub(crate) fn help(cmd: clap::Command) -> clap::Command {
    cmd.about(t("cli.help.plugin"))
        .mut_subcommand("ls", |c| c.about(t("cli.help.pluginLs")))
        .mut_subcommand("check", |c| {
            c.about(t("cli.help.pluginCheck")).mut_arg("dir", |a| a.help(t("cli.help.pluginDir")))
        })
}

pub(crate) fn run(paths: &Paths, cwd: &Path, cmd: PluginCmd) -> Result<()> {
    match cmd {
        PluginCmd::Ls => list(&paths.plugins()),
        PluginCmd::Check { dir } => check_one(&cwd.join(dir)),
    }
}

/// Folders under `dir` that contain a manifest, sorted by name.
fn installed(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join(MANIFEST_FILE).is_file())
        .collect();
    found.sort();
    found
}

fn list(dir: &Path) -> Result<()> {
    let plugins: Vec<(PathBuf, Checked)> = installed(dir).into_iter().map(|p| (p.clone(), check(&p, true))).collect();
    if plugins.is_empty() {
        println!("{}", tf("plugin.lsEmpty", &[("dir", &dir.display())]));
        return Ok(());
    }
    let width = plugins.iter().map(|(p, _)| name(p).len()).max().unwrap_or(0) + 2;
    for (path, checked) in &plugins {
        let (version, execution) =
            checked.manifest.as_ref().map(|m| (m.version.as_str(), m.execution.name())).unwrap_or(("-", "-"));
        let status = if checked.problems.is_empty() {
            t("plugin.statusOk")
        } else {
            tf("plugin.statusProblems", &[("count", &checked.problems.len())])
        };
        println!("{}{}{}{status}", pad(&name(path), width), pad(version, 10), pad(execution, 9));
        for problem in &checked.problems {
            println!("  {}", line(problem));
        }
    }
    Ok(())
}

fn check_one(dir: &Path) -> Result<()> {
    let checked = check(dir, false);
    for problem in &checked.problems {
        println!("{}", line(problem));
    }
    match &checked.manifest {
        Some(m) if checked.problems.is_empty() => {
            println!("{}", tf("plugin.checkPassed", &[("id", &m.id), ("version", &m.version)]));
        }
        _ => {
            let errors = checked.problems.iter().filter(|p| p.is_error()).count();
            let warnings = checked.problems.len() - errors;
            println!("{}", tf("plugin.checkSummary", &[("errors", &errors), ("warnings", &warnings)]));
        }
    }
    if checked.ok() {
        Ok(())
    } else {
        Err(Plain(t("plugin.checkFailed")).into())
    }
}

/// The folder name, which is the plugin id when it is installed correctly.
fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn line(problem: &Problem) -> String {
    let severity = if problem.is_error() { t("plugin.error") } else { t("plugin.warning") };
    tf("plugin.problemLine", &[("severity", &severity), ("message", &problem.message())])
}

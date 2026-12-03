//! Plugin scaffolding, validation, consent and development commands. The desktop host watches
//! the saved plugin state and registered development folders.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use clap::Subcommand;
use duolo_core::{t, tf, Paths, UserError};
use duolo_plugin_api::{check, Checked, Execution, Problem};
use duolo_plugin_host::gate::describe;
use duolo_plugin_host::log::PluginLog;
use duolo_plugin_host::registry::folders;
use duolo_plugin_host::{state, Consent, Plugin, Registry};

use crate::{pad, Plain};

#[derive(Debug, Subcommand)]
pub(crate) enum PluginCmd {
    New {
        id: String,
        #[arg(long, value_enum, default_value = "program")]
        template: Template,
    },
    Ls,
    Check {
        dir: PathBuf,
    },
    Enable {
        id: String,
        #[arg(short, long)]
        yes: bool,
    },
    Disable {
        id: String,
    },
    Logs {
        id: String,
        #[arg(short, long)]
        follow: bool,
    },
    Dev {
        dir: PathBuf,
        #[arg(long)]
        remove: bool,
    },
}

pub(crate) fn help(cmd: clap::Command) -> clap::Command {
    let id = |c: clap::Command| c.mut_arg("id", |a| a.help(t("cli.help.pluginId")));
    cmd.about(t("cli.help.plugin"))
        .mut_subcommand("new", |c| {
            id(c.about(t("cli.help.pluginNew"))).mut_arg("template", |a| a.help(t("cli.help.pluginTemplate")))
        })
        .mut_subcommand("ls", |c| c.about(t("cli.help.pluginLs")))
        .mut_subcommand("check", |c| {
            c.about(t("cli.help.pluginCheck")).mut_arg("dir", |a| a.help(t("cli.help.pluginDir")))
        })
        .mut_subcommand("enable", |c| {
            id(c.about(t("cli.help.pluginEnable"))).mut_arg("yes", |a| a.help(t("cli.help.pluginYes")))
        })
        .mut_subcommand("disable", |c| id(c.about(t("cli.help.pluginDisable"))))
        .mut_subcommand("logs", |c| {
            id(c.about(t("cli.help.pluginLogs"))).mut_arg("follow", |a| a.help(t("cli.help.pluginFollow")))
        })
        .mut_subcommand("dev", |c| {
            c.about(t("cli.help.pluginDev"))
                .mut_arg("dir", |a| a.help(t("cli.help.pluginDir")))
                .mut_arg("remove", |a| a.help(t("cli.help.pluginDevRemove")))
        })
}

pub(crate) fn run(paths: &Paths, cwd: &Path, cmd: PluginCmd) -> Result<()> {
    match cmd {
        PluginCmd::New { id, template } => scaffold(cwd, &id, template),
        PluginCmd::Ls => list(&paths.plugins()),
        PluginCmd::Check { dir } => check_one(&cwd.join(dir)),
        PluginCmd::Enable { id, yes } => enable(paths, &id, yes),
        PluginCmd::Disable { id } => {
            known(&Registry::load(paths), &id)?;
            state::set_enabled(&paths.plugin_state_file(), &id, false)?;
            println!("{}", tf("plugin.disabledOk", &[("id", &id)]));
            Ok(())
        }
        PluginCmd::Logs { id, follow } => logs(paths, &id, follow),
        PluginCmd::Dev { dir, remove } => dev(paths, &cwd.join(dir), remove),
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum Template {
    Data,
    Program,
}

fn scaffold(cwd: &Path, id: &str, template: Template) -> Result<()> {
    if !duolo_plugin_api::manifest::valid_plugin_id(id) {
        return Err(Plain(tf("pluginCheck.idFormat", &[("id", &id)])).into());
    }
    if id.starts_with("duolo.") {
        return Err(Plain(tf("pluginCheck.idReserved", &[("id", &id)])).into());
    }
    let dir = cwd.join(id);
    match std::fs::create_dir(&dir) {
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(UserError::PathExists { path: dir.display().to_string() }.into());
        }
        result => result?,
    }
    let manifest = match template {
        Template::Data => include_str!("../../../sdk/templates/data/duolo-plugin.toml"),
        Template::Program => {
            let sdk = dir.join("sdk");
            std::fs::create_dir(&sdk)?;
            for (name, contents) in [
                ("errors.mjs", include_str!("../../../sdk/typescript/errors.mjs")),
                ("index.mjs", include_str!("../../../sdk/typescript/index.mjs")),
                ("index.d.mts", include_str!("../../../sdk/typescript/index.d.mts")),
                ("wire.d.mts", include_str!("../../../sdk/typescript/wire.d.mts")),
            ] {
                std::fs::write(sdk.join(name), contents)?;
            }
            std::fs::write(dir.join("main.mjs"), include_str!("../../../sdk/templates/program/main.mjs"))?;
            include_str!("../../../sdk/templates/program/duolo-plugin.toml")
        }
    };
    std::fs::write(dir.join(duolo_plugin_api::MANIFEST_FILE), manifest.replace("{{id}}", id))?;
    check_one(&dir)
}

fn list(dir: &Path) -> Result<()> {
    let plugins: Vec<(PathBuf, Checked)> = folders(dir).into_iter().map(|p| (p.clone(), check(&p, true))).collect();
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

/// The working plugin with this id.
fn known<'r>(registry: &'r Registry, id: &str) -> Result<&'r Plugin> {
    registry.get(id).ok_or_else(|| UserError::PluginUnavailable { plugin: id.into() }.into())
}

/// Turns a plugin on. One that runs a program lists what it may do through Duolo and asks first.
fn enable(paths: &Paths, id: &str, yes: bool) -> Result<()> {
    let registry = Registry::load(paths);
    let plugin = known(&registry, id)?;
    let manifest = plugin.manifest.as_ref().ok_or_else(|| UserError::PluginUnavailable { plugin: id.into() })?;
    node_notice(paths, manifest)?;
    if registry.consent(plugin) != Consent::NotNeeded && manifest.execution != Execution::Data {
        println!("{}", tf("plugin.enableAsk", &[("name", &manifest.name), ("id", &manifest.id)]));
        if manifest.capabilities.is_empty() {
            println!("  - {}", t("plugin.noCapabilities"));
        }
        for capability in &manifest.capabilities {
            let risky = if capability.high_risk() { format!(" ({})", t("plugin.highRisk")) } else { String::new() };
            println!("  - {}{risky}", describe(capability));
        }
        println!("{}", t("plugin.enableHonest"));
        if !yes && !confirm()? {
            println!("{}", t("plugin.cancelled"));
            return Ok(());
        }
        state::agree(&paths.plugin_state_file(), manifest)?;
    } else {
        state::set_enabled(&paths.plugin_state_file(), id, true)?;
    }
    println!("{}", tf("plugin.enabledOk", &[("id", &id)]));
    Ok(())
}

fn node_notice(paths: &Paths, manifest: &duolo_plugin_api::Manifest) -> Result<()> {
    use duolo_plugin_host::node::{self, Dist};
    if duolo_plugin_host::host::needs_node(manifest) && node::find(&paths.runtime()).is_none() {
        let dist = Dist::current().ok_or_else(|| Plain(t("plugin.node.unsupported")))?;
        println!(
            "{}",
            tf(
                "plugin.node.needed",
                &[("version", &node::VERSION), ("size", &format!("{:.1} MB", dist.size as f64 / 1e6))]
            )
        );
    }
    Ok(())
}

/// Asks y/N on the terminal. Without a terminal there is nobody to ask, so `--yes` is required.
fn confirm() -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Err(Plain(t("plugin.enableNeedsYes")).into());
    }
    print!("{}", t("plugin.enableConfirm"));
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// Prints the last lines of a plugin's log, and with `follow` keeps printing new ones until Ctrl-C.
fn logs(paths: &Paths, id: &str, follow: bool) -> Result<()> {
    let log = PluginLog::new(&paths.plugin_data().join(id));
    let lines = log.tail(200);
    if lines.is_empty() && !follow {
        println!("{}", tf("plugin.logsEmpty", &[("id", &id)]));
    }
    for line in &lines {
        println!("{line}");
    }
    if follow {
        follow_log(&log, log.tail(1000));
    }
    Ok(())
}

/// Polls the log once a second and prints what is new, until the user presses Ctrl-C.
fn follow_log(log: &PluginLog, mut seen: Vec<String>) {
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = log.tail(1000);
        for line in new_lines(&seen, &now) {
            println!("{line}");
        }
        seen = now;
    }
}

/// The lines of `now` that were not in `seen`. Between two reads the window of the last lines only moves
/// forward: some lines may drop off the front and new ones are added at the end.
fn new_lines<'a>(seen: &[String], now: &'a [String]) -> &'a [String] {
    (0..seen.len())
        .find(|&dropped| now.starts_with(&seen[dropped..]))
        .map_or(now, |dropped| &now[seen.len() - dropped..])
}

/// Registers a folder for development and shows its log, or removes it.
fn dev(paths: &Paths, dir: &Path, remove: bool) -> Result<()> {
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let file = paths.plugin_state_file();
    if remove {
        state::set_dev(&file, &dir, false)?;
        println!("{}", tf("plugin.devRemoved", &[("dir", &dir.display())]));
        return Ok(());
    }
    let checked = check(&dir, false);
    for problem in &checked.problems {
        println!("{}", line(problem));
    }
    let Some(manifest) = checked.manifest.as_ref().filter(|_| checked.ok()) else {
        return Err(Plain(t("plugin.checkFailed")).into());
    };
    node_notice(paths, manifest)?;
    state::set_dev(&file, &dir, true)?;
    println!("{}", tf("plugin.devAdded", &[("dir", &dir.display()), ("id", &manifest.id)]));
    let log = PluginLog::new(&paths.plugin_data().join(&manifest.id));
    follow_log(&log, log.tail(1000));
    Ok(())
}

/// The folder name, which is the plugin id when it is installed correctly.
fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

pub(crate) fn line(problem: &Problem) -> String {
    let severity = if problem.is_error() { t("plugin.error") } else { t("plugin.warning") };
    tf("plugin.problemLine", &[("severity", &severity), ("message", &problem.message())])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn follows_only_new_lines() {
        let seen = lines(&["a", "b", "c"]);
        assert_eq!(new_lines(&seen, &lines(&["a", "b", "c", "d", "e"])), lines(&["d", "e"]));
        assert_eq!(new_lines(&seen, &lines(&["a", "b", "c"])), Vec::<String>::new());
        // The oldest line fell out of the window.
        assert_eq!(new_lines(&seen, &lines(&["b", "c", "d"])), lines(&["d"]));
        // Repeated lines.
        assert_eq!(new_lines(&lines(&["x", "x"]), &lines(&["x", "x", "x"])), lines(&["x"]));
        assert_eq!(new_lines(&[], &lines(&["a"])), lines(&["a"]));
        // Nothing in common (the log was cleared): everything is new.
        assert_eq!(new_lines(&seen, &lines(&["z"])), lines(&["z"]));
    }
}

//! Plugin scaffolding, validation, consent and development commands. The desktop host watches
//! the saved plugin state and registered development folders.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use clap::Subcommand;
use duolo_core::{t, tf, Paths, UserError};
use duolo_plugin_api::{check, Execution, Problem};
use duolo_plugin_host::gate::describe;
use duolo_plugin_host::log::PluginLog;
use duolo_plugin_host::registry::Origin;
use duolo_plugin_host::{state, Consent, Plugin, Registry};

use crate::{pad, Plain};

#[derive(Debug, Subcommand)]
pub(crate) enum PluginCmd {
    New {
        id: String,
        #[arg(long, value_enum, default_value = "program")]
        template: Template,
        /// Create it in ~/DuoloProjects/Plugins and add it to Duolo as a project.
        #[arg(long)]
        project: bool,
    },
    Entry {
        dir: PathBuf,
        #[arg(long)]
        repo: Option<String>,
    },
    Ls,
    Search {
        query: Vec<String>,
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        json: bool,
    },
    Add {
        source: String,
        #[arg(short, long)]
        yes: bool,
    },
    Remove {
        id: String,
    },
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
        #[arg(required_unless_present = "remove_id")]
        dir: Option<PathBuf>,
        #[arg(long, requires = "dir")]
        remove: bool,
        /// Removes the development folders registered for this plugin id, even ones that were moved or deleted.
        #[arg(long, value_name = "ID", conflicts_with_all = ["dir", "remove"])]
        remove_id: Option<String>,
    },
}

pub(crate) fn help(cmd: clap::Command) -> clap::Command {
    let id = |c: clap::Command| c.mut_arg("id", |a| a.help(t("cli.help.pluginId")));
    cmd.about(t("cli.help.plugin"))
        .mut_subcommand("new", |c| {
            id(c.about(t("cli.help.pluginNew")))
                .mut_arg("template", |a| a.help(t("cli.help.pluginTemplate")))
                .mut_arg("project", |a| a.help(t("cli.help.pluginProject")))
        })
        .mut_subcommand("entry", |c| {
            c.about(t("cli.help.pluginEntry"))
                .mut_arg("dir", |a| a.help(t("cli.help.pluginDir")))
                .mut_arg("repo", |a| a.help(t("cli.help.pluginRepo")))
        })
        .mut_subcommand("ls", |c| c.about(t("cli.help.pluginLs")))
        .mut_subcommand("search", |c| {
            c.about(t("cli.help.pluginSearch"))
                .mut_arg("query", |a| a.help(t("cli.help.pluginQuery")))
                .mut_arg("refresh", |a| a.help(t("cli.help.pluginRefresh")))
                .mut_arg("json", |a| a.help(t("cli.help.json")))
        })
        .mut_subcommand("add", |c| {
            c.about(t("cli.help.pluginAdd"))
                .mut_arg("source", |a| a.help(t("cli.help.pluginSource")))
                .mut_arg("yes", |a| a.help(t("cli.help.pluginYes")))
        })
        .mut_subcommand("remove", |c| id(c.about(t("cli.help.pluginRemove"))))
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
                .mut_arg("remove_id", |a| a.help(t("cli.help.pluginDevRemoveId")))
        })
}

pub(crate) fn run(paths: &Paths, cwd: &Path, cmd: PluginCmd) -> Result<()> {
    match cmd {
        PluginCmd::New { id, template, project: false } => scaffold(cwd, &id, template).map(|_| ()),
        PluginCmd::New { id, template, project: true } => new_project(paths, &id, template),
        PluginCmd::Entry { dir, repo } => entry(&cwd.join(dir), repo),
        PluginCmd::Ls => {
            list(&Registry::load(paths, crate::builtins()));
            Ok(())
        }
        PluginCmd::Search { query, refresh, json } => search(paths, &query.join(" "), refresh, json),
        PluginCmd::Add { source, yes } => add(paths, cwd, &source, yes),
        PluginCmd::Remove { id } => {
            duolo_plugin_host::install::remove(paths, &id)?;
            println!("{}", tf("plugin.removedOk", &[("id", &id)]));
            Ok(())
        }
        PluginCmd::Check { dir } => check_one(&cwd.join(dir)),
        PluginCmd::Enable { id, yes } => enable(paths, &id, yes),
        PluginCmd::Disable { id } => {
            known(&Registry::load(paths, crate::builtins()), &id)?;
            state::set_enabled(&paths.plugin_state_file(), &id, false)?;
            println!("{}", tf("plugin.disabledOk", &[("id", &id)]));
            Ok(())
        }
        PluginCmd::Logs { id, follow } => logs(paths, &id, follow),
        PluginCmd::Dev { remove_id: Some(id), .. } => remove_dev_id(paths, &id),
        PluginCmd::Dev { dir, remove, .. } => dev(paths, &cwd.join(dir.unwrap_or_default()), remove),
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum Template {
    Data,
    Program,
}

/// `duolo plugin new --project`: the plugin in ~/DuoloProjects/Plugins, added to Duolo as a project, so Duolo Bot
/// can plan a task there. Not a git repository yet: the task then works in this folder itself, and the folder
/// `duolo plugin dev` loads stays when the task is archived (a worktree would not). Prints the folder and the
/// project id.
fn new_project(paths: &Paths, id: &str, template: Template) -> Result<()> {
    let parent = duolo_core::process::projects_dir().join("Plugins");
    std::fs::create_dir_all(&parent)?;
    let dir = scaffold(&parent, id, template)?;
    let mut engine = crate::open_engine(paths.clone())?;
    let project = engine.add_project(&dir)?;
    println!("{}", tf("plugin.projectCreated", &[("dir", &dir.display()), ("project", &project)]));
    Ok(())
}

/// `duolo plugin entry`: the catalog entry for this plugin at its current commit, to add to the catalog's
/// `index.json`. Warns on stderr when there are uncommitted changes or the commit isn't pushed.
fn entry(dir: &Path, repo: Option<String>) -> Result<()> {
    let checked = check(dir, false);
    let Some(manifest) = checked.manifest.as_ref().filter(|_| checked.ok()) else {
        for problem in &checked.problems {
            eprintln!("{}", line(problem));
        }
        return Err(Plain(t("plugin.checkFailed")).into());
    };
    let commit = duolo_git::head_commit(dir).map_err(|_| Plain(t("plugin.entryNoCommit")))?;
    let repo = repo.or_else(|| duolo_git::remote_url(dir, "origin")).ok_or_else(|| Plain(t("plugin.entryNoRepo")))?;
    if duolo_git::unmerged(dir, "HEAD").is_ok_and(|(_, files)| files > 0) {
        eprintln!("duolo: {}", t("plugin.entryUncommitted"));
    }
    if !duolo_git::pushed(dir, &commit) {
        eprintln!("duolo: {}", t("plugin.entryNotPushed"));
    }
    let locales = locale_codes(dir);
    let english = |text: &str| -> String {
        let Some(key) = duolo_plugin_api::manifest::text_key(text) else { return text.to_string() };
        read_locale(dir, "en").and_then(|c| c.get(key).cloned()).unwrap_or_else(|| text.to_string())
    };
    let description = manifest.description.as_deref().map(english).unwrap_or_default();
    let descriptions: serde_json::Map<String, serde_json::Value> = locales
        .iter()
        .filter(|code| code.as_str() != "en")
        .filter_map(|code| {
            let key = duolo_plugin_api::manifest::text_key(manifest.description.as_deref()?)?;
            let text = read_locale(dir, code)?.get(key)?.clone();
            Some((code.clone(), serde_json::Value::String(text)))
        })
        .collect();
    let mut entry = serde_json::json!({
        "id": manifest.id,
        "name": english(&manifest.name),
        "description": description,
        "version": manifest.version,
        "repo": repo,
        "rev": commit,
        "author": "",
        "tags": [],
        "execution": manifest.execution.name(),
        "capabilities": manifest.capabilities.iter().map(duolo_plugin_api::Capability::name).collect::<Vec<_>>(),
    });
    if !descriptions.is_empty() {
        entry["descriptions"] = serde_json::Value::Object(descriptions);
    }
    println!("{}", serde_json::to_string_pretty(&entry)?);
    Ok(())
}

fn locale_codes(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir.join("locales")).into_iter().flatten().flatten();
    let mut codes: Vec<String> =
        entries.filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().into_owned())).collect();
    codes.sort();
    codes
}

fn read_locale(dir: &Path, code: &str) -> Option<std::collections::BTreeMap<String, String>> {
    let text = std::fs::read_to_string(dir.join("locales").join(format!("{code}.json"))).ok()?;
    serde_json::from_str(&text).ok()
}

/// Creates the plugin folder `<cwd>/<id>` from a template and checks it. Returns the folder.
fn scaffold(cwd: &Path, id: &str, template: Template) -> Result<PathBuf> {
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
    // How to build it, for whichever agent works here (Codex reads AGENTS.md, Claude CLAUDE.md).
    std::fs::write(dir.join("AGENTS.md"), include_str!("../../../sdk/templates/AGENTS.md"))?;
    std::fs::write(dir.join("CLAUDE.md"), include_str!("../../../sdk/templates/CLAUDE.md"))?;
    check_one(&dir)?;
    Ok(dir)
}

fn list(registry: &Registry) {
    let width = registry.iter().map(|p| p.id().len()).max().unwrap_or(0) + 2;
    for plugin in registry.iter() {
        let (version, execution) =
            plugin.manifest.as_ref().map(|m| (m.version.as_str(), m.execution.name())).unwrap_or(("-", "-"));
        let origin = t(match plugin.origin {
            Origin::Builtin => "plugin.origin.builtin",
            Origin::User => "plugin.origin.user",
            Origin::Dev => "plugin.origin.dev",
        });
        let status = if !plugin.problems.is_empty() {
            tf("plugin.statusProblems", &[("count", &plugin.problems.len())])
        } else if registry.enabled(plugin) {
            t("plugin.statusOk")
        } else {
            t("plugin.statusOff")
        };
        println!("{}{}{}{origin}  {status}", pad(&plugin.id(), width), pad(version, 10), pad(execution, 9));
        for problem in &plugin.problems {
            println!("  {}", line(problem));
        }
    }
}

/// The catalogs set in settings, fetched when stale (or `refresh`); ones that can't be fetched are reported on
/// stderr and their cached copy is used.
pub(crate) fn catalogs(paths: &Paths, refresh: bool) -> duolo_plugin_host::catalog::Catalogs {
    let loaded = duolo_plugin_host::catalog::from_settings(paths, refresh);
    for (url, err) in &loaded.errors {
        eprintln!("duolo: {}", UserError::CatalogUnavailable { detail: format!("{url}: {err}") }.localized());
    }
    loaded
}

fn search(paths: &Paths, query: &str, refresh: bool, json: bool) -> Result<()> {
    let loaded = catalogs(paths, refresh);
    let registry = Registry::load(paths, crate::builtins());
    let found = loaded.search(query);
    if json {
        let list: Vec<serde_json::Value> = found
            .iter()
            .map(|l| {
                let e = &l.entry;
                serde_json::json!({
                    "id": e.id, "name": e.name, "description": e.localized_description(), "version": e.version,
                    "author": e.author, "tags": e.tags, "capabilities": e.capabilities, "repo": e.repo,
                    "installed": registry.get(&e.id).is_some(),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    if found.is_empty() {
        let empty = loaded.entries.is_empty() && loaded.errors.is_empty();
        println!("{}", t(if empty { "plugin.catalogEmpty" } else { "plugin.searchNone" }));
        return Ok(());
    }
    let width = found.iter().map(|l| l.entry.id.len()).max().unwrap_or(0) + 2;
    for listed in found {
        let e = &listed.entry;
        let mark = if registry.get(&e.id).is_some() { format!("  ({})", t("plugin.installed")) } else { String::new() };
        println!("{}{}{mark}", pad(&e.id, width), e.name);
        if !e.localized_description().is_empty() {
            println!("{}{}", pad("", width), e.localized_description());
        }
    }
    Ok(())
}

/// `duolo plugin add`: a folder, a git URL (`url#rev`), or the id of a catalog plugin. A plugin that runs code
/// is then offered to turn on, which shows what it asks for, as `enable` does.
fn add(paths: &Paths, cwd: &Path, source: &str, yes: bool) -> Result<()> {
    let folder = cwd.join(source);
    let installed = if folder.is_dir() {
        duolo_plugin_host::install::install(paths, &folder.to_string_lossy(), None, None)?
    } else if duolo_plugin_api::manifest::valid_plugin_id(source) && !source.contains('/') {
        duolo_plugin_host::catalog::install(paths, &catalogs(paths, false), source)?
    } else {
        let (url, rev) = duolo_plugin_host::install::parse_location(source);
        duolo_plugin_host::install::install(paths, url, rev, None)?
    };
    let key = if installed.replaced { "plugin.updatedOk" } else { "plugin.addedOk" };
    println!("{}", tf(key, &[("name", &installed.name), ("id", &installed.id), ("version", &installed.version)]));
    if !installed.needs_consent {
        return Ok(());
    }
    if yes || std::io::stdin().is_terminal() {
        enable(paths, &installed.id, yes)
    } else {
        println!("{}", tf("plugin.addedOff", &[("id", &installed.id)]));
        Ok(())
    }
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
    let registry = Registry::load(paths, crate::builtins());
    let plugin = known(&registry, id)?;
    let manifest = plugin.manifest.as_ref().ok_or_else(|| UserError::PluginUnavailable { plugin: id.into() })?;
    node_notice(paths, manifest)?;
    if needs_agreement(registry.consent(plugin)) && manifest.execution != Execution::Data {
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

/// Whether turning a plugin on must first ask the user. One they already agreed to (and that asks for nothing
/// new since) is just turned on.
fn needs_agreement(consent: Consent) -> bool {
    matches!(consent, Consent::Needed | Consent::Changed)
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
    let log =
        PluginLog::for_id(&paths.plugin_data(), id).ok_or_else(|| Plain(tf("pluginCheck.idFormat", &[("id", &id)])))?;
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
    let file = paths.plugin_state_file();
    if remove {
        for candidate in registered_forms(dir) {
            if state::set_dev(&file, &candidate, false)? {
                println!("{}", tf("plugin.devRemoved", &[("dir", &candidate.display())]));
                return Ok(());
            }
        }
        return Err(Plain(tf("plugin.devNotRegistered", &[("dir", &dir.display())])).into());
    }
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let checked = check(&dir, false);
    for problem in &checked.problems {
        println!("{}", line(problem));
    }
    let Some(manifest) = checked.manifest.as_ref().filter(|_| checked.ok()) else {
        return Err(Plain(t("plugin.checkFailed")).into());
    };
    node_notice(paths, manifest)?;
    state::set_dev(&file, &dir, true)?;
    // Following the log only makes sense for someone watching; an agent running this gets its answer and goes on.
    if std::io::stdout().is_terminal() {
        println!("{}", tf("plugin.devAdded", &[("dir", &dir.display()), ("id", &manifest.id)]));
        let log = PluginLog::new(&paths.plugin_data().join(&manifest.id));
        follow_log(&log, log.tail(1000));
    } else {
        println!("{}", tf("plugin.devLogsHint", &[("dir", &dir.display()), ("id", &manifest.id)]));
    }
    Ok(())
}

/// The ways `dir` may have been saved when it was registered: canonicalized then. A folder that has since been
/// moved or deleted cannot be canonicalized, so its parent is, with the folder name joined back on.
fn registered_forms(dir: &Path) -> Vec<PathBuf> {
    if let Ok(canonical) = dir.canonicalize() {
        return vec![canonical];
    }
    let mut forms = vec![dir.to_path_buf()];
    if let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) {
        if let Ok(parent) = parent.canonicalize() {
            forms.push(parent.join(name));
        }
    }
    forms.dedup();
    forms
}

/// Removes every development folder registered for plugin `id`. A folder whose manifest cannot be read (moved,
/// deleted, broken) goes by its folder name, as `duolo plugin ls` shows it.
fn remove_dev_id(paths: &Paths, id: &str) -> Result<()> {
    let removed = state::PluginState::update(&paths.plugin_state_file(), |s| {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut s.dev).into_iter().partition(|d| dev_id(d) == id);
        s.dev = kept;
        gone
    })?;
    if removed.is_empty() {
        return Err(Plain(tf("plugin.devIdNotRegistered", &[("id", &id)])).into());
    }
    for dir in removed {
        println!("{}", tf("plugin.devRemoved", &[("dir", &dir.display())]));
    }
    Ok(())
}

fn dev_id(dir: &Path) -> String {
    check(dir, false)
        .manifest
        .map(|m| m.id)
        .unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

pub(crate) fn line(problem: &Problem) -> String {
    let severity = if problem.is_error() { t("plugin.error") } else { t("plugin.warning") };
    tf("plugin.problemLine", &[("severity", &severity), ("message", &problem.message())])
}

/// What a plugin host needs from its surroundings, for the command line: plugins asked for something here
/// get nothing (the command line shows no overview and runs no plugin commands).
pub(crate) struct CliDesk;

impl duolo_plugin_host::Desk for CliDesk {
    fn overview(&self) -> duolo_core::wire::Overview {
        duolo_core::wire::Overview::default()
    }
    fn events_since(&self, _: duolo_core::TaskId, _: u64) -> Vec<duolo_core::TaskEvent> {
        Vec::new()
    }
    fn execute(&self, _: &str, _: duolo_core::Command) -> duolo_core::CommandResult {
        duolo_core::CommandResult { ok: false, task: None, error: Some("unavailable".into()) }
    }
    fn notify(&self, _: &str, _: &str, _: Option<duolo_core::TaskId>) {}
}

/// A new task's request from the plugin offering task sources (`duolo new --issue`): a host just for this,
/// running the built-in plugins in this process, without schedules.
pub(crate) fn fetch_from_task_source(
    paths: &Paths,
    repo: &Path,
    input: &str,
    note: &str,
) -> Result<duolo_plugin_api::protocol::SourceDraft> {
    use duolo_plugin_api::protocol::task_source;
    let options = duolo_plugin_host::HostOptions {
        schedules: false,
        natives: duolo_builtins::natives(),
        builtins: crate::builtins().clone(),
        ..Default::default()
    };
    let host = duolo_plugin_host::Host::start(paths.clone(), std::sync::Arc::new(CliDesk), options);
    let args = vec![repo.display().to_string(), input.into(), note.into()];
    let answer = host.task_source(task_source::FETCH, args);
    host.shutdown();
    Ok(serde_json::from_value(answer.map_err(|e| e.into_user_error())?)?)
}

/// Suggests a git branch name for `prompt` using the active naming-provider plugin (`naming_providers`) and this host's
/// tenant-isolated quick AI agent (`Engine::quick_agent`), without schedules or desktop UI dependencies.
pub(crate) fn suggest_branch(host: &duolo_host::HostState, prompt: &str) -> Option<String> {
    struct AgentDesk(duolo_core::process::OneShot);

    impl duolo_plugin_host::Desk for AgentDesk {
        fn overview(&self) -> duolo_core::wire::Overview {
            duolo_core::wire::Overview::default()
        }
        fn events_since(&self, _: duolo_core::TaskId, _: u64) -> Vec<duolo_core::TaskEvent> {
            Vec::new()
        }
        fn execute(&self, _: &str, _: duolo_core::Command) -> duolo_core::CommandResult {
            duolo_core::CommandResult { ok: false, task: None, error: Some("unavailable".into()) }
        }
        fn notify(&self, _: &str, _: &str, _: Option<duolo_core::TaskId>) {}
        fn ask_agent(&self, prompt: &str) -> std::result::Result<String, String> {
            use duolo_core::process::{output_within, Prompted};
            let asked = Prompted::new(&self.0, Some(prompt)).ok_or("the agent takes no prompt")?;
            let (status, out) = output_within(asked, Duration::from_secs(25)).map_err(|e| e.to_string())?;
            if status.success() {
                Ok(out)
            } else {
                Err(format!("the agent exited with {status}"))
            }
        }
    }

    let (paths, quick) = {
        let engine = host.engine();
        (engine.paths().clone(), engine.quick_agent())
    };
    let quick = quick?;
    let options = duolo_plugin_host::HostOptions {
        schedules: false,
        natives: duolo_builtins::natives(),
        builtins: crate::builtins().clone(),
        ..Default::default()
    };
    let plugins = duolo_plugin_host::Host::start(paths, std::sync::Arc::new(AgentDesk(quick)), options);
    let branch = plugins.suggest_branch(prompt);
    plugins.shutdown();
    branch
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|s| s.to_string()).collect()
    }

    fn dev_dirs(paths: &Paths) -> Vec<PathBuf> {
        state::PluginState::load(&paths.plugin_state_file()).dev
    }

    /// A plugin the user already agreed to is turned on without asking again (no terminal needed).
    #[test]
    fn enabling_a_consented_plugin_does_not_ask_again() {
        assert!(needs_agreement(Consent::Needed) && needs_agreement(Consent::Changed));
        assert!(!needs_agreement(Consent::Given) && !needs_agreement(Consent::NotNeeded));
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::at(home.path());
        std::fs::create_dir_all(paths.plugins()).unwrap();
        scaffold(&paths.plugins(), "acme.hello", Template::Program).unwrap();
        let registry = Registry::load(&paths, crate::builtins());
        let manifest = registry.get("acme.hello").unwrap().manifest.clone().unwrap();
        state::agree(&paths.plugin_state_file(), &manifest).unwrap();
        state::set_enabled(&paths.plugin_state_file(), "acme.hello", false).unwrap();
        enable(&paths, "acme.hello", false).unwrap();
        let registry = Registry::load(&paths, crate::builtins());
        assert!(registry.enabled(registry.get("acme.hello").unwrap()));
    }

    /// `--remove` finds a folder that was deleted after it was registered, and fails when nothing matches.
    #[test]
    fn removes_a_deleted_dev_folder_and_reports_an_unknown_one() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::at(home.path());
        let work = tempfile::tempdir().unwrap();
        let dir = work.path().join("acme.gone");
        std::fs::create_dir(&dir).unwrap();
        state::set_dev(&paths.plugin_state_file(), &dir.canonicalize().unwrap(), true).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        dev(&paths, &dir, true).expect("the deleted folder is found");
        assert!(dev_dirs(&paths).is_empty());
        let err = dev(&paths, &work.path().join("never"), true).unwrap_err();
        assert!(err.downcast_ref::<Plain>().is_some(), "{err:#}");
    }

    /// `--remove-id` removes a stale entry by the id `duolo plugin ls` shows (the folder name when the manifest
    /// is gone), and fails when no folder has that id.
    #[test]
    fn removes_dev_folders_by_id() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::at(home.path());
        let work = tempfile::tempdir().unwrap();
        let file = paths.plugin_state_file();
        state::set_dev(&file, &work.path().join("moved-away"), true).unwrap();
        scaffold(work.path(), "acme.live", Template::Data).unwrap();
        state::set_dev(&file, &work.path().join("acme.live"), true).unwrap();
        remove_dev_id(&paths, "moved-away").unwrap();
        assert_eq!(dev_dirs(&paths), [work.path().join("acme.live")]);
        remove_dev_id(&paths, "acme.live").unwrap();
        assert!(dev_dirs(&paths).is_empty());
        assert!(remove_dev_id(&paths, "acme.live").is_err());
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

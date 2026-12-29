//! What one-click install checks around a plugin's install command (docs/design/agent-auto-setup.md): the Node an
//! npm package needs, and why an install failed, to say so plainly. Duolo installs no Node of its own (neither do Orca
//! and T3 Code): the user installs it. Nothing here knows any agent: it reads the plugin's `[install]` command and
//! npm's answers.
//!
//! The network calls take a few seconds: never while holding the engine's lock.

use std::path::Path;
use std::time::Duration;

use duolo_agent::{NeedSpec, Registry};
use duolo_core::process::{self, output_within, OneShot, Prompted};
use duolo_core::text::{is_older, satisfies, version_in};
use duolo_core::AgentKind;

/// npm's registry, and a mirror asked when it can't be reached.
const NPM_REGISTRY: &str = "https://registry.npmjs.org";
const NPM_MIRROR: &str = "https://registry.npmmirror.com";
const TIMEOUT: Duration = Duration::from_secs(8);

/// An install command that is only `npm install -g <packages>`: Duolo can ask npm which Node they need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmInstall {
    /// As written, `@scope/name@tag` included.
    pub packages: Vec<String>,
}

/// Reads `npm install -g …` (or `npm i -g`); None for anything else, or a line that runs more than npm.
pub fn npm_install(command: &str) -> Option<NpmInstall> {
    if command.contains(['|', '&', ';', '>', '<', '`', '$']) {
        return None;
    }
    let mut words = command.split_whitespace();
    if words.next()? != "npm" || !matches!(words.next()?, "install" | "i" | "add") {
        return None;
    }
    let (mut packages, mut global) = (Vec::new(), false);
    while let Some(word) = words.next() {
        match word {
            "-g" | "--global" => global = true,
            // npm's options that take the next word as their value.
            "--prefix" | "--registry" | "--tag" | "--cache" | "--userconfig" | "--allow-scripts" | "-C" => {
                words.next()?;
            }
            _ if word.starts_with('-') => {}
            _ => packages.push(word.to_string()),
        }
    }
    (global && !packages.is_empty()).then_some(NpmInstall { packages })
}

/// `@scope/name@tag` → (`@scope/name`, `tag`); the tag is `latest` when none is given.
fn name_and_tag(package: &str) -> (&str, &str) {
    let at = package.char_indices().skip(1).find(|(_, c)| *c == '@').map(|(i, _)| i);
    match at {
        Some(i) => (&package[..i], &package[i + 1..]),
        None => (package, "latest"),
    }
}

/// The Node each package asks for (`engines.node` of the version that would be installed): `(package, range)`, only
/// for those that say. Packages npm can't be asked about are left out.
pub fn node_ranges(packages: &[String]) -> Vec<(String, String)> {
    std::thread::scope(|scope| {
        let jobs: Vec<_> = packages.iter().map(|p| (p, scope.spawn(move || engines_node(p)))).collect();
        jobs.into_iter().filter_map(|(p, job)| Some((p.clone(), job.join().ok()??))).collect()
    })
}

fn engines_node(package: &str) -> Option<String> {
    let (name, tag) = name_and_tag(package);
    let manifest = npm_manifest(name, tag)?;
    Some(manifest.pointer("/engines/node").and_then(|v| v.as_str()).unwrap_or("*").trim().to_string())
}

/// What npm knows of a package's version (its `package.json`); None when neither registry answers for it.
fn npm_manifest(name: &str, tag: &str) -> Option<serde_json::Value> {
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).user_agent("duolo").build().into();
    [NPM_REGISTRY, NPM_MIRROR].iter().find_map(|registry| {
        let mut response = agent.get(&format!("{registry}/{name}/{tag}")).call().ok()?;
        response.body_mut().read_json().ok()
    })
}

/// `agents`, with `kind`'s install command naming the version its other package supports (`[install].matching`). As it
/// was when the agent has no such pair, the user wrote another command, or npm can't tell.
pub fn matched(agents: Registry, kind: &AgentKind) -> Registry {
    match agents.get(kind).ok().and_then(matched_command) {
        Some(command) => agents.installing_with(kind, command),
        None => agents,
    }
}

fn matched_command(plugin: &duolo_agent::Plugin) -> Option<String> {
    let spec = plugin.matching()?;
    let command = plugin.install_runnable()?;
    // Nothing to ask npm for when the command doesn't install it.
    with_version(command, &spec.package, "latest")?;
    let version = |manifest: serde_json::Value| Some(manifest.get("version")?.as_str()?.to_string());
    let (with, latest) = std::thread::scope(|scope| {
        let with = scope.spawn(|| npm_manifest(&spec.with, "latest"));
        let latest = npm_manifest(&spec.package, "latest").and_then(version);
        (with.join().ok().flatten(), latest)
    });
    let with = with?;
    let peer = spec.peer.as_deref().unwrap_or(&spec.package);
    let range = with.get("peerDependencies")?.get(peer)?.as_str()?;
    let newest = newest_declared(range, &latest?)?;
    npm_manifest(&spec.package, &newest)?;
    with_version(command, &spec.package, &newest)
}

/// Another command an agent needs, on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tool {
    /// There, and recent enough as far as it says.
    Met,
    Missing,
    TooOld,
}

/// Looks for the commands `kind` needs besides its own (`[install].needs`): each with how it was found. Runs them.
pub fn tools(agents: &Registry, kind: &AgentKind) -> Vec<(NeedSpec, Tool)> {
    let needs = agents.get(kind).map(|plugin| plugin.needs().to_vec()).unwrap_or_default();
    let found = |need: NeedSpec| {
        let tool = match (process::find(&need.command), &need.minimum_version) {
            (None, _) => Tool::Missing,
            (Some(path), Some(min)) if version_of(&path).is_some_and(|version| is_older(&version, min)) => Tool::TooOld,
            _ => Tool::Met,
        };
        (need, tool)
    };
    needs.into_iter().map(found).collect()
}

/// `agents`, with `kind`'s install command also installing `packages`.
pub fn with_packages(agents: Registry, kind: &AgentKind, packages: &[&str]) -> Registry {
    let command = agents.get(kind).ok().and_then(|plugin| plugin.install_runnable()).map(str::to_string);
    match command.filter(|command| !packages.is_empty() && npm_install(command).is_some()) {
        Some(command) => agents.installing_with(kind, format!("{command} {}", packages.join(" "))),
        None => agents,
    }
}

/// `command` with `package` at `version`; None when it doesn't install that package.
fn with_version(command: &str, package: &str, version: &str) -> Option<String> {
    let mut found = false;
    let words: Vec<String> = command
        .split(' ')
        .map(|word| {
            if word.is_empty() || name_and_tag(word).0 != package {
                return word.to_string();
            }
            found = true;
            format!("{package}@{version}")
        })
        .collect();
    found.then(|| words.join(" "))
}

/// The newest version `range` declares support for, `latest` at most: `latest` itself when a range such as `^1.2`
/// takes it, else the newest of the versions it lists one by one (`0.3.0-rc.5 || 0.4.0-rc.1`), as packages do for
/// pre-releases: a range takes one only when it names an earlier pre-release of the same version (`^0.4.0-rc.1`).
fn newest_declared(range: &str, latest: &str) -> Option<String> {
    let top = release(latest)?;
    let (listed, ranges): (Vec<&str>, Vec<&str>) =
        range.split("||").map(str::trim).filter(|set| !set.is_empty()).partition(|set| release(set).is_some());
    let named = |set: &str| {
        let words = set.split_whitespace().map(|w| w.trim_start_matches(['^', '~', '>', '=', '<', 'v']));
        words.filter_map(release).any(|v| v.0 == top.0 && !v.1.is_empty() && newer(&v, &top).is_le())
    };
    if ranges.iter().any(|set| satisfies(latest, set) && (top.1.is_empty() || named(set))) {
        return Some(latest.to_string());
    }
    let listed = listed.into_iter().filter_map(|v| Some((release(v)?, v)));
    listed.filter(|(v, _)| newer(v, &top).is_le()).max_by(|(a, _), (b, _)| newer(a, b)).map(|(_, v)| v.to_string())
}

/// A full version as npm orders them: its three numbers and its pre-release parts. None for anything else.
fn release(version: &str) -> Option<([u64; 3], Vec<&str>)> {
    let version = version.split('+').next()?;
    let (numbers, pre) = version.split_once('-').map_or((version, None), |(numbers, pre)| (numbers, Some(pre)));
    let numbers: Vec<u64> = numbers.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    Some((numbers.try_into().ok()?, pre.map(|pre| pre.split('.').collect()).unwrap_or_default()))
}

fn newer(a: &([u64; 3], Vec<&str>), b: &([u64; 3], Vec<&str>)) -> std::cmp::Ordering {
    // Numbers before words, by value; words by their letters.
    let part = |p: &&str| p.parse::<u64>().map_or((1, 0, p.to_string()), |n| (0, n, String::new()));
    let parts = |v: &[&str]| v.iter().map(part).collect::<Vec<_>>();
    // A release comes after its own pre-releases.
    (a.0, a.1.is_empty(), parts(&a.1)).cmp(&(b.0, b.1.is_empty(), parts(&b.1)))
}

/// Whether the user's Node can install and run the packages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeNeed {
    Met,
    /// No `node` (or `npm`) found.
    Missing {
        need: String,
    },
    TooOld {
        have: String,
        need: String,
    },
}

/// The ranges, each once, to show the user (`^24.22.3 || >=26.13.1, >=20`).
fn joined(ranges: &[(String, String)]) -> String {
    let mut needs: Vec<&str> = Vec::new();
    for (_, range) in ranges {
        if range != "*" && !range.is_empty() && !needs.contains(&range.as_str()) {
            needs.push(range);
        }
    }
    needs.join(", ")
}

/// Compares the user's Node (`have`, None when there is none) with what the packages ask for.
pub fn node_need(have: Option<&str>, ranges: &[(String, String)]) -> NodeNeed {
    let need = joined(ranges);
    match have {
        None => NodeNeed::Missing { need },
        Some(have) if ranges.iter().any(|(_, range)| !satisfies(have, range)) => {
            NodeNeed::TooOld { have: have.to_string(), need }
        }
        Some(_) => NodeNeed::Met,
    }
}

/// The user's Node version, asked now (not from the cache: they may just have upgraded); None without node and npm.
pub fn user_node() -> Option<String> {
    process::find("npm")?;
    version_of(&process::find("node")?)
}

fn version_of(program: &Path) -> Option<String> {
    let prompted = Prompted::new(&OneShot::from(vec![program.display().to_string(), "--version".into()]), None)?;
    let (status, out) = output_within(prompted, TIMEOUT).ok()?;
    status.success().then(|| version_in(&out)).flatten()
}

/// Why an install failed, read from what it printed, to tell the user in plain words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// No `npm` or `node`.
    NodeMissing,
    /// npm found no version for this Node (`ETARGET`, `EBADENGINE`), or the package refused it.
    NodeTooOld,
    /// The global folder needs an administrator (`EACCES`).
    Permission,
    /// npm's registry or the download couldn't be reached.
    Network,
}

/// Recognizes the failures of common tools (npm, node, curl, PowerShell), never of a particular agent.
pub fn diagnose(output: &str) -> Option<Cause> {
    // npm's warnings (`npm warn EBADENGINE` about a dependency) don't make an install fail: only its errors tell why.
    let text: String = output
        .to_ascii_lowercase()
        .lines()
        .filter(|line| !line.trim_start().starts_with("npm warn"))
        .collect::<Vec<_>>()
        .join("\n");
    let any = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
    if any(&[
        "npm: command not found",
        "command not found: npm",
        "npm: not found",
        "'npm' is not recognized",
        "term 'npm' is not recognized",
        "node: command not found",
        "command not found: node",
        "env: node: no such file",
        "env: 'node': no such file",
        "'node' is not recognized",
    ]) {
        return Some(Cause::NodeMissing);
    }
    if any(&["code etarget", "code ebadengine", "unsupported engine", "notsup unsupported engine"]) {
        return Some(Cause::NodeTooOld);
    }
    if any(&["code eacces", "eacces: permission denied", "error: eacces"]) {
        return Some(Cause::Permission);
    }
    if any(&[
        "code etimedout",
        "code econnreset",
        "code enotfound",
        "code econnrefused",
        "code eai_again",
        "network request failed",
        "socket hang up",
        "could not resolve host",
        "curl: (6)",
        "curl: (7)",
        "curl: (28)",
        "curl: (35)",
        "unable to connect to the remote server",
        "the remote name could not be resolved",
        "the operation has timed out",
    ]) {
        return Some(Cause::Network);
    }
    None
}

/// What a terminal printed, as text: escape sequences (colors, cursor moves, titles) taken out, `\r\n` as `\n`.
pub fn plain_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI: parameters, then one final character from @ to ~.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC: up to BEL or ESC \.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => out.push('\n'),
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// The last `lines` lines of `text` that aren't blank, at most `chars` characters in all.
pub fn last_lines(text: &str, lines: usize, chars: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut count = 0;
    for line in all.iter().rev().take(lines) {
        count += line.chars().count() + 1;
        if count > chars {
            // A line longer than all of it: its end.
            if kept.is_empty() {
                let skip = line.chars().count().saturating_sub(chars);
                return line.chars().skip(skip).collect();
            }
            break;
        }
        kept.push(line);
    }
    kept.reverse();
    kept.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_npm_install_commands_only() {
        let dsh = npm_install(
            "npm install -g --allow-scripts=@deepseek-ai/dsh-subprocess-local,koffi @deepseek-ai/dsh @deepseek-harness-tui/dsh-tui",
        )
        .unwrap();
        assert_eq!(dsh.packages, ["@deepseek-ai/dsh", "@deepseek-harness-tui/dsh-tui"]);
        assert_eq!(npm_install("npm i -g openclaw@latest").unwrap().packages, ["openclaw@latest"]);
        let spaced = npm_install("npm install -g --registry https://r.test x").unwrap();
        assert_eq!(spaced.packages, ["x"], "an option's value isn't a package");
        assert_eq!(npm_install("npm install cline"), None, "not global");
        assert_eq!(npm_install("curl -fsSL https://x.dev/install.sh | bash"), None);
        assert_eq!(npm_install("npm install -g a && rm -rf b"), None);
        assert_eq!(name_and_tag("@scope/name@next"), ("@scope/name", "next"));
        assert_eq!(name_and_tag("@scope/name"), ("@scope/name", "latest"));
        assert_eq!(name_and_tag("openclaw@2.1.0"), ("openclaw", "2.1.0"));
        assert_eq!(name_and_tag("@deepseek-ai/dsh@0.3.0-rc.2"), ("@deepseek-ai/dsh", "0.3.0-rc.2"));
    }

    #[test]
    fn the_newest_version_declared_up_to_latest() {
        // As dsh-TUI 0.22.2 lists them.
        let listed = "^0.1.0-rc.6 || 0.3.0-alpha.1 || 0.3.0-rc.2 || 0.3.0-rc.5 || 0.4.0-rc.1 || 0.4.0-rc.2";
        let newest = |range, latest| newest_declared(range, latest);
        assert_eq!(newest(listed, "0.4.0-rc.1").as_deref(), Some("0.4.0-rc.1"), "not the one ahead of latest");
        assert_eq!(newest(listed, "0.4.0-rc.10").as_deref(), Some("0.4.0-rc.2"), "latest isn't supported yet");
        assert_eq!(newest(listed, "0.4.0").as_deref(), Some("0.4.0-rc.2"));
        assert_eq!(newest(listed, "0.3.0-rc.1").as_deref(), Some("0.3.0-alpha.1"));
        assert_eq!(newest("^1.2.0 || 1.0.0", "1.4.1").as_deref(), Some("1.4.1"));
        assert_eq!(newest("^1.2.0 || 1.0.0", "2.0.0").as_deref(), Some("1.0.0"));
        assert_eq!(newest("^1.2.0", "2.0.0"), None);
        // Pre-releases in a range, as npm takes them.
        assert_eq!(newest("0.4.0-rc.2 || ^0.5.0-rc.1", "0.5.0-rc.3").as_deref(), Some("0.5.0-rc.3"));
        assert_eq!(newest("0.4.0-rc.2 || ^0.5.0-rc.4", "0.5.0-rc.3").as_deref(), Some("0.4.0-rc.2"));
        assert_eq!(newest("0.4.0-rc.2 || ^0.5.0-rc.1", "0.5.1-rc.1").as_deref(), Some("0.4.0-rc.2"));
        assert_eq!(newest(">=0.5.0-rc.1 <0.6.0", "0.5.0-rc.3").as_deref(), Some("0.5.0-rc.3"));
        assert_eq!(newest(listed, "nightly"), None);
    }

    /// Only a command that isn't there is installed along; one of the user's own is left as it is.
    #[cfg(unix)]
    #[test]
    fn installs_the_commands_an_agent_needs_along_with_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("tool");
        let folder = dir.path().join("agents/toy");
        std::fs::create_dir_all(&folder).unwrap();
        let text = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"toy\"\n[install]\n\
             default = \"npm install -g toy\"\n\
             needs = [{{ command = {:?}, package = \"tool@latest-11\", minimum_version = \"10.0.0\" }}]\n",
            tool.display().to_string()
        );
        std::fs::write(folder.join("agent.toml"), text).unwrap();
        let (agents, problems) = Registry::load(&duolo_core::Config::default(), &dir.path().join("agents"));
        assert!(problems.is_empty(), "{problems:?}");
        let kind = AgentKind("toy".into());
        let found = || tools(&agents, &kind).remove(0).1;
        assert_eq!(found(), Tool::Missing);
        for (script, is) in [("echo 9.15.9", Tool::TooOld), ("echo 10.0.0", Tool::Met), ("exit 1", Tool::Met)] {
            let _ = std::fs::remove_file(&tool);
            std::fs::write(&tool, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(found(), is, "{script}");
        }
        let command = |packages: &[&str]| {
            let agents = with_packages(agents.clone(), &kind, packages);
            agents.get(&kind).unwrap().install().to_string()
        };
        assert_eq!(command(&["tool@latest-11"]), "npm install -g toy tool@latest-11");
        assert_eq!(command(&[]), "npm install -g toy");
    }

    /// `needs` works through the install command: it has to be npm's.
    #[test]
    fn built_in_needs_are_installed_by_npm() {
        for plugin in Registry::builtin().iter().filter(|plugin| !plugin.needs().is_empty()) {
            assert!(npm_install(plugin.install()).is_some(), "{}", plugin.id());
        }
    }

    #[test]
    fn puts_a_version_into_an_install_command() {
        let command = "npm install -g --allow-scripts=@x/cli-sub,koffi @x/cli@1.0.0-rc.1 @y/cli-tui";
        assert_eq!(
            with_version(command, "@x/cli", "1.1.0").as_deref(),
            Some("npm install -g --allow-scripts=@x/cli-sub,koffi @x/cli@1.1.0 @y/cli-tui")
        );
        assert_eq!(with_version("npm i -g @y/cli-tui", "@x/cli", "1.1.0"), None);
        // Every built-in pair is in its own command.
        for plugin in Registry::builtin().iter() {
            let Some(spec) = plugin.matching() else { continue };
            for package in [&spec.package, &spec.with] {
                assert!(with_version(plugin.install(), package, "1.0.0").is_some(), "{}: {package}", plugin.id());
            }
        }
    }

    #[test]
    #[ignore = "asks npm's registry"]
    fn matches_dsh_with_what_dsh_tui_supports() {
        let agents = matched(Registry::builtin(), &AgentKind("dsh".into()));
        let command = agents.get(&AgentKind("dsh".into())).unwrap().install().to_string();
        let packages = npm_install(&command).unwrap().packages;
        println!("{command}");
        assert!(npm_manifest("@deepseek-ai/dsh", name_and_tag(&packages[0]).1).is_some());
    }

    #[test]
    fn terminal_output_as_text() {
        let raw = b"\x1b]0;title\x07\x1b[31mnpm error\x1b[0m code ETARGET\r\n\x1b[2Knext\rover\r\n";
        assert_eq!(plain_text(raw), "npm error code ETARGET\nnext\nover\n");
        assert_eq!(last_lines("a\n\nb\nc\n", 2, 100), "b\nc");
        assert_eq!(last_lines("aaaa\nbb\ncc\n", 10, 6), "bb\ncc", "whole lines within the characters");
        assert_eq!(last_lines("abcdefgh", 10, 3), "fgh");
    }

    #[test]
    #[ignore = "asks npm's registry"]
    fn asks_npm_which_node_packages_need() {
        let dsh = npm_install("npm install -g @deepseek-ai/dsh @deepseek-harness-tui/dsh-tui").unwrap();
        let ranges = node_ranges(&dsh.packages);
        assert_eq!(ranges.len(), 2, "{ranges:?}");
        assert!(matches!(node_need(Some("22.12.0"), &ranges), NodeNeed::TooOld { .. }));
    }

    #[test]
    fn compares_the_users_node_with_what_packages_need() {
        let ranges = vec![
            ("@deepseek-ai/dsh".to_string(), "^24.22.3 || >=26.13.1".to_string()),
            ("@deepseek-harness-tui/dsh-tui".to_string(), "^22.19 || >=24".to_string()),
        ];
        let need = "^24.22.3 || >=26.13.1, ^22.19 || >=24".to_string();
        assert_eq!(
            node_need(Some("22.12.0"), &ranges),
            NodeNeed::TooOld { have: "22.12.0".into(), need: need.clone() }
        );
        assert_eq!(node_need(None, &ranges), NodeNeed::Missing { need });
        assert_eq!(node_need(Some("24.24.0"), &ranges), NodeNeed::Met);
        assert_eq!(node_need(Some("1.0.0"), &[]), NodeNeed::Met, "no package says");
        let same = [("a", ">=20"), ("b", ">=22"), ("c", ">=20")].map(|(p, r)| (p.to_string(), r.to_string()));
        assert_eq!(node_need(None, &same), NodeNeed::Missing { need: ">=20, >=22".into() }, "each range once");
    }

    #[test]
    fn recognizes_common_failures() {
        let etarget = "npm error code ETARGET\nnpm error notarget No matching version found for @deepseek-ai/dsh@*.";
        assert_eq!(diagnose(etarget), Some(Cause::NodeTooOld));
        assert_eq!(diagnose("zsh:1: command not found: npm"), Some(Cause::NodeMissing));
        assert_eq!(
            diagnose("npm : The term 'npm' is not recognized as the name of a cmdlet, function, script file"),
            Some(Cause::NodeMissing)
        );
        assert_eq!(diagnose("env: node: No such file or directory"), Some(Cause::NodeMissing));
        assert_eq!(
            diagnose("npm error code EACCES\nnpm error syscall mkdir\nnpm error path /usr/local/lib/node_modules"),
            Some(Cause::Permission)
        );
        assert_eq!(diagnose("npm error code ECONNRESET\nnpm error network aborted"), Some(Cause::Network));
        // A dependency's engine warning isn't why it failed.
        let warned = "npm warn EBADENGINE Unsupported engine {\nnpm error code EACCES\nnpm error syscall mkdir";
        assert_eq!(diagnose(warned), Some(Cause::Permission));
        assert_eq!(diagnose("npm WARN EBADENGINE Unsupported engine {\nError: something else broke"), None);
        assert_eq!(diagnose("curl: (28) Failed to connect to claude.ai port 443"), Some(Cause::Network));
        assert_eq!(diagnose("Error: something else broke"), None);
    }
}

//! Update checks: Duolo itself (releases on GitHub) and the agents (their newest release on npm).
//! These go online for up to a few seconds: never call them while holding the engine lock.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use duolo_agent::Registry;
use duolo_core::text::is_older;
use duolo_core::AgentKind;
use serde::{Deserialize, Serialize};

/// Duolo 最新发布的版本。
const RELEASES: &str = "https://api.github.com/repos/OtterMind/duolo/releases/latest";
/// npm 上包的最新版本：`{registry}/{包名}/latest`。
const NPM: &str = "https://registry.npmjs.org";
const TIMEOUT: Duration = Duration::from_secs(8);

/// 发布了的版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// 下载页。
    pub url: String,
}

/// Duolo 有没有比 `current` 新的版本。还没发布过任何版本时是 `Ok(None)`；网络不通时是 `Err`。
pub fn duolo_update(current: &str) -> Result<Option<Release>> {
    #[derive(serde::Deserialize)]
    struct Latest {
        tag_name: String,
        html_url: String,
    }
    let latest: Latest = match agent().get(RELEASES).header("Accept", "application/vnd.github+json").call() {
        Ok(mut response) => response.body_mut().read_json().context("unexpected release response")?,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(err) => return Err(err).context("cannot check for updates"),
    };
    let version = latest.tag_name.trim_start_matches('v').to_string();
    Ok(is_older(current, &version).then_some(Release { version, url: latest.html_url }))
}

/// The newest release on npm of each installed agent whose plugin names its package (`[install].npm`), looked up
/// at once: every agent looked up, with None when npm didn't answer for it. A command a desktop app carries is updated
/// with the app, and one a package manager owns moves only to what that manager offers (`managed_install`), so both
/// are left out, as is one of which only the chat program is there: the package is its terminal interface. Err only when there was something to look up and none of it could be (offline).
pub fn agent_versions(agents: &Registry) -> Result<Vec<(AgentKind, Option<String>)>> {
    let packages: Vec<(AgentKind, String)> = agents
        .iter()
        .filter(|p| p.is_installed() && !p.chats_alone() && !p.runs_from_app() && !managed_install(p.command()))
        .filter_map(|p| Some((p.kind(), p.npm_package()?.to_string())))
        .collect();
    let looked_up: Vec<(AgentKind, Option<String>)> = std::thread::scope(|scope| {
        let jobs: Vec<_> =
            packages.iter().map(|(kind, package)| (kind, scope.spawn(move || npm_latest(package)))).collect();
        jobs.into_iter().map(|(kind, job)| (kind.clone(), job.join().ok().and_then(Result::ok))).collect()
    });
    anyhow::ensure!(
        packages.is_empty() || looked_up.iter().any(|(_, version)| version.is_some()),
        "cannot look up the agents' releases"
    );
    Ok(looked_up)
}

/// Where package managers keep what they install. Such an install moves only to the version its manager offers,
/// which can trail npm for days (Homebrew) or never move until the user changes a config (Nix, mise, Volta): npm's
/// release would be hinted with no way to reach it. Orca learned this per manager; matching the folder is enough to
/// stay quiet.
const MANAGED: &[&str] = &[
    "/Cellar/",
    "/Caskroom/",
    "/nix/store/",
    "/mise/installs/",
    "/mise/shims/",
    "/.asdf/",
    "/.volta/",
    "/snap/",
    "/winget/packages/",
    "/scoop/apps/",
    "/scoop/shims/",
];

/// The command found on PATH, or the file it leads to, is in a package manager's folder.
fn managed_install(command: &str) -> bool {
    let Some(found) = duolo_core::process::find(command) else { return false };
    let real = std::fs::canonicalize(&found).unwrap_or_else(|_| found.clone());
    [found, real].iter().any(|path| in_managed_folder(&path.to_string_lossy()))
}

fn in_managed_folder(path: &str) -> bool {
    let path = path.replace('\\', "/").to_lowercase();
    MANAGED.iter().any(|folder| path.contains(&folder.to_lowercase()))
}

fn npm_latest(package: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Latest {
        version: String,
    }
    let latest: Latest = agent().get(&format!("{NPM}/{package}/latest")).call()?.body_mut().read_json()?;
    Ok(latest.version)
}

/// How long after start Duolo first checks for its own update in the background (startup work goes first).
pub const UPDATE_FIRST_CHECK: Duration = Duration::from_secs(30);
/// After a check went through (whether or not it found a new version), how long until the next one.
pub const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// After a check failed (offline), how long until it is tried again.
pub const UPDATE_RETRY_AFTER: Duration = Duration::from_secs(30 * 60);

/// The agents' releases are checked at most twice a day: the hint only has to show up the same day, and every
/// check asks npm once per installed agent.
pub const AGENT_FIRST_CHECK: Duration = Duration::from_secs(60);
pub const AGENT_CHECK_EVERY: Duration = Duration::from_secs(12 * 60 * 60);
pub const AGENT_RETRY_AFTER: Duration = Duration::from_secs(60 * 60);

/// When to check in the background: a while after start, then every few hours, sooner again after a failed check.
/// Intervals follow the wall clock, so a check missed while the computer slept runs as soon as it wakes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSchedule {
    /// When the last check ran, and whether it went through.
    last: Option<(SystemTime, bool)>,
    first: Duration,
    every: Duration,
    retry: Duration,
}

/// Duolo's own updates.
impl Default for UpdateSchedule {
    fn default() -> Self {
        Self { last: None, first: UPDATE_FIRST_CHECK, every: UPDATE_CHECK_EVERY, retry: UPDATE_RETRY_AFTER }
    }
}

impl UpdateSchedule {
    /// The agents' releases, continuing from the last check saved (`AgentUpdates::checked`).
    pub fn agents(last: Option<(SystemTime, bool)>) -> Self {
        Self { last, first: AGENT_FIRST_CHECK, every: AGENT_CHECK_EVERY, retry: AGENT_RETRY_AFTER }
    }

    /// Whether a check is due now. `uptime` is how long the app has been running.
    pub fn due(&self, uptime: Duration, now: SystemTime) -> bool {
        match self.last {
            None => uptime >= self.first,
            Some((at, ok)) => {
                let wait = if ok { self.every } else { self.retry };
                // Also due when the clock was set back (`at` lies ahead), so it never waits forever.
                now.duration_since(at).map_or(true, |passed| passed >= wait)
            }
        }
    }

    /// Records the result of a check (one the user started in the settings counts too).
    pub fn record(&mut self, now: SystemTime, ok: bool) {
        self.last = Some((now, ok));
    }
}

/// What the background check found out about the agents' releases, kept in `Paths::agent_updates_file` so a
/// restart neither asks again nor forgets the hint. A cache: deleting it only means asking again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentUpdates {
    /// When the last check ran (Unix seconds), and whether it went through.
    #[serde(default)]
    pub checked_at: Option<u64>,
    #[serde(default)]
    pub ok: bool,
    /// The newest release found of each agent, by plugin id.
    #[serde(default)]
    pub latest: BTreeMap<String, String>,
    /// The release of each agent the user doesn't want to hear about (or that an update could not reach): no hint
    /// until a newer one comes out.
    #[serde(default)]
    pub dismissed: BTreeMap<String, String>,
    /// The release an update of each agent ended without reaching (its install channel doesn't have it yet): updating
    /// again now would change nothing, so the settings don't offer it either until the next check.
    #[serde(default)]
    pub unreachable: BTreeMap<String, String>,
}

impl AgentUpdates {
    /// Reads the saved file; a damaged one counts as never checked.
    pub fn load(path: &Path) -> Self {
        duolo_core::store::load_json(path).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        duolo_core::store::save_json(path, self)
    }

    /// The last check, for [`UpdateSchedule::agents`].
    pub fn checked(&self) -> Option<(SystemTime, bool)> {
        // A damaged or hand-edited file may name a time past what the system clock holds: never checked then.
        let at = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(self.checked_at?))?;
        Some((at, self.ok))
    }

    /// Records a check. A check that went through replaces the releases known: an agent npm didn't answer for keeps
    /// the one found before, and one no longer looked up (uninstalled, now carried by a desktop app or owned by a
    /// package manager) loses it, or its old npm release would be hinted on. A failed check changes no release.
    pub fn record(&mut self, now: SystemTime, result: &Result<Vec<(AgentKind, Option<String>)>>) {
        self.checked_at = Some(now.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs());
        self.ok = result.is_ok();
        if let Ok(looked_up) = result {
            // By now its channel may have it: the settings offer it again (the sidebar still doesn't hint).
            self.unreachable.clear();
            let mut known = std::mem::take(&mut self.latest);
            for (kind, version) in looked_up {
                if let Some(version) = version.clone().or_else(|| known.remove(&kind.0)) {
                    self.latest.insert(kind.0.clone(), version);
                }
            }
        }
    }

    /// No hint for `version` of `agent`, nor for any older one.
    pub fn dismiss(&mut self, agent: &str, version: &str) {
        self.dismissed.insert(agent.to_string(), version.to_string());
    }

    /// An update of `agent` ended without reaching `version`: not hinted until a newer one comes out, nor
    /// offered in the settings until the next check.
    pub fn unreachable(&mut self, agent: &str, version: &str) {
        self.dismiss(agent, version);
        self.unreachable.insert(agent.to_string(), version.to_string());
    }
}

fn agent() -> ureq::Agent {
    // GitHub 的接口要求带 User-Agent。
    ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).user_agent("duolo").build().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_manager_installs_are_not_hinted() {
        for path in [
            "/opt/homebrew/Cellar/opencode/1.0.0/bin/opencode",
            "/opt/homebrew/Caskroom/claude-code/2.1.0/claude",
            "/nix/store/abc-claude-code-2.1.0/bin/claude",
            "/Users/me/.local/share/mise/installs/npm-anthropic-ai-claude-code/2.1.0/bin/claude",
            "/Users/me/.volta/tools/image/packages/@openai/codex/bin/codex",
            r"C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_x\claude.exe",
        ] {
            assert!(in_managed_folder(path), "{path}");
        }
        for path in [
            "/Users/me/.local/bin/claude",
            "/Users/me/.npm-global/lib/node_modules/@openai/codex/bin/codex.js",
            // npm's global folder under Homebrew's Node: npm owns it, not Homebrew.
            "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js",
            "/usr/local/lib/node_modules/@google/gemini-cli/dist/index.js",
            r"C:\Users\me\AppData\Roaming\npm\codex.cmd",
        ] {
            assert!(!in_managed_folder(path), "{path}");
        }
    }

    #[test]
    fn agents_are_checked_twice_a_day() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let schedule = UpdateSchedule::agents(None);
        assert!(!schedule.due(Duration::from_secs(30), start));
        assert!(schedule.due(AGENT_FIRST_CHECK, start));
        let schedule = UpdateSchedule::agents(Some((start, true)));
        assert!(!schedule.due(Duration::ZERO, start + Duration::from_secs(6 * 3600)));
        assert!(schedule.due(Duration::ZERO, start + AGENT_CHECK_EVERY));
        let failed = UpdateSchedule::agents(Some((start, false)));
        assert!(failed.due(Duration::ZERO, start + AGENT_RETRY_AFTER));
    }

    #[test]
    fn agent_updates_survive_a_restart_and_keep_what_npm_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent-updates.json");
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000);
        let kind = |id: &str| AgentKind(id.into());
        let mut updates = AgentUpdates::default();
        updates.record(
            now,
            &Ok(vec![
                (kind("claude"), Some("2.1.0".into())),
                (kind("codex"), Some("0.1.0".into())),
                (kind("gemini"), Some("0.9.0".into())),
            ]),
        );
        // codex: npm didn't answer. gemini: no longer looked up (now from a desktop app or a package manager).
        updates.record(now, &Ok(vec![(kind("claude"), Some("2.2.0".into())), (kind("codex"), None)]));
        updates.record(now, &Err(anyhow::anyhow!("offline")));
        updates.dismiss("codex", "0.1.0");
        updates.unreachable("claude", "9.9.9");
        updates.save(&path).unwrap();

        let loaded = AgentUpdates::load(&path);
        assert_eq!(loaded.latest["claude"], "2.2.0");
        assert_eq!(loaded.latest["codex"], "0.1.0", "an agent npm skipped keeps its release");
        assert!(!loaded.latest.contains_key("gemini"), "an agent no longer looked up loses its release");
        assert_eq!(loaded.dismissed["codex"], "0.1.0");
        assert_eq!((&loaded.dismissed["claude"], &loaded.unreachable["claude"]), (&"9.9.9".into(), &"9.9.9".into()));
        // A failed check says nothing; the next one that goes through offers it in the settings again.
        let mut later = loaded.clone();
        later.record(SystemTime::now(), &Err(anyhow::anyhow!("offline")));
        assert!(!later.unreachable.is_empty());
        later.record(SystemTime::now(), &Ok(Vec::new()));
        assert!(later.unreachable.is_empty() && later.dismissed["claude"] == "9.9.9");
        assert_eq!(loaded.checked(), Some((now, false)));
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(AgentUpdates::load(&path), AgentUpdates::default(), "a damaged cache counts as never checked");
    }

    #[test]
    fn a_check_time_past_the_clock_counts_as_never_checked() {
        let updates = AgentUpdates { checked_at: Some(u64::MAX), ..Default::default() };
        assert_eq!(updates.checked(), None);
    }

    #[test]
    fn first_check_waits_for_startup() {
        let schedule = UpdateSchedule::default();
        let now = SystemTime::now();
        assert!(!schedule.due(Duration::from_secs(5), now));
        assert!(schedule.due(UPDATE_FIRST_CHECK, now));
    }

    #[test]
    fn checks_again_every_few_hours() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut schedule = UpdateSchedule::default();
        schedule.record(start, true);
        let uptime = Duration::from_secs(3600);
        assert!(!schedule.due(uptime, start + Duration::from_secs(60)));
        assert!(!schedule.due(uptime, start + UPDATE_RETRY_AFTER), "查成了不按重试的间隔");
        assert!(schedule.due(uptime, start + UPDATE_CHECK_EVERY));
        // 睡了一夜醒来：过了时间就马上查。
        assert!(schedule.due(uptime, start + Duration::from_secs(20 * 3600)));
    }

    #[test]
    fn failed_check_retries_sooner() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut schedule = UpdateSchedule::default();
        schedule.record(start, false);
        assert!(!schedule.due(Duration::ZERO, start + Duration::from_secs(60)));
        assert!(schedule.due(Duration::ZERO, start + UPDATE_RETRY_AFTER));
    }

    #[test]
    fn clock_moved_back_checks() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut schedule = UpdateSchedule::default();
        schedule.record(start, true);
        assert!(schedule.due(Duration::ZERO, start - Duration::from_secs(3600)));
    }
}

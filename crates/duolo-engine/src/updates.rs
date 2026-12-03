//! 检查更新：Duolo 自己（GitHub 上发布的版本）和各个 Agent（npm 上的最新版本）。
//! 要联网，最长几秒，不要拿着引擎的锁调用。

use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use duolo_agent::Registry;
use duolo_core::text::is_older;
use duolo_core::AgentKind;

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

/// 各个 Agent 在 npm 上的最新版本（插件写了 `[install].npm` 的才查），同时查。查不到的不在结果里。
pub fn agent_versions(agents: &Registry) -> Vec<(AgentKind, String)> {
    let packages: Vec<(AgentKind, String)> =
        agents.iter().filter_map(|p| Some((p.kind(), p.npm_package()?.to_string()))).collect();
    std::thread::scope(|scope| {
        let jobs: Vec<_> =
            packages.iter().map(|(kind, package)| (kind, scope.spawn(move || npm_latest(package)))).collect();
        jobs.into_iter().filter_map(|(kind, job)| Some((kind.clone(), job.join().ok()?.ok()?))).collect()
    })
}

fn npm_latest(package: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Latest {
        version: String,
    }
    let latest: Latest = agent().get(&format!("{NPM}/{package}/latest")).call()?.body_mut().read_json()?;
    Ok(latest.version)
}

/// 启动后过多久第一次在后台检查 Duolo 的更新（先让启动时的事做完）。
pub const UPDATE_FIRST_CHECK: Duration = Duration::from_secs(30);
/// 查到了（不管有没有新版本）之后，过多久再查。
pub const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// 没查成（网络不通）时，过多久再试。
pub const UPDATE_RETRY_AFTER: Duration = Duration::from_secs(30 * 60);

/// 后台检查 Duolo 更新的节奏：启动后等一会儿查一次，以后每隔几小时查一次，没查成的过半小时再试。
/// 按墙上时间算间隔：电脑睡眠醒来后，过了时间的马上补查。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UpdateSchedule {
    /// 上次查的时间，和查成了没有。
    last: Option<(SystemTime, bool)>,
}

impl UpdateSchedule {
    /// 现在该不该查。`uptime` 是程序启动了多久。
    pub fn due(&self, uptime: Duration, now: SystemTime) -> bool {
        match self.last {
            None => uptime >= UPDATE_FIRST_CHECK,
            Some((at, ok)) => {
                let wait = if ok { UPDATE_CHECK_EVERY } else { UPDATE_RETRY_AFTER };
                // 系统时间往回调了（`at` 在将来）时也查，免得一直等下去。
                now.duration_since(at).map_or(true, |passed| passed >= wait)
            }
        }
    }

    /// 记下这次查的结果（用户在设置里手动查的也算）。
    pub fn record(&mut self, now: SystemTime, ok: bool) {
        self.last = Some((now, ok));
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

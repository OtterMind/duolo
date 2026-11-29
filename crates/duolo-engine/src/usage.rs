//! 任务现在用的账号的额度（桌面应用左下角）：当前 5 小时窗口、本周各用了多少。
//!
//! 怎么读凭据、问哪个接口由插件决定（`[account].usage`，见 `duolo_agent::Plugin::usage_query`）；这里管按账号缓存、
//! 定时刷新。读钥匙串和网络请求都不拿引擎的锁：先用 [`Engine::usage_target`] 取出要查哪个账号（很快），
//! 再在锁外调用 [`UsageCache::get`]。令牌只在请求里用，不记日志、不存下来。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{ensure, Context, Result};
use duolo_agent::{Account, Home, Plugin, UsageWindow};
use duolo_core::{AgentKind, AgentRole, TaskId};

use crate::engine::Engine;

/// 隔多久重新查一次。
const REFRESH: Duration = Duration::from_secs(2 * 60);
/// 一直查不到（断网、令牌过期）时，上一次的结果最多再显示多久。
const KEEP_FOR: Duration = Duration::from_secs(10 * 60);
const TIMEOUT: Duration = Duration::from_secs(10);

/// 要查的账号：哪种 Agent、哪个账号。
#[derive(Debug, Clone)]
pub struct UsageTarget {
    plugin: Plugin,
    account: Account,
    home: Home,
}

/// 一个账号的额度。
#[derive(Debug, Clone, PartialEq)]
pub struct AccountUsage {
    pub agent: AgentKind,
    pub account: Account,
    /// 登录的邮箱，凭据里没有时为 None。
    pub email: Option<String>,
    /// 按窗口从短到长。
    pub windows: Vec<UsageWindow>,
}

/// 用量的颜色：快用完了变黄，基本用完了变红。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageLevel {
    Normal,
    Warning,
    Critical,
}

impl UsageLevel {
    pub fn of(percent: f64) -> Self {
        if percent >= 95.0 {
            Self::Critical
        } else if percent >= 80.0 {
            Self::Warning
        } else {
            Self::Normal
        }
    }
}

impl Engine {
    /// 任务写代码的 Agent 现在用的账号：正在跑的用它启动时定下的，没在跑的用现在选的（下次启动会用的，
    /// 用户刚换了账号时就是换过的那个）；插件不支持查额度时为 None。只看内存和文件夹，很快。
    pub fn usage_target(&mut self, task: TaskId) -> Option<UsageTarget> {
        let task = self.state.task(task)?;
        let writer = task.agent_with_role(AgentRole::Writer)?;
        let (key, kind) = (task.key(writer.id), writer.kind.clone());
        let account = if self.is_running(key) { self.account_of(key, &kind) } else { self.chosen_account(&kind) };
        self.account_usage_target(&kind, account)
    }

    /// 查某个账号额度用的；插件不支持查额度时为 None。
    pub fn account_usage_target(&self, kind: &AgentKind, account: Account) -> Option<UsageTarget> {
        let plugin = self.agents.get(kind).ok()?;
        plugin.has_usage().then(|| UsageTarget { plugin: plugin.clone(), account, home: self.live.home.clone() })
    }
}

/// 按账号缓存的额度。可以复制，复制出来的是同一份。
#[derive(Debug, Clone, Default)]
pub struct UsageCache {
    entries: Arc<Mutex<HashMap<String, Entry>>>,
}

#[derive(Debug, Default)]
struct Entry {
    /// 最近一次查到的。
    last: Option<Fetched>,
    /// 最近一次开始查的时候（不论成功与否）。
    tried: Option<Instant>,
    /// 正在查。
    busy: bool,
}

#[derive(Debug, Clone)]
struct Fetched {
    email: Option<String>,
    windows: Vec<UsageWindow>,
    at: Instant,
}

/// 这次要不要查、怎么查。
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// 用缓存的。
    Cached,
    /// 先用缓存的，在后台重新查。
    Background,
    /// 还没有结果：等着查完。
    Now,
}

fn plan(entry: &Entry, now: Instant) -> Plan {
    if entry.busy {
        return Plan::Cached;
    }
    match entry.tried {
        Some(tried) if now.duration_since(tried) < REFRESH => Plan::Cached,
        _ if visible(entry, now).is_some() => Plan::Background,
        _ => Plan::Now,
    }
}

/// 还能显示的结果：太久没查到新的就不显示了。
fn visible(entry: &Entry, now: Instant) -> Option<&Fetched> {
    entry.last.as_ref().filter(|f| now.duration_since(f.at) < KEEP_FOR)
}

/// 已经过了重新计算时间的窗口，用量从 0 开始（下次查到之前）。
fn current(windows: &[UsageWindow], now: u64) -> Vec<UsageWindow> {
    windows
        .iter()
        .map(|w| match w.resets_at {
            Some(at) if at <= now => UsageWindow { percent: 0.0, resets_at: None, ..w.clone() },
            _ => w.clone(),
        })
        .collect()
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

impl UsageCache {
    /// 这个账号的额度；查不到时为 None。缓存过期了在后台重新查、先给上一次的；第一次查时等结果（最多十几秒），
    /// 所以不要在界面线程、也不要拿着引擎的锁调用。
    pub fn get(&self, target: &UsageTarget) -> Option<AccountUsage> {
        let key = format!("{}\n{}", target.plugin.id(), target.account.id());
        let todo = {
            let mut entries = self.lock();
            let entry = entries.entry(key.clone()).or_default();
            let todo = plan(entry, Instant::now());
            if todo != Plan::Cached {
                entry.busy = true;
                entry.tried = Some(Instant::now());
            }
            todo
        };
        match todo {
            Plan::Cached => {}
            Plan::Now => self.refresh(&key, target),
            Plan::Background => {
                let (cache, key, target) = (self.clone(), key.clone(), target.clone());
                std::thread::spawn(move || cache.refresh(&key, &target));
            }
        }
        let entries = self.lock();
        let fetched = visible(entries.get(&key)?, Instant::now())?;
        Some(AccountUsage {
            agent: target.plugin.kind(),
            account: target.account.clone(),
            email: fetched.email.clone(),
            windows: current(&fetched.windows, unix_now()),
        })
    }

    fn refresh(&self, key: &str, target: &UsageTarget) {
        let result = fetch(target);
        let mut entries = self.lock();
        let entry = entries.entry(key.to_string()).or_default();
        entry.busy = false;
        // 查不到时留着上一次的（`visible` 决定还显示多久）。
        if let Ok((email, windows)) = result {
            entry.last = Some(Fetched { email, windows, at: Instant::now() });
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// 读凭据、问接口。出错时只说哪一步错了，不带令牌。
fn fetch(target: &UsageTarget) -> Result<(Option<String>, Vec<UsageWindow>)> {
    let query = target
        .plugin
        .usage_query(&target.home, &target.account, unix_now())
        .context("not signed in with a subscription, or the token has expired")?;
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).user_agent("duolo").build().into();
    let mut request = agent.get(query.url);
    for (name, value) in query.headers() {
        request = request.header(name, value);
    }
    let body: serde_json::Value =
        request.call().context("usage request failed")?.body_mut().read_json().context("unexpected usage response")?;
    let windows = query.parse(&body);
    ensure!(!windows.is_empty(), "no usage windows in the response");
    Ok((query.email, windows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(minutes: u32, percent: f64, resets_at: Option<u64>) -> UsageWindow {
        UsageWindow { minutes, percent, resets_at }
    }

    #[test]
    fn refreshes_every_couple_of_minutes() {
        let start = Instant::now();
        let mut entry = Entry::default();
        // 从来没查过：等着查。
        assert_eq!(plan(&entry, start), Plan::Now);
        entry.busy = true;
        assert_eq!(plan(&entry, start), Plan::Cached, "正在查的不再查一遍");
        entry.busy = false;
        entry.tried = Some(start);
        entry.last = Some(Fetched { email: None, windows: vec![window(300, 10.0, None)], at: start });
        assert_eq!(plan(&entry, start + Duration::from_secs(30)), Plan::Cached);
        // 过了刷新间隔：先给旧的，后台重新查。
        assert_eq!(plan(&entry, start + REFRESH), Plan::Background);
        assert!(visible(&entry, start + REFRESH).is_some());
        // 一直查不到新的，旧的太久了就不显示，下次等着查。
        let late = start + KEEP_FOR;
        assert!(visible(&entry, late).is_none());
        assert_eq!(plan(&entry, late), Plan::Now);
        // 刚查失败过（没有结果）：等刷新间隔过了再试，不是每次都试。
        let failed = Entry { last: None, tried: Some(start), busy: false };
        assert_eq!(plan(&failed, start + Duration::from_secs(5)), Plan::Cached);
        assert_eq!(plan(&failed, start + REFRESH), Plan::Now);
    }

    #[test]
    fn windows_past_their_reset_start_over() {
        let windows = [window(300, 90.0, Some(1_000)), window(10080, 40.0, Some(5_000)), window(10080, 7.0, None)];
        assert_eq!(
            current(&windows, 2_000),
            [window(300, 0.0, None), window(10080, 40.0, Some(5_000)), window(10080, 7.0, None)]
        );
    }

    #[test]
    fn colors_follow_how_much_is_used() {
        assert_eq!(UsageLevel::of(0.0), UsageLevel::Normal);
        assert_eq!(UsageLevel::of(79.9), UsageLevel::Normal);
        assert_eq!(UsageLevel::of(80.0), UsageLevel::Warning);
        assert_eq!(UsageLevel::of(94.9), UsageLevel::Warning);
        assert_eq!(UsageLevel::of(95.0), UsageLevel::Critical);
        assert_eq!(UsageLevel::of(100.0), UsageLevel::Critical);
    }

    /// 用本机真的登录查一次（`cargo test -p duolo-engine real_usage -- --ignored --nocapture`），只打印百分比。
    #[test]
    #[ignore]
    fn real_usage() {
        let (registry, _) =
            duolo_agent::Registry::load(&duolo_core::Config::default(), std::path::Path::new("no-such-dir"));
        for plugin in registry.iter().filter(|p| p.has_usage()) {
            let target = UsageTarget { plugin: plugin.clone(), account: Account::default_account(), home: Home::User };
            match fetch(&target) {
                Ok((_, windows)) => {
                    for w in windows {
                        println!("{}: {} min {:.0}% resets {:?}", plugin.id(), w.minutes, w.percent, w.resets_at);
                    }
                }
                Err(err) => println!("{}: {err:#}", plugin.id()),
            }
        }
    }
}

//! 账号的额度（桌面应用左下角的摘要、点开的详情、设置里的账号列表）：每个窗口用了多少、什么时候重新计算，
//! 套餐、超额用量，查不到时为什么。
//!
//! 怎么读凭据、问哪个接口由插件决定（`[account].usage`，见 `duolo_agent::Plugin::usage_query`）；这里管按账号缓存、
//! 定时和手动刷新。读钥匙串和网络请求都不拿引擎的锁：先用 [`Engine::usage_target`] / [`Engine::usage_targets`]
//! 取出要查哪些账号（很快），再在锁外调用 [`UsageCache`]。令牌只在请求里用，不记日志、不存下来。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use duolo_agent::{Account, Extra, Home, Plugin, UsageReport, UsageWindow};
use duolo_core::{AgentKind, AgentRole, TaskId};

use crate::engine::Engine;

/// 隔多久在后台重新查一次（界面一直在问，过了这么久才真的去查）。
const REFRESH: Duration = Duration::from_secs(3 * 60);
/// 手动刷新（点刷新、打开详情）两次之间至少隔多久，免得狂点。
const MIN_FORCE: Duration = Duration::from_secs(30);
/// 一直查不到（断网、令牌过期）时，上一次的结果最多再显示多久（标明是什么时候的）。
const KEEP_FOR: Duration = Duration::from_secs(6 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(10);

/// 要查的账号：哪种 Agent、哪个账号。
#[derive(Debug, Clone)]
pub struct UsageTarget {
    plugin: Plugin,
    account: Account,
    home: Home,
}

/// 最近一次没查到的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageProblem {
    /// 没登录、令牌过期或者被拒绝：要重新登录（或者等 Agent 自己刷新令牌）。
    SignedOut,
    /// 网络或接口出错。
    Failed,
}

/// 一个账号的额度。
#[derive(Debug, Clone, PartialEq)]
pub struct AccountUsage {
    pub agent: AgentKind,
    pub account: Account,
    /// 登录的邮箱，凭据里没有时为 None。
    pub email: Option<String>,
    /// 套餐（`Max 20x`、`Pro`…）。
    pub plan: Option<String>,
    /// 订阅续到什么时候（Unix 秒）。
    pub renews_at: Option<u64>,
    /// 按窗口从短到长，按模型的排在后面；还没查到时为空。
    pub windows: Vec<UsageWindow>,
    pub extra: Option<Extra>,
    /// Codex：还能用几次额度重置。
    pub reset_credits: Option<u32>,
    /// 显示的数据是什么时候查到的（Unix 秒）；还没查到过时为 None。
    pub checked_at: Option<u64>,
    /// 最近一次没查到的原因（有旧数据时照样显示旧的）。
    pub problem: Option<UsageProblem>,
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

/// 用量的节奏：和窗口已经过去的时间比。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UsagePace {
    /// 照现在的速度，到重新计算时用不完。
    Steady,
    /// 用得比时间快：照这个速度大约 `runs_out_at`（Unix 秒）用完，早于重新计算的时间。
    Fast { runs_out_at: u64 },
}

/// 看一个窗口的节奏：用了多少、窗口过去了多少。窗口刚开始（不到 5%）或者不知道重置时间时看不出来，为 None。
pub fn pace(window: &UsageWindow, now: u64) -> Option<UsagePace> {
    let resets_at = window.resets_at?;
    let length = u64::from(window.minutes) * 60;
    let start = resets_at.checked_sub(length)?;
    let elapsed = now.checked_sub(start)?;
    if elapsed * 20 < length || now >= resets_at {
        return None;
    }
    if window.percent >= 100.0 {
        return Some(UsagePace::Fast { runs_out_at: now });
    }
    // 照已经过去的这段时间的速度，用完剩下的要多久。
    let rate = window.percent / elapsed as f64;
    if rate <= 0.0 {
        return Some(UsagePace::Steady);
    }
    let runs_out_at = now + ((100.0 - window.percent) / rate) as u64;
    Some(if runs_out_at < resets_at { UsagePace::Fast { runs_out_at } } else { UsagePace::Steady })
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

    /// 一种 Agent 所有账号（设置里的账号列表、详情里的"其他账号"）；插件不支持查额度时为空。
    pub fn usage_targets(&self, kind: &AgentKind) -> Vec<UsageTarget> {
        let accounts = self.accounts_of(kind).unwrap_or_default();
        accounts.into_iter().filter_map(|account| self.account_usage_target(kind, account)).collect()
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
    /// 最近一次没查到的原因；查到了就清掉。
    problem: Option<UsageProblem>,
}

#[derive(Debug, Clone)]
struct Fetched {
    email: Option<String>,
    plan: Option<String>,
    renews_at: Option<u64>,
    report: UsageReport,
    at: Instant,
    at_unix: u64,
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

/// 手动刷新这次算不算数：正在查、刚查过的不再查。
fn may_force(entry: &Entry, now: Instant) -> bool {
    !entry.busy && entry.tried.is_none_or(|tried| now.duration_since(tried) >= MIN_FORCE)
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

fn key_of(target: &UsageTarget) -> String {
    format!("{}\n{}", target.plugin.id(), target.account.id())
}

impl UsageCache {
    /// 这个账号的额度。缓存过期了在后台重新查、先给上一次的；第一次查时等结果（最多十几秒），
    /// 所以不要在界面线程、也不要拿着引擎的锁调用。
    pub fn get(&self, target: &UsageTarget) -> AccountUsage {
        let key = key_of(target);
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
        self.read(&key, target)
    }

    /// 马上重新查（点了刷新、打开了详情）；刚查过的不再查，直接给缓存的。
    pub fn force(&self, target: &UsageTarget) -> AccountUsage {
        let key = key_of(target);
        let go = {
            let mut entries = self.lock();
            let entry = entries.entry(key.clone()).or_default();
            let go = may_force(entry, Instant::now());
            if go {
                entry.busy = true;
                entry.tried = Some(Instant::now());
            }
            go
        };
        if go {
            self.refresh(&key, target);
        }
        self.read(&key, target)
    }

    /// 几个账号一起查（各自一个线程），顺序和 `targets` 一样。
    pub fn all(&self, targets: &[UsageTarget], force: bool) -> Vec<AccountUsage> {
        std::thread::scope(|scope| {
            let handles: Vec<_> = targets
                .iter()
                .map(|target| scope.spawn(move || if force { self.force(target) } else { self.get(target) }))
                .collect();
            handles
                .into_iter()
                .zip(targets)
                .map(|(h, t)| h.join().unwrap_or_else(|_| self.read(&key_of(t), t)))
                .collect()
        })
    }

    fn read(&self, key: &str, target: &UsageTarget) -> AccountUsage {
        let entries = self.lock();
        let entry = entries.get(key);
        let fetched = entry.and_then(|e| visible(e, Instant::now()));
        AccountUsage {
            agent: target.plugin.kind(),
            account: target.account.clone(),
            email: fetched.and_then(|f| f.email.clone()),
            plan: fetched.and_then(|f| f.plan.clone()),
            // 令牌里记的是签发时的订阅期限，已经过去了说明不准（订阅多半已经续上），不显示。
            renews_at: fetched.and_then(|f| f.renews_at).filter(|&at| at > unix_now()),
            windows: fetched.map(|f| current(&f.report.windows, unix_now())).unwrap_or_default(),
            extra: fetched.and_then(|f| f.report.extra.clone()),
            reset_credits: fetched.and_then(|f| f.report.reset_credits),
            checked_at: fetched.map(|f| f.at_unix),
            problem: entry.and_then(|e| e.problem),
        }
    }

    fn refresh(&self, key: &str, target: &UsageTarget) {
        let result = fetch(target);
        let mut entries = self.lock();
        let entry = entries.entry(key.to_string()).or_default();
        entry.busy = false;
        // 查不到时留着上一次的（`visible` 决定还显示多久），记下原因。
        match result {
            Ok(fetched) => {
                entry.last = Some(fetched);
                entry.problem = None;
            }
            Err(problem) => entry.problem = Some(problem),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// 读凭据、问接口。不带令牌的错误原因。
fn fetch(target: &UsageTarget) -> Result<Fetched, UsageProblem> {
    let query = target.plugin.usage_query(&target.home, &target.account, unix_now()).ok_or(UsageProblem::SignedOut)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .user_agent("duolo")
        .build()
        .into();
    let mut request = agent.get(query.url);
    for (name, value) in query.headers() {
        request = request.header(name, value);
    }
    let mut response = request.call().map_err(|_| UsageProblem::Failed)?;
    match response.status().as_u16() {
        401 | 403 => return Err(UsageProblem::SignedOut),
        200..=299 => {}
        _ => return Err(UsageProblem::Failed),
    }
    let body: serde_json::Value = response.body_mut().read_json().map_err(|_| UsageProblem::Failed)?;
    let report = query.parse(&body);
    if report.windows.is_empty() {
        return Err(UsageProblem::Failed);
    }
    Ok(Fetched {
        email: query.email,
        plan: report.plan.clone().or(query.plan),
        renews_at: query.renews_at,
        report,
        at: Instant::now(),
        at_unix: unix_now(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(minutes: u32, percent: f64, resets_at: Option<u64>) -> UsageWindow {
        UsageWindow { minutes, percent, resets_at, model: None }
    }

    fn fetched(at: Instant) -> Fetched {
        let report = UsageReport { windows: vec![window(300, 10.0, None)], ..UsageReport::default() };
        Fetched { email: None, plan: None, renews_at: None, report, at, at_unix: 0 }
    }

    #[test]
    fn refreshes_every_few_minutes() {
        let start = Instant::now();
        let mut entry = Entry::default();
        // 从来没查过：等着查。
        assert_eq!(plan(&entry, start), Plan::Now);
        entry.busy = true;
        assert_eq!(plan(&entry, start), Plan::Cached, "正在查的不再查一遍");
        entry.busy = false;
        entry.tried = Some(start);
        entry.last = Some(fetched(start));
        assert_eq!(plan(&entry, start + Duration::from_secs(30)), Plan::Cached);
        // 过了刷新间隔：先给旧的，后台重新查。
        assert_eq!(plan(&entry, start + REFRESH), Plan::Background);
        assert!(visible(&entry, start + REFRESH).is_some());
        // 一直查不到新的，旧的太久了就不显示，下次等着查。
        let late = start + KEEP_FOR;
        assert!(visible(&entry, late).is_none());
        assert_eq!(plan(&entry, late), Plan::Now);
        // 刚查失败过（没有结果）：等刷新间隔过了再试，不是每次都试。
        let failed = Entry { last: None, tried: Some(start), busy: false, problem: Some(UsageProblem::Failed) };
        assert_eq!(plan(&failed, start + Duration::from_secs(5)), Plan::Cached);
        assert_eq!(plan(&failed, start + REFRESH), Plan::Now);
    }

    #[test]
    fn manual_refresh_has_a_minimum_gap() {
        let start = Instant::now();
        assert!(may_force(&Entry::default(), start));
        let entry = Entry { tried: Some(start), ..Entry::default() };
        assert!(!may_force(&entry, start + Duration::from_secs(10)));
        assert!(may_force(&entry, start + MIN_FORCE));
        let busy = Entry { busy: true, ..Entry::default() };
        assert!(!may_force(&busy, start));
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

    #[test]
    fn pace_compares_usage_with_elapsed_time() {
        // 5 小时窗口，在 1 万秒重新计算，开始于 1 万 - 18000。
        let resets = 100_000;
        let start = resets - 18_000;
        // 过了一半时间用了 30%：照这个速度用不完。
        assert_eq!(pace(&window(300, 30.0, Some(resets)), start + 9_000), Some(UsagePace::Steady));
        // 过了一半时间用了 80%：大约再过 2250 秒用完，早于重新计算。
        assert_eq!(
            pace(&window(300, 80.0, Some(resets)), start + 9_000),
            Some(UsagePace::Fast { runs_out_at: start + 9_000 + 2_250 })
        );
        // 刚开始、不知道重置时间、已经过了重置时间：看不出来。
        assert_eq!(pace(&window(300, 50.0, Some(resets)), start + 100), None);
        assert_eq!(pace(&window(300, 50.0, None), start + 9_000), None);
        assert_eq!(pace(&window(300, 50.0, Some(resets)), resets + 1), None);
        // 用完了。
        assert_eq!(
            pace(&window(300, 100.0, Some(resets)), start + 9_000),
            Some(UsagePace::Fast { runs_out_at: start + 9_000 })
        );
    }

    /// 用本机真的登录查一次（`cargo test -p duolo-engine real_usage -- --ignored --nocapture`），不打印令牌。
    #[test]
    #[ignore]
    fn real_usage() {
        let (registry, _) =
            duolo_agent::Registry::load(&duolo_core::Config::default(), std::path::Path::new("no-such-dir"));
        for plugin in registry.iter().filter(|p| p.has_usage()) {
            let target = UsageTarget { plugin: plugin.clone(), account: Account::default_account(), home: Home::User };
            match fetch(&target) {
                Ok(f) => {
                    println!(
                        "{}: plan {:?} renews {:?} extra {:?} resets {:?}",
                        plugin.id(),
                        f.plan,
                        f.renews_at,
                        f.report.extra,
                        f.report.reset_credits
                    );
                    for w in f.report.windows {
                        println!("  {} min {:?} {:.0}% resets {:?}", w.minutes, w.model, w.percent, w.resets_at);
                    }
                }
                Err(err) => println!("{}: {err:?}", plugin.id()),
            }
        }
    }
}

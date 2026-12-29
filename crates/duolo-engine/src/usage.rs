//! Account quota queries and caching for the sidebar and account settings.
//! The agent declares the source id and the application supplies enabled providers. Credential reads and
//! network requests run outside the engine lock. Only parsed usage data is cached or returned to the UI.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use duolo_agent::ResetOutcome;
use duolo_agent::{Account, Extra, Home, Plugin, UsageReport, UsageWindow};
use duolo_core::settings::AccountNote;
use duolo_core::{AgentKind, AgentRole, Settings, TaskId, UserEnv};

use crate::engine::Engine;

/// Minimum interval between automatic provider requests.
const REFRESH: Duration = Duration::from_secs(3 * 60);
/// 一直查不到（断网、令牌过期）时，上一次的结果最多再显示多久（标明是什么时候的）。
const KEEP_FOR: Duration = Duration::from_secs(6 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(10);
/// How long a provider that said "too many requests" without saying how long is left alone.
const BUSY_FOR: Duration = REFRESH;

/// 要查的账号：哪种 Agent、哪个账号。
#[derive(Debug, Clone)]
pub struct UsageTarget {
    source: &'static dyn duolo_agent::UsageSource,
    plugin: Plugin,
    account: Account,
    /// The name the user gave the account ([`Engine::account_note`]).
    name: String,
    /// Which values the user saved for reading its usage ([`AccountNote::usage_keys`]).
    saved: Vec<String>,
    home: Home,
    set: UserEnv,
    env_remove: Vec<String>,
}

/// The values the user saved for reading an account's usage, kept in the system's credential store by the host. Reading
/// one can take a while: never while holding the engine's lock.
pub trait UsageKeys: std::fmt::Debug + Send + Sync {
    /// `account`: [`Account::id`]. None when it isn't there any more.
    fn get(&self, agent: &str, account: &str, name: &str) -> anyhow::Result<Option<String>>;
}

impl UsageTarget {
    pub(crate) fn new(
        source: &'static dyn duolo_agent::UsageSource,
        plugin: Plugin,
        account: Account,
        note: AccountNote,
        home: Home,
        set: UserEnv,
        env_remove: Vec<String>,
    ) -> Self {
        // One a newer or older version of the plugin asked for is left alone.
        let mut saved = note.usage_keys;
        saved.retain(|name| plugin.usage_keys().iter().any(|key| key.env == *name));
        Self { source, plugin, account, name: note.name, saved, home, set, env_remove }
    }

    /// The account it reads ([`Account::id`]).
    pub fn account_id(&self) -> String {
        self.account.id()
    }

    /// The user can save a value for reading its usage under this name (`[account].usage_keys`).
    pub fn takes_key(&self, name: &str) -> bool {
        self.plugin.usage_keys().iter().any(|key| key.env == name)
    }

    /// Duolo can spend one of its usage-limit resets itself ([`UsageCache::reset`]).
    pub fn offers_reset(&self) -> bool {
        self.source.offers_reset()
    }

    /// Whether `window` of its usage limits turns on `model` ([`duolo_agent::UsageSource::limits`]).
    pub fn limits(&self, window: &UsageWindow, model: &str) -> bool {
        self.source.limits(window, model)
    }
}

/// Why the latest reading failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageProblem {
    /// Signed out, or a token refused with nothing to renew it: sign in again.
    SignedOut,
    /// The token expired or was refused, and the agent renews it the next time it runs with this account (Duolo never
    /// does, see [`duolo_agent::NoQuery::Expired`]): the last reading stays until then.
    Expired,
    /// 网络或接口出错。
    Failed,
}

/// Why one of an account's usage-limit resets wasn't spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetProblem {
    /// This agent's provider has none to spend.
    NotOffered,
    /// Signed out, or the token expired or was refused.
    SignedOut,
    /// The network or the provider failed (tried twice, the same request both times: spent once at most).
    Failed,
}

/// 一个账号的额度。
#[derive(Debug, Clone, PartialEq)]
pub struct AccountUsage {
    pub agent: AgentKind,
    pub account: Account,
    /// The name the user gave it; empty for who is signed in.
    pub name: String,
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
        let account = if self.is_running(key) {
            self.account_of(key, &kind)
        } else {
            self.account_to_use(key).unwrap_or_else(|| self.chosen_account(&kind))
        };
        self.account_usage_target(&kind, account)
    }

    /// Target for checking one account's quota; None when the plugin does not declare a usage source.
    pub fn account_usage_target(&self, kind: &AgentKind, account: Account) -> Option<UsageTarget> {
        let plugin = self.agents.get(kind).ok()?;
        let source = duolo_agent::usage_source(plugin.usage_source()?)?;
        let env_remove = self.agents.env_remove();
        let note = self.account_note(kind, &account.id());
        Some(UsageTarget::new(
            source,
            plugin.clone(),
            account,
            note,
            self.live.home.clone(),
            self.user_env(kind),
            env_remove,
        ))
    }

    /// Where every agent keeps its sessions, for counting the tokens they used (`duolo_agent::tokens`): in every
    /// folder it is signed in from, also two with one login (each keeps its own sessions), with the variables the
    /// user set for that kind of agent (e.g. CODEX_HOME), a relative one from every task's folder. Only looks at
    /// folders: quick.
    pub fn token_sources(&self) -> Vec<duolo_agent::tokens::TokenSource> {
        let settings = Settings::load(&self.paths.settings_file()).unwrap_or_default();
        let cwds: Vec<_> = self.state.tasks.iter().map(|task| task.folder().to_path_buf()).collect();
        self.available_agents()
            .iter()
            .filter_map(|plugin| {
                let kind = plugin.kind();
                let set = settings.env_for(&kind.0);
                let accounts = plugin.account_folders(&self.own_accounts(&kind), &self.live.home);
                let homes: Vec<_> =
                    accounts.iter().map(|account| plugin.home_for(&self.live.home, account, &set)).collect();
                plugin.token_source(&homes, &cwds)
            })
            .collect()
    }

    /// One account's usage target, by its id (`Account::id`), or by the one phones know it by when `token` is set
    /// (`account_token`).
    pub fn usage_target_of(&self, kind: &AgentKind, id: &str, token: bool) -> Option<UsageTarget> {
        let id = if token { self.account_by_token(kind, id)? } else { id.to_string() };
        let account = self.account_at(kind, &id)?;
        self.account_usage_target(kind, account)
    }
}

/// 按账号缓存的额度。可以复制，复制出来的是同一份。
#[derive(Debug, Clone, Default)]
pub struct UsageCache {
    entries: Arc<Mutex<HashMap<String, Entry>>>,
    keys: Option<Arc<dyn UsageKeys>>,
}

#[derive(Debug, Default)]
struct Entry {
    /// 最近一次查到的。
    last: Option<Fetched>,
    /// 最近一次开始查的时候（不论成功与否）。
    tried: Option<Instant>,
    /// All readers of this account join the same provider request.
    flight: Option<Arc<OnceLock<()>>>,
    /// 最近一次没查到的原因；查到了就清掉。
    problem: Option<UsageProblem>,
    /// The provider asked to be left alone until then (429): asking sooner, even by hand, only puts it off further.
    busy_until: Option<Instant>,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    Automatic,
    Sidebar,
    Manual,
}

impl Entry {
    /// The flag is set only for the first sidebar request, which can return before the fetch completes.
    fn request(&mut self, mode: Read, now: Instant) -> (Option<Arc<OnceLock<()>>>, bool) {
        if let Some(flight) = &self.flight {
            return (Some(flight.clone()), false);
        }
        if self.busy_until.is_some_and(|until| now < until) {
            return (None, false);
        }
        if mode != Read::Manual && self.tried.is_some_and(|at| now.duration_since(at) < REFRESH) {
            return (None, false);
        }
        let background = mode == Read::Sidebar && self.tried.is_none();
        let flight = Arc::new(OnceLock::new());
        self.flight = Some(flight.clone());
        self.tried = Some(now);
        (Some(flight), background)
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

fn key_of(target: &UsageTarget) -> String {
    format!("{}\n{}", target.plugin.id(), target.account.id())
}

impl UsageCache {
    /// Reads what the user saved for an account's usage from `keys`.
    pub fn with_keys(keys: Arc<dyn UsageKeys>) -> Self {
        Self { keys: Some(keys), ..Self::default() }
    }

    /// Drops what is known of an account's usage: it was read with a key the user has changed since.
    pub fn forget(&self, target: &UsageTarget) {
        self.lock().remove(&key_of(target));
    }

    /// Return a fresh snapshot, waiting for a provider request when the cache expires.
    pub fn get(&self, target: &UsageTarget) -> AccountUsage {
        self.get_with(target, Read::Automatic)
    }

    /// Give the sidebar a placeholder immediately on its first read.
    pub fn get_background(&self, target: &UsageTarget) -> AccountUsage {
        self.get_with(target, Read::Sidebar)
    }

    /// What is known now, without asking the provider or waiting for a request already running.
    pub fn cached(&self, target: &UsageTarget) -> AccountUsage {
        self.read(&key_of(target), target)
    }

    /// An explicit refresh bypasses the automatic interval and joins any request already running.
    pub fn force(&self, target: &UsageTarget) -> AccountUsage {
        self.get_with(target, Read::Manual)
    }

    fn get_with(&self, target: &UsageTarget, mode: Read) -> AccountUsage {
        let key = key_of(target);
        let (flight, background) = {
            let mut entries = self.lock();
            let entry = entries.entry(key.clone()).or_default();
            entry.request(mode, Instant::now())
        };
        if let Some(flight) = flight {
            if background {
                let (cache, key, target) = (self.clone(), key.clone(), target.clone());
                std::thread::spawn(move || {
                    flight.get_or_init(|| cache.refresh(&key, &target, &flight));
                });
            } else {
                flight.get_or_init(|| self.refresh(&key, target, &flight));
            }
        }
        self.read(&key, target)
    }

    /// Spends one of the account's usage-limit resets, then reads its usage again (its windows start over). Takes
    /// seconds: never while holding the engine's lock.
    pub fn reset(&self, target: &UsageTarget) -> Result<ResetOutcome, ResetProblem> {
        let outcome = spend_reset(target);
        if outcome.is_ok() {
            self.force(target);
        }
        outcome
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
            name: target.name.clone(),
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

    fn refresh(&self, key: &str, target: &UsageTarget, flight: &Arc<OnceLock<()>>) {
        let result = fetch(target, self.keys.as_deref());
        self.landed(key, target, flight, result);
    }

    /// Keeps what request `flight` found, unless the account was forgotten meanwhile ([`UsageCache::forget`]).
    fn landed(&self, key: &str, target: &UsageTarget, flight: &Arc<OnceLock<()>>, result: Result<Fetched, Failure>) {
        let mut entries = self.lock();
        let mine = |entry: &&mut Entry| entry.flight.as_ref().is_some_and(|f| Arc::ptr_eq(f, flight));
        let Some(entry) = entries.get_mut(key).filter(mine) else { return };
        entry.flight = None;
        // Keep the previous successful reading on failure until its retention period expires.
        match result {
            Ok(fetched) => {
                entry.last = Some(fetched);
                entry.problem = None;
                entry.busy_until = None;
            }
            Err(failure) => {
                // Once per change: a signed-out account fails the same way every few minutes.
                if entry.problem != Some(failure.problem) || failure.busy_for.is_some() {
                    // Which account: each fails on its own, and several look like one failing again otherwise.
                    let account = target.account.dir.as_deref().and_then(|d| d.file_name());
                    let account = account.map_or("default".into(), |name| name.to_string_lossy());
                    eprintln!("usage of {} ({account}): {}", target.plugin.id(), failure.why);
                }
                entry.problem = Some(failure.problem);
                entry.busy_until = failure.busy_for.map(|wait| Instant::now() + wait);
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Spends one of the account's usage-limit resets, without reading its usage again (see [`UsageCache::reset`]).
/// Takes seconds: never while holding the engine's lock.
pub fn spend_reset(target: &UsageTarget) -> Result<ResetOutcome, ResetProblem> {
    if !target.source.offers_reset() {
        return Err(ResetProblem::NotOffered);
    }
    let at = target.plugin.usage_location(&target.home, &target.account, &target.set).ok_or(ResetProblem::SignedOut)?;
    // Named once: tried again after a failed answer, it isn't spent a second time.
    let request = uuid::Uuid::new_v4().to_string();
    let outcome = spend(target, &at, &request);
    if outcome == Err(ResetProblem::Failed) {
        return spend(target, &at, &request);
    }
    outcome
}

/// Asks the provider to spend one reset, named `request`.
fn spend(target: &UsageTarget, at: &duolo_agent::UsageLocation, request: &str) -> Result<ResetOutcome, ResetProblem> {
    // Offered (checked first), so no query means no credentials to send.
    let query = target.source.reset(at, unix_now(), request).ok_or(ResetProblem::SignedOut)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .user_agent("duolo")
        .build()
        .into();
    let mut request = agent.post(query.url);
    for (name, value) in &query.headers {
        request = request.header(*name, value.as_str());
    }
    let mut response = request.send_json(&query.body).map_err(|_| ResetProblem::Failed)?;
    match response.status().as_u16() {
        401 | 403 => return Err(ResetProblem::SignedOut),
        200..=299 => {}
        _ => return Err(ResetProblem::Failed),
    }
    let body: serde_json::Value = response.body_mut().read_json().map_err(|_| ResetProblem::Failed)?;
    (query.parse)(&body).ok_or(ResetProblem::Failed)
}

/// Why a reading failed: for the account, and for the log (never with the token).
#[derive(Debug)]
struct Failure {
    problem: UsageProblem,
    why: String,
    /// The provider said to wait this long before asking again.
    busy_for: Option<Duration>,
}

impl Failure {
    fn new(problem: UsageProblem, why: impl Into<String>) -> Self {
        Self { problem, why: why.into(), busy_for: None }
    }
}

/// How long a 429 says to wait: `Retry-After` in seconds (the form these providers use), an hour at most.
fn busy_for(retry_after: Option<&str>) -> Duration {
    let asked = retry_after.and_then(|v| v.trim().parse::<u64>().ok()).map(Duration::from_secs);
    asked.unwrap_or(BUSY_FOR).min(Duration::from_secs(60 * 60))
}

/// Maximum number of sequential HTTP/command steps allowed per usage fetch.
const MAX_STEPS: usize = 8;

/// Read credentials and fetch usage from the provider (never includes tokens in error strings).
fn fetch(target: &UsageTarget, keys: Option<&dyn UsageKeys>) -> Result<Fetched, Failure> {
    let signed_out = |why: &str| Failure::new(UsageProblem::SignedOut, why);
    let mut at = target
        .plugin
        .usage_location(&target.home, &target.account, &target.set)
        .ok_or_else(|| signed_out("no folder"))?;
    at.env_remove = target.env_remove.clone();
    if let Some(keys) = keys {
        for name in &target.saved {
            let value = keys
                .get(target.plugin.id(), &target.account.id(), name)
                .map_err(|err| Failure::new(UsageProblem::Failed, format!("cannot read the saved {name}: {err}")))?;
            at.saved.extend(value.map(|value| (name.clone(), value)));
        }
    }
    let plan = target.source.plan(&at, unix_now()).map_err(|why| match why {
        duolo_agent::NoQuery::SignedOut => signed_out("no token"),
        duolo_agent::NoQuery::Expired => Failure::new(UsageProblem::Expired, "the token has expired"),
    })?;
    match plan {
        duolo_agent::UsagePlan::Http(query) => fetch_http(&query),
        duolo_agent::UsagePlan::Steps { email, plan, renews_at, mut stepper } => {
            fetch_steps(email, plan, renews_at, &mut *stepper, &at.env_remove)
        }
    }
}

fn fetch_http(query: &duolo_agent::UsageQuery) -> Result<Fetched, Failure> {
    let signed_out = |why: &str| Failure::new(UsageProblem::SignedOut, why);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .user_agent("duolo")
        .build()
        .into();
    let mut request = agent.get(&query.url);
    for (name, value) in query.headers() {
        request = request.header(name, value);
    }
    let failed = |why: String| Failure::new(UsageProblem::Failed, why);
    let mut response = request.call().map_err(|err| failed(format!("no answer: {err}")))?;
    match response.status().as_u16() {
        401 | 403 if query.renewable => return Err(Failure::new(UsageProblem::Expired, "the token was refused")),
        401 | 403 => return Err(signed_out("the token was refused")),
        429 => {
            let wait = busy_for(response.headers().get("retry-after").and_then(|v| v.to_str().ok()));
            let why = format!("too many requests, waiting {}s", wait.as_secs());
            return Err(Failure { busy_for: Some(wait), ..failed(why) });
        }
        200..=299 => {}
        status => return Err(failed(format!("answered {status}"))),
    }
    let body: serde_json::Value =
        response.body_mut().read_json().map_err(|err| failed(format!("unreadable answer: {err}")))?;
    let report = query.parse(&body);
    finish_report(report, query.email.clone(), query.plan.clone(), query.renews_at)
}

fn fetch_steps(
    email: Option<String>,
    plan: Option<String>,
    renews_at: Option<u64>,
    stepper: &mut dyn duolo_agent::UsageStepper,
    env_remove: &[String],
) -> Result<Fetched, Failure> {
    use duolo_agent::StepAction;
    let mut action = stepper.start();
    for _ in 0..MAX_STEPS {
        match action {
            StepAction::Done(report) => return finish_report(report, email, plan, renews_at),
            StepAction::SignedOut(why) => return Err(Failure::new(UsageProblem::SignedOut, why)),
            StepAction::Expired(why) => return Err(Failure::new(UsageProblem::Expired, why)),
            StepAction::RateLimited { retry_after, why } => {
                let wait = busy_for(retry_after.as_deref());
                return Err(Failure { busy_for: Some(wait), ..Failure::new(UsageProblem::Failed, why) });
            }
            StepAction::Failed(why) => return Err(Failure::new(UsageProblem::Failed, why)),
            StepAction::Http(req) => {
                let input = run_http_step(&req);
                action = stepper.step(input);
            }
            StepAction::Command(mut cmd) => {
                if cmd.command.env_remove.is_empty() && !env_remove.is_empty() {
                    cmd.command.env_remove = env_remove.to_vec();
                }
                let input = run_command_step(&cmd);
                action = stepper.step(input);
            }
        }
    }
    Err(Failure::new(UsageProblem::Failed, "usage fetch exceeded step limit"))
}

fn run_http_step(req: &duolo_agent::UsageHttpRequest) -> duolo_agent::StepInput {
    use duolo_agent::{HttpMethod, StepInput};
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(req.timeout))
        .http_status_as_error(false)
        .user_agent("duolo")
        .build()
        .into();
    let response = match req.method {
        HttpMethod::Get => {
            let mut r = agent.get(&req.url);
            for (k, v) in &req.headers {
                r = r.header(k.as_str(), v.as_str());
            }
            r.call()
        }
        HttpMethod::Post => {
            let mut r = agent.post(&req.url);
            for (k, v) in &req.headers {
                r = r.header(k.as_str(), v.as_str());
            }
            if let Some(ct) = req.content_type {
                r = r.header("Content-Type", ct);
            }
            match &req.body {
                Some(body) => r.send(body.as_str()),
                None => r.send_empty(),
            }
        }
    };
    let mut response = match response {
        Ok(r) => r,
        Err(err) => return StepInput::HttpError(format!("no answer: {err}")),
    };
    let status = response.status().as_u16();
    let retry_after = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
    let body = response.body_mut().read_to_string().unwrap_or_default();
    StepInput::Http { status, body, retry_after }
}

fn run_command_step(cmd: &duolo_agent::UsageCommandRequest) -> duolo_agent::StepInput {
    use duolo_agent::StepInput;
    use duolo_core::process::{output_tree_with_input, Prompted};
    let Some(mut prompted) = Prompted::new(&cmd.command, None) else {
        return StepInput::CommandError("command unavailable".into());
    };
    match output_tree_with_input(&mut prompted.cmd, &[], cmd.timeout) {
        Ok(out) => StepInput::Command {
            success: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        },
        Err(err) => StepInput::CommandError(err.to_string()),
    }
}

fn finish_report(
    report: UsageReport,
    email: Option<String>,
    plan: Option<String>,
    renews_at: Option<u64>,
) -> Result<Fetched, Failure> {
    if report.windows.is_empty() && report.extra.is_none() {
        return Err(Failure::new(UsageProblem::Failed, "no usage windows in the answer"));
    }
    Ok(Fetched {
        email: report.email.clone().or(email),
        plan: report.plan.clone().or(plan),
        renews_at,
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
    fn manual_and_list_reads_join_the_initial_sidebar_request() {
        let now = Instant::now();
        let mut entry = Entry::default();
        let (first, background) = entry.request(Read::Sidebar, now);
        assert!(background);
        let first = first.unwrap();
        for mode in [Read::Manual, Read::Automatic, Read::Sidebar] {
            let (joined, background) = entry.request(mode, now);
            assert!(!background);
            assert!(Arc::ptr_eq(&first, &joined.unwrap()));
        }
    }

    /// The key was changed while a request with the old one ran: what that finds says nothing about the new one.
    #[test]
    fn a_request_from_before_the_account_was_forgotten_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(duolo_core::Paths::at(dir.path())).unwrap();
        let target = engine.usage_target_of(&AgentKind("minimax".into()), "", false).unwrap();
        let (cache, key) = (UsageCache::default(), key_of(&target));
        let start = || cache.lock().entry(key.clone()).or_default().request(Read::Manual, Instant::now()).0.unwrap();
        let old = start();
        cache.forget(&target);
        cache.landed(&key, &target, &old, Err(Failure::new(UsageProblem::SignedOut, "old key")));
        assert!(cache.cached(&target).problem.is_none(), "none is running");
        let new = start();
        cache.landed(&key, &target, &old, Err(Failure::new(UsageProblem::SignedOut, "old key")));
        assert!(cache.lock()[&key].flight.is_some(), "the new one still runs");
        cache.landed(&key, &target, &new, Ok(fetched(Instant::now())));
        let now = cache.cached(&target);
        assert!(now.problem.is_none() && now.windows.len() == 1);
    }

    #[test]
    fn a_warm_sidebar_waits_for_the_new_reading_and_manual_refresh_bypasses_the_interval() {
        let now = Instant::now();
        let mut entry = Entry { tried: Some(now), last: Some(fetched(now)), ..Entry::default() };
        assert!(entry.request(Read::Sidebar, now).0.is_none());
        let (manual, background) = entry.request(Read::Manual, now);
        assert!(manual.is_some());
        assert!(!background);
        entry.flight = None;
        let (warm, background) = entry.request(Read::Sidebar, now + REFRESH);
        assert!(warm.is_some());
        assert!(!background);
    }

    #[test]
    fn automatic_reads_back_off_after_failure_but_manual_retry_is_immediate() {
        let now = Instant::now();
        let mut entry = Entry { tried: Some(now), problem: Some(UsageProblem::Failed), ..Entry::default() };
        assert!(entry.request(Read::Automatic, now).0.is_none());
        assert!(entry.request(Read::Manual, now).0.is_some());
    }

    #[test]
    fn a_busy_provider_is_left_alone_even_by_hand_until_it_said() {
        let now = Instant::now();
        let mut entry =
            Entry { busy_until: Some(now + REFRESH), problem: Some(UsageProblem::Failed), ..Entry::default() };
        assert!(entry.request(Read::Manual, now).0.is_none());
        assert!(entry.request(Read::Sidebar, now).0.is_none());
        assert!(entry.request(Read::Manual, now + REFRESH).0.is_some());
        assert_eq!(busy_for(Some("30")), Duration::from_secs(30));
        assert_eq!(busy_for(Some("Wed, 21 Oct 2026 07:28:00 GMT")), BUSY_FOR);
        assert_eq!(busy_for(None), BUSY_FOR);
        assert_eq!(busy_for(Some("86400")), Duration::from_secs(60 * 60));
    }

    #[test]
    fn old_readings_expire_after_the_retention_period() {
        let start = Instant::now();
        let entry = Entry { last: Some(fetched(start)), ..Entry::default() };
        assert!(visible(&entry, start + REFRESH).is_some());
        assert!(visible(&entry, start + KEEP_FOR).is_none());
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
}

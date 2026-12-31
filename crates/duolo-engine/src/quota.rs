//! What happens when an agent's account runs out of usage or its sign-in expires ([`Cause`]): another account goes on,
//! or the agent waits until usage is back (docs/design/task-accounts.md).
//!
//! An agent is in one [`Phase`] at a time, or in none:
//!
//! ```text
//! a turn failed, not said why ──> Checking ── it didn't run out ──> none
//!                                    │ it did
//! the agent says it ran out ─────────┴──> is there another account?
//!                                           │ no              │ yes
//!                                           v                 v
//!                                        Waiting ── back ──> started again ── fails ──> Retrying ── fails ──> Failed
//! ```
//!
//! An expired sign-in goes the same way, but waiting doesn't bring it back: the agent waits only for accounts that are
//! signed in. Without one it stays as it is ([`Phase::SignedOut`]), and its own error says what to do.
//!
//! Any start, and the user speaking to it, ends the phase. Waiting and Failed count as waiting for the user.
//!
//! Every way it goes on (switched, tried again, usage back, the user's own word) is [`Engine::go_on`]; they only differ
//! in who picks the account. Only the user's word may pick one they left out of switching: a start that merely needs
//! the agent to run ([`Engine::start_agent`], which the window calls for the task on screen) picks as a new try does.
//! All of it is in memory: after a restart of Duolo nothing goes on by itself.
//!
//! The engine keeps the phases and decides. What an account's usage is now is read by the host, outside the engine's
//! lock (`duolo_host::quota_wait`), and handed over with [`Engine::limit_checked`] and [`Engine::quota_checked`]: both
//! ignore what was read for a phase that is over.
//!
//! A phase only holds what happened (which account ran out, when, what the user chose). Which accounts may go on
//! follows from the settings, the task and the accounts there are, all of which may change while it lasts: it is worked
//! out anew for each check ([`WaitCheck`]) and each new try, never kept.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_agent::Account;
use duolo_core::text::now_secs;
use duolo_core::{t, AgentKey, AgentKind, EventKind, TaskId, UserError};

use crate::accounts::{account_token, AccountReader};
use crate::engine::{Engine, Started};
use crate::status::AgentStatus;

/// How long after a failed start it is tried again.
const RETRY_AFTER: Duration = Duration::from_secs(5);
/// Going on after a wait and running out again within this long makes the next wait longer.
const TRIES_FOR: Duration = Duration::from_secs(30 * 60);
/// How long an account that ran out is skipped when switching, when it isn't known when it is back; one that was signed
/// out too, as the user may sign in outside Duolo ([`Engine::sign_in_works`] sees it only once an agent works with it).
const OUT_FOR: Duration = Duration::from_secs(3600);

/// Where every agent stands whose account ran out, and which accounts did.
#[derive(Debug, Default)]
pub(crate) struct Limits {
    phases: HashMap<AgentKey, Phase>,
    /// Times in a row an agent went on after a wait and ran out again, and when it last went on.
    tries: HashMap<AgentKey, (u32, Instant)>,
    /// The accounts that ran out ([`Account::id`]), until they are chosen, reset or have usage again.
    out: HashMap<(AgentKind, String), Out>,
    /// Those whose sign-in expired, and when, until they are chosen, signed in or seen working. Apart from `out`: one can
    /// be both, and signing it in brings no usage back.
    signed_out: HashMap<(AgentKind, String), Instant>,
    /// Distinct agent-reported limits awaiting delivery to local quota observers.
    reported: Vec<(String, String)>,
    /// The number of the last [`LimitCheck`].
    last_check: u64,
}

/// Why an account can't go on, as its agent said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    RanOut,
    /// Its sign-in expired or was refused.
    SignedOut,
}

/// What an agent that was stopped is told when it goes on in the same session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tell {
    /// To go on: it was in the middle of its work.
    GoOn,
    /// That the commands it had left running in the background ended with it: it waits to be woken by them.
    CommandsStopped,
    /// Nothing: it had finished, and waits for the user's next message.
    Nothing,
}

#[derive(Debug, Clone)]
pub(crate) enum Phase {
    /// A turn failed without saying why: the host reads the account's usage.
    Checking(LimitCheck),
    /// No account can go on: until usage is back.
    Waiting(QuotaWait),
    /// A start after switching accounts failed once: tried again [`RETRY_AFTER`] later.
    Retrying { since: Instant, switch: Switch },
    /// It failed again: left to the user. `seq`: the `account_switched` event that says so.
    Failed { seq: u64, switch: Switch },
    /// Its sign-in expired in the middle of its work, and no account can go on: left to the user.
    SignedOut,
}

impl Phase {
    /// Why its account is known not to go on, while the agent has not gone on yet.
    pub(crate) fn cause(&self) -> Option<Cause> {
        match self {
            Self::Checking(_) => None,
            Self::Waiting(wait) => Some(wait.cause),
            Self::Retrying { switch, .. } | Self::Failed { switch, .. } => Some(switch.cause),
            Self::SignedOut => Some(Cause::SignedOut),
        }
    }

    /// The switch it couldn't start after.
    fn switch(&self) -> Option<&Switch> {
        match self {
            Self::Retrying { switch, .. } | Self::Failed { switch, .. } => Some(switch),
            Self::Checking(_) | Self::Waiting(_) | Self::SignedOut => None,
        }
    }
}

/// An account that ran out: since when, and when it is back (Unix seconds), as far as the host read it.
#[derive(Debug, Clone)]
struct Out {
    at: Instant,
    back: Option<u64>,
    /// Who it is signed in as, when known: all their folders are marked together, and have usage again together.
    login: Option<String>,
}

/// Which accounts had run out at one moment, and what waited for usage then ([`Engine::known_out`]). Usage asked for after
/// it says something about these, and nothing about what ran out since.
#[derive(Debug, Clone, Default)]
pub struct KnownOut {
    marks: HashMap<(AgentKind, String), Instant>,
    waits: Vec<QuotaWait>,
}

impl KnownOut {
    /// When account `id` was marked, and the waits that began with it running out.
    fn of(&self, kind: &AgentKind, id: &str) -> (Option<Instant>, Vec<(AgentKey, u64, u64)>) {
        let used = |wait: &&QuotaWait| wait.kind == *kind && wait.used == id;
        let mut waits: Vec<_> = self.waits.iter().filter(used).map(|w| (w.key, w.seq, w.since)).collect();
        waits.sort_by_key(|(key, ..)| (key.task.0, key.agent));
        (self.marks.get(&(kind.clone(), id.to_string())).copied(), waits)
    }

    /// Whether `wait` had begun already.
    pub(crate) fn has(&self, wait: &QuotaWait) -> bool {
        self.waits.iter().any(|w| (w.key, w.seq, w.since) == (wait.key, wait.seq, wait.since))
    }
}

/// What was read about an account running out, when anything was.
#[derive(Debug, Clone, Default)]
pub(crate) struct Limit {
    /// When it is back (Unix seconds).
    pub back: Option<u64>,
    /// The model it ran out for; empty when not told.
    pub model: String,
}

/// A failed turn of an agent whose errors don't say whether usage ran out (`[account].checks_usage`): the host reads the
/// account's usage and answers with [`Engine::limit_checked`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitCheck {
    pub key: AgentKey,
    pub kind: AgentKind,
    pub account: Account,
    /// The model the turn ran on, empty when not told: its usage may be counted apart.
    pub model: String,
    /// Tells it from a later one of the same agent.
    pub seq: u64,
}

/// An agent waiting for usage to come back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaWait {
    pub key: AgentKey,
    pub kind: AgentKind,
    /// The `no_account_left` event it started with.
    pub seq: u64,
    /// When it started (Unix seconds).
    pub since: u64,
    /// When usage is back (Unix seconds), as far as the host read it.
    pub until: Option<u64>,
    /// The account it ran with ([`Account::id`]), and why that one can't go on.
    pub used: String,
    pub cause: Cause,
    /// The model its turn ran on, when the agent said: other models' usage doesn't matter. Empty when not told.
    pub model: String,
    /// Times in a row it went on after waiting and ran out again: each makes the next wait longer.
    pub tries: u32,
    /// The account the user chose meanwhile ([`Account::id`]): it goes on with that one at the next check.
    pub chose: Option<String>,
    /// The agent's sessions that ran out, as its errors name them (empty when they don't).
    pub sessions: Vec<String>,
    /// What the last check found, to be shown: no account is left it may go on with by itself ([`Next::Choose`]).
    pub needs_choice: bool,
}

/// Whom a waiting agent may go on with, as things are now ([`WaitCheck::next`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// This one, without waiting: the user chose it, or the one that ran out is gone and new tasks use this one.
    Now(Account),
    /// The first of these with usage again.
    Back(Vec<Account>),
    /// The one it could wait for was removed or is signed out, and so is the one new tasks use, or it is left out of
    /// switching: the user chooses.
    Choose,
}

/// A wait, and all that says who may go on, taken under the engine's lock. The accounts are listed outside it.
#[derive(Debug)]
pub struct WaitCheck {
    pub wait: QuotaWait,
    accounts: AccountReader,
    rules: Rules,
}

/// What the user set that says who may go on. [`Engine::quota_checked`] compares it with how things are by then.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rules {
    /// The account chosen for the task.
    pinned: Option<String>,
    /// The one new tasks use.
    chosen: String,
    auto_switch: bool,
    /// The accounts whose sign-in expired: waiting doesn't bring them back.
    signed_out: BTreeSet<String>,
    /// [`Engine::accounts_rev`]: the names, the order and what is left out of switching.
    rev: u64,
}

impl WaitCheck {
    /// Lists the accounts: not under the engine's lock.
    pub fn next(&self) -> Next {
        let list = self.accounts.read();
        let find = |id: &str| list.accounts.iter().find(|a| a.id() == id).cloned();
        if let Some(chose) = self.wait.chose.as_deref().and_then(find) {
            return Next::Now(chose);
        }
        let signed_in = |a: &Account| !self.rules.signed_out.contains(&a.id());
        // Only that one, so it waits rather than using up the others.
        if let Some(pinned) = self.rules.pinned.as_deref().and_then(find) {
            return if signed_in(&pinned) { Next::Back(vec![pinned]) } else { Next::Choose };
        }
        let switches = |a: &&Account| self.rules.auto_switch && !self.accounts.paused(a) && signed_in(a);
        let mut free: Vec<Account> = list.accounts.iter().filter(switches).cloned().collect();
        if !free.is_empty() {
            // The folder it runs in stands for its login: another one has the same usage, but maybe not its session.
            let used = &self.wait.used;
            if free.iter().any(|a| a.id() == *used) {
                free.retain(|a| a.id() == *used || !self.accounts.same_login(&a.id(), used));
            }
            return Next::Back(free);
        }
        // Its sign-in expired since: only switching, or the user, may move it on to another.
        if let Some(used) = find(&self.wait.used) {
            return if signed_in(&used) { Next::Back(vec![used]) } else { Next::Choose };
        }
        match find(&list.chosen(self.rules.chosen.clone())).filter(|a| !self.accounts.paused(a) && signed_in(a)) {
            Some(chosen) => Next::Now(chosen),
            None => Next::Choose,
        }
    }

    /// Account `id`, when it is one the agent waits for.
    pub(crate) fn waits_for(&self, id: &str) -> Option<Account> {
        match self.next() {
            Next::Back(accounts) => {
                let same = |a: &Account| a.id() == id || self.accounts.same_login(&a.id(), id);
                accounts.into_iter().find(same)
            }
            Next::Now(_) | Next::Choose => None,
        }
    }

    /// Which of `back` ([`Next::Back`]) goes on when nobody can tell whose usage is back: the one new tasks use, or else
    /// the one it ran with.
    pub fn untold(&self, back: &[Account]) -> Option<Account> {
        let find = |id: &str| back.iter().find(|a| a.id() == id);
        find(&self.rules.chosen).or_else(|| find(&self.wait.used)).or(back.first()).cloned()
    }
}

/// What the usage read for a [`WaitCheck`] says to do ([`Engine::quota_checked`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitStep {
    /// Keep waiting; usage is back at `until` (Unix seconds) as far as known.
    Wait { until: Option<u64> },
    /// Keep waiting, for the user to choose an account.
    Choose,
    /// Go on with this account.
    GoOn(Account),
}

/// The session an agent goes on in with another account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Went {
    /// The same one.
    On,
    /// A new one, its context being large ([`EventKind::FreshSession`]).
    Fresh,
    /// A new one: the account can't open the other's ([`Engine::leaves_for`]).
    Apart,
}

/// A switch to another account that the agent couldn't start after: the account that couldn't go on and why, the one it
/// was starting with ([`Account::id`]), and the session it goes on in.
#[derive(Debug, Clone)]
pub(crate) struct Switch {
    from: String,
    cause: Cause,
    to: String,
    went: Went,
    /// The one it was starting with was left out of switching already: the user asked for it, or nothing else is left.
    /// Leaving it out since says not to use it.
    left_out: bool,
}

impl Limits {
    /// The agents whose start is tried again ([`Engine::retry_restarts`]).
    pub(crate) fn retried(&self) -> impl Iterator<Item = AgentKey> + '_ {
        self.phases.iter().filter(|(_, phase)| matches!(phase, Phase::Retrying { .. })).map(|(key, _)| *key)
    }

    /// It starts, or the user took over: whatever phase it was in is over.
    pub(crate) fn end(&mut self, key: AgentKey) -> Option<Phase> {
        self.phases.remove(&key)
    }

    /// Its start failed: what it was started for is still to be done.
    pub(crate) fn start_failed(&mut self, key: AgentKey, before: Option<Phase>) {
        if let Some(phase) = before.filter(|phase| phase.cause().is_some()) {
            self.phases.insert(key, phase);
        }
    }

    fn waiting(&self, key: AgentKey) -> Option<&QuotaWait> {
        match self.phases.get(&key) {
            Some(Phase::Waiting(wait)) => Some(wait),
            _ => None,
        }
    }

    fn waiting_mut(&mut self, key: AgentKey) -> Option<&mut QuotaWait> {
        match self.phases.get_mut(&key) {
            Some(Phase::Waiting(wait)) => Some(wait),
            _ => None,
        }
    }

    fn waits(&self) -> impl Iterator<Item = &QuotaWait> {
        self.phases.values().filter_map(|phase| match phase {
            Phase::Waiting(wait) => Some(wait),
            _ => None,
        })
    }

    pub(crate) fn waiting_for_usage(&self, key: AgentKey) -> bool {
        self.waiting(key).is_some()
    }

    /// It waits for usage, or for its start to be tried again.
    pub(crate) fn busy(&self, key: AgentKey) -> bool {
        matches!(self.phases.get(&key), Some(Phase::Waiting(_) | Phase::Retrying { .. }))
    }

    /// Replace the unassigned sequence once a contended log has caught up. A cancelled wait stays cancelled.
    pub(crate) fn recorded(&mut self, event: &duolo_core::TaskEvent) {
        let (EventKind::NoAccountLeft { agent, .. } | EventKind::AccountSwitched { agent, resumed: false, .. }) =
            event.kind
        else {
            return;
        };
        match (&event.kind, self.phases.get_mut(&AgentKey { task: event.task, agent })) {
            (EventKind::NoAccountLeft { .. }, Some(Phase::Waiting(wait))) => wait.seq = event.seq,
            (EventKind::AccountSwitched { .. }, Some(Phase::Failed { seq, .. })) => *seq = event.seq,
            _ => {}
        }
    }

    /// Account `id` ran out of usage, which it can only do signed in, and with it the `folders` signed in to as `login`
    /// ([`Engine::same_login`]).
    fn mark_out(
        &mut self,
        kind: &AgentKind,
        id: &str,
        (login, folders): (Option<String>, Vec<String>),
        back: Option<u64>,
    ) {
        self.sign_in_works(kind, id);
        let out = Out { at: Instant::now(), back, login };
        self.out.extend(folders.into_iter().map(|id| ((kind.clone(), id), out.clone())));
    }

    /// Whether what is marked under `key` is account `id` of `kind`, by its login too.
    fn same(&self, kind: &AgentKind, id: &str) -> impl Fn(&(AgentKind, String), &Out) -> bool {
        let key = (kind.clone(), id.to_string());
        let login = self.out.get(&key).and_then(|out| out.login.clone());
        move |of, out| *of == key || (of.0 == key.0 && login.is_some() && out.login == login)
    }

    pub(crate) fn mark_signed_out(&mut self, kind: &AgentKind, id: &str) {
        self.signed_out.insert((kind.clone(), id.to_string()), Instant::now());
    }

    /// The account is to be used again, the user having chosen it or an agent working with it: switching no longer skips it.
    pub(crate) fn not_out(&mut self, kind: &AgentKind, id: &str) {
        self.usage_back(kind, id);
        self.sign_in_works(kind, id);
    }

    /// The account has usage again, and every folder of its login. Its sign-in may still have expired.
    fn usage_back(&mut self, kind: &AgentKind, id: &str) {
        let same = self.same(kind, id);
        self.out.retain(|of, out| !same(of, out));
    }

    /// The account's sign-in works, whatever was said of it before. Its usage may still be out.
    fn sign_in_works(&mut self, kind: &AgentKind, id: &str) {
        self.signed_out.remove(&(kind.clone(), id.to_string()));
    }

    /// The host read when an account is back; nothing for one that didn't run out.
    fn note_back(&mut self, kind: &AgentKind, id: &str, back: u64) {
        let same = self.same(kind, id);
        self.out.iter_mut().filter(|(of, out)| same(of, out)).for_each(|(_, out)| out.back = Some(back));
    }

    /// When a run-out account is back (Unix seconds), as far as known.
    pub(crate) fn back_at(&self, kind: &AgentKind, id: &str) -> Option<u64> {
        self.out.get(&(kind.clone(), id.to_string()))?.back
    }

    /// Not to be switched to now: it isn't back yet, or ran out lately and nobody knows when it is, or its sign-in
    /// expired lately.
    pub(crate) fn is_out(&self, kind: &AgentKind, id: &str) -> bool {
        let of = (kind.clone(), id.to_string());
        let spent = self.out.get(&of).is_some_and(|out| match out.back {
            Some(back) => back > now_secs(),
            None => out.at.elapsed() < OUT_FOR,
        });
        spent || self.signed_out.get(&of).is_some_and(|at| at.elapsed() < OUT_FOR)
    }

    /// The accounts of `kind` that ran out, and how long ago.
    pub(crate) fn out_since<'a>(&'a self, kind: &'a AgentKind) -> impl Iterator<Item = (&'a str, Duration)> {
        self.out.iter().filter(move |((of, _), _)| of == kind).map(|((_, id), out)| (id.as_str(), out.at.elapsed()))
    }

    /// The accounts of `kind` whose sign-in expired, however long ago: what waits isn't started with one because time
    /// passed, it would only fail and wait no more.
    pub(crate) fn signed_out(&self, kind: &AgentKind) -> BTreeSet<String> {
        self.signed_out.keys().filter(|(of, _)| of == kind).map(|(_, id)| id.clone()).collect()
    }

    /// Why the agent's account stopped it in the middle of its work, when it did.
    pub(crate) fn stopped(&self, key: AgentKey) -> Option<Cause> {
        self.phases.get(&key)?.cause()
    }

    /// Account `used` of `kind` ran out: noted for the quota observers.
    fn report(&mut self, kind: &AgentKind, used: &str) {
        let limit = (kind.0.clone(), used.to_string());
        if self.reported.len() < 256 && !self.reported.contains(&limit) {
            self.reported.push(limit);
        }
    }
}

// Running out: what is said, and what follows.
impl Engine {
    pub fn take_quota_limits(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.accounts.limits.reported)
    }

    /// Record structured limit errors even when automatic account switching is off. Whether `error`, of the agent's
    /// `session` (empty when not told), was its account's (out of usage or signed out) and is said by switching accounts
    /// or waiting. An expired sign-in with no account to go on with is not, nor a refused key of the user's own, which
    /// every account would run on: the agent's own words say what to do.
    pub(crate) fn agent_failed(&mut self, key: AgentKey, error: &str, session: &str) -> bool {
        let Ok(plugin) = self.plugin_of(key) else { return false };
        let kind = plugin.kind();
        if plugin.is_sign_in_error(error) {
            return !self.on_own_key(key) && self.account_signed_out(key, &kind);
        }
        if !plugin.is_limit_error(error) {
            return false;
        }
        self.out_of_usage(key, &kind, Limit::default());
        if let Some(wait) = self.accounts.limits.waiting_mut(key).filter(|w| !w.sessions.iter().any(|s| s == session)) {
            wait.sessions.push(session.to_string());
        }
        true
    }

    /// `key` runs on a key of the user's own: what comes of it says nothing about its account's sign-in.
    fn on_own_key(&self, key: AgentKey) -> bool {
        let Ok(plugin) = self.plugin_of(key) else { return false };
        let cwd = self.state.task(key.task).map(|task| task.folder().to_path_buf()).unwrap_or_default();
        let (home, account, set) = (self.home_of(key), self.used_account(key), self.user_env(&plugin.kind()));
        plugin.uses_own_key(&home, &account, &set, &cwd, self.runs_in_chat(key))
    }

    /// A turn of `key` on `model` failed without saying why: when its agent's usage can tell, the host reads it.
    pub(crate) fn turn_failed(&mut self, key: AgentKey, model: String) {
        let Ok(plugin) = self.plugin_of(key) else { return };
        if !plugin.checks_usage() || self.accounts.limits.busy(key) {
            return;
        }
        let kind = plugin.kind();
        let Some(account) = self.accounts.used.get(&key).cloned() else { return };
        let limits = &mut self.accounts.limits;
        limits.last_check += 1;
        let check = LimitCheck { key, kind, account, model, seq: limits.last_check };
        limits.phases.insert(key, Phase::Checking(check));
    }

    /// The failed turns whose account's usage is still to be read, outside the engine's lock.
    pub fn limit_checks(&self) -> Vec<LimitCheck> {
        let checks = self.accounts.limits.phases.values().filter_map(|phase| match phase {
            Phase::Checking(check) => Some(check.clone()),
            _ => None,
        });
        checks.collect()
    }

    /// The host read the usage for `check`: `ran_out` with when it is back (Unix seconds, when known), or None when
    /// it wasn't used up (or can't be read). Nothing happens when the agent started again meanwhile, or another turn
    /// failed: that one is read by itself.
    pub fn limit_checked(&mut self, check: &LimitCheck, ran_out: Option<Option<u64>>) {
        let key = check.key;
        if !matches!(self.accounts.limits.phases.get(&key), Some(Phase::Checking(now)) if now.seq == check.seq) {
            return;
        }
        self.accounts.limits.end(key);
        let Some(back) = ran_out.filter(|_| self.is_running(key)) else { return };
        self.out_of_usage(key, &check.kind, Limit { back, model: check.model.clone() });
    }

    /// The account `key` runs with ran out: another one goes on, or it waits.
    fn out_of_usage(&mut self, key: AgentKey, kind: &AgentKind, limit: Limit) {
        // Reported again while it already waits (or is being restarted).
        if self.accounts.limits.busy(key) {
            return;
        }
        let used = self.used_account(key).id();
        // An account chosen for the task: only that one, so it waits rather than using up the others. Chosen while it
        // ran with another, it goes on with the task's own, leaving the one chosen for its kind as it is.
        let own = self.task_account(key);
        let next = match &own {
            Some(account) => {
                self.accounts.limits.report(kind, &used);
                let login = self.same_login(kind, &used);
                self.accounts.limits.mark_out(kind, &used, login, limit.back);
                Some(account.clone()).filter(|a| a.id() != used)
            }
            None => self.ran_out(kind, &used, limit.back),
        };
        match next {
            Some(account) => {
                self.restart_after_limit(key, &used, Cause::RanOut, account);
            }
            None => self.wait_for_quota(key, kind, &used, Cause::RanOut, limit),
        }
    }

    /// The sign-in of the account `key` runs with expired: another one goes on, or it waits for the usage of one that is
    /// signed in. False when neither can be: an agent that keeps to its account, or no other is signed in.
    fn account_signed_out(&mut self, key: AgentKey, kind: &AgentKind) -> bool {
        // Reported by another of its sessions while it already waits (or is being restarted).
        if self.accounts.limits.busy(key) {
            return true;
        }
        let used = self.used_account(key).id();
        let own = self.task_account(key);
        let next = match &own {
            Some(account) => {
                self.accounts.limits.mark_signed_out(kind, &used);
                Some(account.clone()).filter(|a| a.id() != used)
            }
            None => self.signed_out(kind, &used),
        };
        if let Some(account) = next {
            return self.restart_after_limit(key, &used, Cause::SignedOut, account);
        }
        if own.is_none() {
            let (wait, next) = self.wait_of(key, kind, &used, Cause::SignedOut, String::new());
            // Not for one that couldn't take its conversation along then either.
            let goes = |to: &Account| !self.would_start_over(key, to);
            if matches!(&next, Some(Next::Back(accounts)) if accounts.iter().any(goes)) {
                self.start_waiting(wait, next, None);
                return true;
            }
        }
        self.accounts.limits.phases.insert(key, Phase::SignedOut);
        false
    }

    /// Account `used` of `kind` ran out (a session's or a review's; `back`: when it is back, when that was read):
    /// noted for the quota observers, and the account to go on with ([`Engine::next_instead`]). None when switching is
    /// off or no account can be used now.
    pub(crate) fn ran_out(&mut self, kind: &AgentKind, used: &str, back: Option<u64>) -> Option<Account> {
        self.accounts.limits.report(kind, used);
        // It can only run out signed in.
        self.accounts.limits.sign_in_works(kind, used);
        if self.auto_switch_account() != Some(true) {
            return None;
        }
        let login = self.same_login(kind, used);
        self.accounts.limits.mark_out(kind, used, login, back);
        self.next_instead(kind, used)
    }

    /// The same for one whose sign-in expired, which is no usage limit to report.
    pub(crate) fn signed_out(&mut self, kind: &AgentKind, used: &str) -> Option<Account> {
        self.accounts.limits.mark_signed_out(kind, used);
        if self.auto_switch_account() != Some(true) {
            return None;
        }
        self.next_instead(kind, used)
    }

    /// The review of `task` as account `used` of `kind` ran on a key of the user's own, which no other account changes.
    pub(crate) fn reviews_on_own_key(&self, task: TaskId, kind: &AgentKind, used: &str) -> bool {
        let Ok(plugin) = self.agents.get(kind) else { return false };
        let set = self.user_env(kind);
        let dir = (!used.is_empty()).then(|| used.into());
        let account = Account { dir, ..Account::default_account() };
        let cwd = self.state.task(task).map(|task| task.worktree.clone()).unwrap_or_default();
        plugin.review_uses_own_key(&plugin.home_for(&self.live.home, &account, &set), &account, &set, &cwd)
    }

    /// The account of `kind` to go on with instead of `used`: the chosen one when something else already moved on from
    /// `used`, otherwise the next one that can be used as far as known, chosen from now on.
    fn next_instead(&mut self, kind: &AgentKind, used: &str) -> Option<Account> {
        let free = |a: &Account| {
            !self.account_note(kind, &a.id()).paused && !self.accounts.limits.is_out(kind, &a.id()) && a.id() != used
        };
        // Something else already moved on, unless to an account that has run out too.
        let chosen = self.chosen_account(kind);
        if free(&chosen) {
            return Some(chosen);
        }
        let next = next_account(&self.ordered_accounts(kind).ok()?, used, &free)?;
        // Not saved, it is the next one for this agent all the same.
        if let Err(err) = self.save_chosen_account(kind, &next.id()) {
            eprintln!("cannot save the switched account: {err:#}");
            duolo_core::errors::failed("accounts.save", &err);
        }
        Some(next)
    }

    /// The agent whose account `from` can't go on (`cause`) goes on with account `to`: in a new session when its context
    /// is large, otherwise the same one. A start that fails is tried once more ([`Engine::retry_restarts`]).
    /// False when it is left as it is, its sign-in expired: it can't take its conversation along.
    pub(crate) fn restart_after_limit(&mut self, key: AgentKey, from: &str, cause: Cause, to: Account) -> bool {
        // Told what to do by a handoff then.
        let left = self.leaves_for(key, &to);
        let large = if self.fresh_session_on_switch() && !left { self.large_context(key) } else { None };
        if let Some(context) = large {
            match self.fresh_session(key, context, &to) {
                Ok(next) if self.is_running(next) => {
                    self.say_switched(next, from, cause, &to.id(), Went::Fresh, true);
                    return true;
                }
                Ok(next) => {
                    self.retry_later(next, from, cause, &to, true);
                    return true;
                }
                Err(err) => {
                    eprintln!("fresh session after switching accounts: {err:#}");
                    duolo_core::errors::failed("agent.fresh_session", &err);
                }
            }
        }
        if cause == Cause::SignedOut && self.would_start_over(key, &to) {
            self.accounts.limits.phases.insert(key, Phase::SignedOut);
            return false;
        }
        match self.go_on(key, from, &to, false, Some(cause), Tell::GoOn) {
            Ok(Started { saved: Err(err) }) => {
                eprintln!("cannot save the switch to another account: {err:#}");
                duolo_core::errors::failed("accounts.save", &err);
            }
            Ok(_) => {}
            Err(_) => self.retry_later(key, from, cause, &to, false),
        }
        true
    }

    /// Stops `key` and starts it again with account `to`, in place of `from`. `fresh`: in the new session made for it.
    /// `cause`: why `from` can't go on, which is said in the task ([`EventKind::AccountSwitched`]); None when it could.
    /// An error means that it doesn't run.
    fn go_on(
        &mut self,
        key: AgentKey,
        from: &str,
        to: &Account,
        fresh: bool,
        cause: Option<Cause>,
        tell: Tell,
    ) -> Result<Started> {
        let went = self.goes(key, to, fresh);
        self.preserve_unsent(key);
        self.stop_agent(key);
        // When the account turns out not to have its conversation, it stops there: its request isn't given again.
        if went == Went::On {
            self.keep_session.insert(key);
        }
        let started = self.spawn_as(key, false, Some(to))?;
        // A new session is told what to do by its handoff.
        if went == Went::On {
            match tell {
                Tell::GoOn => {
                    self.queue_message(key, continue_message(from, &to.id(), cause == Some(Cause::RanOut)));
                }
                Tell::CommandsStopped => self.queue_message(key, t("account.commandsStopped")),
                Tell::Nothing => {}
            }
        }
        if let Some(cause) = cause {
            self.say_switched(key, from, cause, &to.id(), went, true);
        }
        Ok(started)
    }

    /// The session `key` goes on in with account `to`.
    fn goes(&self, key: AgentKey, to: &Account, fresh: bool) -> Went {
        if fresh {
            Went::Fresh
        } else if self.leaves_for(key, to) {
            Went::Apart
        } else {
            Went::On
        }
    }

    fn retry_later(&mut self, key: AgentKey, from: &str, cause: Cause, to: &Account, fresh: bool) {
        let left_out = self.plugin_of(key).is_ok_and(|p| self.account_note(&p.kind(), &to.id()).paused);
        let switch = Switch { from: from.to_string(), cause, to: to.id(), went: self.goes(key, to, fresh), left_out };
        self.accounts.limits.phases.insert(key, Phase::Retrying { since: Instant::now(), switch });
        self.ask_again(key);
    }

    /// Starts after switching accounts that failed: tried once more after [`RETRY_AFTER`]; failing again is said in
    /// the task and waits for the user ([`Engine::restart_failed`]). Starting an agent is quick: called with each
    /// snapshot.
    pub fn retry_restarts(&mut self) {
        let due = |(key, phase): (&AgentKey, &Phase)| match phase {
            Phase::Retrying { since, switch } if since.elapsed() >= RETRY_AFTER => Some((*key, switch.clone())),
            _ => None,
        };
        let due: Vec<(AgentKey, Switch)> = self.accounts.limits.phases.iter().filter_map(due).collect();
        for (key, switch) in due {
            self.accounts.limits.end(key);
            if self.state.task(key.task).and_then(|t| t.agent(key.agent)).is_none() {
                continue;
            }
            match self.switch_again(key, &switch) {
                Ok(Started { saved: Err(err) }) => {
                    eprintln!("cannot save the switch to another account: {err:#}");
                    duolo_core::errors::failed("accounts.save", &err);
                }
                Ok(_) => {}
                Err(_) => {
                    let to = self.account_to_retry(key, &switch).map_or_else(|| switch.to.clone(), |a| a.id());
                    let seq = self.say_switched(key, &switch.from, switch.cause, &to, switch.went, false);
                    let switch = Switch { left_out: switch.left_out && to == switch.to, to, ..switch };
                    self.accounts.limits.phases.insert(key, Phase::Failed { seq, switch });
                }
            }
        }
    }

    /// Starts an agent that couldn't start after switching accounts, for someone who only needs it to run: the switch
    /// tried again. None when nothing of the kind is left to do.
    pub(crate) fn start_after_switching(&mut self, key: AgentKey) -> Option<Result<()>> {
        let switch = self.accounts.limits.phases.get(&key)?.switch()?.clone();
        Some(self.switch_again(key, &switch).and_then(|started| started.saved))
    }

    /// Goes on with a switch the agent couldn't start after.
    fn switch_again(&mut self, key: AgentKey, switch: &Switch) -> Result<Started> {
        let to = self.account_to_retry(key, switch);
        let to = to.ok_or_else(|| {
            let agent = self.state.task(key.task).map(|task| self.name_of(task, key.agent)).unwrap_or_default();
            UserError::ChooseAccount { agent }
        })?;
        self.go_on(key, &switch.from, &to, switch.went == Went::Fresh, Some(switch.cause), Tell::GoOn)
    }

    /// The account a failed start is tried again with: the one chosen for the task by now, else the one it was starting
    /// with, else, that one being gone or left out of switching since, the one new tasks use. None when that is left out
    /// too: the user chooses.
    fn account_to_retry(&self, key: AgentKey, switch: &Switch) -> Option<Account> {
        if let Some(pinned) = self.task_account(key) {
            return Some(pinned);
        }
        let kind = self.plugin_of(key).ok()?.kind();
        let paused = |a: &Account| self.account_note(&kind, &a.id()).paused;
        let same = self.account_at(&kind, &switch.to);
        let same = same.filter(|a| switch.left_out || !paused(a));
        same.or_else(|| Some(self.chosen_account(&kind)).filter(|a| !paused(a)))
    }

    /// Says in the task that agent `key` went on with account `to` as `from` couldn't (`cause`), or (not `resumed`)
    /// couldn't start: the event's number.
    fn say_switched(&mut self, key: AgentKey, from: &str, cause: Cause, to: &str, went: Went, resumed: bool) -> u64 {
        let event = EventKind::AccountSwitched {
            agent: key.agent,
            from: account_token(from),
            to: account_token(to),
            fresh: went == Went::Fresh,
            apart: went == Went::Apart,
            resumed,
            signed_out: cause == Cause::SignedOut && from != to,
        };
        self.record(key.task, event).unwrap_or_default()
    }
}

// Waiting for usage to come back.
impl Engine {
    /// Account `used` can't go on (`cause`) and no other can now: wait for usage to come back, said in the task
    /// ([`EventKind::NoAccountLeft`]).
    pub(crate) fn wait_for_quota(&mut self, key: AgentKey, kind: &AgentKind, used: &str, cause: Cause, limit: Limit) {
        let (wait, next) = self.wait_of(key, kind, used, cause, limit.model);
        self.start_waiting(wait, next, limit.back);
    }

    /// The wait it would be, and whom it may go on with.
    fn wait_of(
        &self,
        key: AgentKey,
        kind: &AgentKind,
        used: &str,
        cause: Cause,
        model: String,
    ) -> (QuotaWait, Option<Next>) {
        let tries = match self.accounts.limits.tries.get(&key) {
            Some(&(tries, at)) if at.elapsed() < TRIES_FOR => tries,
            _ => 0,
        };
        let wait = QuotaWait {
            key,
            kind: kind.clone(),
            seq: 0,
            since: now_secs(),
            until: None,
            used: used.into(),
            cause,
            model,
            tries,
            chose: None,
            sessions: Vec::new(),
            needs_choice: false,
        };
        let next = self.check_of(&wait).map(|check| check.next());
        (wait, next)
    }

    /// `back`: when the account it ran with is back (Unix seconds), when that was read.
    fn start_waiting(&mut self, wait: QuotaWait, next: Option<Next>, back: Option<u64>) {
        let key = wait.key;
        let limits = &self.accounts.limits;
        let back = |a: &Account| back.filter(|_| a.id() == wait.used).or_else(|| limits.back_at(&wait.kind, &a.id()));
        let until = match &next {
            Some(Next::Back(accounts)) => accounts.iter().filter_map(back).min(),
            _ => None,
        };
        let signed_out = wait.cause == Cause::SignedOut;
        let event = EventKind::NoAccountLeft { agent: key.agent, resets_at: until.map(|s| s * 1000), signed_out };
        let seq = self.record(key.task, event).unwrap_or_default();
        let wait = QuotaWait { seq, until, needs_choice: next == Some(Next::Choose), ..wait };
        self.accounts.limits.phases.insert(key, Phase::Waiting(wait));
    }

    /// What waits for usage to come back, for the host to check against the accounts' usage.
    pub fn wait_checks(&self) -> Vec<WaitCheck> {
        self.accounts.limits.waits().filter_map(|wait| self.check_of(wait)).collect()
    }

    /// The same for one agent; None when it doesn't wait.
    pub(crate) fn wait_check(&self, key: AgentKey) -> Option<WaitCheck> {
        self.check_of(self.accounts.limits.waiting(key)?)
    }

    fn check_of(&self, wait: &QuotaWait) -> Option<WaitCheck> {
        let mut accounts = self.account_reader(&wait.kind).ok()?;
        accounts.in_use.push(wait.used.clone());
        Some(WaitCheck { wait: wait.clone(), accounts, rules: self.rules_for(wait) })
    }

    fn rules_for(&self, wait: &QuotaWait) -> Rules {
        Rules {
            pinned: self.pinned_account(wait.key),
            chosen: self.chosen_account_id(&wait.kind),
            auto_switch: self.auto_switch_account() == Some(true),
            signed_out: self.accounts.limits.signed_out(&wait.kind),
            rev: self.accounts_rev(),
        }
    }

    /// The task's agent waiting for usage.
    pub fn quota_wait(&self, task: TaskId) -> Option<&QuotaWait> {
        self.accounts.limits.waits().find(|w| w.key.task == task)
    }

    /// What the host read for `check`: when accounts that are used up are back (`back`, by [`Account::id`]), and what
    /// follows. False, and nothing done, when the wait is over or what `check` was worked out from has changed since:
    /// the next check reads for that.
    pub fn quota_checked(&mut self, check: &WaitCheck, back: &[(String, u64)], next: WaitStep) -> bool {
        let read = &check.wait;
        let now = self.accounts.limits.waiting(read.key);
        let same = |w: &QuotaWait| (w.seq, w.since, &w.chose) == (read.seq, read.since, &read.chose);
        if !now.is_some_and(|wait| same(wait) && self.rules_for(wait) == check.rules) {
            return false;
        }
        for (id, back) in back {
            self.accounts.limits.note_back(&read.kind, id, *back);
        }
        let (until, needs_choice) = match next {
            WaitStep::Wait { until } => (until, false),
            WaitStep::Choose => (None, true),
            WaitStep::GoOn(to) => {
                self.accounts.limits.end(read.key);
                self.accounts.limits.tries.insert(read.key, (read.tries + 1, Instant::now()));
                let from = self.used_account(read.key).id();
                self.restart_after_limit(read.key, &from, read.cause, to);
                return true;
            }
        };
        if let Some(wait) = self.accounts.limits.waiting_mut(read.key) {
            (wait.until, wait.needs_choice) = (until, needs_choice);
        }
        true
    }

    /// The user chose account `id` of `kind`: what waits goes on with it, except tasks with their own account.
    pub(crate) fn wake_quota_waits(&mut self, kind: &AgentKind, id: &str) {
        let waits = self.accounts.limits.waits().filter(|w| w.kind == *kind && self.task_account(w.key).is_none());
        for key in waits.map(|w| w.key).collect::<Vec<_>>() {
            self.wake_quota_wait(key, id);
        }
    }

    /// What `key` waits for goes on with account `id`, which the user chose, at the next check.
    pub(crate) fn wake_quota_wait(&mut self, key: AgentKey, id: &str) {
        if let Some(wait) = self.accounts.limits.waiting_mut(key) {
            wait.chose = Some(id.to_string());
        }
    }

    /// The agents of `kind` that wait for usage.
    pub(crate) fn waiting_agents(&self, kind: &AgentKind) -> Vec<AgentKey> {
        self.accounts.limits.waits().filter(|w| w.kind == *kind).map(|w| w.key).collect()
    }

    /// The account was signed in (again): switching may use it, and what waits since its sign-in expired goes on with it,
    /// unless it ran out as well: then once its usage is back.
    pub fn signed_in(&mut self, kind: &AgentKind, id: &str) {
        self.accounts.limits.sign_in_works(kind, id);
        if self.accounts.limits.is_out(kind, id) {
            return;
        }
        let stopped = |w: &&QuotaWait| w.kind == *kind && w.cause == Cause::SignedOut && w.used == id;
        for key in self.accounts.limits.waits().filter(stopped).map(|w| w.key).collect::<Vec<_>>() {
            // Not when the user chose another one meanwhile, or one for the task.
            if self.pinned_account(key).is_none_or(|own| own == id) {
                if let Some(wait) = self.accounts.limits.waiting_mut(key) {
                    wait.chose.get_or_insert_with(|| id.to_string());
                }
            }
        }
    }

    /// The account has usage again: switching no longer skips it.
    pub(crate) fn account_back(&mut self, kind: &AgentKind, id: &str) {
        self.accounts.limits.usage_back(kind, id);
    }

    /// What is known to have run out now: taken before usage is asked for, for [`crate::ops::usage_read_again`].
    pub fn known_out(&self) -> KnownOut {
        let limits = &self.accounts.limits;
        KnownOut {
            marks: limits.out.iter().map(|(of, out)| (of.clone(), out.at)).collect(),
            waits: limits.waits().cloned().collect(),
        }
    }

    /// Account `id`, which had run out by `before`, has usage again: switching no longer skips it. False, and nothing
    /// done, when it hadn't, or ran out again since.
    pub(crate) fn back_since(&mut self, before: &KnownOut, kind: &AgentKind, id: &str) -> bool {
        let then = before.of(kind, id);
        let back = then != (None, Vec::new()) && self.known_out().of(kind, id) == then;
        if back {
            self.account_back(kind, id);
        }
        back
    }

    /// `key` got work done with the account it runs with: that one is signed in, wherever the user did it (`/login` in
    /// its terminal).
    pub(crate) fn sign_in_works(&mut self, key: AgentKey) {
        let Ok(kind) = self.plugin_of(key).map(|plugin| plugin.kind()) else { return };
        let used = self.used_account(key).id();
        // Looked into only for one that is marked: this comes with every turn.
        if self.accounts.limits.signed_out(&kind).contains(used.as_str()) && !self.on_own_key(key) {
            self.accounts.limits.sign_in_works(&kind, &used);
        }
    }

    /// Its `session` ran out of usage, tried again by itself and goes on: starting the agent again would cut that short.
    /// Not while another of its sessions that ran out (a subagent's, or the one that started it) still waits.
    pub(crate) fn goes_on_itself(&mut self, key: AgentKey, session: &str) {
        let Some(wait) = self.accounts.limits.waiting_mut(key) else { return };
        // None noted: its usage was read to tell, not said by one of them.
        if !wait.sessions.is_empty() {
            let before = wait.sessions.len();
            wait.sessions.retain(|s| s != session);
            if wait.sessions.len() == before || !wait.sessions.is_empty() {
                return;
            }
        }
        let kind = wait.kind.clone();
        self.accounts.limits.end(key);
        let used = self.used_account(key).id();
        self.accounts.limits.not_out(&kind, &used);
    }
}

// The user steps in.
impl Engine {
    /// The user's "Try now" / "Try again": the task's agent that waits for usage or failed to start goes on now, with
    /// the account it uses now. Nothing waiting any more (it went on by itself meanwhile) is `TaskChanged`: what the
    /// user saw is gone, and the agent that went on isn't stopped. A start that fails is the user's error to see.
    pub fn restart_agent(&mut self, task: TaskId) -> Result<()> {
        let stopped = |(key, phase): (&AgentKey, &Phase)| {
            (key.task == task && matches!(phase, Phase::Waiting(_) | Phase::Failed { .. })).then_some(*key)
        };
        let key = self.accounts.limits.phases.iter().find_map(stopped);
        self.restart_now(key.ok_or(UserError::TaskChanged)?)
    }

    /// `key` goes on with the account it uses now, whichever that is: the user said so. When the start fails, what it
    /// waited for is kept: the button, and going on by itself. Its account not known to have run out, the user switched
    /// with enough usage left.
    pub(crate) fn restart_now(&mut self, key: AgentKey) -> Result<()> {
        let to = self.account_to_use(key).ok_or(UserError::AgentNotRunning)?;
        self.restart_with(key, &to, Tell::GoOn)
    }

    /// The running writer `key` goes on with the account chosen for its kind: what the user may ask for after choosing
    /// another account, as running agents keep the one they started with. Nothing to do when it isn't running, already
    /// uses that account, or its task has an account of its own. `key` and `account` ([`Account::id`]): the agent and the
    /// account the user saw; another agent took over (also a new session of its kind), or another account chosen since (by
    /// switching, or on a phone) is an error, not what the user sent there. `accounts`: those of its kind, read without the
    /// lock ([`crate::ops::follow_chosen_account`]). `drop_draft`: the user knows that what is typed in its terminal and not sent
    /// is lost; without it, something typed there since the user looked is an error.
    pub(crate) fn follow_chosen_account(
        &mut self,
        key: AgentKey,
        account: &str,
        accounts: &[Account],
        drop_draft: bool,
    ) -> Result<()> {
        if self.writer_key(key.task)? != key {
            return Err(UserError::TaskChanged.into());
        }
        let kind = self.plugin_of(key)?.kind();
        self.available_agent(&kind)?;
        let Some(used) = self.started_account(key) else { return Ok(()) };
        if self.pinned_account(key).is_some() || used == account {
            return Ok(());
        }
        let to = accounts.iter().find(|a| a.id() == account).filter(|_| self.chosen_account_id(&kind) == account);
        let to = to.ok_or(UserError::AccountChanged)?;
        self.may_switch(key, to, self.input_held_id(key).filter(|_| drop_draft))?;
        self.switch_running(key, to)
    }

    /// Whether the running `key` can go on with account `to`: an error when it would start over there, or when something
    /// typed in its terminal and not sent would be lost, other than the draft the user agreed to lose ([`Engine::input_held_id`]).
    pub(crate) fn may_switch(&self, key: AgentKey, to: &Account, agreed: Option<u64>) -> Result<()> {
        let title = || self.state.task(key.task).map(|task| task.title.clone()).unwrap_or_default();
        if self.input_held_id(key).is_some_and(|held| agreed != Some(held)) {
            return Err(UserError::UnsentDraft { task: title() }.into());
        }
        if self.would_start_over(key, to) {
            return Err(UserError::WouldStartOver { task: title() }.into());
        }
        Ok(())
    }

    /// The running `key` goes on with account `to` ([`Engine::may_switch`]), told to only when it has something to go on
    /// with.
    pub(crate) fn switch_running(&mut self, key: AgentKey, to: &Account) -> Result<()> {
        let tell = if self.accounts.limits.stopped(key).is_some() || self.agent_status(key) != AgentStatus::Idle {
            Tell::GoOn
        } else if self.sessions.get(&key).is_some_and(|session| session.commands_left()) {
            Tell::CommandsStopped
        } else {
            Tell::Nothing
        };
        self.restart_with(key, to, tell)
    }

    /// Started again with account `to`, `key` could neither go on with its conversation, as which session that is isn't
    /// known (yet) or it can't be resumed, nor be handed what was said: it would get its first request once more, or go on
    /// with the latest session of the folder, which may be another task's.
    fn would_start_over(&self, key: AgentKey, to: &Account) -> bool {
        let Some(agent) = self.state.task(key.task).and_then(|t| t.agent(key.agent)) else { return false };
        let Ok(plugin) = self.plugin_of(key) else { return false };
        if self.leaves_for(key, to) {
            return false;
        }
        // As its start decides ([`Engine::spawn_chat`], [`Engine::spawn_terminal`]).
        let resumed = if self.runs_in_chat(key) {
            agent.launched && agent.session.is_some()
        } else {
            agent.launched && plugin.can_resume(agent.session.as_deref())
        };
        if !resumed {
            return self.gives_prompt(key) || !self.chat_never_started(key.task);
        }
        // Not by its id, it is the latest session of the folder.
        let latest = !self.runs_in_chat(key) && (agent.session.is_none() || !plugin.resumes_session());
        latest && crate::live::shares_folder(&self.state, key)
    }

    /// [`Engine::restart_now`] with account `to`.
    fn restart_with(&mut self, key: AgentKey, to: &Account, tell: Tell) -> Result<()> {
        self.ready_folder(key)?;
        let phase = self.accounts.limits.phases.get(&key);
        let cause = phase.and_then(Phase::cause);
        let (from, fresh) = match phase.and_then(Phase::switch) {
            Some(switch) => (switch.from.clone(), switch.went == Went::Fresh),
            None => (self.used_account(key).id(), false),
        };
        // On the same account, nothing was switched.
        let started = self.go_on(key, &from, to, fresh, cause.filter(|_| to.id() != from), tell)?;
        self.accounts.limits.tries.remove(&key);
        started.saved
    }

    /// The user spoke to the agent: it no longer waits on its own.
    pub(crate) fn user_took_over(&mut self, key: AgentKey) {
        // A launch command must not be pasted into what the user typed or queued.
        self.live.typed.remove(&key);
        self.accounts.limits.end(key);
        self.accounts.limits.tries.remove(&key);
    }

    /// The task's agent that couldn't start after switching accounts: the `account_switched` event that says so.
    pub fn restart_failed(&self, task: TaskId) -> Option<u64> {
        self.accounts.limits.phases.iter().find_map(|(key, phase)| match phase {
            Phase::Failed { seq, .. } if key.task == task => Some(*seq),
            _ => None,
        })
    }

    pub(crate) fn forget_quota_waits(&mut self, task: TaskId) {
        self.accounts.limits.phases.retain(|k, _| k.task != task);
        self.accounts.limits.tries.retain(|k, _| k.task != task);
    }
}

/// The account to switch to when `used` ran out: the next `free` one in order. `used` may have been removed since it
/// started: then from the first on.
fn next_account(accounts: &[Account], used: &str, free: &dyn Fn(&Account) -> bool) -> Option<Account> {
    let start = accounts.iter().position(|a| a.id() == used).map_or(0, |at| at + 1);
    (0..accounts.len()).map(|i| &accounts[(start + i) % accounts.len()]).find(|a| free(a)).cloned()
}

/// What an agent started again is told to go on with: that the account it used ran out and it was switched (`limit`),
/// that it was switched to another account, or, on the same account, only to go on.
pub(crate) fn continue_message(from: &str, to: &str, limit: bool) -> String {
    match (from == to, limit) {
        (true, _) => t("account.resume"),
        (false, true) => t("account.continue"),
        (false, false) => t("account.moved"),
    }
}

#[cfg(all(test, unix))]
impl Engine {
    /// The start of `key` with account `to` just failed, and is due to be tried again.
    pub(crate) fn retry_soon(&mut self, key: AgentKey, from: &str, to: &Account) {
        self.accounts.limits.end(key);
        self.retry_later(key, from, Cause::RanOut, to, false);
        if let Some(Phase::Retrying { since, .. }) = self.accounts.limits.phases.get_mut(&key) {
            *since -= RETRY_AFTER;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_agent::AccountSource;

    #[test]
    fn the_next_free_account_in_order_goes_on() {
        let accounts: Vec<_> =
            ["a", "b", "c"].map(|id| Account { dir: Some(id.into()), source: AccountSource::Duolo }).into();
        let next = |used: &str, out: &[&str]| {
            next_account(&accounts, used, &|a| a.id() != used && !out.contains(&a.id().as_str())).map(|a| a.id())
        };
        assert_eq!(next("a", &["b"]).as_deref(), Some("c"));
        assert_eq!(next("c", &[]).as_deref(), Some("a"));
        assert_eq!(next("c", &["a", "b"]), None);
        assert_eq!(next("removed", &[]).as_deref(), Some("a"));
    }

    #[test]
    fn an_account_is_skipped_until_it_is_back_or_for_an_hour() {
        let (kind, mut limits) = (AgentKind("claude".into()), Limits::default());
        limits.note_back(&kind, "a", now_secs() + 600);
        assert!(!limits.is_out(&kind, "a") && limits.back_at(&kind, "a").is_none(), "it didn't run out");
        let alone = |id: &str| (None, vec![id.to_string()]);
        limits.mark_out(&kind, "a", alone("a"), None);
        assert!(limits.is_out(&kind, "a"));
        limits.note_back(&kind, "a", now_secs() - 1);
        assert!(!limits.is_out(&kind, "a"));
        // Out again: what was read before is old.
        limits.mark_out(&kind, "a", alone("a"), None);
        assert!(limits.is_out(&kind, "a") && limits.back_at(&kind, "a").is_none());
        limits.mark_out(&kind, "b", alone("b"), None);
        limits.not_out(&kind, "a");
        assert!(!limits.is_out(&kind, "a") && limits.is_out(&kind, "b"));
        // Two folders of one login go together, whichever is asked about.
        limits.mark_out(&kind, "a", (Some("alice".into()), vec!["a".into(), "c".into()]), None);
        limits.note_back(&kind, "c", 7);
        assert_eq!((limits.back_at(&kind, "a"), limits.back_at(&kind, "b")), (Some(7), None));
        limits.mark_out(&kind, "a", (Some("alice".into()), vec!["a".into(), "c".into()]), None);
        limits.not_out(&kind, "a");
        assert!(!limits.is_out(&kind, "c") && limits.is_out(&kind, "b"));
    }

    /// An account can be out of usage and signed out: getting over one says nothing about the other.
    #[test]
    fn signing_in_brings_no_usage_back() {
        let (kind, mut limits) = (AgentKind("claude".into()), Limits::default());
        let later = now_secs() + 3 * 86400;
        limits.mark_out(&kind, "a", (None, vec!["a".into()]), Some(later));
        limits.mark_signed_out(&kind, "a");
        limits.sign_in_works(&kind, "a");
        assert!(limits.is_out(&kind, "a") && limits.signed_out(&kind).is_empty());
        assert_eq!(limits.back_at(&kind, "a"), Some(later));
        limits.mark_signed_out(&kind, "a");
        limits.usage_back(&kind, "a");
        assert!(limits.is_out(&kind, "a"), "still signed out");
        // Tried again when switching after an hour, but nothing waits for it.
        let Some(long_ago) = Instant::now().checked_sub(OUT_FOR) else { return };
        limits.signed_out.insert((kind.clone(), "a".into()), long_ago);
        assert!(!limits.is_out(&kind, "a") && limits.signed_out(&kind).contains("a"));
        limits.mark_out(&kind, "a", (None, vec!["a".into()]), None);
        assert!(limits.signed_out(&kind).is_empty(), "it ran out, so it is signed in");
    }

    /// Whatever failed about a start, the agent is in one phase only, and what is still to be done isn't lost.
    #[test]
    fn a_failed_start_keeps_only_what_can_still_go_on() {
        let (key, mut limits) = (AgentKey { task: TaskId(1), agent: 0 }, Limits::default());
        let switch =
            Switch { from: String::new(), cause: Cause::RanOut, to: String::new(), went: Went::On, left_out: false };
        limits.phases.insert(key, Phase::Failed { seq: 7, switch: switch.clone() });
        let before = limits.end(key);
        assert!(limits.phases.is_empty());
        limits.start_failed(key, before);
        assert!(matches!(limits.phases.get(&key), Some(Phase::Failed { seq: 7, .. })));
        limits.end(key);
        limits.start_failed(key, Some(Phase::Retrying { since: Instant::now(), switch }));
        assert!(limits.busy(key), "the window started it: still to be tried again");
    }
}

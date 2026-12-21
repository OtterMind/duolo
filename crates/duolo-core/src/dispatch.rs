//! Dispatch: one global coordinating agent (the bot) splits your requests into tasks and dispatches them, then follows up, continues
//! work on a task and archives finished ones. The bot is itself a task, in its own folder; see `duolo_engine::dispatch`.
//!
//! A split is recorded as a [`Plan`]. How much the bot may do without you is the [`Autonomy`] setting: by default a plan starts
//! right away unless it is big or holds actions whose risk level ([`Risk`]) needs approval. Besides tasks and automations a plan
//! can hold generic actions ([`PlanAction`]), interpreted by the list in `duolo_engine::actions`; see docs/dispatch-bot.md.

use serde::{Deserialize, Serialize};

use crate::model::{AgentKind, AutomationId, ProjectId, TaskId};

/// 调度方案的编号，全局递增。
pub type PlanId = u64;

/// bot 拆出来、等你批准的一份方案。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: PlanId,
    /// 这份方案为了哪个需求，一句话。
    pub title: String,
    /// Unix 毫秒，和对话事件的时间一样，界面按它把方案插进对话。
    pub created_at: u64,
    pub items: Vec<PlanItem>,
    /// 新建、删除的定时任务：会在没人看着时反复运行，和任务一样等你批准。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automations: Vec<PlanAutomation>,
    /// Generic actions (clean, archive…), after tasks and automations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PlanAction>,
    /// Actions the bot ran directly because the settings didn't require approval: recorded as an approved plan so the chat shows what was done.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
    /// Started without approval because the [`Autonomy`] setting allowed it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    /// Approved but not carried out yet: the desktop app starts it (agents belong to its process), then clears this.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub starting: bool,
    /// Proposed outside the bot's task (another task's agent, the user's terminal): it always waits for approval, and the
    /// bot is neither told when it is decided nor follows its tasks. Plans from older versions are the bot's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_others: bool,
    /// 几个任务之间先定好的接口（跨仓库、前后端），各自照着做。
    #[serde(default)]
    pub agreement: Option<String>,
    /// 可能冲突的地方和谁来解决，例如"两个任务都改 api.ts，后合的那个解决冲突"。
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub status: PlanStatus,
    /// 批准或取消的时间，Unix 毫秒。
    #[serde(default)]
    pub decided_at: Option<u64>,
}

/// 方案里的一个任务：新建一个，或者接着在已有的任务上做。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub title: String,
    /// 交给写代码的 Agent 的需求，要写清楚、能单独完成。
    pub prompt: String,
    /// 新建任务时在哪个项目；接着做已有任务时不用填。
    #[serde(default)]
    pub project: Option<ProjectId>,
    /// 接着在这个已有任务上做，需求作为一句话发给它。
    #[serde(default)]
    pub task: Option<TaskId>,
    /// 谁写、谁审，不填按默认。
    #[serde(default)]
    pub writer: Option<AgentKind>,
    #[serde(default)]
    pub reviewer: Option<AgentKind>,
    /// 写完要不要审阅（只改文档之类的不用审），以及为什么。
    #[serde(default = "yes")]
    pub review: bool,
    #[serde(default)]
    pub review_note: Option<String>,
    /// 预计会改的文件，看冲突用。
    #[serde(default)]
    pub files: Vec<String>,
    /// The project's repositories a new task changes, by their folder in the project (or name), the main one first:
    /// one task across them (docs/design/multi-repo-tasks.md). Empty: one repository, as usual.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
    /// 批准后建好（或接着做）的任务。
    #[serde(default)]
    pub created: Option<TaskId>,
    /// Unticked when approved, so not done.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

/// 方案里的一个定时任务：`remove` 有值时删除它，否则新建一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanAutomation {
    /// 删除这个定时任务；这时其他字段不用填。
    #[serde(default)]
    pub remove: Option<AutomationId>,
    #[serde(default)]
    pub name: String,
    /// 5 段的 cron，按这台电脑的时区。
    #[serde(default)]
    pub cron: String,
    /// 每次交给 Agent 的需求。
    #[serde(default)]
    pub prompt: String,
    /// 每次在哪个项目里新建任务；和 `task` 都不填时不针对哪个项目。
    #[serde(default)]
    pub project: Option<ProjectId>,
    /// 每次发进这个任务接着对话。
    #[serde(default)]
    pub task: Option<TaskId>,
    #[serde(default)]
    pub agent: Option<AgentKind>,
    /// 批准后建好的定时任务。
    #[serde(default)]
    pub created: Option<AutomationId>,
    /// Unticked when approved, so not done.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

/// A generic action in a plan: `kind` is a kind from the action list (`worktree.clean`, later a plugin's `<plugin id>.<name>`);
/// that kind of action interprets `params` itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanAction {
    pub kind: String,
    #[serde(default)]
    pub params: serde_json::Value,
    /// The bot's reason, read before approving.
    #[serde(default)]
    pub reason: Option<String>,
    /// The outcome once run; None before.
    #[serde(default)]
    pub outcome: Option<ActionOutcome>,
}

/// The outcome of running an action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionOutcome {
    pub status: ActionStatus,
    /// What was done (already translated) or why it failed.
    #[serde(default)]
    pub note: String,
    /// Unix milliseconds.
    pub at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    Done,
    Failed,
    /// Unticked when approved.
    Skipped,
}

/// How risky a kind of action is; decides whether the bot may do it without approval ([`crate::Settings::needs_approval`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    /// Only looks.
    Read,
    /// Can be undone (removing build output: a rebuild brings it back).
    Reversible,
    /// Can't be undone or costs money (archiving, creating tasks).
    Hard,
    /// Leaves this computer (merge, push, open a PR, install a plugin).
    External,
}

impl Risk {
    pub const ALL: [Risk; 4] = [Risk::Read, Risk::Reversible, Risk::Hard, Risk::External];

    pub fn name(self) -> &'static str {
        match self {
            Risk::Read => "read",
            Risk::Reversible => "reversible",
            Risk::Hard => "hard",
            Risk::External => "external",
        }
    }
}

/// How much the bot may do on its own. One setting instead of a switch per risk level; see docs/mobile-bot.md.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Autonomy {
    /// Every plan and every action that changes something waits for approval.
    Ask,
    /// Plans start right away unless they are big; actions that leave this computer wait.
    #[default]
    Auto,
    /// Everything starts right away except actions that leave this computer.
    Open,
}

impl Autonomy {
    pub const ALL: [Autonomy; 3] = [Autonomy::Ask, Autonomy::Auto, Autonomy::Open];

    /// Whether an action of this risk waits for approval at this level, unless changed per risk.
    pub fn asks(self, risk: Risk) -> bool {
        match self {
            Autonomy::Ask => risk != Risk::Read,
            Autonomy::Auto | Autonomy::Open => risk == Risk::External,
        }
    }

    /// Whether a plan's tasks and automations wait for approval; `big` as `duolo_engine::dispatch` measures it.
    pub fn asks_for_plan(self, big: bool) -> bool {
        match self {
            Autonomy::Ask => true,
            Autonomy::Auto => big,
            Autonomy::Open => false,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Autonomy::Ask => "ask",
            Autonomy::Auto => "auto",
            Autonomy::Open => "open",
        }
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    /// 等你批准。
    #[default]
    Proposed,
    Approved,
    Discarded,
}

/// Results of patrols (Duolo's built-in scheduled checks that cost no tokens), kept in `State.patrol` for the home and plan cards.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatrolState {
    /// When all patrols last finished, Unix seconds.
    #[serde(default)]
    pub last_run_at: Option<u64>,
    /// Each patrol's latest result, by id.
    #[serde(default)]
    pub reports: std::collections::BTreeMap<String, PatrolReport>,
}

/// What a patrol found last time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatrolReport {
    /// Unix seconds.
    pub at: u64,
    /// How many things are worth handling; 0 means all is well.
    #[serde(default)]
    pub items: u32,
    /// How much space handling them frees (bytes); 0 when not about space.
    #[serde(default)]
    pub bytes: u64,
    /// The patrol's own details, interpreted by it.
    #[serde(default)]
    pub details: serde_json::Value,
}

/// The bot asked to be woken up later (`duolo wake add`): at a time, or once a task stops this round or is
/// archived. Duolo then hands it `message`, so it can follow up without anyone asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotWake {
    pub id: u64,
    /// Unix milliseconds.
    pub created_at: u64,
    /// What the bot wrote for itself: what to do when woken.
    pub message: String,
    /// Wake at this time, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// Wake once this task stops this round (finished, waiting for the user, failed) or is archived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_task: Option<TaskId>,
    /// `after_task` was seen working since this was set, so its next stop is the one to wait for.
    #[serde(default)]
    pub armed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_written_by_the_bot_needs_only_the_essentials() {
        let json = r#"{"id":1,"title":"Order export","created_at":5,
            "items":[{"title":"API","prompt":"Add GET /orders/export","project":"shop-api"},
                     {"title":"Docs","prompt":"Update README","task":12,"review":false}]}"#;
        let plan: Plan = serde_json::from_str(json).unwrap();
        assert_eq!(plan.status, PlanStatus::Proposed);
        assert!(plan.items[0].review, "默认要审");
        assert_eq!((plan.items[1].task, plan.items[1].review), (Some(TaskId(12)), false));
        assert!(plan.actions.is_empty() && !plan.direct && !plan.items[0].skipped);
    }

    #[test]
    fn actions_keep_their_params_as_written() {
        let json = r#"{"id":2,"title":"Clean up","created_at":5,"items":[],
            "actions":[{"kind":"worktree.clean","params":{"task":62},"reason":"idle for a week"}]}"#;
        let plan: Plan = serde_json::from_str(json).unwrap();
        assert_eq!(plan.actions[0].kind, "worktree.clean");
        assert_eq!(plan.actions[0].params["task"], 62);
        assert!(plan.actions[0].outcome.is_none());
        let again: Plan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(again, plan);
    }
}

/// Duolo Bot asks you to pick one of a few options: the last non-empty line of its message is `> option | option` (2 to 4
/// options, each non-empty and at most [`ASK_OPTION_CHARS`] characters). Desktop and phones show it as something waiting
/// for you, and hide that line in the chat. The rule and its cases: `botAsk` in mobile/contract/behavior.json.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotAsk {
    /// The last paragraph before the options line; may be empty.
    pub question: String,
    pub options: Vec<String>,
}

/// Longest option, in characters.
pub const ASK_OPTION_CHARS: usize = 40;

impl BotAsk {
    /// The choice at the end of `text`, if it has one.
    pub fn parse(text: &str) -> Option<BotAsk> {
        let (before, line) = Self::split(text)?;
        let options: Vec<String> = line.split('|').map(|o| o.trim().to_string()).collect();
        let fits = (2..=4).contains(&options.len())
            && options.iter().all(|o| !o.is_empty() && o.chars().count() <= ASK_OPTION_CHARS);
        if !fits {
            return None;
        }
        let question = before.trim_end().rsplit("\n\n").next().unwrap_or("").trim().to_string();
        Some(BotAsk { question, options })
    }

    /// `text` as the chat shows it: without the options line when it is a choice.
    pub fn shown(text: &str) -> &str {
        match Self::split(text) {
            Some((before, _)) if Self::parse(text).is_some() => before.trim_end(),
            _ => text,
        }
    }

    /// The text before the last non-empty line, and that line without its `>`, when it starts with one.
    fn split(text: &str) -> Option<(&str, &str)> {
        let trimmed = text.trim_end();
        let start = trimmed.rfind('\n').map_or(0, |i| i + 1);
        let line = trimmed[start..].trim().strip_prefix('>')?;
        Some((&trimmed[..start], line))
    }
}

#[cfg(test)]
mod ask_tests {
    use super::*;

    #[test]
    fn bot_asks_match_the_contract() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/contract/behavior.json");
        let contract: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for case in contract["botAsk"]["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let text = case["text"].as_str().unwrap();
            let ask = BotAsk::parse(text);
            let options: Option<Vec<String>> = serde_json::from_value(case["options"].clone()).unwrap();
            assert_eq!(ask.as_ref().map(|a| a.options.clone()), options, "{name}");
            assert_eq!(ask.map(|a| a.question).unwrap_or_default(), case["question"].as_str().unwrap(), "{name}");
            assert_eq!(BotAsk::shown(text), case["shown"].as_str().unwrap(), "{name}");
        }
    }
}

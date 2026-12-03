//! 调度：一个全局的调度 Agent（bot）把你的需求拆成几个互不依赖的任务，你批准后派出去，之后问它进度、
//! 让它接着在某个任务上做、归档做完的。bot 本身也是一个任务，放在专门的文件夹里，见 `duolo_engine::dispatch`。
//!
//! 拆分的方案先记成 [`Plan`]，等你批准：第一版一律先批准再派活。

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
    /// 批准后建好（或接着做）的任务。
    #[serde(default)]
    pub created: Option<TaskId>,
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
    }
}

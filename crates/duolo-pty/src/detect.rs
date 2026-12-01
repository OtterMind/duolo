//! 从屏幕内容和输出节奏判断 Agent 的状态。
//!
//! 这是第一版的启发式规则：确认请求按关键字识别，"running"按最近是否有输出识别。
//! 以后接入 hooks 和会话日志后，这里会作为兜底规则保留。

use std::time::Duration;

use crate::session::Exit;

/// 超过这个时长没有输出，就认为 Agent 停下来了。
const QUIET_THRESHOLD: Duration = Duration::from_millis(1_500);

/// 怎么从画面认出状态，由启动会话的一方按 Agent 给出。统一按小写比较，这里的文字也要是小写。
#[derive(Debug, Clone, Default)]
pub struct Rules {
    /// 出现这些文字说明 Agent 在等用户确认。
    pub approval: Vec<String>,
    /// 出现这些文字说明 Agent 正在工作，即使暂时没有新输出。
    pub busy: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    /// 正在工作。
    Running,
    /// 在等用户确认。
    NeedsInput,
    /// 空闲，等待下一条指令。
    Idle,
    Exited(Exit),
}

/// `tail` 是屏幕底部的文字，`quiet_for` 是距离最近一次输出的时长。
pub fn classify(rules: &Rules, tail: &str, quiet_for: Duration) -> AgentState {
    let lower = tail.to_lowercase();
    if rules.approval.iter().any(|m| lower.contains(m)) {
        return AgentState::NeedsInput;
    }
    if rules.busy.iter().any(|m| lower.contains(m)) || quiet_for < QUIET_THRESHOLD {
        return AgentState::Running;
    }
    AgentState::Idle
}

/// 画面底部停着一个确认框：有确认框的字样，又没有正在工作的字样（转圈那一行带着"esc to interrupt"）。
/// Agent 自己报告"在工作"时也要看这个：Claude Code 的 auto 模式拿不准、弹框问用户时，报告的还是"在工作"。
pub fn shows_dialog(rules: &Rules, tail: &str) -> bool {
    let lower = tail.to_lowercase();
    rules.approval.iter().any(|m| lower.contains(m)) && !rules.busy.iter().any(|m| lower.contains(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Duration = Duration::from_secs(10);
    const BUSY: Duration = Duration::from_millis(100);

    fn classify(tail: &str, quiet_for: Duration) -> AgentState {
        let rules = Rules { approval: vec!["1. yes".into()], busy: vec!["esc to interrupt".into()] };
        super::classify(&rules, tail, quiet_for)
    }

    #[test]
    fn approval_prompt_wins() {
        assert_eq!(classify("Allow command?\n› 1. Yes", BUSY), AgentState::NeedsInput);
        assert_eq!(classify("Proceed?\n❯ 1. YES\n  2. No\nesc to interrupt", QUIET), AgentState::NeedsInput);
    }

    #[test]
    fn spinner_means_running() {
        assert_eq!(classify("✻ Thinking… (Esc to interrupt)", QUIET), AgentState::Running);
        assert_eq!(classify("> ", BUSY), AgentState::Running);
    }

    #[test]
    fn a_dialog_is_a_question_without_a_spinner() {
        let rules = Rules { approval: vec!["do you want to proceed".into()], busy: vec!["esc to interrupt".into()] };
        let dialog = "Bash command\necho hi\nDo you want to proceed?\n❯ 1. Yes\n  2. No\nEsc to cancel · Tab to amend";
        assert!(shows_dialog(&rules, dialog));
        // 干活时它自己写的话里出现这句，底部还有转圈那一行：不算。
        assert!(!shows_dialog(&rules, "Do you want to proceed? I will ask.\n✻ Zesting… (esc to interrupt)"));
        assert!(!shows_dialog(&Rules::default(), dialog));
    }

    #[test]
    fn quiet_prompt_is_idle() {
        assert_eq!(classify("> \n? for shortcuts", QUIET), AgentState::Idle);
    }
}

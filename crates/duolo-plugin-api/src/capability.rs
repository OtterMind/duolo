//! What a plugin may ask Duolo to do. A manifest lists the capabilities it needs; the user grants them when
//! enabling the plugin, and the host refuses any call that needs one that was not granted.
//!
//! Capabilities only limit what a plugin does *through Duolo*. A plugin program is an ordinary process on
//! the user's computer, and the consent dialog says so.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A capability, written in manifests as a string such as `"task:read"` or `"net:api.example.com"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Capability {
    /// Read the overview (the same one the phone sees) and task events.
    TaskRead,
    /// Observe anonymized account quota windows and limits.
    UsageRead,
    /// Publish numeric quota windows under the plugin's own source IDs.
    UsageProvide,
    /// Create tasks.
    TaskCreate,
    /// Start reviews, switch agents, close tasks.
    TaskWrite,
    /// Send messages to an agent or interrupt it, on the user's behalf. High risk.
    AgentSend,
    /// Create auxiliary terminals and write only to terminals created by this plugin.
    TerminalOpen,
    /// A private key-value store.
    StorageOwn,
    /// Show system notifications.
    Notify,
    /// Be woken up on a cron schedule.
    Schedule,
    /// Change a new task's request, title and branch before it is created (`task.create.before`).
    HooksTransform,
    /// Change messages to agents before they are sent (`agent.prompt.before`). High risk: it can put words in
    /// the user's mouth, as `agent:send` can.
    HooksPrompt,
    /// Update the badge and busy state of its own toolbar buttons.
    UiActions,
    /// Ask the user's quick AI agent a one-off question (`agent/ask`). Uses the user's quota.
    AgentAsk,
    /// Read a task's changes and diffs (`git/changes`, `git/fileDiff`).
    GitRead,
    /// Keep which tasks may use which of its resources (`grants/*`), as the user sets in its UI.
    GrantsOwn,
    /// Keep passwords in the system's credential store (`secrets/*`), apart from other plugins.
    SecretsOwn,
    /// Open a web page (`https://`) in the user's browser when they click in its window (`url/open`).
    UrlOpen,
    /// Declares a site the plugin talks to. Enforced for web plugins (CSP); only disclosed for programs.
    Net(String),
}

/// The fixed capabilities, in the order they are shown to the user.
pub const FIXED: &[Capability] = &[
    Capability::TaskRead,
    Capability::UsageRead,
    Capability::UsageProvide,
    Capability::TaskCreate,
    Capability::TaskWrite,
    Capability::AgentSend,
    Capability::TerminalOpen,
    Capability::StorageOwn,
    Capability::Notify,
    Capability::Schedule,
    Capability::HooksTransform,
    Capability::HooksPrompt,
    Capability::UiActions,
    Capability::AgentAsk,
    Capability::GitRead,
    Capability::GrantsOwn,
    Capability::SecretsOwn,
    Capability::UrlOpen,
];

impl Capability {
    pub fn name(&self) -> String {
        match self {
            Self::UsageProvide => "usage:provide".into(),
            Self::UsageRead => "usage:read".into(),
            Self::TaskRead => "task:read".into(),
            Self::TaskCreate => "task:create".into(),
            Self::TaskWrite => "task:write".into(),
            Self::TerminalOpen => "terminal:open".into(),
            Self::AgentSend => "agent:send".into(),
            Self::StorageOwn => "storage:own".into(),
            Self::Notify => "notify".into(),
            Self::Schedule => "schedule".into(),
            Self::HooksTransform => "hooks:transform".into(),
            Self::HooksPrompt => "hooks:prompt".into(),
            Self::UiActions => "ui:actions".into(),
            Self::AgentAsk => "agent:ask".into(),
            Self::GitRead => "git:read".into(),
            Self::GrantsOwn => "grants:own".into(),
            Self::SecretsOwn => "secrets:own".into(),
            Self::UrlOpen => "url:open".into(),
            Self::Net(domain) => format!("net:{domain}"),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        if let Some(domain) = text.strip_prefix("net:") {
            return valid_domain(domain).then(|| Self::Net(domain.to_ascii_lowercase()));
        }
        FIXED.iter().find(|c| c.name() == text).cloned()
    }

    /// Acts for the user in a way they might not expect. Until there is a reviewed catalog, only plugins
    /// in development mode get these (see docs/plugin-p0.md, "Decisions").
    pub fn high_risk(&self) -> bool {
        matches!(self, Self::AgentSend | Self::HooksPrompt)
    }

    /// The least risk of a bot tool from a plugin that has this (see `BotToolSpec::risk_with`): reaching the
    /// network or sending to agents may act beyond this computer; creating or changing tasks and secrets can't be
    /// taken back.
    pub fn least_risk(&self) -> duolo_core::Risk {
        use duolo_core::Risk;
        match self {
            Self::Net(_) | Self::AgentSend | Self::AgentAsk | Self::TerminalOpen | Self::UrlOpen => Risk::External,
            Self::TaskCreate | Self::TaskWrite | Self::SecretsOwn | Self::GrantsOwn => Risk::Hard,
            Self::StorageOwn | Self::Schedule | Self::HooksTransform | Self::HooksPrompt | Self::UiActions => {
                Risk::Reversible
            }
            Self::UsageProvide | Self::UsageRead | Self::TaskRead | Self::Notify | Self::GitRead => Risk::Read,
        }
    }

    /// The interface version this capability arrived in.
    pub fn since(&self) -> (u32, u32) {
        match self {
            Self::TerminalOpen | Self::HooksPrompt | Self::AgentAsk | Self::GitRead => (1, 1),
            Self::GrantsOwn | Self::SecretsOwn => (1, 2),
            Self::UrlOpen => (1, 3),
            _ => (1, 0),
        }
    }
}

/// `example.com`, `api.example.com` or `*.example.com`: lowercase letters, digits, dots and dashes.
fn valid_domain(domain: &str) -> bool {
    let rest = domain.strip_prefix("*.").unwrap_or(domain);
    let labels: Vec<&str> = rest.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

impl TryFrom<String> for Capability {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text).ok_or_else(|| format!("unknown capability {text:?}"))
    }
}

impl From<Capability> for String {
    fn from(capability: Capability) -> Self {
        capability.name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for capability in FIXED {
            assert_eq!(Capability::parse(&capability.name()).as_ref(), Some(capability));
        }
        assert_eq!(Capability::parse("net:API.example.com"), Some(Capability::Net("api.example.com".into())));
        assert_eq!(Capability::parse("net:*.cdn.example.com").unwrap().name(), "net:*.cdn.example.com");
    }

    #[test]
    fn rejects_unknown_and_bad_domains() {
        for text in ["task", "terminal:send", "net:", "net:localhost", "net:-a.com", "net:a..com", "net:a b.com"] {
            assert_eq!(Capability::parse(text), None, "{text}");
        }
        let parsed: Result<Vec<Capability>, _> = serde_json::from_str(r#"["task:read", "net:x.io"]"#);
        assert_eq!(parsed.unwrap(), [Capability::TaskRead, Capability::Net("x.io".into())]);
        assert!(serde_json::from_str::<Capability>(r#""agent:approve""#).is_err());
    }

    #[test]
    fn putting_words_in_the_users_mouth_is_high_risk() {
        let risky: Vec<_> = FIXED.iter().filter(|c| c.high_risk()).collect();
        assert_eq!(risky, [&Capability::AgentSend, &Capability::HooksPrompt]);
        assert_eq!(Capability::parse("hooks:prompt"), Some(Capability::HooksPrompt));
    }
}

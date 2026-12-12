//! The capability gate: every call a plugin makes to the host passes here first. A call needing a capability
//! the user did not grant is refused with `capabilityDenied`; high-risk commands (sending messages to an
//! agent) are only for plugins built into Duolo or in development mode until there is a reviewed catalog.

use duolo_plugin_api::protocol::{command_capability, method_capability, ErrorCode, ExecuteParams};
use duolo_plugin_api::Capability;
use serde_json::Value;

use crate::registry::Origin;

/// What a capability lets a plugin do, in the user's language (consent dialog, `duolo plugin enable`).
pub fn describe(capability: &Capability) -> String {
    let key = match capability {
        Capability::UsageProvide => "plugin.capability.usageProvide",
        Capability::UsageRead => "plugin.capability.usageRead",
        Capability::TaskRead => "plugin.capability.taskRead",
        Capability::TaskCreate => "plugin.capability.taskCreate",
        Capability::TaskWrite => "plugin.capability.taskWrite",
        Capability::AgentSend => "plugin.capability.agentSend",
        Capability::StorageOwn => "plugin.capability.storageOwn",
        Capability::Notify => "plugin.capability.notify",
        Capability::Schedule => "plugin.capability.schedule",
        Capability::HooksTransform => "plugin.capability.hooksTransform",
        Capability::HooksPrompt => "plugin.capability.hooksPrompt",
        Capability::TerminalOpen => "plugin.capability.terminalOpen",
        Capability::UiActions => "plugin.capability.uiActions",
        Capability::AgentAsk => "plugin.capability.agentAsk",
        Capability::GitRead => "plugin.capability.gitRead",
        Capability::GrantsOwn => "plugin.capability.grantsOwn",
        Capability::SecretsOwn => "plugin.capability.secretsOwn",
        Capability::UrlOpen => "plugin.capability.urlOpen",
        Capability::Net(domain) => return duolo_core::tf("plugin.capability.net", &[("domain", domain)]),
    };
    duolo_core::t(key)
}

/// Whether a plugin with `granted` capabilities, from `origin`, may call `method` with `params`.
pub fn authorize(method: &str, params: &Value, granted: &[Capability], origin: Origin) -> Result<(), ErrorCode> {
    match method_capability(method) {
        None => Err(ErrorCode::UnknownMethod),
        Some(Some(capability)) if !granted.contains(&capability) => Err(ErrorCode::CapabilityDenied),
        // Methods, like commands, need more than the grant for a high-risk capability (`message/send`).
        Some(Some(capability)) if capability.high_risk() && !may_take_high_risk(origin) => {
            Err(ErrorCode::CapabilityDenied)
        }
        // Duolo's whole state and its old passwords are for moving a built-in plugin's old data only.
        Some(_) if is_legacy(method) && origin != Origin::Builtin => Err(ErrorCode::CapabilityDenied),
        Some(_) if method == duolo_plugin_api::protocol::method::EXECUTE => {
            let execute: ExecuteParams =
                serde_json::from_value(params.clone()).map_err(|_| ErrorCode::InvalidParams)?;
            match command_capability(&execute.command) {
                None => Err(ErrorCode::CapabilityDenied),
                Some(c) if !granted.contains(&c) => Err(ErrorCode::CapabilityDenied),
                Some(c) if c.high_risk() && !may_take_high_risk(origin) => Err(ErrorCode::CapabilityDenied),
                Some(_) => Ok(()),
            }
        }
        Some(_) => Ok(()),
    }
}

fn is_legacy(name: &str) -> bool {
    use duolo_plugin_api::protocol::method;
    matches!(name, method::LEGACY_STATE | method::LEGACY_SECRET)
}

/// Built-in plugins (reviewed with Duolo) and plugins in development (the user's own) may use high-risk
/// capabilities; installed plugins may not, whatever they were granted.
pub fn may_take_high_risk(origin: Origin) -> bool {
    matches!(origin, Origin::Builtin | Origin::Dev)
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_plugin_api::protocol::method;
    use serde_json::json;

    fn execute(command: Value) -> Value {
        json!({ "id": "1", "command": command })
    }

    #[test]
    fn every_capability_is_described() {
        duolo_core::i18n::set_locale("en");
        for capability in duolo_plugin_api::capability::FIXED {
            let text = describe(capability);
            assert!(!text.starts_with("plugin.capability."), "{capability} has no text");
        }
        assert!(describe(&Capability::Net("x.io".into())).contains("x.io"));
    }

    #[test]
    fn methods_need_their_capability() {
        let none: &[Capability] = &[];
        let read = &[Capability::TaskRead];
        assert_eq!(authorize(method::OVERVIEW, &json!(null), none, Origin::User), Err(ErrorCode::CapabilityDenied));
        assert_eq!(authorize(method::OVERVIEW, &json!(null), read, Origin::User), Ok(()));
        assert_eq!(authorize(method::LOG, &json!({}), none, Origin::User), Ok(()), "anyone may log");
        for method in [method::TERMINAL_OPEN, method::TERMINAL_WRITE] {
            assert_eq!(authorize(method, &json!({}), read, Origin::User), Err(ErrorCode::CapabilityDenied));
            assert_eq!(authorize(method, &json!({}), &[Capability::TerminalOpen], Origin::User), Ok(()));
        }
        assert_eq!(authorize("terminal/send", &json!({}), read, Origin::User), Err(ErrorCode::UnknownMethod));
        assert_eq!(authorize(method::STORAGE_SET, &json!({}), read, Origin::User), Err(ErrorCode::CapabilityDenied));
        assert_eq!(
            authorize(method::USAGE_ACCOUNTS, &json!(null), read, Origin::User),
            Err(ErrorCode::CapabilityDenied)
        );
        assert_eq!(authorize(method::USAGE_ACCOUNTS, &json!(null), &[Capability::UsageRead], Origin::User), Ok(()));
    }

    #[test]
    fn commands_need_their_capability() {
        let create = execute(json!({ "type": "create_task", "project": "p", "prompt": "x" }));
        assert_eq!(authorize(method::EXECUTE, &create, &[], Origin::User), Err(ErrorCode::CapabilityDenied));
        assert_eq!(authorize(method::EXECUTE, &create, &[Capability::TaskCreate], Origin::User), Ok(()));
        assert_eq!(
            authorize(method::EXECUTE, &json!({"id": "1"}), &[Capability::TaskCreate], Origin::User),
            Err(ErrorCode::InvalidParams)
        );
    }

    #[test]
    fn deciding_for_the_user_is_never_allowed() {
        let answer = execute(json!({ "type": "answer", "task": 1, "option": 0 }));
        let all: Vec<Capability> = duolo_plugin_api::capability::FIXED.to_vec();
        assert_eq!(authorize(method::EXECUTE, &answer, &all, Origin::Dev), Err(ErrorCode::CapabilityDenied));
    }

    #[test]
    fn only_built_in_plugins_read_the_legacy_state() {
        for legacy in [method::LEGACY_STATE, method::LEGACY_SECRET] {
            assert_eq!(authorize(legacy, &json!(null), &[], Origin::Builtin), Ok(()));
            assert_eq!(authorize(legacy, &json!(null), &[], Origin::Dev), Err(ErrorCode::CapabilityDenied));
            assert_eq!(authorize(legacy, &json!(null), &[], Origin::User), Err(ErrorCode::CapabilityDenied));
        }
        let grants = &[Capability::GrantsOwn];
        assert_eq!(authorize(method::GRANTS_SET, &json!({}), &[], Origin::User), Err(ErrorCode::CapabilityDenied));
        assert_eq!(authorize(method::GRANTS_SET, &json!({}), grants, Origin::User), Ok(()));
        assert_eq!(authorize(method::SECRETS_GET, &json!({}), grants, Origin::User), Err(ErrorCode::CapabilityDenied));
    }

    #[test]
    fn agent_send_is_only_for_development_plugins() {
        let send = execute(json!({ "type": "send_message", "task": 1, "text": "hi" }));
        let granted = &[Capability::AgentSend];
        assert_eq!(authorize(method::EXECUTE, &send, granted, Origin::User), Err(ErrorCode::CapabilityDenied));
        assert_eq!(authorize(method::EXECUTE, &send, granted, Origin::Dev), Ok(()));
        assert_eq!(authorize(method::EXECUTE, &send, granted, Origin::Builtin), Ok(()));
        assert_eq!(authorize(method::EXECUTE, &send, &[], Origin::Dev), Err(ErrorCode::CapabilityDenied));
    }

    #[test]
    fn high_risk_methods_are_only_for_built_in_and_development_plugins() {
        let granted = &[Capability::AgentSend];
        let params = json!({ "task": 1, "agent": 0, "text": "yes" });
        for method in [method::MESSAGE_SEND, method::COMMENTS_SEND, method::REVIEW_DECIDE] {
            assert_eq!(authorize(method, &params, granted, Origin::User), Err(ErrorCode::CapabilityDenied), "{method}");
            assert_eq!(authorize(method, &params, granted, Origin::Dev), Ok(()), "{method}");
            assert_eq!(authorize(method, &params, granted, Origin::Builtin), Ok(()), "{method}");
        }
    }
}

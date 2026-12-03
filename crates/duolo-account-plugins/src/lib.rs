//! Bundled account extensions. Only compiled providers can prepare an authenticated request.
use duolo_agent::{Extra, UsageLocation, UsageQuery, UsageReport, UsageSource, UsageWindow};
use duolo_engine::usage::AccountExtensions;
use serde_json::Value;
use std::path::Path;

#[path = "../../../plugins/duolo.usage-claude/provider.rs"]
mod claude;
#[path = "../../../plugins/duolo.usage-codex/provider.rs"]
mod codex;

const EXPIRY_MARGIN: u64 = 60;

fn plan_name(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let mut chars = raw.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

fn parse_time(text: &str) -> Option<u64> {
    let time = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    u64::try_from(time.timestamp()).ok()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

#[path = "../../../plugins/duolo.account-switch/policy.rs"]
mod rotation;

/// Bind active manifest declarations to the native implementations shipped in this build.
pub fn resolve(active: duolo_plugin_host::registry::NativeAccounts) -> AccountExtensions {
    let mut extensions = AccountExtensions::default();
    for (plugin, name) in active.sources {
        let source: &'static dyn UsageSource = match plugin.as_str() {
            "duolo.usage-claude" => &claude::ClaudeOauth,
            "duolo.usage-codex" => &codex::ChatGpt,
            _ => continue,
        };
        extensions.sources.insert(name, source);
    }
    if active.policies.iter().any(|p| p == "rotate_on_limit") {
        extensions.switch = Some(rotation::next);
    }
    extensions
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use duolo_agent::{Account, AccountSource};
    use duolo_core::{AgentKind, Paths};
    use duolo_engine::Engine;
    use duolo_plugin_host::{state::set_enabled, Registry};

    use super::*;

    #[test]
    fn installed_providers_meter_and_rotation_toggle_independently() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::at(temp.path());
        let state = paths.plugin_state_file();
        let mut engine = Engine::open(paths.clone()).unwrap();
        engine.set_account_extensions({
            let paths = paths.clone();
            move || resolve(Registry::load(&paths).native_accounts())
        });
        let available = |engine: &Engine, kind: &str| {
            engine.account_usage_target(&AgentKind(kind.into()), Account::default_account()).is_some()
        };
        assert!(available(&engine, "claude") && available(&engine, "codex"));
        assert_eq!(engine.auto_switch_account(), Some(true));

        set_enabled(&state, "duolo.usage-claude", false).unwrap();
        assert!(!available(&engine, "claude") && available(&engine, "codex"));
        assert!(engine.usage_targets(&AgentKind("claude".into())).is_empty());
        assert!(Registry::load(&paths).native_accounts().usage_meter);

        set_enabled(&state, "duolo.usage-meter", false).unwrap();
        assert!(!Registry::load(&paths).native_accounts().usage_meter);
        assert!(available(&engine, "codex"));

        engine.set_auto_switch_account(false);
        set_enabled(&state, "duolo.account-switch", false).unwrap();
        assert_eq!(engine.auto_switch_account(), None);
        assert!(available(&engine, "codex"));
        set_enabled(&state, "duolo.account-switch", true).unwrap();
        assert_eq!(engine.auto_switch_account(), Some(false));
        set_enabled(&state, "duolo.usage-claude", true).unwrap();
        assert!(available(&engine, "claude"));
    }

    #[test]
    fn rotation_skips_recently_exhausted_accounts_and_wraps() {
        let accounts: Vec<_> =
            ["a", "b", "c"].map(|id| Account { dir: Some(id.into()), source: AccountSource::Duolo }).into();
        assert_eq!(
            rotation::next(&accounts, "a", &|a| (a.id() == "b").then_some(Duration::ZERO)),
            Some(accounts[2].clone())
        );
        assert_eq!(rotation::next(&accounts, "c", &|_| Some(Duration::from_secs(3600))), Some(accounts[0].clone()));
        assert_eq!(rotation::next(&accounts, "c", &|_| Some(Duration::ZERO)), None);
        assert_eq!(rotation::next(&accounts[..1], "a", &|_| None), None);
    }

    /// Optional live smoke test. Regular tests only use synthetic account files.
    #[test]
    #[ignore]
    fn real_usage() {
        let paths = Paths::discover().unwrap();
        let extensions = resolve(Registry::load(&paths).native_accounts());
        let mut engine = Engine::open(paths).unwrap();
        engine.set_account_extensions(move || extensions.clone());
        let cache = duolo_engine::usage::UsageCache::default();
        for plugin in engine.agents().iter() {
            let Some(target) = engine.account_usage_target(&plugin.kind(), Account::default_account()) else {
                continue;
            };
            let report = cache.force(&target);
            println!("{}: {} windows, status {:?}", plugin.id(), report.windows.len(), report.problem);
        }
    }
}

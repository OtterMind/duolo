use super::{name_ok, native_command, output_tree_within, parse_enabled, FeatureGate, PROBE_TIMEOUT};
use crate::UserError;
use std::process::Command;
use std::process::{Output, Stdio};

fn failed(servers: &[String]) -> UserError {
    UserError::McpVerificationFailed { servers: servers.join(", ") }
}

#[derive(serde::Deserialize)]
struct Server {
    name: String,
    enabled: bool,
}

// A tolerant feature parser alone cannot prove that a listing is complete and unambiguous.
fn servers(out: &[u8]) -> Result<Vec<Server>, UserError> {
    // Derived structs also accept positional arrays. Only named fields are valid here.
    let rows: Vec<serde_json::Value> = serde_json::from_slice(out).map_err(|_| failed(&[]))?;
    if !rows.iter().all(serde_json::Value::is_object) {
        return Err(failed(&[]));
    }
    // Decode the original bytes so duplicate name/enabled fields cannot be silently overwritten.
    let items: Vec<Server> = serde_json::from_slice(out).map_err(|_| failed(&[]))?;
    let mut seen = std::collections::HashSet::new();
    for item in &items {
        if !name_ok(&item.name) || !seen.insert(&item.name) {
            return Err(failed(&[]));
        }
    }
    Ok(items)
}

// Reuse the resolved executable, shim arguments and environment. The login shell may
// finish loading while feature checks run, changing the result of another lookup.
pub(super) fn probe_command(run: &Command) -> Command {
    let mut probe = native_command(run.get_program());
    probe.args(run.get_args());
    for (key, value) in run.get_envs() {
        match value {
            Some(value) => probe.env(key, value),
            None => probe.env_remove(key),
        };
    }
    if let Some(dir) = run.get_current_dir() {
        probe.current_dir(dir);
    }
    probe
}

impl FeatureGate {
    pub(super) fn verified_args(&self, run: &Command, args: &[String]) -> Result<Vec<String>, UserError> {
        let list = |extra: &[String]| -> Result<Output, UserError> {
            let mut probe = probe_command(run);
            probe.args(&self.list).args(extra).stdin(Stdio::null());
            output_tree_within(&mut probe, PROBE_TIMEOUT).map_err(|_| failed(&[]))
        };
        let initial = list(&[])?;
        if !initial.status.success() {
            return Err(failed(&[]));
        }
        let original = servers(&initial.stdout)?;
        let enabled = parse_enabled(std::str::from_utf8(&initial.stdout).map_err(|_| failed(&[]))?);
        if !original.iter().filter(|s| s.enabled).map(|s| &s.name).eq(&enabled) {
            return Err(failed(&[]));
        }
        let mut disable: Vec<_> = enabled.iter().flat_map(|name| self.args_for(name)).collect();
        let mut config = Vec::new();
        let mut iter = args.iter();
        while let Some(flag) = iter.next() {
            if self.config_flags.contains(flag) {
                config.push(flag.clone());
                config.push(iter.next().ok_or_else(|| failed(&[]))?.clone());
            }
        }
        let mut retried = Vec::new();
        loop {
            let mut check = config.clone();
            check.extend_from_slice(&disable);
            let output = list(&check)?;
            if output.status.success() {
                let result = servers(&output.stdout)?;
                let mut problems: Vec<_> = result
                    .iter()
                    .filter(|s| s.enabled || !original.iter().any(|old| old.name == s.name))
                    .map(|s| s.name.clone())
                    .collect();
                // A disabled plugin may disappear. Every server we had to disable must be accounted for.
                problems.extend(enabled.iter().filter(|name| !result.iter().any(|s| &s.name == *name)).cloned());
                return if problems.is_empty() { Ok(disable) } else { Err(failed(&problems)) };
            }

            // Never echo raw diagnostics or transport credentials. Only retry a diagnostic naming
            // an enabled server whose disable override just created a transport-less entry.
            let stderr = std::str::from_utf8(&output.stderr).map_err(|_| failed(&[]))?;
            let message = stderr.lines().map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            let Some(name) = enabled.iter().find(|name| {
                let diagnostic = self.missing_transport.replace("{feature}", name);
                self.missing_transport.contains("{feature}")
                    && (message == diagnostic
                        || message.strip_suffix(&diagnostic).is_some_and(|prefix| prefix.ends_with(": ")))
            }) else {
                return Err(failed(&[]));
            };
            if self.fallback.is_empty() || retried.contains(&name) {
                return Err(failed(std::slice::from_ref(name)));
            }
            retried.push(name);
            disable.extend(self.fallback.iter().map(|arg| arg.replace("{feature}", name)));
        }
    }
}

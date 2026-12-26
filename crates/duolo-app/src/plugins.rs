use duolo_plugin_host::HostOptions;
/// Set by the app's environment to start in safe mode, like `duolo --safe`.
const SAFE_ENV: &str = "DUOLO_SAFE_MODE";

/// Safe mode: only built-in plugins, so a misbehaving one can be turned off from inside Duolo.
pub fn safe_mode(mut args: impl Iterator<Item = String>) -> bool {
    args.any(|a| a == duolo_cli::SAFE_ARG) || std::env::var(SAFE_ENV).is_ok_and(|v| v == "1")
}

/// Duolo's built-in plugins (`duolo-builtins`), checked once.
pub fn builtins() -> &'static duolo_plugin_host::Builtins {
    static BUILTINS: std::sync::LazyLock<duolo_plugin_host::Builtins> =
        std::sync::LazyLock::new(|| duolo_plugin_host::Builtins::new(duolo_builtins::manifests()));
    &BUILTINS
}

pub fn options() -> HostOptions {
    HostOptions {
        safe: safe_mode(std::env::args()),
        natives: duolo_builtins::natives(),
        native_program: std::env::current_exe().ok(),
        builtins: builtins().clone(),
        ..HostOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_mode_from_the_command_line() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter();
        assert!(safe_mode(args(&["Duolo", "--safe", "/repo"])));
        if std::env::var(SAFE_ENV).is_err() {
            assert!(!safe_mode(args(&["Duolo", "/repo"])));
        }
    }
}

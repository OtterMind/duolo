use super::*;
use std::fs;

const ON: &str = r#"[{"name":"db","enabled":true}]"#;
const OFF: &str = r#"[{"name":"db","enabled":false}]"#;

// Run a separate process for each query. Its account and relative files must resolve in the review folder.
fn agent(dir: &std::path::Path) -> OneShot {
    let script = dir.join("agent.sh");
    fs::write(
        &script,
        r#"set -eu
if [ "$1" = features ]; then echo 'apps stable true'; exit 0; fi
[ "$ACCOUNT" = example ] && [ -f original ] || exit 2
if [ "$1" = exec ]; then echo "$*" > ran; exit 0; fi
[ "$1 $2 $3" = 'mcp list --json' ] || exit 3
shift 3
if [ "$#" = 0 ]; then
    if [ ! -s original ]; then echo '[]'; exit 1; fi
    cat original; exit 0
fi
echo "$*" >> probes
if [ -f failure ]; then . ./failure; fi
cat result
"#,
    )
    .unwrap();
    let path = script.display().to_string();
    OneShot {
        argv: vec!["sh".into(), path.clone(), "exec".into(), "-c".into(), "mcp_servers={}".into()],
        // Git for Windows expands braces in native arguments unless globbing is disabled.
        env: vec![("ACCOUNT".into(), "example".into()), ("MSYS".into(), "noglob".into())],
        features: Some(FeatureGate {
            list: vec![path.clone(), "features".into(), "list".into()],
            disable: vec!["--disable".into(), "{feature}".into()],
            ..Default::default()
        }),
        mcp_servers: Some(FeatureGate {
            list: vec![path, "mcp".into(), "list".into(), "--json".into()],
            disable: vec!["-c".into(), "mcp_servers.{feature}.enabled=false".into()],
            missing_transport: "invalid transport in `mcp_servers.{feature}`".into(),
            fallback: vec!["-c".into(), "mcp_servers.{feature}.command=placeholder".into()],
            config_flags: vec!["-c".into(), "--disable".into()],
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn mcp_checks_the_actual_settings_each_run() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let one = agent(dir);
    let run = |original: &str, result: &str, expected: &str| {
        fs::write(dir.join("original"), original).unwrap();
        fs::write(dir.join("result"), result).unwrap();
        fs::write(dir.join("probes"), "").unwrap();
        let (mut child, _tree) = Prompted::new_in(&one, Some("go"), Some(dir)).unwrap().spawn().unwrap();
        assert!(child.wait().unwrap().success());
        let args = format!("-c mcp_servers={{}} --disable apps{expected}");
        assert_eq!(fs::read_to_string(dir.join("ran")).unwrap().trim(), format!("exec {args} go"));
        let probes = fs::read_to_string(dir.join("probes")).unwrap();
        assert_eq!(probes.lines().last(), Some(args.as_str()));
        probes
    };
    assert_eq!(run("[]", "[]", "").lines().count(), 1);
    let db = " -c mcp_servers.db.enabled=false";
    assert_eq!(run(ON, OFF, db).lines().count(), 1);
    fs::write(
        dir.join("failure"),
        r#"case "$*" in
  *'mcp_servers.plugin.command=placeholder'*) ;;
  *) printf 'Error: failed to load bootstrap configuration\n\nCaused by:\n    invalid transport\n    in `mcp_servers.plugin`\n' >&2; exit 1;;
esac
"#,
    )
    .unwrap();
    let original = r#"[{"name":"db","enabled":true},{"name":"idle","enabled":false},{"name":"plugin","enabled":true}]"#;
    let result = original.replace("true", "false");
    let disabled = format!("{db} -c mcp_servers.plugin.enabled=false");
    let probes = run(original, &result, &format!("{disabled} -c mcp_servers.plugin.command=placeholder"));
    assert_eq!(probes.lines().count(), 2);
    assert_eq!(probes.lines().next().unwrap(), format!("-c mcp_servers={{}} --disable apps{disabled}"));
}

fn blocked(original: &str, result: &str, failure: &str) -> String {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let one = agent(dir);
    fs::write(dir.join("original"), original).unwrap();
    fs::write(dir.join("result"), result).unwrap();
    fs::write(dir.join("failure"), failure).unwrap();
    let err = Prompted::new_in(&one, None, Some(dir)).unwrap().spawn().unwrap_err();
    assert!(!dir.join("ran").exists());
    assert!(!err.to_string().contains("private"));
    match err.get_ref().and_then(|e| e.downcast_ref::<crate::UserError>()) {
        Some(crate::UserError::McpVerificationFailed { servers }) => servers.clone(),
        _ => panic!("unexpected error: {err}"),
    }
}

#[test]
fn mcp_blocks_unverified_or_changed_listings() {
    assert_eq!(
        parse_enabled(
            r#"[{"name":"db","enabled":true},{"name":"idle","enabled":false},{"name":"a.b","enabled":true}]"#
        ),
        ["db"]
    );
    assert_eq!(blocked(ON, ON, ""), "db");
    blocked("", "[]", "");
    blocked(ON, "[]", "");
    blocked("[]", OFF, "");
    blocked("[]", ON, "");
    for bad in [
        r#"[["db",true]]"#,
        r#"[["db",false]]"#,
        r#"[{"name":"db","enabled":true,"enabled":false}]"#,
        r#"[{"name":"db","enabled":false},{"name":"db","enabled":false}]"#,
        r#"[{"name":"db","enabled":"false"}]"#,
        "private",
        "{}",
        r#"[{"name":"db"}]"#,
        r#"[{"name":"a.b","enabled":true}]"#,
    ] {
        blocked(bad, "[]", "");
        blocked(ON, bad, "");
    }
    blocked(ON, OFF, "cat result; echo private >&2; exit 1\n");
    blocked(ON, OFF, "echo 'invalid transport in `mcp_servers.unknown`' >&2; exit 1\n");
    assert_eq!(blocked(ON, OFF, "echo 'invalid transport in `mcp_servers.db`' >&2; exit 1\n"), "db");
}

#[cfg(unix)]
#[test]
fn mcp_timeout_blocks_spawn() {
    let start = Instant::now();
    blocked(ON, OFF, "sleep 60\n");
    assert!(start.elapsed() >= PROBE_TIMEOUT);
    assert!(start.elapsed() < Duration::from_secs(45));
}

#[test]
fn mcp_probes_reuse_the_resolved_agent_and_account() {
    let mut run = command("sh");
    run.arg("shim").env("ACCOUNT", "example").env_remove("OTHER_ACCOUNT").current_dir("work");
    let probe = mcp::probe_command(&run);
    assert_eq!(probe.get_program(), run.get_program());
    assert!(probe.get_args().eq(run.get_args()));
    assert!(probe.get_envs().eq(run.get_envs()));
    assert_eq!(probe.get_current_dir(), run.get_current_dir());
}

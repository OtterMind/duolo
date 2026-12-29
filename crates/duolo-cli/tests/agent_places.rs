//! Every command looks for agents in the same places: one that `duolo doctor` finds can review too.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run(cmd: &mut Command) -> Output {
    let out = cmd.stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{cmd:?}: {out:?}");
    out
}

#[test]
fn an_agent_only_in_npms_own_prefix_is_found_by_every_command() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let bin = path("packages/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(path("shop")).unwrap();
    std::fs::write(path(".npmrc"), "prefix=~/packages\n").unwrap();
    let agent = bin.join("duolo-test-toy");
    std::fs::write(&agent, "#!/bin/sh\n[ \"$1\" = --version ] && echo 1.5.32 && exit\necho '[PASS] looks fine'\n")
        .unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();

    // macOS checks a file the first time it runs, longer than a version is waited for while other tests run new ones.
    run(Command::new(&agent).arg("--version"));

    let plugin = path("data/agents/toy");
    std::fs::create_dir_all(&plugin).unwrap();
    let manifest = "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"duolo-test-toy\"\n[review]\nargs = []\n";
    std::fs::write(plugin.join("agent.toml"), manifest).unwrap();

    // Ahead of it, one that can't be run: every command, each a process of its own, goes on to the one that can.
    let broken = path("broken/duolo-test-toy");
    std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
    std::fs::write(&broken, "#!/usr/bin/env duolo-no-such-node\n").unwrap();
    std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).unwrap();
    let search = format!("{}:/usr/bin:/bin", broken.parent().unwrap().display());

    let clean = |program: &str, cwd: &Path| {
        let mut cmd = Command::new(program);
        cmd.current_dir(cwd).env_clear().env("HOME", dir.path()).env("PATH", &search);
        cmd.env("GIT_CONFIG_NOSYSTEM", "1").env("DUOLO_HOME", path("data"));
        cmd
    };
    let git = |args: &[&str]| {
        let user = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        run(clean("git", &path("shop")).args(user).args(args));
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "start"]);
    let duolo = |args: &[&str]| run(clean(env!("CARGO_BIN_EXE_duolo"), &path("shop")).args(args));

    let doctor = String::from_utf8(duolo(&["doctor"]).stdout).unwrap();
    assert!(doctor.lines().any(|line| line.starts_with('✓') && line.contains("1.5.32")), "{doctor}");
    duolo(&["new", "add a readme"]);
    let review = String::from_utf8(duolo(&["review", "1", "--reviewer", "toy"]).stdout).unwrap();
    assert!(review.contains("[PASS] looks fine"), "{review}");
}

//! The command line with the desktop's WSL hosts, as the dispatch bot uses it: `duolo status` and `duolo ls` show a
//! host's tasks as `wsl:<distro>/<number>`, and commands for one run there. A stand-in for `wsl.exe` runs the
//! command with a home folder of its own (the distro's), as WSL would; the real thing runs in CI's WSL job.

#![cfg(unix)]

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

struct Machine {
    _dir: tempfile::TempDir,
    desktop: PathBuf,
    distro_home: PathBuf,
    wsl: PathBuf,
}

/// This computer with one WSL host, Ubuntu, that has this build's `duolo` installed and a project with one task; and
/// a second, Debian, that has nothing installed.
fn machine() -> Machine {
    let dir = tempfile::tempdir().unwrap();
    let desktop = dir.path().join("desktop");
    let distro_home = dir.path().join("ubuntu-home");
    let bin = distro_home.join(".duolo/bin").join(duolo_host::rpc::build());
    std::fs::create_dir_all(&bin).unwrap();
    symlink(env!("CARGO_BIN_EXE_duolo"), bin.join("duolo")).unwrap();
    std::fs::create_dir_all(&desktop).unwrap();
    let hosts = r#"{"hosts":[
        {"id":"wsl:Ubuntu","name":"Ubuntu","launch":{"kind":"wsl","distro":"Ubuntu"}},
        {"id":"wsl:Debian","name":"Debian","launch":{"kind":"wsl","distro":"Debian"}}]}"#;
    std::fs::write(desktop.join("hosts.json"), hosts).unwrap();
    // Whatever this computer's language is: what it says is checked.
    std::fs::write(desktop.join("settings.json"), r#"{"language":"en"}"#).unwrap();
    // `wsl.exe -d <distro> --exec <program> <args>…`: the program in the distro, with its home and not Windows'
    // environment.
    let wsl = dir.path().join("wsl.exe");
    let homes = dir.path().display();
    std::fs::write(
        &wsl,
        format!(
            "#!/bin/sh\ndistro=$2\nshift 3\nhome={homes}/$(echo \"$distro\" | tr A-Z a-z)-home\nmkdir -p \"$home\"\n\
             exec env -u DUOLO_HOME -u DUOLO_TEST_WSL_EXE HOME=\"$home\" \"$@\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wsl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let machine = Machine { _dir: dir, desktop, distro_home, wsl };
    // A project with a task in the distro.
    let shop = machine.distro_home.join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    let added = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["add", &shop.display().to_string()])
        .env("DUOLO_HOME", machine.distro_home.join(".duolo"))
        .output()
        .unwrap();
    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
    let state_file = machine.distro_home.join(".duolo/state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    state["tasks"] = serde_json::json!([{
        "id": 1, "project": "shop", "title": "Fix the cart", "prompt": "Fix it", "branch": "duolo/1-fix",
        "base": "main", "worktree": shop.join("wt1").display().to_string(), "created_at": 1_700_000_000u64,
        "agents": [{ "id": 1, "kind": "shell", "role": "shell" }], "reviewer": "shell"
    }]);
    state["next_task_id"] = 2.into();
    std::fs::write(&state_file, serde_json::to_vec(&state).unwrap()).unwrap();
    machine
}

impl Machine {
    fn duolo(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(args)
            .env("DUOLO_HOME", &self.desktop)
            .env("DUOLO_TEST_WSL_EXE", &self.wsl)
            .output()
            .unwrap()
    }

    fn remote_task(&self) -> Value {
        let state: Value =
            serde_json::from_slice(&std::fs::read(self.distro_home.join(".duolo/state.json")).unwrap()).unwrap();
        state["tasks"][0].clone()
    }
}

fn text(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

/// The bot's view (`duolo status --json`): the host's projects and tasks next to this computer's, named its way, and
/// the host it couldn't ask said so rather than left out silently.
#[test]
fn status_shows_the_hosts_tasks() {
    let m = machine();
    let out = m.duolo(&["status", "--json"]);
    assert!(out.status.success(), "{}", text(&out));
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    let projects = status["projects"].as_array().unwrap();
    let shop = projects.iter().find(|p| p["id"] == "wsl:Ubuntu/shop").expect("the host's project");
    assert_eq!(shop["host"], "wsl:Ubuntu");
    assert_eq!(shop["tasks"][0]["id"], "wsl:Ubuntu/1");
    assert_eq!(shop["tasks"][0]["title"], "Fix the cart");
    let unreachable = status["unreachable_hosts"].as_array().expect("Debian has no duolo");
    assert_eq!(unreachable[0]["host"], "wsl:Debian");

    let out = m.duolo(&["ls"]);
    assert!(text(&out).contains("#wsl:Ubuntu/1"), "{}", text(&out));
}

/// Once nobody reads the output, the hosts aren't asked: one that doesn't answer would hold up the prompt.
#[test]
fn a_list_nobody_reads_on_asks_no_host() {
    let m = machine();
    let asked = m.desktop.join("asked");
    std::fs::write(&m.wsl, format!("#!/bin/sh\ntouch '{}'\n", asked.display())).unwrap();
    let ls = |stdout: std::process::Stdio| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_duolo"));
        cmd.arg("ls").env("DUOLO_HOME", &m.desktop).env("DUOLO_TEST_WSL_EXE", &m.wsl);
        assert!(cmd.stdout(stdout).status().unwrap().success());
    };
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    ls(writer.into());
    assert!(!asked.exists());
    ls(std::process::Stdio::null());
    assert!(asked.exists(), "the stand-in is asked otherwise");
}

/// Commands for a host's task change it there, with the host's own number.
#[test]
fn commands_for_a_hosts_task_run_there() {
    let m = machine();
    let out = m.duolo(&["rename", "wsl:Ubuntu/1", "Fix", "the", "total"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(m.remote_task()["title"], "Fix the total");

    let out = m.duolo(&["send", "wsl:Ubuntu/1", "Also", "the", "tax"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(m.remote_task().to_string().contains("Also the tax"), "{}", m.remote_task());
}

/// A host without this build's `duolo` says how to get it, instead of a shell's "not found".
#[test]
fn a_host_without_duolo_says_what_to_do() {
    let m = machine();
    let out = m.duolo(&["send", "wsl:Debian/1", "hi"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("wsl:Debian"), "{}", text(&out));
    assert!(text(&out).contains("Remote hosts") && !text(&out).contains("No such file"), "{}", text(&out));
}

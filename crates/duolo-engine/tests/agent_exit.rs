//! In a program of its own: what records errors is set once a process.
#![cfg(unix)]

use std::process::Command;
use std::time::{Duration, Instant};

use duolo_core::errors::{self, Program};
use duolo_core::Paths;
use duolo_engine::Engine;

/// The agent's process starts, so no command of Duolo's fails; without a record nobody hears of it.
#[test]
fn an_agent_that_fails_to_start_is_recorded_without_its_words() {
    let dir = tempfile::tempdir().unwrap();
    let (home, repo) = (dir.path().join("home"), dir.path().join("shop"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"];
    for args in [&["init", "-q", "--template=", "-b", "main"][..], &commit] {
        assert!(Command::new("git").args(args).current_dir(&repo).status().unwrap().success());
    }
    let config = "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"[ -e left ] || { touch left; read x; exit 130; }; echo secret-words; exit 7\", \"agent\"]\n";
    std::fs::write(home.join("config.toml"), config).unwrap();
    let paths = Paths::at(&home);
    errors::install(&paths, Program::App);
    let mut engine = Engine::open(paths.clone()).unwrap();
    engine.set_agent_home(dir.path().join("user-home"));
    let project = engine.add_project(&repo).unwrap();
    let task = engine.create_task(&project, "Fix the export").unwrap();
    let key = engine.state().task(task).unwrap().key(0);
    engine.start_agent(key).unwrap();
    // The first time the user ends it, which is no failure.
    engine.write(key, b"q\r").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while engine.session(key).is_some_and(|session| session.exited_after().is_none()) {
        engine.poll_events();
        assert!(Instant::now() < deadline, "it goes on");
        std::thread::sleep(Duration::from_millis(50));
    }
    engine.poll_events();
    engine.start_agent(key).unwrap();

    let log = paths.logs().join(errors::FILE);
    let deadline = Instant::now() + Duration::from_secs(20);
    let recorded = loop {
        engine.retry_failed_resumes();
        engine.poll_events();
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("agent.start") {
            break text;
        }
        assert!(Instant::now() < deadline, "nothing recorded: {text}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(recorded.contains("agent.start.claude") && recorded.contains("exit_7.program"), "{recorded}");
    assert!(!recorded.contains("secret-words"), "what the agent said stays out: {recorded}");
    assert_eq!(recorded.lines().count(), 1, "once: {recorded}");
    engine.shutdown();
    drop(engine);

    // Codex that can't reach what it needs: nothing of Duolo's to fix, so it isn't an internal error.
    let said = "Failed to load cloud config bundle (secret-words)";
    let config =
        format!("[agents.codex]\ncommand = \"sh\"\nargs = [\"-c\", \"echo '{said}'; sleep 0.5; exit 1\", \"agent\"]\n");
    std::fs::write(home.join("config.toml"), config).unwrap();
    let mut engine = Engine::open(paths.clone()).unwrap();
    engine.set_agent_home(dir.path().join("user-home"));
    let codex = duolo_core::AgentKind("codex".into());
    let opts = duolo_engine::TaskOptions { writer: Some(codex), ..Default::default() };
    let task = engine.create_task_with(&project, "Fix the import", &opts).unwrap();
    engine.start_agent(engine.state().task(task).unwrap().key(0)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let recorded = loop {
        engine.retry_failed_resumes();
        engine.poll_events();
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if let Some(line) = text.lines().find(|line| line.contains("agent.start.codex")) {
            break line.to_string();
        }
        assert!(Instant::now() < deadline, "nothing recorded: {text}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(recorded.contains("agentCantStart") && recorded.contains("exit_1.program.network"), "{recorded}");
    assert!(!recorded.contains("internal") && !recorded.contains("secret-words"), "{recorded}");
    engine.shutdown();
}

/// An agent that doesn't ship with Duolo, added by hand: what it is called is the user's.
#[test]
fn an_agent_of_the_users_own_is_not_named() {
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agents/private-client");
    std::fs::create_dir_all(&agent).unwrap();
    let manifest = "schema = 1\nid = \"private-client\"\nname = \"Private\"\ncommand = \"sh\"\n";
    std::fs::write(agent.join("agent.toml"), manifest).unwrap();
    let engine = Engine::open(Paths::at(dir.path())).unwrap();
    let own = engine.agents().get(&duolo_core::AgentKind("private-client".into())).unwrap();
    assert_eq!(own.reported_id(), "custom");
    assert!(engine.agents().iter().filter(|p| p.package().is_some()).all(|p| p.reported_id() == p.id()));
}

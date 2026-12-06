use duolo_core::{Command, Paths, Settings, TaskId};
use duolo_engine::Engine;
use duolo_host::{view::QuitOptionsView, Runtime};
use duolo_link::Host as _;

#[test]
fn the_phone_reads_the_desktops_engine_without_a_window() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::at(temp.path().join("data"));
    std::fs::create_dir_all(paths.root()).unwrap();
    std::fs::write(paths.config_file(), "server = \"\"\n").unwrap();
    let runtime = Runtime::new(Engine::open(paths).unwrap(), &Settings::default());
    runtime.start_link("test computer".into(), "test", || {});
    let (link, phone) = runtime.link.get().unwrap();
    assert_eq!(link.status(), duolo_link::Status::Off);
    let project = temp.path().join("example");
    std::fs::create_dir(&project).unwrap();
    runtime.engine().add_project(&project).unwrap();
    assert!(duolo_link::Host::overview(phone.as_ref()).projects.iter().any(|p| p.id == "example"));
    let wake = runtime.engine().add_wake("check the build", Some(60_000), None).unwrap();
    assert!(phone.execute("cancel-wake", Command::CancelWake { wake }).ok);
    assert!(runtime.engine().state().bot_wakes.is_empty());
    let rejected = phone.execute("missing-task", Command::SendMessage { task: TaskId(987), text: "hello".into() });
    assert!(!rejected.ok);
    assert_eq!(runtime.engine().live_agent_count(), 0);
}

#[test]
fn quitting_protects_sessions_phones_and_automations_and_respects_remembered_choices() {
    let mut options = QuitOptionsView { live: 0, phones: 0, automations: 0, remembered: None };
    assert!(!options.needs_dialog());
    assert!(!options.confirm_full_quit());
    for (live, phones, automations) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
        options = QuitOptionsView { live, phones, automations, remembered: None };
        assert!(options.needs_dialog());
        assert_eq!(options.confirm_full_quit(), live > 0);
        options.remembered = Some(true);
        assert!(!options.needs_dialog());
        assert_eq!(options.confirm_full_quit(), live > 0);
        options.remembered = Some(false);
        assert!(!options.needs_dialog());
        assert!(!options.confirm_full_quit());
    }
}

#[test]
fn only_a_new_first_pairing_schedules_the_login_offer_across_restarts() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::at(temp.path());
    let settings = paths.settings_file();
    // A first pairing committed just before exit. The UI notification never ran.
    let server = "http://127.0.0.1:1";
    std::fs::write(paths.config_file(), format!("server = {server:?}")).unwrap();
    std::fs::write(
        paths.link_file(),
        format!(r#"{{"server":"{server}","everPaired":true,"offerLaunchAtLogin":true,"phones":[{{"id":"phone"}}]}}"#),
    )
    .unwrap();
    let runtime = Runtime::new(Engine::open(paths).unwrap(), &Settings::default());
    runtime.start_link("test computer".into(), "test", || {});
    let (link, _) = runtime.link.get().unwrap();
    assert!(link.login_offer_pending(&Settings::load(&settings).unwrap()));
    Settings::update(&settings, |s| s.login_asked = Some(true)).unwrap();
    assert!(!link.login_offer_pending(&Settings::load(&settings).unwrap()));
}

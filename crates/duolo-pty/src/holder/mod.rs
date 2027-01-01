//! Terminals that outlive Duolo (docs/design/agents-outlive-app.md): a small process of its own, the holder, runs the
//! agents' programs and holds their pseudo terminals. The app is connected to it once per terminal; when it quits,
//! restarts or crashes the agents go on, and the next one picks the terminals up where they are.
//!
//! The holder knows nothing of tasks: it keeps a `label` with each terminal for whoever lists them. It answers what a
//! program asks of its terminal while nobody is connected, remembers what was printed, and ends once it holds nothing
//! and nobody uses it.
//!
//! Each version of Duolo starts a holder of its own and leaves those of earlier ones alone until their last terminal
//! ends, so they are talked to by later versions: [`wire`] is only ever added to.

mod client;
mod place;
mod server;
mod wire;

pub(crate) use client::{record_not_started, Link};
pub use client::{Holder, Kept};
pub(crate) use place::UnixStream;
#[doc(hidden)]
pub use place::{listens, new_socket};
pub use server::run;
pub(crate) use wire::{
    frame, json_frame, receive, Ended, Launch, Resize, EXIT, INPUT, NOTE, OUTPUT, PAST, RESIZE, STOP, WRITTEN,
};

/// The first argument of a process that is a holder. The socket's path and the build follow.
pub const HOLD_ARG: &str = "__hold";

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::*;
    #[cfg(unix)]
    use crate::Reported;
    use crate::{Rules, Session, SessionSpec, Size};

    /// A holder in this process, as `Holder::open` finds one already running.
    fn holder(root: &Path, build: &str) -> Holder {
        server::serve_for_test(root, build);
        Holder::open(root, Path::new("/nonexistent"), build, &root.join("log")).unwrap()
    }

    fn spec(script: &str) -> SessionSpec {
        SessionSpec {
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            env: vec![("GREETING".into(), "hello".into())],
            env_remove: vec!["CARGO_MANIFEST_DIR".into()],
            size: Size::new(10, 40),
            rules: Rules::default(),
            on_output: None,
        }
    }

    #[track_caller]
    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn screen(session: &Session) -> String {
        session.with_screen(|s| s.contents())
    }

    fn alive(pid: u32) -> bool {
        if cfg!(windows) {
            let filter = format!("PID eq {pid}");
            let table = std::process::Command::new("tasklist").args(["/NH", "/FO", "CSV", "/FI", &filter]).output();
            return String::from_utf8_lossy(&table.unwrap().stdout).contains(&format!("\"{pid}\""));
        }
        let table = std::process::Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
        let state = String::from_utf8_lossy(&table.stdout).trim().to_string();
        !state.is_empty() && !state.starts_with('Z')
    }

    #[test]
    fn a_terminal_left_goes_on_and_is_picked_up_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        let script = "echo \"$GREETING:${CARGO_MANIFEST_DIR-none}\"; while read line; do echo \"got $line\"; done";
        let mut first = Session::spawn_held(spec(script), &holder, json!({ "task": 7 })).unwrap();
        wait_until("the greeting", || screen(&first).contains("hello:none"));
        first.write(b"a\n").unwrap();
        wait_until("a", || screen(&first).contains("got a"));
        wait_until("all written", || first.written());
        let pid = first.pid().unwrap();
        assert!(first.is_held() && Kept::all(dir.path())[0].is_attached());

        first.leave();
        let kept = || Kept::all(dir.path()).into_iter().next().unwrap();
        wait_until("nobody attached", || !kept().is_attached());
        assert!(kept().is_running() && kept().away_since().is_some());
        assert_eq!(kept().label(), &json!({ "task": 7 }));

        let mut second = Session::attach_held(&kept(), Rules::default(), None).unwrap();
        assert_eq!((second.pid(), second.size()), (Some(pid), Size::new(10, 40)));
        wait_until("what was there", || screen(&second).contains("got a"));
        second.write(b"b\n").unwrap();
        wait_until("b", || screen(&second).contains("got b"));
        assert_eq!(screen(&second).matches("got a").count(), 1);

        second.stop();
        assert!(second.poll_exit().is_some() && !alive(pid));
        assert!(Kept::all(dir.path()).is_empty());
    }

    /// `$!` is another number than Windows'.
    #[cfg(unix)]
    #[test]
    fn dropping_a_session_ends_the_program_and_what_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        let session = Session::spawn_held(spec("sleep 300 & echo \"pid $!\"; wait"), &holder, json!(null)).unwrap();
        wait_until("the child", || screen(&session).contains("pid "));
        let child: u32 = screen(&session).split("pid ").nth(1).unwrap().trim().parse().unwrap();
        drop(session);
        wait_until("both gone", || !alive(child) && Kept::all(dir.path()).is_empty());
    }

    #[test]
    fn how_a_program_ended_while_nobody_looked_is_known_after() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        let session = Session::spawn_held(spec("echo going; sleep 0.5; echo done; exit 3"), &holder, json!(1)).unwrap();
        wait_until("it runs", || screen(&session).contains("going"));
        session.leave();
        wait_until("it ends", || Kept::all(dir.path()).iter().all(|kept| !kept.is_running()));
        let mut later = Session::attach_held(&Kept::all(dir.path())[0], Rules::default(), None).unwrap();
        wait_until("the exit", || later.poll_exit().is_some());
        assert_eq!(later.poll_exit().unwrap().code, 3);
        assert!(screen(&later).contains("done"));
        drop(later);
        wait_until("forgotten once told", || Kept::all(dir.path()).is_empty());
    }

    /// Nobody was told how it ended, so the holder stays longer than for nothing (0.4 s in tests).
    #[test]
    fn a_program_that_ended_unseen_is_kept_when_nothing_else_runs() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        let session = Session::spawn_held(spec("echo going; sleep 0.3; echo done"), &holder, json!(1)).unwrap();
        wait_until("it runs", || screen(&session).contains("going"));
        session.leave();
        drop(holder);
        wait_until("it ends", || Kept::all(dir.path()).iter().all(|kept| !kept.is_running()));
        std::thread::sleep(Duration::from_millis(900));
        let mut later = Session::attach_held(&Kept::all(dir.path())[0], Rules::default(), None).unwrap();
        wait_until("the exit", || later.poll_exit().is_some());
        assert!(screen(&later).contains("done"));
    }

    /// An app that hangs or is suspended.
    #[test]
    fn an_app_that_does_not_read_hides_nothing_and_keeps_nothing_running() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        let script = "echo going; while :; do echo 0123456789012345678901234567890123456789; done";
        let session = Session::spawn_held(spec(script), &holder, json!(1)).unwrap();
        wait_until("it runs", || screen(&session).contains("going") || screen(&session).contains("0123"));
        let pid = session.pid().unwrap();
        session.leave();
        let (unread, ..) = Kept::all(dir.path())[0].connect().unwrap();
        // The connection is full by then.
        std::thread::sleep(Duration::from_millis(500));
        let asked = Instant::now();
        let kept = Kept::all(dir.path());
        assert!(kept.len() == 1 && kept[0].is_attached() && asked.elapsed() < Duration::from_secs(1));
        Kept::end(&kept);
        assert!(!alive(pid) && Kept::all(dir.path()).is_empty());
        drop(unread);
    }

    /// `$!` is another number than Windows'.
    #[cfg(unix)]
    #[test]
    fn stopping_waits_for_all_it_started_also_once_it_has_exited() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        for after in ["wait", "exit 0"] {
            let script = format!("(trap '' HUP; exec sleep 300) & echo \"pid $! .\"; sleep 0.2; {after}");
            let mut session = Session::spawn_held(spec(&script), &holder, json!(1)).unwrap();
            wait_until("the child", || screen(&session).contains(" ."));
            let child: u32 = screen(&session).split(' ').nth(1).unwrap().parse().unwrap();
            if after != "wait" {
                wait_until("the exit", || session.poll_exit().is_some());
            }
            assert!(alive(child), "{after}");
            session.stop();
            assert!(!alive(child) && session.poll_exit().is_some(), "{after}");
        }
    }

    #[test]
    fn a_holder_that_does_not_start_it_keeps_nobody_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let socket = new_socket(dir.path()).unwrap();
        let listener = place::UnixListener::bind(&socket).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                std::thread::sleep(Duration::from_millis(500));
                drop(stream);
            }
        });
        let holder = Holder::at(socket);
        let asked = Instant::now();
        let mut session = Session::spawn_held(spec("echo here; sleep 300"), &holder, json!(1)).unwrap();
        assert!(asked.elapsed() < Duration::from_millis(400) && !session.not_started() && session.is_held());
        session.resize(Size::new(12, 50)).unwrap();
        wait_until("it gives up", || session.not_started());
        assert!(!session.is_held() && session.poll_exit().is_none());
        let mut here = session.start_here().unwrap();
        wait_until("it runs", || screen(&here).contains("here"));
        assert_eq!((here.is_held(), here.size()), (false, Size::new(12, 50)));
        here.stop();
    }

    /// A holder that answers what it holds, and a start only after `delay`, if at all. Tells when the app has the
    /// terminal (true), or its connection ended without (false).
    fn slow_holder(root: &Path, delay: Option<Duration>) -> (Holder, std::sync::mpsc::Receiver<bool>) {
        let socket = new_socket(root).unwrap();
        let listener = place::UnixListener::bind(&socket).unwrap();
        let (told, taken) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, told) = (stream.unwrap(), told.clone());
                std::thread::spawn(move || {
                    let Ok((_, body)) = receive(&mut stream) else { return };
                    let answer = match serde_json::from_slice(&body).unwrap() {
                        wire::Ask::Start(_) => match delay {
                            Some(delay) => {
                                std::thread::sleep(delay);
                                json!({ "Ok": { "id": 1, "pid": 4_000_000, "rows": 10, "cols": 40, "age": 0 } })
                            }
                            None => return told.send(receive(&mut stream).is_ok()).unwrap(),
                        },
                        _ => json!({ "Ok": { "build": "slow", "terminals": [] } }),
                    };
                    let _ = stream.write_all(&json_frame(wire::ANSWER, &answer).unwrap());
                    if delay.is_some() && answer["Ok"]["id"] == 1 {
                        let _ = told.send(receive(&mut stream).is_ok_and(|(kind, _)| kind == wire::TAKEN));
                        std::thread::sleep(Duration::from_secs(5));
                    }
                });
            }
        });
        (Holder::at(socket), taken)
    }

    #[test]
    fn a_slow_start_is_waited_for_and_the_time_runs_from_then() {
        let dir = tempfile::tempdir().unwrap();
        // Longer than it takes to ask whether the holder is there.
        let (holder, taken) = slow_holder(dir.path(), Some(Duration::from_millis(1200)));
        let asked = Instant::now();
        let session = Session::spawn_held(spec("sleep 300"), &holder, json!(1)).unwrap();
        wait_until("it is started", || session.pid().is_some());
        assert!(taken.recv_timeout(Duration::from_secs(5)).unwrap());
        assert!(session.is_held() && session.started() >= asked + Duration::from_millis(1200));
    }

    #[test]
    fn one_stopped_during_a_slow_start_keeps_nobody_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let (holder, taken) = slow_holder(dir.path(), None);
        let mut session = Session::spawn_held(spec("sleep 300"), &holder, json!(1)).unwrap();
        let asked = Instant::now();
        session.stop();
        assert!(asked.elapsed() < Duration::from_secs(5), "{:?}", asked.elapsed());
        assert!(!session.is_starting() && !session.is_held());
        assert!(!taken.recv_timeout(Duration::from_secs(5)).unwrap(), "the holder is told by the connection's end");
    }

    /// Before its program runs, in a folder that may be gone.
    #[test]
    fn a_start_nobody_waits_for_any_more_runs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, ran) = (new_socket(dir.path()).unwrap(), dir.path().join("ran"));
        let listener = place::UnixListener::bind(&socket).unwrap();
        let launch = |file: &Path| wire::Launch {
            argv: ["sh", "-c", "echo > \"$RAN\"; sleep 300"].map(String::from).to_vec(),
            cwd: dir.path().display().to_string(),
            env: std::env::vars().chain([("RAN".into(), file.display().to_string())]).collect(),
            rows: 10,
            cols: 40,
            label: json!(1),
        };
        let app = place::UnixStream::connect(&socket).unwrap();
        let (held, _) = listener.accept().unwrap();
        let runs = || wait_until("it runs", || ran.exists());
        assert!(server::start_for_test(launch(&ran), &held, runs), "it is waited for");
        std::fs::remove_file(&ran).unwrap();
        app.shutdown(std::net::Shutdown::Both).unwrap();
        assert!(!server::start_for_test(launch(&ran), &held, || {}));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!ran.exists());
    }

    #[test]
    fn the_log_tells_what_a_start_took() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        let mut session = Session::spawn_held(spec("sleep 300"), &holder, json!("secret")).unwrap();
        wait_until("it runs", || session.pid().is_some());
        let log = || std::fs::read_to_string(dir.path().join("hold-starts.log")).unwrap_or_default();
        wait_until("the log", || log().contains("terminal 1: started in "));
        let log = log();
        assert!(log.contains("listens, build one") && log.contains("terminal 1: asked for"), "{log}");
        assert!(log.contains("(console ") && !log.contains("secret") && !log.contains("sleep"), "{log}");
        session.stop();
    }

    #[test]
    fn one_stopped_while_its_holder_is_awaited_does_not_go_on() {
        let dir = tempfile::tempdir().unwrap();
        let expected = Holder::expected();
        let session = Session::spawn_held(spec("sleep 300"), &expected, json!(1)).unwrap();
        assert!(!expected.is_gone() && session.is_held() && session.pid().is_none());
        let stopping = std::thread::spawn(move || {
            let mut session = session;
            session.stop();
        });
        std::thread::sleep(Duration::from_millis(100));
        let holder = holder(dir.path(), "one");
        expected.arrived(&holder);
        stopping.join().unwrap();
        wait_until("it ends", || Kept::all(dir.path()).iter().all(|kept| !kept.is_running()));
    }

    /// Windows' pseudo console doesn't pass these on.
    #[cfg(unix)]
    #[test]
    fn reports_are_answered_and_kept_while_nobody_is_connected() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        // Asks whether the terminal knows OSC 7501 only once the app has gone, and reports when told it does.
        let script = "stty raw -echo; printf ready; sleep 0.5; printf '\\033]7501;?\\033\\\\'; head -c 9 >/dev/null; \
                      printf '\\033]7501;state=working:app=t\\033\\\\'; sleep 30";
        let session = Session::spawn_held(spec(script), &holder, json!(1)).unwrap();
        wait_until("it runs", || screen(&session).contains("ready"));
        session.leave();
        std::thread::sleep(Duration::from_millis(900));
        let later = Session::attach_held(&Kept::all(dir.path())[0], Rules::default(), None).unwrap();
        assert_eq!((later.reported(), later.working_reports()), (Some(Reported::Working), 1));
        // Known from the agent's hooks, which are read only once.
        later.set_turn_over(true);
        later.keep_note("form", json!({ "id": 1 }));
        assert_eq!(later.reported(), Some(Reported::Done));
        wait_until("written", || later.written());
        later.leave();
        let mut last = Session::attach_held(&Kept::all(dir.path())[0], Rules::default(), None).unwrap();
        assert_eq!(last.reported(), Some(Reported::Done));
        assert_eq!(last.kept_note("form"), json!({ "id": 1 }));
        last.stop();
    }

    /// Windows' pseudo console draws the screen its own way.
    #[cfg(unix)]
    #[test]
    fn more_output_than_is_kept_still_shows_the_latest_screen() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        let script = "printf '\\033]2;busy\\007'; seq 1 40000; printf 'the end'; sleep 30";
        let session = Session::spawn_held(spec(script), &holder, json!(1)).unwrap();
        wait_until("all of it", || screen(&session).contains("the end"));
        session.leave();
        let mut later = Session::attach_held(&Kept::all(dir.path())[0], Rules::default(), None).unwrap();
        wait_until("the end again", || screen(&later).contains("39999\n40000\nthe end"));
        later.stop();
    }

    #[test]
    fn a_program_or_folder_that_is_not_there_is_said_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        let spec = SessionSpec { program: "/nonexistent/agent".into(), ..spec("") };
        let err = Session::spawn_held(spec, &holder, json!(1)).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(duolo_core::UserError::CommandNotFound { .. })), "{err:#}");
        let spec = SessionSpec { cwd: dir.path().join("gone"), ..self::spec("echo") };
        let err = Session::spawn_held(spec, &holder, json!(1)).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(duolo_core::UserError::FolderGone { .. })), "{err:#}");
        assert!(Kept::all(dir.path()).is_empty());
    }

    #[test]
    fn an_app_that_comes_later_takes_over_and_can_end_them_all() {
        let dir = tempfile::tempdir().unwrap();
        let holder = holder(dir.path(), "one");
        let mut first = Session::spawn_held(spec("printf hi; sleep 300"), &holder, json!(1)).unwrap();
        wait_until("it runs", || screen(&first).contains("hi"));
        let pid = first.pid().unwrap();
        let second = Session::attach_held(&Kept::all(dir.path())[0], Rules::default(), None).unwrap();
        wait_until("the first is let go", || first.poll_exit().is_some());
        drop(first);
        std::thread::sleep(Duration::from_millis(100));
        assert!(alive(pid), "dropping one that lost it ends nothing");
        Kept::end(&Kept::all(dir.path()));
        assert!(!alive(pid) && Kept::all(dir.path()).is_empty());
        drop(second);
    }

    /// What [`Holder::open`] starts below: this test program with [`HOLD_ARG`], which picks this test by its name.
    #[test]
    fn __hold() {
        let args: Vec<_> = std::env::args().collect();
        if let [_, arg, socket, build] = args.as_slice() {
            if arg == HOLD_ARG {
                run(Path::new(socket), build, None).unwrap();
            }
        }
    }

    #[test]
    fn a_holder_is_a_process_of_its_own_started_once() {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let program = std::env::current_exe().unwrap();
            Holder::open(dir.path(), &program, "0.0.0-test", &dir.path().join("logs").join("hold.log")).unwrap()
        };
        let first = open();
        let session = Session::spawn_held(spec("echo going; sleep 300"), &first, json!(1)).unwrap();
        wait_until("it runs", || screen(&session).contains("going"));
        let pid = session.pid().unwrap();
        session.leave();
        drop(first);
        let again = open();
        assert!(!again.is_gone());
        let mut session = Session::attach_held(&Kept::all(dir.path())[0], Rules::default(), None).unwrap();
        assert_eq!(session.pid(), Some(pid));
        wait_until("what was there", || screen(&session).contains("going"));
        session.stop();
        assert!(!alive(pid));
    }

    /// The system refuses one now and then; the next has a socket of another name.
    #[cfg(unix)]
    #[test]
    fn a_holder_that_ends_at_once_is_started_again_and_not_forever() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("duolo");
        let starts = dir.path().join("starts");
        let open = |fails: usize| {
            let _ = std::fs::remove_file(&starts);
            let script = format!(
                "#!/bin/sh\necho \"$2\" >> '{0}'\n[ $(wc -l < '{0}') -gt {fails} ] || exit 7\nexec '{1}' \"$@\"\n",
                starts.display(),
                std::env::current_exe().unwrap().display(),
            );
            // By another process: a test beside this one that forks while it is written would keep it busy (ETXTBSY).
            let write = ["-c", r#"printf %s "$1" > "$0""#];
            assert!(std::process::Command::new("sh").args(write).arg(&program).arg(script).status().unwrap().success());
            std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            Holder::open(dir.path(), &program, "0.0.0-again", &dir.path().join("hold.log"))
        };
        assert!(open(9).is_err());
        let sockets = std::fs::read_to_string(&starts).unwrap();
        let names: std::collections::HashSet<_> = sockets.lines().collect();
        assert_eq!((sockets.lines().count(), names.len()), (3, 3), "each with a name of its own");
        assert!(!open(2).unwrap().is_gone());
    }

    /// A folder something runs in can't be renamed.
    #[cfg(windows)]
    #[test]
    fn dropping_a_session_ends_all_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let (work, moved) = (dir.path().join("work"), dir.path().join("moved"));
        std::fs::create_dir(&work).unwrap();
        let holder = holder(dir.path(), "one");
        let spec = SessionSpec {
            program: "cmd".into(),
            args: vec!["/c".into(), "ping -n 300 127.0.0.1".into()],
            cwd: work.clone(),
            ..spec("")
        };
        let session = Session::spawn_held(spec, &holder, json!(null)).unwrap();
        wait_until("the child", || screen(&session).contains("127.0.0.1"));
        assert!(std::fs::rename(&work, &moved).is_err());
        drop(session);
        wait_until("all gone", || std::fs::rename(&work, &moved).is_ok());
        wait_until("forgotten", || Kept::all(dir.path()).is_empty());
    }

    /// Another version of Duolo has its own; the old one ends once nothing runs in it and nobody uses it.
    #[test]
    fn each_build_has_a_holder_and_an_unused_one_ends() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (holder(dir.path(), "old"), holder(dir.path(), "new"));
        let mut session = Session::spawn_held(spec("sleep 300"), &old, json!(1)).unwrap();
        let (run, prefix) = place::sockets(dir.path()).unwrap();
        let sockets = || {
            let entries = std::fs::read_dir(&run).unwrap().flatten();
            entries.filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix)).count()
        };
        drop(old);
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(sockets(), 2, "it still has a program running");
        session.stop();
        drop(session);
        wait_until("the old one ends", || sockets() == 1);
        assert!(!new.is_gone());
    }
}

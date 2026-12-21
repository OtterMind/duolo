use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde_json::Value;

use super::*;

/// A size a stream asked for: the watch, and the size (None: the desktop's).
type Fit = (u64, Option<(u16, u16)>);

/// A computer with one terminal per task: output is pushed in by the test, writes are recorded.
#[derive(Default)]
struct Fake {
    off: AtomicBool,
    next: AtomicU64,
    sinks: Mutex<HashMap<u64, Sink>>,
    screen: Mutex<Vec<u8>>,
    size: Mutex<(u16, u16)>,
    gone: AtomicBool,
    written: Mutex<Vec<Vec<u8>>>,
    scrolled: Mutex<Vec<bool>>,
    unwatched: Mutex<Vec<u64>>,
    fits: Mutex<Vec<Fit>>,
    /// The watch the terminal is at the size of.
    holder: Mutex<Option<u64>>,
}

impl Fake {
    fn new() -> Arc<Self> {
        let fake = Self::default();
        *fake.size.lock().unwrap() = (80, 24);
        *fake.screen.lock().unwrap() = b"$ ".to_vec();
        Arc::new(fake)
    }

    /// The user typed on the desktop: it takes its size back.
    fn typed_on_desktop(&self) {
        *self.holder.lock().unwrap() = None;
        *self.size.lock().unwrap() = (120, 40);
    }

    /// The terminal prints `bytes`.
    fn output(&self, bytes: &[u8]) {
        self.screen.lock().unwrap().extend_from_slice(bytes);
        for sink in self.sinks.lock().unwrap().values_mut() {
            sink(bytes);
        }
    }
}

impl Terminals for Fake {
    fn terminal_enabled(&self) -> bool {
        !self.off.load(Ordering::Relaxed)
    }
    fn watch(&self, task: TaskId, sink: Sink) -> Result<(Watched, Snapshot), String> {
        if task.0 == 404 {
            return Err("agentNotRunning".into());
        }
        let watch = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.sinks.lock().unwrap().insert(watch, sink);
        let (cols, rows) = *self.size.lock().unwrap();
        let bytes = self.screen.lock().unwrap().clone();
        Ok((Watched { task, agent: 1, watch }, Snapshot { bytes, cols, rows }))
    }
    fn unwatch(&self, watched: Watched) {
        self.sinks.lock().unwrap().remove(&watched.watch);
        self.unwatched.lock().unwrap().push(watched.watch);
        let mut holder = self.holder.lock().unwrap();
        if *holder == Some(watched.watch) {
            *holder = None;
            *self.size.lock().unwrap() = (80, 24);
        }
    }
    fn size(&self, _: Watched) -> Option<(u16, u16)> {
        (!self.gone.load(Ordering::Relaxed)).then(|| *self.size.lock().unwrap())
    }
    fn write(&self, _: Watched, bytes: &[u8], scroll: bool) -> Result<(), String> {
        self.scrolled.lock().unwrap().push(scroll);
        self.written.lock().unwrap().push(bytes.to_vec());
        Ok(())
    }
    fn fit(&self, watched: Watched, size: Option<(u16, u16)>) {
        self.fits.lock().unwrap().push((watched.watch, size));
        let mut holder = self.holder.lock().unwrap();
        match size {
            Some(size) => {
                *holder = Some(watched.watch);
                *self.size.lock().unwrap() = size;
            }
            None if *holder == Some(watched.watch) => {
                *holder = None;
                *self.size.lock().unwrap() = (80, 24);
            }
            None => {}
        }
    }
    fn fitted(&self, watched: Watched) -> bool {
        *self.holder.lock().unwrap() == Some(watched.watch)
    }
}

type Sent = Arc<Mutex<Vec<(String, DesktopTerminal)>>>;

fn streams(fake: &Arc<Fake>) -> (Arc<Streams>, Sent) {
    let sent: Sent = Arc::default();
    let log = sent.clone();
    let send: Sender = Arc::new(move |phone: &str, bytes: Vec<u8>| {
        let packet: Packet<DesktopTerminal> = serde_json::from_slice(&bytes).unwrap();
        log.lock().unwrap().push((phone.to_string(), packet.message));
    });
    (Streams::new(fake.clone(), send), sent)
}

const NOW: u64 = 1_800_000_000_000;

fn open(streams: &Arc<Streams>, id: &str, task: u64) {
    streams.handle("phone", PhoneTerminal::TerminalOpen { id: id.into(), at: NOW, task: TaskId(task) }, NOW);
}

fn outputs(sent: &Sent) -> Vec<Output> {
    sent.lock()
        .unwrap()
        .iter()
        .filter_map(|(_, m)| match m {
            DesktopTerminal::TerminalOutput(o) => Some(o.clone()),
            DesktopTerminal::TerminalEnd { .. } => None,
        })
        .collect()
}

fn ends(sent: &Sent) -> Vec<(String, Option<String>)> {
    sent.lock()
        .unwrap()
        .iter()
        .filter_map(|(_, m)| match m {
            DesktopTerminal::TerminalEnd { id, error } => Some((id.clone(), error.clone())),
            DesktopTerminal::TerminalOutput(_) => None,
        })
        .collect()
}

fn text(frames: &[Output]) -> String {
    let bytes: Vec<u8> =
        frames.iter().flat_map(|f| base64::engine::general_purpose::STANDARD.decode(&f.data).unwrap()).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn wait_until(mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if f() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out");
}

#[test]
fn opens_with_a_snapshot_then_streams_the_output() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    let first = &outputs(&sent)[0];
    assert_eq!((first.id.as_str(), first.seq, first.reset), ("s1", 1, true));
    assert_eq!((first.cols, first.rows), (Some(80), Some(24)));
    assert_eq!(text(std::slice::from_ref(first)), "$ ");
    fake.output(b"ls\r\n");
    wait_until(|| text(&outputs(&sent)) == "$ ls\r\n");
    let frames = outputs(&sent);
    assert!(frames.windows(2).all(|w| w[1].seq == w[0].seq + 1), "numbered without gaps");
    assert!(frames[1..].iter().all(|f| !f.reset && f.cols.is_none()));
    assert!(streams.watching(TaskId(7)));
}

#[test]
fn output_waits_for_acknowledgements() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    let big = vec![b'x'; WINDOW_BYTES * 2];
    fake.output(&big);
    wait_until(|| text(&outputs(&sent)).len() >= WINDOW_BYTES);
    thread::sleep(COALESCE * 6);
    let frames = outputs(&sent);
    let unacked: usize =
        frames.iter().map(|f| base64::engine::general_purpose::STANDARD.decode(&f.data).unwrap().len()).sum();
    assert!(unacked <= WINDOW_BYTES + 2, "no more than the window goes unacknowledged: {unacked}");
    assert!(frames.iter().all(|f| f.data.len() <= FRAME_BYTES * 4 / 3 + 4));
    // As a phone does: acknowledge what came, until all of it has.
    wait_until(|| {
        let last = outputs(&sent).last().unwrap().seq;
        streams.handle("phone", PhoneTerminal::TerminalAck { id: "s1".into(), seq: last, resync: false }, NOW);
        text(&outputs(&sent)).len() == 2 + big.len()
    });
}

#[test]
fn a_phone_that_falls_behind_gets_a_fresh_snapshot() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    // Never acknowledged: past the buffer, what waits is dropped.
    for _ in 0..(BUFFER_BYTES / FRAME_BYTES + WINDOW_BYTES / FRAME_BYTES + 4) {
        fake.output(&vec![b'y'; FRAME_BYTES]);
    }
    thread::sleep(COALESCE * 6);
    let last = outputs(&sent).last().unwrap().seq;
    streams.handle("phone", PhoneTerminal::TerminalAck { id: "s1".into(), seq: last, resync: false }, NOW);
    wait_until(|| outputs(&sent).iter().filter(|f| f.reset).count() == 2);
    let reset = outputs(&sent).into_iter().filter(|f| f.reset).nth(1).unwrap();
    assert_eq!(reset.seq, last + 1, "it goes on numbering");
    assert_eq!((reset.cols, reset.rows), (Some(80), Some(24)));
    assert_eq!(fake.unwatched.lock().unwrap().len(), 1, "watched again");
}

#[test]
fn a_resync_starts_over_from_a_snapshot() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    streams.handle("phone", PhoneTerminal::TerminalAck { id: "s1".into(), seq: 1, resync: true }, NOW);
    wait_until(|| outputs(&sent).iter().filter(|f| f.reset).count() == 2);
}

/// The phone missed frame 2 of 2 and 3: it never acknowledges them, and still gets a snapshot.
#[test]
fn a_resync_with_frames_in_flight_starts_over() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    fake.output(b"two");
    wait_until(|| outputs(&sent).len() == 2);
    fake.output(b"three");
    wait_until(|| outputs(&sent).len() == 3);
    streams.handle("phone", PhoneTerminal::TerminalAck { id: "s1".into(), seq: 1, resync: true }, NOW);
    wait_until(|| outputs(&sent).iter().filter(|f| f.reset).count() == 2);
    assert_eq!(outputs(&sent).last().unwrap().seq, 4, "it goes on numbering");
}

/// One lost on the way (while watching again) isn't skipped by the next: that waits for the phone to send both again.
#[test]
fn input_after_a_lost_one_waits_for_it() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    let input = |seq: u64, data: &str| {
        streams.handle(
            "phone",
            PhoneTerminal::TerminalInput { id: "s1".into(), seq, data: data.into(), scroll: false },
            NOW,
        )
    };
    input(2, "b");
    assert!(fake.written.lock().unwrap().is_empty());
    input(1, "a");
    input(2, "b");
    assert_eq!(*fake.written.lock().unwrap(), vec![b"a".to_vec(), b"b".to_vec()]);
}

#[test]
fn scrolling_is_written_as_scrolling() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    let input = |seq: u64, data: &str, scroll: bool| {
        streams.handle("phone", PhoneTerminal::TerminalInput { id: "s1".into(), seq, data: data.into(), scroll }, NOW)
    };
    input(1, "\x1b[A", true);
    input(2, "x", false);
    assert_eq!(*fake.scrolled.lock().unwrap(), vec![true, false]);
}

#[test]
fn input_is_typed_once_in_order() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    let input = |seq: u64, data: &str| {
        streams.handle(
            "phone",
            PhoneTerminal::TerminalInput { id: "s1".into(), seq, data: data.into(), scroll: false },
            NOW,
        )
    };
    input(1, "l");
    input(2, "s\r");
    input(2, "s\r");
    input(1, "l");
    assert_eq!(*fake.written.lock().unwrap(), vec![b"l".to_vec(), b"s\r".to_vec()]);
    wait_until(|| outputs(&sent).last().is_some_and(|f| f.input == 2));
}

#[test]
fn the_size_follows_the_computer_and_an_ended_process_ends_the_stream() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    *fake.size.lock().unwrap() = (120, 30);
    wait_until(|| outputs(&sent).iter().any(|f| !f.reset && f.cols == Some(120) && f.rows == Some(30)));
    fake.gone.store(true, Ordering::Relaxed);
    wait_until(|| ends(&sent) == vec![("s1".to_string(), Some(code::ENDED.to_string()))]);
    assert_eq!(streams.count(), 0);
}

#[test]
fn refuses_when_off_stale_busy_or_not_running() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    fake.off.store(true, Ordering::Relaxed);
    open(&streams, "off", 7);
    fake.off.store(false, Ordering::Relaxed);
    streams.handle(
        "phone",
        PhoneTerminal::TerminalOpen { id: "old".into(), at: NOW - WINDOW_MS - 1, task: TaskId(7) },
        NOW,
    );
    open(&streams, "gone", 404);
    for n in 0..PER_PHONE {
        open(&streams, &format!("s{n}"), 7);
    }
    open(&streams, "more", 7);
    let ends = ends(&sent);
    assert_eq!(
        ends,
        vec![
            ("off".to_string(), Some(code::OFF.to_string())),
            ("old".to_string(), Some(code::STALE.to_string())),
            ("gone".to_string(), Some("agentNotRunning".to_string())),
            ("more".to_string(), Some(code::BUSY.to_string())),
        ]
    );
    assert_eq!(streams.count(), PER_PHONE);
}

#[test]
fn closing_or_going_offline_stops_watching() {
    let fake = Fake::new();
    let (streams, _) = streams(&fake);
    open(&streams, "a", 7);
    open(&streams, "b", 8);
    streams.handle("phone", PhoneTerminal::TerminalClose { id: "a".into() }, NOW);
    assert_eq!(fake.sinks.lock().unwrap().len(), 1);
    streams.forget(Some("phone"));
    assert!(fake.sinks.lock().unwrap().is_empty());
    assert_eq!(streams.count(), 0);
}

#[test]
fn turning_it_off_stops_typing() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    fake.off.store(true, Ordering::Relaxed);
    streams.handle(
        "phone",
        PhoneTerminal::TerminalInput { id: "s1".into(), seq: 1, data: "x".into(), scroll: false },
        NOW,
    );
    assert!(fake.written.lock().unwrap().is_empty());
    assert_eq!(ends(&sent), vec![("s1".to_string(), Some(code::OFF.to_string()))]);
}

/// Turned off while a phone watches: the stream ends within a round, without waiting for the phone to type.
#[test]
fn turning_it_off_ends_what_phones_watch() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    fake.off.store(true, Ordering::Relaxed);
    wait_until(|| !ends(&sent).is_empty());
    assert_eq!(ends(&sent), vec![("s1".to_string(), Some(code::OFF.to_string()))]);
    assert_eq!(streams.count(), 0);
    assert!(fake.sinks.lock().unwrap().is_empty());
}

fn contract() -> Value {
    serde_json::from_str(include_str!("../../../../mobile/contract/terminal.json")).unwrap()
}

/// The samples both phones read decode here, and what this computer sends reads as the samples say.
#[test]
fn contract_round_trips() {
    let contract = contract();
    for sample in contract["phone"].as_array().unwrap() {
        let bytes = serde_json::to_vec(sample).unwrap();
        let decoded = decode(&bytes).unwrap_or_else(|| panic!("decodes {sample}"));
        let again: Value = serde_json::from_slice(&serde_json::to_vec(&Packet::new(decoded)).unwrap()).unwrap();
        assert_eq!(&again, sample);
    }
    for sample in contract["desktop"].as_array().unwrap() {
        let packet: Packet<DesktopTerminal> = serde_json::from_value(sample.clone()).unwrap();
        let again: Value = serde_json::from_slice(&encode(packet.message)).unwrap();
        assert_eq!(&again, sample);
    }
}

#[test]
fn limits_match_the_contract() {
    let limits = &contract()["limits"];
    assert_eq!(limits["frameBytes"], FRAME_BYTES);
    assert_eq!(limits["windowBytes"], WINDOW_BYTES);
    assert_eq!(limits["heartbeatMs"], HEARTBEAT.as_millis() as u64);
    assert_eq!(limits["quietMs"], QUIET.as_millis() as u64);
    assert_eq!(limits["maxInput"], MAX_INPUT);
    assert_eq!(limits["windowMs"], WINDOW_MS);
    assert_eq!(limits["fitCols"], serde_json::json!([FIT_COLS.start(), FIT_COLS.end()]));
    assert_eq!(limits["fitRows"], serde_json::json!([FIT_ROWS.start(), FIT_ROWS.end()]));
}

fn fit(streams: &Arc<Streams>, id: &str, cols: u16, rows: u16) {
    streams.handle("phone", PhoneTerminal::TerminalFit { id: id.into(), cols, rows }, NOW);
}

#[test]
fn a_phone_gets_the_terminal_at_its_own_size_and_gives_it_back() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    // Asked while still opening: applied once it watches, after the snapshot.
    open(&streams, "s1", 7);
    fit(&streams, "s1", 44, 30);
    wait_until(|| outputs(&sent).iter().any(|f| f.cols == Some(44) && f.rows == Some(30) && !f.reset));
    assert_eq!(*fake.fits.lock().unwrap(), vec![(1, Some((44, 30)))]);
    // The same size again changes nothing; 0 × 0 (and a size no phone has) is the desktop's.
    fit(&streams, "s1", 44, 30);
    fit(&streams, "s1", 0, 0);
    fit(&streams, "s1", 9999, 30);
    assert_eq!(*fake.fits.lock().unwrap(), vec![(1, Some((44, 30))), (1, None)]);
}

#[test]
fn typing_on_the_phone_takes_its_size_back_from_the_desktop() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    wait_until(|| !outputs(&sent).is_empty());
    fit(&streams, "s1", 44, 30);
    wait_until(|| outputs(&sent).iter().any(|f| f.cols == Some(44)));
    // The user typed on the desktop, which took its size back.
    fake.typed_on_desktop();
    wait_until(|| outputs(&sent).iter().any(|f| f.cols == Some(120)));
    // Scrolling isn't typing; a key is.
    streams.handle(
        "phone",
        PhoneTerminal::TerminalInput { id: "s1".into(), seq: 1, data: "\x1b[A".into(), scroll: true },
        NOW,
    );
    assert_eq!(fake.fits.lock().unwrap().len(), 1);
    streams.handle(
        "phone",
        PhoneTerminal::TerminalInput { id: "s1".into(), seq: 2, data: "y".into(), scroll: false },
        NOW,
    );
    assert_eq!(fake.fits.lock().unwrap().last(), Some(&(1, Some((44, 30)))));
    assert_eq!(fake.fits.lock().unwrap().len(), 2);
    // The phone redraws at its size again.
    wait_until(|| outputs(&sent).iter().rev().find_map(|f| f.cols) == Some(44));
}

#[test]
fn watching_again_keeps_the_size_without_resizing_twice() {
    let fake = Fake::new();
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    fit(&streams, "s1", 44, 30);
    wait_until(|| outputs(&sent).iter().any(|f| f.cols == Some(44)));
    // A resync: the new watch takes the size over, the desktop's size is never put back in between.
    streams.handle("phone", PhoneTerminal::TerminalAck { id: "s1".into(), seq: 1, resync: true }, NOW);
    wait_until(|| fake.unwatched.lock().unwrap().contains(&1));
    assert_eq!(*fake.fits.lock().unwrap(), vec![(1, Some((44, 30))), (2, Some((44, 30)))]);
    assert_eq!(*fake.holder.lock().unwrap(), Some(2));
    // The desktop took its size back: watching again leaves it the desktop's, until the phone types.
    fake.typed_on_desktop();
    streams.handle("phone", PhoneTerminal::TerminalAck { id: "s1".into(), seq: 1, resync: true }, NOW);
    wait_until(|| fake.unwatched.lock().unwrap().contains(&2));
    assert_eq!(fake.fits.lock().unwrap().len(), 2);
    assert_eq!(*fake.size.lock().unwrap(), (120, 40));
}

#[test]
fn a_terminal_at_the_size_already_is_still_told_and_typing_refits_at_once() {
    let fake = Fake::new();
    *fake.size.lock().unwrap() = (44, 30);
    let (streams, sent) = streams(&fake);
    open(&streams, "s1", 7);
    fit(&streams, "s1", 44, 30);
    wait_until(|| !fake.fits.lock().unwrap().is_empty());
    assert_eq!(*fake.holder.lock().unwrap(), Some(1));
    wait_until(|| !outputs(&sent).is_empty());
    // Typing on the phone right after the desktop took the size back, before a round saw the new size.
    fake.typed_on_desktop();
    streams.handle(
        "phone",
        PhoneTerminal::TerminalInput { id: "s1".into(), seq: 1, data: "y".into(), scroll: false },
        NOW,
    );
    assert_eq!(*fake.holder.lock().unwrap(), Some(1));
    assert_eq!(fake.fits.lock().unwrap().len(), 2);
}

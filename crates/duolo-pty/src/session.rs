use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use duolo_core::proctree::{Members, ProcessTree};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

use crate::detect::{classify, classify_spinning, shows_dialog, AgentState, Rules};
use crate::status::{Message, Reported, Scanner, QUERY_REPLY};
use crate::title::Title;

/// The terminal parser, keeping the title the program set (see [`Title`]).
type Terminal = vt100::Parser<Title>;

/// 保留的回滚行数。
const SCROLLBACK_LINES: usize = 5_000;
/// 状态识别时查看屏幕底部的行数。
const DETECT_TAIL_LINES: usize = 14;

/// 请 Agent 自己退出后等多久（它要保存会话），还不退出就强制结束。
const GRACE: Duration = Duration::from_millis(800);
/// 强制结束后最长等多久。
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// How much the writer thread writes at a time (see [`spawn_writer`]).
const WRITE_CHUNK: usize = 4 * 1024;

/// 不支持括号粘贴的 Agent，启动多久之后才当作准备好了。
const PLAIN_READY_AFTER: Duration = Duration::from_secs(1);
/// 报告"在工作"、画面上却停着确认框，要持续多久才当作在等用户（见 [`Session::state`]）。
const DIALOG_SETTLE: Duration = Duration::from_secs(2);

/// 终端尺寸（字符格）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
}

impl Size {
    pub fn new(rows: u16, cols: u16) -> Self {
        Self { rows: rows.max(2), cols: cols.max(10) }
    }

    /// vt100 要的非零行列数。`Size::new` 保证了下限，直接构造的 0 也按 1 处理。
    fn dims(self) -> (std::num::NonZeroU16, std::num::NonZeroU16) {
        let nz = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        (nz(self.rows), nz(self.cols))
    }

    fn to_pty(self) -> PtySize {
        PtySize { rows: self.rows, cols: self.cols, pixel_width: 0, pixel_height: 0 }
    }
}

/// 保留的原始输出字节数，新的界面接入时用来重放。超出后改用当前画面重放。
const HISTORY_BYTES: usize = 8 * 1024 * 1024;

/// 有新输出时的回调，界面层用它触发重绘。
pub type OutputHook = Arc<dyn Fn() + Send + Sync>;

/// 原始输出的订阅者。桌面端把字节原样交给 xterm.js 渲染。
pub type OutputSink = Box<dyn FnMut(&[u8]) + Send>;

/// 原始输出的历史和订阅者。读线程先更新解析器再更新这里，两把锁的顺序固定。
#[derive(Default)]
struct Tap {
    history: Vec<u8>,
    /// 历史被截断过，重放时改用解析器里的当前画面。
    truncated: bool,
    sink: Option<OutputSink>,
    /// Further watchers beside the desktop's `sink` (a phone mirroring the terminal), by [`Session::watch`] id.
    watchers: Vec<(u64, OutputSink)>,
}

impl Tap {
    fn push(&mut self, bytes: &[u8]) {
        if self.history.len() + bytes.len() > HISTORY_BYTES {
            self.history.clear();
            self.truncated = true;
        }
        if !self.truncated {
            self.history.extend_from_slice(bytes);
        }
        if let Some(sink) = &mut self.sink {
            sink(bytes);
        }
        for (_, watcher) in &mut self.watchers {
            watcher(bytes);
        }
    }
}

/// Ids of [`Session::watch`]ers, unique across sessions: a watcher of a session that was replaced is not found in the
/// new one.
static NEXT_WATCH: AtomicU64 = AtomicU64::new(1);

/// How much scrollback a [`Mirror`] carries at most (bytes, before the visible screen).
const MIRROR_SCROLLBACK_BYTES: usize = 192 * 1024;

/// The terminal as it is now, for a new watcher to start from: its recent scrollback, then the screen redrawn on
/// top. Fed to an empty terminal of `size`, it shows what this one shows; the output that follows goes on from there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mirror {
    pub bytes: Vec<u8>,
    pub size: Size,
}

impl Mirror {
    /// The latest screen, also while the desktop looks back in the history (see [`Session::set_scrollback`]).
    fn latest(parser: &mut Terminal) -> Self {
        let offset = parser.screen().scrollback();
        parser.screen_mut().set_scrollback(0);
        let mirror = Self::of(parser.screen());
        parser.screen_mut().set_scrollback(offset);
        mirror
    }

    fn of(screen: &vt100::Screen) -> Self {
        let (rows, cols) = screen.size();
        let mut bytes = Vec::new();
        // The alternate screen (a full-screen program) has no scrollback of its own.
        if screen.alternate_screen() {
            bytes.extend_from_slice(b"\x1b[?1049h");
        } else {
            let mut lines = String::new();
            let mut state = vt100::capture::BasicFormattedCaptureState::new();
            let full = vt100::capture::BasicFormattedCaptureRange::Full(&mut state);
            // Writing to a String cannot fail.
            let _ = screen.write_contents_formatted_basic(&mut lines, full);
            let scrollback = scrollback_part(&lines, rows.get() as usize);
            if !scrollback.is_empty() {
                bytes.extend_from_slice(b"\x1b[m");
                bytes.extend_from_slice(scrollback.replace('\n', "\r\n").as_bytes());
                bytes.extend_from_slice(b"\x1b[m");
                // Push all of it above the screen, into the watcher's own scrollback.
                bytes.extend(std::iter::repeat_n(b"\r\n".as_slice(), rows.get() as usize).flatten());
            }
        }
        bytes.extend_from_slice(screen.state_formatted().as_bytes());
        Self { bytes, size: Size::new(rows.get(), cols.get()) }
    }
}

/// The lines of a full capture above its last `rows` (the screen, redrawn separately), at most
/// [`MIRROR_SCROLLBACK_BYTES`] of the latest of them, starting at a line.
fn scrollback_part(full: &str, rows: usize) -> &str {
    let lines = full.split('\n').count();
    let Some(above) = lines.checked_sub(rows).filter(|n| *n > 0) else { return "" };
    let end = full.match_indices('\n').nth(above - 1).map_or(full.len(), |(at, _)| at);
    let part = &full[..end];
    if part.len() <= MIRROR_SCROLLBACK_BYTES {
        return part;
    }
    let mut start = part.len() - MIRROR_SCROLLBACK_BYTES;
    while !part.is_char_boundary(start) {
        start += 1;
    }
    part[start..].find('\n').map_or("", |at| &part[start + at + 1..])
}

/// 启动一个会话所需的信息。
#[derive(Clone)]
pub struct SessionSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// 不传给子进程的环境变量。
    pub env_remove: Vec<String>,
    pub size: Size,
    /// 怎么从画面认出状态。
    pub rules: Rules,
    pub on_output: Option<OutputHook>,
}

impl std::fmt::Debug for SessionSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionSpec")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// 进程退出信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: u32,
    pub success: bool,
}

/// 最近一次输出的时间，供状态识别使用。
#[derive(Debug)]
struct Activity {
    origin: Instant,
    last_output_ms: AtomicU64,
}

impl Activity {
    fn touch(&self) {
        let ms = u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_output_ms.store(ms, Ordering::Relaxed);
    }

    fn quiet_for(&self) -> Duration {
        let last = Duration::from_millis(self.last_output_ms.load(Ordering::Relaxed));
        self.origin.elapsed().saturating_sub(last)
    }
}

/// 一个运行中的 Agent CLI。
pub struct Session {
    terminal: Arc<Mutex<Terminal>>,
    /// 程序自己报告的状态（OSC 7501）；还没报告过时为 None。
    reported: Arc<Mutex<Option<Reported>>>,
    /// How many times it has reported working.
    working_reports: Arc<AtomicU64>,
    /// Its turn is over though it still reports working (see [`Session::set_turn_over`]).
    turn_over: Arc<AtomicBool>,
    /// [`Session::working_reports`] when that was said.
    reports_at_turn_over: AtomicU64,
    tap: Arc<Mutex<Tap>>,
    activity: Arc<Activity>,
    /// 要写给 Agent 的内容，由写线程写（见 [`spawn_writer`]）。
    writer: Input,
    /// Set when stopping: the writer thread drops what it hasn't written yet.
    stopping: Arc<AtomicBool>,
    /// None once closed: on Windows [`Session::stop`] closes the pseudo console first (see there).
    master: Option<Box<dyn MasterPty + Send>>,
    /// 停止后为 None。
    child: Option<Box<dyn Child + Send + Sync>>,
    tree: ProcessTree,
    pid: Option<u32>,
    started: Instant,
    size: Size,
    rules: Rules,
    exit: Option<Exit>,
    /// How long it ran, once it is known to have exited.
    ran: Option<Duration>,
    /// 报告"在工作"、画面上停着确认框，从什么时候开始。
    dialog_since: Option<Instant>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("pid", &self.pid)
            .field("size", &self.size)
            .field("exit", &self.exit)
            .finish_non_exhaustive()
    }
}

/// Opens a pseudo terminal, trying again a few times. On macOS, opening one while others open and close in the same
/// process (tasks starting and stopping at once) now and then fails with "Unknown error: -6": the kernel's internal
/// EREDRIVEOPEN, which asks for the open to be done again and should never reach `openpty`'s caller.
fn open_pty(size: PtySize) -> Result<portable_pty::PtyPair> {
    retried(|| native_pty_system().openpty(size), thread::sleep).context("cannot open a pseudo terminal")
}

/// `attempt` until it works, at most `TRIES` times, `pause`ing 10, 20, 40… ms in between: a real failure (no
/// terminals left) fails every try and is given up after about 0.15 s.
fn retried<T>(mut attempt: impl FnMut() -> Result<T>, mut pause: impl FnMut(Duration)) -> Result<T> {
    const TRIES: u32 = 5;
    let mut tries = 1;
    loop {
        match attempt() {
            Err(_) if tries < TRIES => pause(Duration::from_millis(5 << tries)),
            done => return done,
        }
        tries += 1;
    }
}

impl Session {
    pub fn spawn(spec: SessionSpec) -> Result<Self> {
        let pair = open_pty(spec.size.to_pty())?;

        let program = duolo_core::process::resolve(&spec.program);
        let mut cmd = if let Some((node, script)) = duolo_core::process::npm_shim(&program) {
            // An npm shim only runs node on the package's script: started directly, arguments with line breaks
            // (an agent's instructions) get through, which cmd.exe cannot pass.
            let mut cmd = CommandBuilder::new(node);
            cmd.arg(script);
            cmd.args(&spec.args);
            cmd
        } else if duolo_core::process::is_batch_file(&program) {
            // Windows 的批处理文件（npm 装的 claude.cmd）要交给 cmd.exe。portable-pty 会按普通程序的规则给参数加引号，
            // cmd.exe 不认，所以把整条命令放进环境变量，让 cmd 自己展开（见 process::batch_command_line）。
            let line = duolo_core::process::batch_command_line(program.as_os_str(), &spec.args)
                .context("arguments for a batch file cannot contain line breaks")?;
            let mut cmd = CommandBuilder::new("cmd.exe");
            cmd.args(["/d", "/c", "%DUOLO_LAUNCH%"]);
            cmd.env("DUOLO_LAUNCH", line);
            cmd
        } else {
            let mut cmd = CommandBuilder::new(program);
            cmd.args(&spec.args);
            cmd
        };
        cmd.cwd(&spec.cwd);
        // 有的程序按 PWD 找项目（见 duolo_core::process::Prompted::in_dir）。
        cmd.env("PWD", &spec.cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // Always given: on Windows portable-pty would otherwise put the registry's PATH in place of Duolo's, losing
        // what the one Duolo was started with has on top (a Node put first by the terminal it was started from).
        if let Some(path) = duolo_core::process::search_path().or_else(|| std::env::var_os("PATH")) {
            cmd.env("PATH", path);
        }
        // The login shell's variables read after startup (API keys, proxies); the spec's own still win.
        let (vars, removed) = duolo_core::process::shell_env_vars();
        for (key, value) in vars {
            cmd.env(key, value);
        }
        for key in removed {
            cmd.env_remove(key);
        }
        for key in &spec.env_remove {
            cmd.env_remove(key);
        }
        for (key, value) in &spec.env {
            cmd.env(key, value);
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|_| duolo_core::UserError::CommandNotFound { program: spec.program.clone() })?;
        // 子进程已持有从端，父进程这边关闭，进程退出时读端才能收到 EOF。
        drop(pair.slave);
        let pid = child.process_id();
        let tree = process_tree(child.as_ref());

        let terminal = Arc::new(Mutex::new(new_parser(spec.size)));
        let activity = Arc::new(Activity { origin: Instant::now(), last_output_ms: AtomicU64::new(0) });
        let tap = Arc::new(Mutex::new(Tap::default()));
        let reported = Arc::new(Mutex::new(None));
        let working_reports = Arc::new(AtomicU64::new(0));
        let turn_over = Arc::new(AtomicBool::new(false));
        let reader = pair.master.try_clone_reader().context("cannot read from the pseudo terminal")?;
        let writer = pair.master.take_writer().context("cannot write to the pseudo terminal")?;
        let stopping = Arc::new(AtomicBool::new(false));
        let writer = spawn_writer(writer, Arc::clone(&stopping));
        spawn_reader(
            reader,
            writer.clone(),
            Arc::clone(&terminal),
            Arc::clone(&tap),
            Arc::clone(&activity),
            (Arc::clone(&reported), Arc::clone(&working_reports), Arc::clone(&turn_over)),
            spec.on_output,
        );

        Ok(Self {
            terminal,
            reported,
            working_reports,
            turn_over,
            reports_at_turn_over: AtomicU64::new(0),
            tap,
            activity,
            writer,
            stopping,
            master: Some(pair.master),
            child: Some(child),
            tree,
            pid,
            started: Instant::now(),
            size: spec.size,
            rules: spec.rules,
            exit: None,
            ran: None,
            dialog_since: None,
        })
    }

    /// 把字节原样写给 Agent，例如按键编码。马上返回，Agent 暂时不读也不会卡住调用方。
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.writer.send(bytes.to_vec()).context("the agent has exited")
    }

    /// Everything written so far has reached the terminal (a big paste waits there while the agent reads slowly).
    /// Also once the writer has stopped (the agent exited, or the session is stopping): nothing more will be written.
    pub fn written(&self) -> bool {
        self.writer.closed.load(Ordering::Relaxed) || self.writer.unwritten.load(Ordering::Relaxed) == 0
    }

    /// How many times it has reported working (OSC 7501): a change since a message was sent means it took it.
    pub fn working_reports(&self) -> u64 {
        self.working_reports.load(Ordering::Relaxed)
    }

    /// Whether wheel scrolls are translated into Up/Down arrow keys (alternate screen without mouse tracking).
    pub fn scrolls_with_arrows(&self) -> bool {
        self.with_screen(|s| s.alternate_screen() && s.mouse_protocol_mode() == vt100::MouseProtocolMode::None)
    }

    /// 粘贴一段文字。Agent 开启了括号粘贴模式时会加上标记，避免换行被当成回车。
    pub fn paste(&mut self, text: &str) -> Result<()> {
        let bracketed = self.screen().bracketed_paste();
        self.write(&paste_bytes(text, bracketed))
    }

    pub fn resize(&mut self, size: Size) -> Result<()> {
        if size == self.size {
            return Ok(());
        }
        if let Some(master) = &self.master {
            master.resize(size.to_pty()).context("cannot resize the pseudo terminal")?;
        }
        let (rows, cols) = size.dims();
        self.screen().set_size(rows, cols);
        self.size = size;
        Ok(())
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// 在锁内读取当前画面。The latest one, also while the user looks back (see [`Session::set_scrollback`]): what
    /// the agent shows now is what is looked at (a dialog that came up meanwhile).
    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        let mut parser = self.lock();
        let offset = parser.screen().scrollback();
        if offset == 0 {
            return f(parser.screen());
        }
        parser.screen_mut().set_scrollback(0);
        let result = f(parser.screen());
        parser.screen_mut().set_scrollback(offset);
        result
    }

    /// The screen as the user looks at it: back in its history when they scrolled ([`Session::set_scrollback`]).
    pub fn with_view<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        let parser = self.lock();
        f(parser.screen())
    }

    /// 订阅原始输出：先把目前为止的输出交给 `sink` 重放，之后的新输出实时推送。
    /// 同一时间只有一个订阅者，新的订阅会替换旧的。
    pub fn attach(&self, mut sink: OutputSink) {
        let parser = self.lock();
        let mut tap = self.tap.lock().unwrap_or_else(|p| p.into_inner());
        if tap.truncated {
            sink(parser.screen().state_formatted().as_bytes());
        } else {
            sink(&tap.history);
        }
        tap.sink = Some(sink);
    }

    /// The same, for a subscriber far away: it starts from what the terminal shows now and its recent scrollback, which
    /// `start` gets, instead of everything printed so far. No output is missed or sent twice in between.
    pub fn attach_mirrored(&self, sink: OutputSink, start: impl FnOnce(&[u8])) {
        let mut parser = self.lock();
        start(&Mirror::latest(&mut parser).bytes);
        self.tap.lock().unwrap_or_else(|p| p.into_inner()).sink = Some(sink);
    }

    pub fn detach(&self) {
        self.tap.lock().unwrap_or_else(|p| p.into_inner()).sink = None;
    }

    /// Another watcher of the output beside the desktop's (a phone mirroring this terminal): what the terminal shows
    /// now to start from, then every new byte, until [`Session::unwatch`]. Its id, unique across sessions.
    pub fn watch(&self, sink: OutputSink) -> (u64, Mirror) {
        let mut parser = self.lock();
        let mirror = Mirror::latest(&mut parser);
        let id = NEXT_WATCH.fetch_add(1, Ordering::Relaxed);
        self.tap.lock().unwrap_or_else(|p| p.into_inner()).watchers.push((id, sink));
        (id, mirror)
    }

    pub fn unwatch(&self, id: u64) {
        self.tap.lock().unwrap_or_else(|p| p.into_inner()).watchers.retain(|(w, _)| *w != id);
    }

    /// Whether anyone besides the desktop watches this session.
    pub fn watched(&self) -> bool {
        !self.tap.lock().unwrap_or_else(|p| p.into_inner()).watchers.is_empty()
    }

    /// Whether `id` watches this session.
    pub fn watched_by(&self, id: u64) -> bool {
        self.tap.lock().unwrap_or_else(|p| p.into_inner()).watchers.iter().any(|(w, _)| *w == id)
    }

    /// What the terminal shows now, for a watcher that missed output (it fell behind) to start over from.
    pub fn mirror(&self) -> Mirror {
        Mirror::latest(&mut self.lock())
    }

    /// 查看回滚：`offset` 为离开底部的行数，0 表示回到最新画面。
    pub fn set_scrollback(&self, offset: usize) {
        self.screen().set_scrollback(offset);
    }

    pub fn scrollback(&self) -> usize {
        self.lock().screen().scrollback()
    }

    pub fn started(&self) -> Instant {
        self.started
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// 检查进程是否已退出，退出后结果会被缓存。
    pub fn poll_exit(&mut self) -> Option<Exit> {
        if self.exit.is_none() {
            if let Some(Ok(Some(status))) = self.child.as_mut().map(|c| c.try_wait()) {
                self.exit = Some(Exit { code: status.exit_code(), success: status.success() });
                self.ran = Some(self.started.elapsed());
            }
        }
        self.exit
    }

    /// How it exited and how long it had run, once [`Session::poll_exit`] saw it exit (checked every moment by
    /// the engine). Within the time between two checks.
    pub fn exited_after(&self) -> Option<(Exit, Duration)> {
        self.exit.zip(self.ran)
    }

    /// 程序自己报告的状态（OSC 7501）。没报告过（不支持，或者还停在启动时的对话框上）时为 None。
    /// Working after its turn is over ([`Session::set_turn_over`]) reads as done.
    pub fn reported(&self) -> Option<Reported> {
        let reported = *self.reported.lock().unwrap_or_else(|p| p.into_inner());
        match reported {
            Some(Reported::Working) if self.turn_over.load(Ordering::Relaxed) => Some(Reported::Done),
            _ => reported,
        }
    }

    /// Its hooks say the turn ended with only commands left running in the background (`true`), or that a turn
    /// started (`false`). Claude Code keeps reporting working until those commands end, though it has answered and
    /// waits for the next message. Counts only while it reports working, and until it reports anything else.
    ///
    /// A turn that starts then is a working report too, for whoever waits for one after an Enter: Copilot, already
    /// reporting working, says nothing new. Not when it reported working again since (Claude Code does).
    pub fn set_turn_over(&self, over: bool) {
        let reported = self.reported.lock().unwrap_or_else(|p| p.into_inner());
        let over = over && *reported == Some(Reported::Working);
        let was_over = self.turn_over.swap(over, Ordering::Relaxed);
        let reports = self.working_reports();
        if over {
            self.reports_at_turn_over.store(reports, Ordering::Relaxed);
        } else if was_over && self.reports_at_turn_over.load(Ordering::Relaxed) == reports {
            self.working_reports.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Agent 正在做什么：它自己报告过就以报告为准；否则根据最近输出和屏幕底部内容判断。
    pub fn state(&mut self) -> AgentState {
        if let Some(exit) = self.poll_exit() {
            return AgentState::Exited(exit);
        }
        if let Some(reported) = self.reported() {
            let state = match reported {
                Reported::Working => AgentState::Running,
                Reported::Blocked => AgentState::NeedsInput,
                Reported::Idle | Reported::Done | Reported::Error => AgentState::Idle,
            };
            // 说在工作，画面上却停着确认框：Claude Code 的 auto 模式拿不准、弹框问用户时不报告（还是"在工作"）。
            // 确认框稳定一会儿才算，免得把一闪而过的画面当真。
            if state == AgentState::Running && self.shows_dialog() {
                if self.dialog_since.get_or_insert_with(Instant::now).elapsed() >= DIALOG_SETTLE {
                    return AgentState::NeedsInput;
                }
            } else {
                self.dialog_since = None;
            }
            return state;
        }
        let tail = self.with_screen(|screen| tail_text(screen, DETECT_TAIL_LINES));
        // A spinner turning in the title is work even when nothing else is written.
        let spinning = self.lock().callbacks().spinning();
        if spinning {
            return classify_spinning(&self.rules, &tail);
        }
        classify(&self.rules, &tail, self.activity.quiet_for())
    }

    /// 画面底部最多 `lines` 行有字的（行尾空格去掉），手机上照着它按键回答（见 `duolo_engine` 的 `press_keys`）。
    pub fn tail(&self, lines: usize) -> String {
        self.with_screen(|screen| tail_text(screen, lines))
    }

    /// 画面底部停着确认框（见 [`shows_dialog`]）：这时回车会替用户选，不能替用户发消息。
    pub fn shows_dialog(&self) -> bool {
        let tail = self.with_screen(|screen| tail_text(screen, DETECT_TAIL_LINES));
        shows_dialog(&self.rules, &tail)
    }

    /// Whether a shell has a command running in the foreground: the terminal is another process group's then. True on
    /// Windows, which doesn't tell.
    pub fn runs_a_job(&self) -> bool {
        #[cfg(unix)]
        {
            let front = self.master.as_ref().and_then(|master| master.process_group_leader());
            let shell = self.pid.and_then(|pid| i32::try_from(pid).ok());
            matches!((front, shell), (Some(front), Some(shell)) if front > 0 && front != shell)
        }
        #[cfg(not(unix))]
        true
    }

    /// How long since it last wrote anything.
    pub fn quiet_for(&self) -> Duration {
        self.activity.quiet_for()
    }

    /// 画面上有内容、而且已经可以接收粘贴了。Claude Code、Codex 准备好输入框时会打开括号粘贴模式；
    /// 不支持这个模式的 Agent 只看画面是不是空的。
    pub fn is_ready_for_input(&self) -> bool {
        if let Some(reported) = self.reported() {
            return matches!(reported, Reported::Idle | Reported::Done | Reported::Error);
        }
        let (bracketed, blank) = self.with_screen(|s| (s.bracketed_paste(), s.contents().trim().is_empty()));
        !blank && (bracketed || self.started.elapsed() >= PLAIN_READY_AFTER)
    }

    /// 结束 Agent 和它启动的所有进程，等它们真的消失。会等一会儿，不要拿着锁调用。
    pub fn stop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        self.stopping.store(true, Ordering::Relaxed);
        let members = self.tree.members();
        // Windows has no SIGHUP to send (`ProcessTree::hang_up` does nothing there). Closing the pseudo console is its
        // hang-up: what runs in it gets CTRL_CLOSE_EVENT (Node takes it as SIGHUP) and can save and quit on its own
        // before the tree is killed, instead of leaving half a turn or a `.git/index.lock` behind.
        #[cfg(windows)]
        drop(self.master.take());
        stop_process(child.as_mut(), &self.tree, members, self.exit.is_some());
        if let Ok(Some(status)) = child.try_wait() {
            self.exit.get_or_insert(Exit { code: status.exit_code(), success: status.success() });
        }
    }

    fn lock(&self) -> MutexGuard<'_, Terminal> {
        // 解析器只在读线程和这里被访问，中毒时继续使用里面的状态即可。
        self.terminal.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn screen(&self) -> ScreenGuard<'_> {
        ScreenGuard(self.lock())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // 没有先调用 stop：在后台结束，不让调用方等。自己退出的就不管了（它可能特意留下了开发服务器）。
        if self.poll_exit().is_some() {
            return;
        }
        let Some(mut child) = self.child.take() else { return };
        self.stopping.store(true, Ordering::Relaxed);
        let tree = std::mem::replace(&mut self.tree, ProcessTree::empty());
        thread::spawn(move || stop_process(child.as_mut(), &tree, tree.members(), false));
    }
}

fn stop_process(child: &mut (dyn Child + Send + Sync), tree: &ProcessTree, members: Members, exited: bool) {
    if !exited {
        tree.hang_up();
        wait_exit(child, GRACE);
    }
    tree.kill(Some(members), STOP_TIMEOUT);
    if !exited && !wait_exit(child, Duration::ZERO) {
        // 进程树没能结束它（Windows 上建不了作业对象）。
        let _ = child.kill();
        wait_exit(child, STOP_TIMEOUT);
    }
}

/// 最多等 `timeout`，返回退出了没有。
fn wait_exit(child: &mut (dyn Child + Send + Sync), timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            _ if Instant::now() >= deadline => return false,
            _ => thread::sleep(Duration::from_millis(10)),
        }
    }
}

#[cfg(unix)]
fn process_tree(child: &(dyn Child + Send + Sync)) -> ProcessTree {
    child.process_id().map_or_else(ProcessTree::empty, ProcessTree::of_pid)
}

#[cfg(windows)]
fn process_tree(child: &(dyn Child + Send + Sync)) -> ProcessTree {
    child.as_raw_handle().map_or_else(ProcessTree::empty, ProcessTree::of_handle)
}

/// 写线程：Agent 不读输入时，往终端里写会一直阻塞（例如粘贴一大段文字）。写失败（Agent 退出了）时线程结束。
///
/// Writes in chunks and gives up the rest once `stopping` is set. A program in line mode that doesn't read its input
/// makes the kernel echo a bell for every byte that no longer fits, holding the terminal for the whole write, and the
/// program cannot exit until that write is done: seconds for a paste of megabytes.
/// What goes to the writer thread, counting the bytes it has not written yet.
#[derive(Clone)]
struct Input {
    sender: Sender<Vec<u8>>,
    unwritten: Arc<AtomicU64>,
    /// The writer thread has stopped: bytes still counted in `unwritten` will never be written.
    closed: Arc<AtomicBool>,
}

impl Input {
    fn send(&self, bytes: Vec<u8>) -> std::result::Result<(), mpsc::SendError<Vec<u8>>> {
        self.unwritten.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        self.sender.send(bytes)
    }
}

fn spawn_writer(mut writer: Box<dyn Write + Send>, stopping: Arc<AtomicBool>) -> Input {
    let (sender, receiver) = mpsc::channel::<Vec<u8>>();
    let unwritten = Arc::new(AtomicU64::new(0));
    let closed = Arc::new(AtomicBool::new(false));
    let input = Input { sender, unwritten: Arc::clone(&unwritten), closed: Arc::clone(&closed) };
    thread::Builder::new()
        .name("duolo-pty-writer".into())
        .spawn(move || {
            /// Marks the writer closed however the thread ends.
            struct Closed(Arc<AtomicBool>);
            impl Drop for Closed {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _closed = Closed(closed);
            for bytes in receiver {
                for chunk in bytes.chunks(WRITE_CHUNK) {
                    if stopping.load(Ordering::Relaxed) || writer.write_all(chunk).is_err() {
                        return;
                    }
                    unwritten.fetch_sub(chunk.len() as u64, Ordering::Relaxed);
                }
                if writer.flush().is_err() {
                    return;
                }
            }
        })
        .expect("cannot spawn writer thread");
    input
}

/// 让 `self.screen().xxx()` 可以直接调用可变的屏幕方法。
struct ScreenGuard<'a>(MutexGuard<'a, Terminal>);

impl std::ops::Deref for ScreenGuard<'_> {
    type Target = vt100::Screen;
    fn deref(&self) -> &Self::Target {
        self.0.screen()
    }
}

impl std::ops::DerefMut for ScreenGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.screen_mut()
    }
}

fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    writer: Input,
    terminal: Arc<Mutex<Terminal>>,
    tap: Arc<Mutex<Tap>>,
    activity: Arc<Activity>,
    (reported, working_reports, turn_over): (Arc<Mutex<Option<Reported>>>, Arc<AtomicU64>, Arc<AtomicBool>),
    on_output: Option<OutputHook>,
) {
    thread::Builder::new()
        .name("duolo-pty-reader".into())
        .spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            // Windows 的伪终端（ConPTY）一启动先问光标在哪，得到回答之前什么都不输出。没有界面订阅的任务没人回答，
            // 所以由我们回答，也不再交给界面，免得它又回答一次、变成发给 Agent 的输入。
            let mut asks_cursor = cfg!(windows);
            let mut status = Scanner::default();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut bytes = std::borrow::Cow::Borrowed(&buf[..n]);
                        if asks_cursor {
                            if let Some(rest) = without_cursor_query(&bytes) {
                                asks_cursor = false;
                                let _ = writer.send(b"\x1b[1;1R".to_vec());
                                bytes = std::borrow::Cow::Owned(rest);
                            }
                        }
                        for message in status.scan(&bytes) {
                            match message {
                                // 回答了它才会报告；界面上的终端不认识这个询问，不会再答一次。
                                Message::Query => {
                                    let _ = writer.send(QUERY_REPLY.to_vec());
                                }
                                Message::Report(state) => {
                                    if state == Some(Reported::Working) {
                                        working_reports.fetch_add(1, Ordering::Relaxed);
                                    }
                                    let mut reported = reported.lock().unwrap_or_else(|p| p.into_inner());
                                    *reported = state;
                                    // Its own word that the work ended: what it reports next is another turn.
                                    if state != Some(Reported::Working) {
                                        turn_over.store(false, Ordering::Relaxed);
                                    }
                                }
                            }
                        }
                        let mut parser = terminal.lock().unwrap_or_else(|p| p.into_inner());
                        process_or_reset(&mut parser, &bytes);
                        tap.lock().unwrap_or_else(|p| p.into_inner()).push(&bytes);
                        drop(parser);
                        activity.touch();
                        if let Some(hook) = &on_output {
                            hook();
                        }
                    }
                }
            }
            // The end of its output is news too: it may take a moment to be reaped, so whoever watches looks again
            // soon (as after output) rather than at an idle pace.
            activity.touch();
            if let Some(hook) = &on_output {
                hook();
            }
        })
        .expect("cannot spawn reader thread");
}

/// 去掉第一个"光标在哪"的询问（`ESC [ 6 n`）；没有时返回 None。
fn without_cursor_query(bytes: &[u8]) -> Option<Vec<u8>> {
    const QUERY: &[u8] = b"\x1b[6n";
    let at = bytes.windows(QUERY.len()).position(|w| w == QUERY)?;
    Some([&bytes[..at], &bytes[at + QUERY.len()..]].concat())
}

/// 新的 VT 解析器。
fn new_parser(size: Size) -> Terminal {
    let (rows, cols) = size.dims();
    vt100::Parser::new_with_callbacks(rows, cols, SCROLLBACK_LINES, Title::default())
}

/// 把一段输出交给解析器。解析器 panic 时换一个同样大小的空白解析器接着用：
/// 读线程不能死，它一死就没人读 Agent 的输出，Agent 写满缓冲区后会一直卡住。
/// 这一段输出和之前的画面会丢掉，Agent 下次重绘时画面就回来了。
fn process_or_reset(parser: &mut Terminal, bytes: &[u8]) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| parser.process(bytes)));
    if result.is_err() {
        let (rows, cols) = parser.screen().size();
        eprintln!("duolo-pty: terminal parser panicked at {rows}x{cols}; screen reset");
        *parser = new_parser(Size::new(rows.get(), cols.get()));
    }
}

/// 屏幕底部 `lines` 行非空文本。
fn tail_text(screen: &vt100::Screen, lines: usize) -> String {
    let (_, cols) = screen.size();
    let rows: Vec<String> = screen.rows(0, cols.get()).collect();
    let mut tail: Vec<&str> = rows.iter().rev().map(|r| r.trim_end()).filter(|r| !r.is_empty()).take(lines).collect();
    tail.reverse();
    tail.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(program: &str, args: &[&str]) -> SessionSpec {
        SessionSpec {
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            env_remove: Vec::new(),
            size: Size::new(10, 40),
            rules: Rules::default(),
            on_output: None,
        }
    }

    #[test]
    fn opening_a_terminal_is_tried_again_after_a_passing_failure() {
        let mut pauses = Vec::new();
        let mut calls = 0;
        let opened = retried(
            || {
                calls += 1;
                if calls < 3 {
                    anyhow::bail!("failed to openpty: Unknown error: -6")
                } else {
                    Ok(calls)
                }
            },
            |pause| pauses.push(pause.as_millis()),
        );
        assert_eq!(opened.unwrap(), 3);
        assert_eq!(pauses, [10, 20]);

        let mut calls = 0;
        let mut pauses = Vec::new();
        let failed = retried::<()>(
            || {
                calls += 1;
                anyhow::bail!("out of terminals")
            },
            |pause| pauses.push(pause.as_millis()),
        );
        assert_eq!(failed.unwrap_err().to_string(), "out of terminals");
        assert_eq!(calls, 5);
        assert_eq!(pauses, [10, 20, 40, 80]);
    }

    fn wait_until(mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if f() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out");
    }

    /// 程序问"支持 OSC 7501 吗"，回答之后它报告的状态说了算，画面上写什么都不管。
    #[cfg(unix)]
    #[test]
    fn reported_status_wins() {
        let dir = tempfile::tempdir().unwrap();
        let reply = dir.path().join("reply");
        // 画面上一直显示"1. Yes"（按画面规则是在等确认），报告的却是正在工作，然后才是在等确认。
        let script = format!(
            "stty raw -echo; printf '1. Yes\\033]7501;?\\033\\\\'; head -c 9 > {reply}; \
             printf '\\033]7501;state=working:app=t\\033\\\\'; sleep 1; \
             printf '\\033]7501;state=blocked:kind=permission\\033\\\\'; sleep 1; \
             printf '\\033]7501;state=idle\\007'; sleep 5",
            reply = reply.display()
        );
        let mut spec = spec("sh", &["-c", &script]);
        spec.rules = Rules { approval: vec!["1. yes".into()], busy: Vec::new() };
        let mut session = Session::spawn(spec).unwrap();
        wait_until(|| session.reported() == Some(Reported::Working));
        assert_eq!(std::fs::read(&reply).unwrap(), b"\x1b]7501;?:", "回答了它的询问");
        assert_eq!(session.state(), AgentState::Running);
        assert!(!session.is_ready_for_input());
        wait_until(|| session.state() == AgentState::NeedsInput);
        wait_until(|| session.state() == AgentState::Idle);
        assert!(session.is_ready_for_input());
        session.stop();
    }

    /// Claude Code reports working until its background commands end; its hooks say the turn is over before that.
    #[cfg(unix)]
    #[test]
    fn a_turn_over_with_commands_left_is_idle() {
        let script = "stty raw -echo; printf '\\033]7501;state=working\\007'; head -c 1 > /dev/null; \
                      printf '\\033]7501;state=working:msg=bGVmdA==\\007'; head -c 1 > /dev/null; \
                      printf '\\033]7501;state=done\\007'; head -c 1 > /dev/null; \
                      printf '\\033]7501;state=working\\007'; sleep 10";
        let mut session = Session::spawn(spec("sh", &["-c", script])).unwrap();
        wait_until(|| session.working_reports() == 1);
        session.set_turn_over(true);
        assert_eq!(session.state(), AgentState::Idle);
        assert!(session.is_ready_for_input());
        session.write(b"x").unwrap();
        wait_until(|| session.working_reports() == 2);
        assert_eq!(session.state(), AgentState::Idle, "still only the command: it says working again");
        session.set_turn_over(false);
        assert_eq!(session.state(), AgentState::Running, "a new turn");
        assert_eq!(session.working_reports(), 2, "it said so itself");
        session.set_turn_over(true);
        session.write(b"x").unwrap();
        wait_until(|| *session.reported.lock().unwrap() == Some(Reported::Done));
        session.set_turn_over(true);
        session.write(b"x").unwrap();
        wait_until(|| session.working_reports() == 3);
        assert_eq!(session.state(), AgentState::Running, "said late, it doesn't hide the next turn");
        session.set_turn_over(true);
        session.set_turn_over(false);
        assert_eq!(session.working_reports(), 4, "a turn it reports nothing for (Copilot) is counted");
        session.stop();
    }

    /// A program that animates a spinner in its title is working while it does, though it writes nothing else;
    /// once the spinner stops, recent output decides again.
    #[cfg(unix)]
    #[test]
    fn a_spinning_title_means_work() {
        let script = "printf '\\033]0;\\342\\240\\202 fix\\007> '; sleep 2; \
                      printf '\\033]0;\\342\\234\\263 fix\\007'; sleep 5";
        let mut session = Session::spawn(spec("sh", &["-c", script])).unwrap();
        wait_until(|| session.lock().callbacks().spinning());
        std::thread::sleep(Duration::from_millis(1_600));
        assert_eq!(session.state(), AgentState::Running, "no output for a while, the title still spins");
        wait_until(|| session.state() == AgentState::Idle);
        session.stop();
    }

    /// 和 [`reported_status_wins`] 一样只在 unix 上测：Windows 的伪终端（ConPTY）不转发它不认识的 OSC，
    /// 程序问"支持 OSC 7501 吗"到不了这里，一直等回答。
    #[cfg(unix)]
    #[test]
    fn a_dialog_while_reported_working_needs_input() {
        // Claude Code 的 auto 模式弹框问用户时，报告的还是"在工作"。
        let script = "stty raw -echo; printf '\\033]7501;?\\033\\\\'; head -c 9 > /dev/null; \
                      printf '\\033]7501;state=working\\033\\\\✻ Thinking (esc to interrupt)\\r\\n'; sleep 1; \
                      printf '\\033[2J\\033[HDo you want to proceed?\\r\\n> 1. Yes\\r\\n  2. No\\r\\n'; sleep 10";
        let mut spec = spec("sh", &["-c", script]);
        spec.rules = Rules { approval: vec!["do you want to proceed".into()], busy: vec!["esc to interrupt".into()] };
        let mut session = Session::spawn(spec).unwrap();
        wait_until(|| session.reported() == Some(Reported::Working));
        assert_eq!(session.state(), AgentState::Running, "转圈的时候在工作");
        wait_until(|| session.shows_dialog());
        assert_eq!(session.state(), AgentState::Running, "确认框刚出现，还要稳定一会儿");
        wait_until(|| session.state() == AgentState::NeedsInput);
        session.stop();
    }

    /// Fed to an empty terminal of its size, a mirror shows the same screen and keeps the scrollback above it.
    #[test]
    fn a_mirror_redraws_the_screen_with_its_scrollback() {
        let mut parser = new_parser(Size::new(4, 20));
        let lines: String = (1..=10).map(|n| format!("\x1b[31mline {n}\x1b[m\r\n")).collect();
        parser.process(format!("{lines}> typed").as_bytes());
        let mirror = Mirror::latest(&mut parser);
        assert_eq!(mirror.size, Size::new(4, 20));
        let mut copy = new_parser(mirror.size);
        copy.process(&mirror.bytes);
        assert_eq!(copy.screen().contents(), parser.screen().contents());
        assert_eq!(copy.screen().cursor_position(), parser.screen().cursor_position());
        assert_eq!(copy.screen().cell(0, 0).unwrap().fgcolor(), parser.screen().cell(0, 0).unwrap().fgcolor());
        copy.screen_mut().set_scrollback(usize::MAX);
        assert!(copy.screen().contents().starts_with("line 1\n"), "the scrollback came along");
    }

    /// Looking back on the desktop doesn't change what a mirror shows, nor where the desktop looks.
    #[test]
    fn a_mirror_shows_the_latest_screen_while_the_desktop_looks_back() {
        let mut parser = new_parser(Size::new(3, 20));
        parser.process((1..=9).map(|n| format!("line {n}\r\n")).collect::<String>().as_bytes());
        parser.screen_mut().set_scrollback(4);
        let mirror = Mirror::latest(&mut parser);
        assert_eq!(parser.screen().scrollback(), 4);
        let mut copy = new_parser(mirror.size);
        copy.process(&mirror.bytes);
        assert!(copy.screen().contents().starts_with("line 8\nline 9"));
    }

    #[test]
    fn a_mirror_of_a_full_screen_program_switches_to_its_screen() {
        let mut parser = new_parser(Size::new(3, 20));
        parser.process(b"before\r\n\x1b[?1049hmenu");
        let mirror = Mirror::latest(&mut parser);
        let mut copy = new_parser(mirror.size);
        copy.process(&mirror.bytes);
        assert!(copy.screen().alternate_screen());
        assert_eq!(copy.screen().contents(), "menu");
    }

    #[test]
    fn the_scrollback_part_keeps_whole_recent_lines() {
        assert_eq!(scrollback_part("a\nb\nc", 3), "");
        assert_eq!(scrollback_part("a\nb\nc\nd", 2), "a\nb");
        let long: String = (0..40_000).map(|n| format!("line {n}\n")).collect();
        let part = scrollback_part(&long, 1);
        assert!(part.len() <= MIRROR_SCROLLBACK_BYTES);
        assert!(part.starts_with("line ") && part.ends_with("line 39999"));
    }

    /// A watcher gets the output beside the desktop's sink, and nothing once it stops watching.
    #[cfg(unix)]
    #[test]
    fn watchers_get_the_output_beside_the_desktop() {
        let session = Session::spawn(spec("sh", &["-c", "printf ready; read x; printf \"got $x\"; sleep 5"])).unwrap();
        let desktop = Arc::new(Mutex::new(Vec::new()));
        let seen = desktop.clone();
        session.attach(Box::new(move |b| seen.lock().unwrap().extend_from_slice(b)));
        wait_until(|| String::from_utf8_lossy(&desktop.lock().unwrap()).contains("ready"));
        let phone = Arc::new(Mutex::new(Vec::new()));
        let seen = phone.clone();
        let (id, mirror) = session.watch(Box::new(move |b| seen.lock().unwrap().extend_from_slice(b)));
        assert!(String::from_utf8_lossy(&mirror.bytes).contains("ready"));
        assert!(session.watched_by(id));
        let mut session = session;
        session.write(b"hi\r").unwrap();
        wait_until(|| String::from_utf8_lossy(&phone.lock().unwrap()).contains("got hi"));
        assert!(String::from_utf8_lossy(&desktop.lock().unwrap()).contains("got hi"));
        session.unwatch(id);
        assert!(!session.watched_by(id));
        session.stop();
    }

    #[test]
    fn removes_the_cursor_query() {
        assert_eq!(without_cursor_query(b"\x1b[6n").unwrap(), b"");
        assert_eq!(without_cursor_query(b"\x1b[?25l\x1b[6nhi").unwrap(), b"\x1b[?25lhi");
        assert!(without_cursor_query(b"hello \x1b[6m").is_none());
    }

    /// The user scrolled back: they see the history, what the agent shows now is still looked at.
    #[cfg(unix)]
    #[test]
    fn the_latest_screen_is_looked_at_while_the_user_scrolls_back() {
        let s = Session::spawn(spec("sh", &["-c", "seq 1 40; printf 'bottom'; sleep 5"])).unwrap();
        wait_until(|| s.with_screen(|scr| scr.contents().contains("bottom")));
        s.set_scrollback(20);
        assert!(s.with_screen(|scr| scr.contents().contains("bottom")));
        assert!(!s.with_view(|scr| scr.contents().contains("bottom")), "the user's view");
        assert_eq!(s.scrollback(), 20, "kept where they are");
    }

    #[test]
    fn renders_output_and_exits() {
        let mut s = Session::spawn(spec("sh", &["-c", "printf 'hello\\nworld'"])).unwrap();
        wait_until(|| s.poll_exit().is_some());
        wait_until(|| s.with_screen(|scr| scr.contents().contains("world")));
        assert!(matches!(s.state(), AgentState::Exited(Exit { success: true, .. })));
    }

    /// Agent 的 PWD 是它的工作目录（有的程序按 PWD 找项目）。
    #[cfg(unix)]
    #[test]
    fn pwd_is_the_working_directory() {
        // It stays a moment after printing: on macOS the output of a program that exits at once can be lost in the
        // pseudo terminal before it is read (rarely, under load). Duolo covers that for agents with
        // `Engine::early_exit`; this test is about `PWD`.
        let mut s = Session::spawn(spec("sh", &["-c", "printenv PWD; sleep 1"])).unwrap();
        let expected = std::env::temp_dir().display().to_string();
        wait_until(|| s.with_screen(|scr| scr.contents().contains(expected.trim_end_matches('/'))));
        wait_until(|| s.poll_exit().is_some());
    }

    /// 在终端里启动真实的批处理文件（npm 装的 claude.cmd 就是），参数里的特殊字符不能变。
    #[cfg(windows)]
    #[test]
    fn runs_batch_files() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("my tools");
        std::fs::create_dir(&bin).unwrap();
        let script = bin.join("claude.cmd");
        std::fs::write(&script, "@echo off\r\necho 1=%1\r\necho 2=%2\r\necho 3=%3\r\n").unwrap();
        let mut spec = spec(script.to_str().unwrap(), &["--continue", "50% %PATH% done", "a & b > c"]);
        spec.size = Size::new(20, 120);
        let mut s = Session::spawn(spec).unwrap();
        wait_until(|| s.poll_exit().is_some());
        wait_until(|| s.with_screen(|scr| scr.contents().contains("3=")));
        let screen = s.with_screen(|scr| scr.contents());
        for line in ["1=\"--continue\"", "2=\"50% %PATH% done\"", "3=\"a & b > c\""] {
            assert!(screen.contains(line), "{line} not in:\n{screen}");
        }
    }

    /// 停止时，批处理文件启动的进程也要结束，工作目录才能删。
    #[cfg(windows)]
    #[test]
    fn stop_releases_the_working_directory() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let script = dir.path().join("claude.cmd");
        std::fs::write(&script, "@echo off\r\necho started\r\nping -n 60 127.0.0.1\r\n").unwrap();
        let mut spec = spec(script.to_str().unwrap(), &[]);
        spec.cwd = work.clone();
        let mut s = Session::spawn(spec).unwrap();
        wait_until(|| s.with_screen(|scr| scr.contents().contains("127.0.0.1")));
        assert!(std::fs::rename(&work, dir.path().join("moved")).is_err(), "正在用，不能改名");
        s.stop();
        wait_until(|| std::fs::rename(&work, dir.path().join("moved")).is_ok());
    }

    /// Smoke test of an agent as Windows users have it: npm's `claude.cmd` shim in front of a Node script, in ConPTY.
    /// Each step is a bug found by hand on Windows: instructions with line breaks must reach it whole (cmd.exe drops
    /// them), an Enter written a moment after a paste must arrive on its own (or it's a new line in the input box,
    /// see `WINDOWS_SUBMIT_DELAY_MS` in duolo-engine), and stopping must let it quit on its own before what it
    /// started is ended too.
    #[cfg(windows)]
    #[test]
    fn an_npm_installed_agent_gets_its_input_and_stops_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("node_modules").join("fake-agent");
        std::fs::create_dir_all(&package).unwrap();
        let script = r#"
            const fs = require("fs");
            const log = (entry) => fs.appendFileSync(process.env.AGENT_LOG, JSON.stringify(entry) + "\n");
            log({ args: process.argv.slice(2) });
            const helper = require("child_process").spawn("ping", ["-n", "60", "127.0.0.1"], { stdio: "ignore" });
            log({ helper: helper.pid });
            process.on("SIGHUP", () => { log({ hangup: true }); process.exit(0); });
            process.stdin.setRawMode(true);
            process.stdin.on("data", (data) => log({ input: data.toString() }));
            process.stdout.write("\x1b[?2004hready> ");
        "#;
        std::fs::write(package.join("cli.js"), script).unwrap();
        // What npm's cmd-shim writes (trimmed to the line Duolo reads).
        let shim =
            "@ECHO off\r\nSETLOCAL\r\nSET dp0=%~dp0\r\n\"node\"  \"%dp0%\\node_modules\\fake-agent\\cli.js\" %*\r\n";
        let program = dir.path().join("claude.cmd");
        std::fs::write(&program, shim).unwrap();
        let log = dir.path().join("agent.log");
        let mut spec = spec(program.to_str().unwrap(), &["--append-system-prompt", "line one\nline two"]);
        spec.env.push(("AGENT_LOG".into(), log.display().to_string()));
        let entries = || -> Vec<serde_json::Value> {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
        };

        let mut s = Session::spawn(spec).unwrap();
        wait_until(|| s.with_screen(|scr| scr.contents().contains("ready>")));
        let all = entries();
        assert_eq!(all[0]["args"], serde_json::json!(["--append-system-prompt", "line one\nline two"]));
        let helper = all.iter().find_map(|e| e["helper"].as_u64()).expect("the agent started a helper") as u32;

        s.paste("first line\nsecond line").unwrap();
        thread::sleep(Duration::from_millis(300));
        s.write(b"\r").unwrap();
        wait_until(|| entries().iter().any(|e| e["input"] == "\r"));
        let typed: String = entries().iter().filter_map(|e| e["input"].as_str().map(String::from)).collect();
        assert!(typed.contains("second line"), "{typed:?}");

        s.stop();
        assert!(entries().iter().any(|e| e["hangup"] == true), "it was asked to quit before being ended");
        let running = |pid: u32| {
            let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output();
            String::from_utf8_lossy(&out.unwrap().stdout).contains(&pid.to_string())
        };
        wait_until(|| !running(helper));
    }

    #[test]
    fn attach_replays_then_streams() {
        let mut s = Session::spawn(spec("cat", &[])).unwrap();
        s.write(b"one\r").unwrap();
        wait_until(|| s.with_screen(|scr| scr.contents().contains("one")));

        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        s.attach(Box::new(move |bytes| sink_seen.lock().unwrap().extend_from_slice(bytes)));
        s.write(b"two\r").unwrap();
        wait_until(|| String::from_utf8_lossy(&seen.lock().unwrap()).contains("two"));
        let text = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
        assert!(text.find("one").unwrap() < text.find("two").unwrap(), "{text:?}");
        s.stop();
    }

    #[test]
    fn echoes_input_and_resizes() {
        let mut s = Session::spawn(spec("cat", &[])).unwrap();
        s.write(b"duolo\r").unwrap();
        wait_until(|| s.with_screen(|scr| scr.contents().contains("duolo")));
        s.resize(Size::new(20, 60)).unwrap();
        assert_eq!(s.with_screen(|scr| (scr.size().0.get(), scr.size().1.get())), (20, 60));
        s.stop();
        assert!(s.poll_exit().is_some());
    }

    /// 缩窄终端时正好切开一个宽字符（中文），之后又往那一行写：解析器不能 panic，后面的输出照样读得到。
    /// vt100 0.16 在这里 panic，读线程一死，Agent 写满缓冲区后就一直卡住。
    #[test]
    fn narrowing_through_a_wide_character_keeps_reading() {
        let script = r"printf 'abcdefghi\344\270\255\346\226\207'; read x; printf '\033[1;10HX\r\nafter'; read y";
        let mut spec = spec("sh", &["-c", script]);
        spec.size = Size::new(10, 20);
        let mut s = Session::spawn(spec).unwrap();
        wait_until(|| s.with_screen(|scr| scr.contents().contains('中')));
        // "中" 在第 9、10 列，缩到 10 列把它切成两半。
        s.resize(Size::new(10, 10)).unwrap();
        s.write(b"\r").unwrap();
        wait_until(|| s.with_screen(|scr| scr.contents().contains("after")));
        s.stop();
    }

    #[test]
    fn writing_never_blocks() {
        // An agent that never reads its input: pasting a long text still returns at once.
        // Raw mode like real agents: in line mode the kernel echoes a bell for every byte that no longer fits, holding
        // the terminal while it does, and on a busy machine the agent cannot exit for seconds after `stop`.
        #[cfg(unix)]
        let mut s = Session::spawn(spec("sh", &["-c", "stty raw -echo; printf ready; exec sleep 30"])).unwrap();
        #[cfg(unix)]
        wait_until(|| s.with_screen(|scr| scr.contents().contains("ready")));
        #[cfg(windows)]
        let mut s = Session::spawn(spec("sleep", &["30"])).unwrap();
        let started = Instant::now();
        s.paste(&"x".repeat(4 * 1024 * 1024)).unwrap();
        s.write(b"\r").unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        s.stop();
        assert!(s.poll_exit().is_some());
    }

    /// A program in line mode that doesn't read its input: stopping it doesn't wait for a big paste to be written.
    #[test]
    #[cfg(unix)]
    fn stop_drops_unwritten_input() {
        let mut s = Session::spawn(spec("sleep", &["30"])).unwrap();
        // Written whole, this holds up the exit for seconds even on an idle machine.
        s.write(&vec![b'x'; 64 * 1024 * 1024]).unwrap();
        thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        s.stop();
        assert!(s.poll_exit().is_some());
        assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
        // Nothing more will be written: a caller waiting for the paste to go in doesn't wait for it.
        wait_until(|| s.written());
    }

    #[test]
    #[cfg(unix)]
    fn stop_ends_background_processes() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        // 后台进程忽略挂断信号，另开一个会话，一直写文件。
        let script = format!(
            "perl -e 'use POSIX; if (fork == 0) {{ POSIX::setsid(); $SIG{{HUP}} = q(IGNORE); \
             while (1) {{ open F, q(>>), q({}); print F qq(x); close F; select(undef, undef, undef, 0.02) }} }}; sleep 60'; true",
            log.display()
        );
        let mut s = Session::spawn(spec("sh", &["-c", &script])).unwrap();
        wait_until(|| std::fs::metadata(&log).is_ok_and(|m| m.len() > 3));
        s.stop();
        let size = || std::fs::metadata(&log).unwrap().len();
        let before = size();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(size(), before, "后台进程也要结束");
    }

    #[test]
    fn ready_only_after_something_is_drawn() {
        let mut s = Session::spawn(spec("sh", &["-c", "sleep 0.4; printf '\\033[?2004hhello'; cat"])).unwrap();
        assert!(!s.is_ready_for_input(), "画面还是空的");
        wait_until(|| s.is_ready_for_input());
        assert!(s.started().elapsed() >= Duration::from_millis(300));
        s.stop();
    }
}

/// The bytes of a paste. Paste markers inside the text are removed: one would end the paste early and turn
/// the rest of the text into key presses.
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
    let mut bytes = Vec::with_capacity(text.len() + 12);
    if bracketed {
        bytes.extend_from_slice(b"\x1b[200~");
    }
    bytes.extend_from_slice(text.as_bytes());
    if bracketed {
        bytes.extend_from_slice(b"\x1b[201~");
    }
    bytes
}

#[cfg(test)]
mod paste_tests {
    use super::paste_bytes;

    #[test]
    fn a_paste_cannot_end_itself_early() {
        assert_eq!(paste_bytes("hi", true), b"\x1b[200~hi\x1b[201~");
        assert_eq!(paste_bytes("a\x1b[201~\rb", true), b"\x1b[200~a\rb\x1b[201~");
        assert_eq!(paste_bytes("a\x1b[200~b", false), b"ab");
    }
}

import Foundation

/// What a terminal on the phone shows next.
public enum TerminalEvent: Sendable, Equatable {
    /// Draw this; once drawn, call `TerminalSession.drawn(seq)` (the computer sends more as the phone keeps up).
    case step(TerminalStep, seq: Int64)
    case state(TerminalSession.State)
    /// The stream ended: the agent exited or restarted, typing was turned off on the computer, the task runs in chat
    /// mode (`terminalInChat`), and the like. `nil` when it just ended.
    case ended(AppError?)
}

/// A task's terminal mirrored on the phone (docs/mobile.md, "Terminal on the phone"). Made by
/// `SyncEngine.openTerminal`; the screen draws its `events` and types through it. Reconnects open a new stream on
/// their own (Orca's terminal-stream-resume): the computer forgets a phone's streams when it goes offline.
public actor TerminalSession {
    public enum State: Sendable, Equatable {
        case connecting
        case live
        /// The computer or the connection is away: the terminal comes back on its own.
        case offline
    }

    public nonisolated let task: Int64
    public nonisolated let events: AsyncStream<TerminalEvent>
    private let continuation: AsyncStream<TerminalEvent>.Continuation
    private weak var engine: SyncEngine?
    private let now: @Sendable () -> Int64
    private(set) var id = ""
    private var frames = TerminalFrames()
    private var input = TerminalInputQueue()
    private var drawnSeq: Int64 = 0
    private var ackedSeq: Int64 = 0
    private var state: State = .connecting
    private var open = false
    private var closed = false
    private var ticker: Task<Void, Never>?
    /// The phone's size the terminal should take (`terminal_fit`), sent again with every new stream; nil: the desktop's.
    private var fitted: [Int]?

    init(task: Int64, engine: SyncEngine, now: @escaping @Sendable () -> Int64) {
        self.task = task
        self.engine = engine
        self.now = now
        (events, continuation) = AsyncStream.makeStream(of: TerminalEvent.self, bufferingPolicy: .unbounded)
    }

    /// Opens a new stream (also after it ended, or after a reconnect).
    public func reopen() async {
        guard !closed, let engine else { return }
        if open { await send(TerminalWire.close(id: id)) }
        await engine.terminals.forget(id)
        id = UUID().uuidString.lowercased()
        frames = TerminalFrames()
        input.restart()
        drawnSeq = 0
        ackedSeq = 0
        open = true
        set(.connecting)
        await engine.terminals.register(self, id: id)
        // Not sent (the computer is offline): shown offline, and opened again when it is back (relinked).
        if !(await send(TerminalWire.open(id: id, at: now(), task: task))) {
            set(.offline)
        } else if let fitted {
            await send(TerminalWire.fit(id: id, cols: fitted[0], rows: fitted[1]))
        }
        startTicker()
    }

    /// The screen is gone.
    public func close() async {
        guard !closed else { return }
        closed = true
        ticker?.cancel()
        if open { await send(TerminalWire.close(id: id)) }
        open = false
        await engine?.terminals.forget(id)
        continuation.finish()
    }

    /// Shows the terminal at the phone's size, `cols` × `rows` (programs lay themselves out for it); nil: at the
    /// desktop's. A computer from before this keeps its own size, and the screen fits that to the phone's width.
    public func fit(cols: Int, rows: Int) async {
        let next = cols > 0 && rows > 0 ? [cols, rows] : nil
        guard next != fitted else { return }
        fitted = next
        if open { await send(TerminalWire.fit(id: id, cols: next?[0] ?? 0, rows: next?[1] ?? 0)) }
    }

    /// The screen drew the frame `seq`: acknowledge it, so the computer sends more.
    public func drawn(_ seq: Int64) async {
        guard seq > drawnSeq else { return }
        drawnSeq = seq
        await acknowledge()
    }

    /// Types text from the phone's keyboard or a paste, with the toolbar's held modifiers. What the phone's own
    /// terminal answered by itself (`TerminalReplies`) is not typed.
    public func type(_ text: String, modifiers: TerminalModifiers = .init()) async {
        guard !TerminalReplies.isReply(text) else { return }
        await typeRaw(TerminalKeys.text(text, modifiers: modifiers))
    }

    /// Scrolls a program that scrolls itself: what the page made of a swipe (wheel reports, or arrows). Not typing,
    /// so also while the phone only watches.
    public func scroll(_ text: String) async {
        await typeRaw(text, scroll: true)
    }

    /// Types a toolbar key (`TerminalKeys.plain`'s names).
    public func key(_ name: String, modifiers: TerminalModifiers = .init(), app: Bool = false) async {
        guard let text = TerminalKeys.key(name, modifiers: modifiers, app: app) else { return }
        await typeRaw(text)
    }

    private func typeRaw(_ text: String, scroll: Bool = false) async {
        guard open, !text.isEmpty else { return }
        for piece in input.add(text, now: .now, scroll: scroll) {
            await send(TerminalWire.input(id: id, seq: piece.seq, data: piece.data, scroll: piece.scroll))
        }
    }

    // MARK: From the computer

    func receive(_ message: TerminalIncoming) async {
        guard open, message.id == id else { return }
        switch message {
        case .output(let output):
            if output.input > 0 { input.acknowledge(output.input) }
            for step in frames.apply(output) {
                if step == .resync {
                    await send(TerminalWire.ack(id: id, seq: frames.seq, resync: true))
                } else {
                    continuation.yield(.step(step, seq: output.seq))
                }
            }
            // Live once it has a screen to show: from the first reset on.
            if !frames.waiting { set(.live) }
            // Frames applied with nothing to draw (ignored while waiting for a reset) need no acknowledgement.
        case .end(_, let error):
            open = false
            ticker?.cancel()
            await engine?.terminals.forget(id)
            continuation.yield(.ended(error.map { AppError($0) }))
        }
    }

    /// The connection came back with the computer online: a new stream (the computer dropped the old one).
    func relinked() async {
        guard open || state == .offline, !closed else { return }
        await reopen()
    }

    func wentOffline() {
        guard open else { return }
        set(.offline)
    }

    // MARK: Inside

    private func set(_ next: State) {
        guard state != next else { return }
        state = next
        continuation.yield(.state(next))
    }

    private func acknowledge(force: Bool = false) async {
        guard open, force || drawnSeq > ackedSeq else { return }
        ackedSeq = drawnSeq
        await send(TerminalWire.ack(id: id, seq: drawnSeq))
    }

    /// The heartbeat (an acknowledgement at least every `TerminalLimits.heartbeat`) and input sent again.
    private func startTicker() {
        ticker?.cancel()
        ticker = Task { [weak self] in
            var beat = ContinuousClock.now
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                guard let self, !Task.isCancelled else { return }
                if ContinuousClock.now - beat >= TerminalLimits.heartbeat {
                    beat = .now
                    await self.acknowledge(force: true)
                }
                await self.resendDue()
            }
        }
    }

    private func resendDue() async {
        guard open, state == .live else { return }
        for piece in input.due(now: .now) {
            await send(TerminalWire.input(id: id, seq: piece.seq, data: piece.data, scroll: piece.scroll))
        }
    }

    @discardableResult
    private func send(_ plaintext: Data) async -> Bool {
        guard let engine else { return false }
        return await engine.sendTransient(plaintext, id: UUID().uuidString.lowercased())
    }
}

/// The open terminals, by stream id, for messages from the computer and the connection's changes.
actor TerminalHub {
    private struct Entry {
        weak var session: TerminalSession?
    }

    private var sessions: [String: Entry] = [:]

    func register(_ session: TerminalSession, id: String) {
        sessions[id] = Entry(session: session)
    }

    func forget(_ id: String) {
        sessions[id] = nil
    }

    func receive(_ message: TerminalIncoming) async {
        await sessions[message.id]?.session?.receive(message)
    }

    /// The link changed: online again reopens the streams; anything else shows them offline.
    func linkChanged(online: Bool) async {
        let live = sessions.values.compactMap(\.session)
        for session in live {
            if online { await session.relinked() } else { await session.wentOffline() }
        }
    }
}

extension SyncEngine {
    /// Mirrors `task`'s terminal: its writer's, as the computer shows it. The computer must have `Feature.terminal`.
    public func openTerminal(task: Int64) async -> TerminalSession {
        let session = TerminalSession(task: task, engine: self, now: now)
        await session.reopen()
        return session
    }
}

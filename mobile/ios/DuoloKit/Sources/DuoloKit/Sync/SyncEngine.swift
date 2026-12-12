import Foundation

/// 和一台电脑的同步。一台电脑一个，全部状态只在这个 actor 里改。
///
/// 稳定性靠这几条（详见 docs/mobile.md）：
/// - 收到的消息先存进数据库再确认，没存成就不确认，服务器下次补发；
/// - 重复、乱序、缺了中间的都能处理：总览看版本号，事件看编号，缺了就重新要；
/// - 命令先存再发，同一个编号重发不会执行两次；回答和打断只在电脑在线时发，不排队；
/// - 断线按退避重连，半死的连接靠心跳发现。
public actor SyncEngine {
    public enum Link: Equatable, Sendable {
        case connecting
        /// 连上服务器了；电脑不一定在线。
        case connected(computerOnline: Bool)
        /// 断了，等一会儿重连。
        case waiting
        /// 这台手机被解除了，要重新配对。
        case unlinked
    }

    public enum Change: Equatable, Sendable {
        case link(Link)
        /// Why the connection to the server ended (the error, or the code it was closed with), for the log. Comes
        /// before the link turns to `waiting`.
        case dropped(String)
        case overview
        case task(Int64)
        case outbox
        case failure(AppError)
        /// The computer's accounts and usage (`PhoneMessage.accounts`); a newer one may follow once it has checked.
        case accounts(AccountsOverview)
        /// A handoff made task `to` from task `from` (`HandoffMode.fork`).
        case forked(from: Int64, to: Int64)
        /// An earlier review round asked for couldn't be had now: the host the task is on wasn't reachable.
        case roundUnavailable(task: Int64, round: Int)
        /// The files a task changed, or why they couldn't be read (`requestChanges`).
        case changes(task: Int64, changes: ChangesOverview?, error: String?)
        /// A file's diff, or why it couldn't be read (`requestFileDiff`).
        case fileDiff(task: Int64, path: String, to: String, diff: FileDiffOverview?, error: String?)
        /// A page of tasks older than the window came (`loadOlderTasks`); `more` when there are older ones still.
        case olderTasks(project: String?, more: Bool)
        /// A whole window came: the older tasks read before are gone and read again from its end.
        case olderReset
        /// Plans left out of the window (`requestPlanHistory`).
        case planHistory(plans: [PlanOverview], more: Bool)
        /// How far the plan history's tasks it gave no rows for got, all of them (`PlanProgress`'s `states`): kept as
        /// patches have them, a task gone dropped.
        case planStates([Int64: PlanTaskState])
        /// A project's branches (`requestBranches`).
        case branches(project: String, branch: String, branches: [String])
    }

    public struct Timing: Sendable {
        /// 心跳间隔，和多久没收到任何消息就算断了：网络悄悄断掉时（换网络、进电梯）半分钟左右发现，不让列表停在旧状态。
        public var ping: Duration = .seconds(15)
        public var silence: Duration = .seconds(35)
        /// The server answers a ping at once: no word in this long after one means the connection is gone
        /// (docs/design/realtime-sync.md, D5).
        public var pong: Duration = .seconds(5)
        /// Acknowledgements wait this long, or for `ackBatch` of them, and go together (D3).
        public var ackDelay: Duration = .milliseconds(100)
        public var reply: Duration = .seconds(15)
        public var backoff: @Sendable (Int) -> Duration = { Backoff.jittered($0) }

        public init() {}
    }

    public nonisolated let computer: Computer
    private let store: LocalStore
    private let token: String
    private let channel: SecureChannel
    private let transport: any RelayTransport
    private let timing: Timing
    private let now: @Sendable () -> Int64

    public private(set) var link: Link = .connecting
    private var connection: (any RelayConnection)?
    /// Counts connections, so a check meant for one doesn't close the next.
    private var generation = 0
    private var lastHeard = ContinuousClock.now
    /// Messages applied and not acknowledged yet (`ack`).
    private var acks: [String] = []
    private var acking: Task<Void, Never>?
    static let ackBatch = 50
    /// Waiting for the whole overview after a patch that didn't fit what is stored.
    private var resyncing = false
    private var attempt = 0
    private var runner: Task<Void, Never>?
    private var sleeper: Task<Void, Never>?
    /// 打开着的任务，电脑上线后接着补它的事件。
    private var focus: Int64?
    /// 第一次打开、还没有事件的任务：要的是从哪条之后（见 `fetch`）。回来之前电脑推来的新事件不存，
    /// 否则手机以为已经有到最新的了，随后回来的前面的事件会被当成旧的丢掉。
    private var opening: [Int64: Int64] = [:]
    /// 预先取过对话的任务（见 `warmUp`）。
    private var warmed: Set<Int64> = []
    /// Watched tasks found behind the overview, asked for after the seq they had then, and when (`fetchMissing`).
    private var missing: [Int64: (after: Int64, at: Int64)] = [:]
    /// The same gap is asked for again only after this long (ms): the answer may still be on its way.
    private static let missingAgain: Int64 = 10_000
    /// 预先取对话的任务数。
    static let warmTasks = 3
    /// How long the server keeps a request for a computer that is away: by then the phone has asked again.
    static let requestTTL: Int64 = 30_000
    /// The most tasks outside the window a `sync` says it keeps, rows and states together: as many as the computer keeps
    /// track of, and a message the server takes.
    static let olderSaid = 2048
    /// How long an intent may still run, from when it was queued: the computer's `COMMAND_TTL_MS`.
    static let commandTTL: Int64 = 7 * 24 * 3600 * 1000
    /// 在等结果的实时命令（回答、打断）。
    private var live: [String: CheckedContinuation<Void, any Error>] = [:]
    /// The decisions waiting for their result (they aren't in the outbox).
    private var liveSent: [String: Command] = [:]
    /// Those of them handed to the server: cut off before the result, the computer may have done them (`noReply`).
    private var liveTransmitted: Set<String> = []
    /// Earlier review rounds asked for and not answered yet: asked again once the computer is back.
    private var wantedRounds: Set<RoundKey> = []
    private struct RoundKey: Hashable {
        let task: Int64
        let round: Int
    }
    /// Findings a window left out, asked for: the round and the version they are for (`hydrate`).
    private var hydrating: [Int64: ReadFindings] = [:]
    /// What the computer can do, as its last overview said (`overviewAck`, `syncAgain`); read from the store the first time.
    private var computerFeatures: [String]?
    /// What the store keeps of them, read once (`hydrate` runs on every patch).
    private var readFindings: [Int64: ReadFindings]?
    /// Where the next page of older tasks starts, by project ("" for all of them).
    private var pageCursors: [String: TaskCursor] = [:]
    /// The overview's rev when a patch last had a task outside the window, and its row there (none when gone, or out of
    /// the window and kept already): a page read before has it older (`fresh`). Only kept while pages are asked for.
    private var olderAt: [Int64: (rev: Int64, row: TaskOverview?)] = [:]
    /// The states of tasks the plan history gave no rows for (`Change.planStates`).
    private var planStates: [Int64: PlanTaskState] = [:]
    /// The pages and plan histories asked for and not answered, by their `request`: an answer to none other is from
    /// before the pages started over.
    private var pagesAsked: Set<String> = []
    private var pagesCount = 0
    private var observers: [UUID: AsyncStream<Change>.Continuation] = [:]
    /// The images this phone sends (`ImageStore`); none in tests that send no images.
    private let images: ImageStore?
    private let api: ServerAPI
    /// Images sealed onto the server already (their ids) and when, so a message sent again doesn't send them again
    /// while the server still keeps them (`uploadKept`).
    private var uploaded: [String: ContinuousClock.Instant] = [:]
    /// Less than the server keeps an image the computer hasn't taken (a week).
    static let uploadKept: Duration = .seconds(6 * 24 * 3600)
    /// Queued messages whose images are going up now, and how many of them are up.
    public private(set) var uploading: [String: Int] = [:]
    /// The outbox going out (`pump`): one pass at a time, in the order queued.
    private var pumping: Task<Void, Never>?
    private var pumpAgain = false
    /// The next pass sends everything again: a new connection, or the computer back.
    private var pumpAll = false
    /// Sent on this connection already (passes after `submit` send only what is new).
    private var pumped: Set<String> = []
    /// Images that couldn't go up for now (offline, the server busy): tried again after a wait that grows.
    private var uploadRetry: Task<Void, Never>?
    /// Queued messages whose images are going up now, by id (`startUpload`).
    private var uploads: [String: Task<Void, Never>] = [:]
    private var uploadAttempt = 0
    /// 打开电脑本机网页时在等的请求（见 `SyncEngine+Localhost.swift`）。
    let localhost = LocalhostTunnel()

    public init(
        computer: Computer, secrets: Secrets, store: LocalStore, transport: any RelayTransport = URLSessionTransport(), timing: Timing = Timing(),
        images: ImageStore? = nil, session: URLSession = .shared,
        now: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }
    ) throws {
        self.computer = computer
        self.store = store
        self.images = images
        api = ServerAPI(server: computer.server, session: session)
        self.transport = transport
        self.timing = timing
        self.now = now
        token = secrets.token
        channel = try SecureChannel(privateKey: secrets.privateKey, desktopKey: computer.desktopKey, secret: secrets.secret)
    }

    // MARK: 生命周期

    public func start() {
        guard runner == nil, link != .unlinked else { return }
        runner = Task { [weak self] in await self?.run() }
    }

    /// 应用进后台、换了电脑：断开，不再重连。
    public func stop() {
        runner?.cancel()
        runner = nil
        sleeper?.cancel()
        connection?.close()
        connection = nil
        failLive(.network)
        Task { [localhost] in await localhost.failAll(.network) }
    }

    /// 网络恢复、回到前台：不等退避，马上重连。
    public func nudge() {
        attempt = 0
        sleeper?.cancel()
    }

    /// 换了网络（Wi-Fi 和蜂窝网络之间）：旧连接多半已经不通但系统还没发现，断开马上重连。
    public func reconnect() {
        attempt = 0
        if let connection { connection.close() } else { sleeper?.cancel() }
    }

    public func changes() -> AsyncStream<Change> {
        AsyncStream { continuation in
            let id = UUID()
            observers[id] = continuation
            continuation.yield(.link(link))
            continuation.onTermination = { [weak self] _ in Task { await self?.drop(id) } }
        }
    }

    private func drop(_ id: UUID) { observers[id] = nil }

    private func emit(_ change: Change) {
        for observer in observers.values { observer.yield(change) }
    }

    private func set(_ next: Link) {
        guard link != next else { return }
        link = next
        emit(.link(next))
    }

    private func run() async {
        while !Task.isCancelled {
            set(.connecting)
            let closed = await connectOnce()
            if Task.isCancelled { return }
            connection?.close()
            connection = nil
            failLive(.network)
            await localhost.failAll(.network)
            if Task.isCancelled { return }
            if closed == 4401 {
                set(.unlinked)
                runner = nil
                return
            }
            set(.waiting)
            let delay = timing.backoff(attempt)
            attempt += 1
            let sleep = Task { _ = try? await Task.sleep(for: delay) }
            sleeper = sleep
            await withTaskCancellationHandler { await sleep.value } onCancel: { sleep.cancel() }
        }
    }

    /// 连一次，直到断开。返回关闭码。
    private func connectOnce() async -> Int {
        do {
            let connection = try await transport.open(server: computer.server, token: token)
            guard !Task.isCancelled else { connection.close(); return 0 }
            self.connection = connection
            generation += 1
            acks = []
            lastHeard = .now
            let heartbeat = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: self?.timing.ping ?? .seconds(25))
                    if Task.isCancelled { return }
                    await self?.beat()
                }
            }
            defer { heartbeat.cancel() }
            while !Task.isCancelled {
                let text = try await connection.receive()
                guard !Task.isCancelled else { return 0 }
                lastHeard = .now
                await handle(text)
            }
            return 0
        } catch let closed as RelayClosed {
            emit(.dropped("closed \(closed.code)"))
            return closed.code
        } catch {
            emit(.dropped(String(describing: error)))
            return 0
        }
    }

    /// 心跳：太久没有任何消息，说明连接已经断了但系统还没发现。
    private func beat() async {
        if ContinuousClock.now - lastHeard > timing.silence {
            connection?.close()
        } else {
            await probe()
            if link == .connected(computerOnline: true) { await sync(beat: true) }
        }
    }

    /// Pings the server; no word back within `timing.pong` closes the connection, to connect again at once.
    private func probe() async {
        guard connection != nil else { return }
        let sent = ContinuousClock.now
        let current = generation
        await transmit(.ping)
        Task { [weak self, pong = timing.pong] in
            try? await Task.sleep(for: pong)
            await self?.closeIfSilent(since: sent, generation: current)
        }
    }

    private func closeIfSilent(since sent: ContinuousClock.Instant, generation current: Int) {
        guard current == generation, lastHeard < sent else { return }
        connection?.close()
    }

    /// Tells the computer the overview this phone has, what it reads, the tasks it watches and, but for the heartbeat's
    /// (`beat`), what it keeps outside the window.
    private func sync(rev: Int64?? = nil, beat: Bool = false) async {
        let rev = rev ?? (try? store.overviewRevision(computer.id))
        // With the rows it has, a computer that doesn't know what it sent sends only what differs; with those it keeps
        // outside the window, the computer patches them by what it has, not by what it took it to have been given.
        // Neither changes on its own: the heartbeat's says only the rev to a computer that asks for them when it isn't
        // the one last sent (`syncAgain`, docs/design/push-pacing.md, P6), and the rows to one that doesn't.
        let light = beat && computerReads(Feature.syncAgain)
        let rows = rev == nil || light ? [] : (try? store.windowRows(computer.id)) ?? []
        let kept = beat ? nil : rev == nil ? [] : (try? store.olderRows(computer.id, limit: Self.olderSaid)) ?? []
        // The states of the tasks it has no row of, with the rows as many as the computer keeps track of (the newest first).
        let room = Self.olderSaid - (kept?.count ?? 0)
        let withRows = Set((kept ?? []).map(\.id))
        let states = kept == nil || rev == nil ? [:] : Dictionary(uniqueKeysWithValues: planStates.filter { !withRows.contains($0.key) }
            .sorted { $0.key > $1.key }.prefix(room).map { ($0.key, $0.value) })
        let message = PhoneMessage.sync(rev: rev, features: PhoneFeature.all, watching: watching(), rows: rows, older: kept, olderStates: states)
        // The heartbeat's is of no use late: a computer back online is synced anew.
        if beat {
            await send(message, id: UUID().uuidString.lowercased(), transient: true)
        } else {
            await request(message)
        }
    }

    /// Keeps the plan history's states as `patch` has their tasks: gone, or a new row (kept as a row read in a page).
    private func keepPlanStates(_ patch: OverviewPatch) throws {
        guard !planStates.isEmpty else { return }
        let before = planStates
        for task in patch.deleted { planStates[task] = nil }
        let rows = patch.olderTasks.filter { planStates[$0.id] != nil }
        try store.saveOlder(rows, for: computer.id)
        for row in rows { planStates[row.id] = nil }
        if planStates != before { emit(.planStates(planStates)) }
    }

    /// Names a page or plan history asked for.
    private func askPages() -> String {
        pagesCount += 1
        let request = "p\(pagesCount)"
        pagesAsked.insert(request)
        return request
    }

    /// Takes an answer to a page or plan history off what is asked for; false when it was asked before the pages started
    /// over (none of it holds). An older computer doesn't name them: it answers in turn, all of them so far. Saved, an
    /// answer then `settle`s.
    private func answered(_ request: String?) -> Bool {
        guard let request else {
            pagesAsked = []
            return true
        }
        return pagesAsked.remove(request) != nil
    }

    /// Nothing asked for still: no page to come is older than a patch had.
    private func settle() {
        if pagesAsked.isEmpty { olderAt = [:] }
    }

    /// The tasks of a page read at `rev`, as a patch since had them (gone, or a newer row); all of them as they are from
    /// a computer that doesn't say when it read them.
    private func fresh(_ tasks: [TaskOverview], _ rev: Int64) -> [TaskOverview] {
        guard rev != 0 else { return tasks }
        return tasks.compactMap { task in
            guard let later = olderAt[task.id], later.rev > rev else { return task }
            return later.row
        }
    }

    /// Asks for the findings a window left out, for the tasks that show them: those with findings waiting for a
    /// decision (the pending sheet shows them) and the one open. Again when they change.
    private func hydrate() async {
        guard link == .connected(computerOnline: true), let overview = try? store.overview(computer.id), overview.older != nil else { return }
        if readFindings == nil { readFindings = (try? store.fullReviewVersions(computer.id)) ?? [:] }
        let have = readFindings ?? [:]
        for task in overview.tasks {
            guard let review = task.review, (review.brief?.findings ?? 0) > 0, review.waitingCount > 0 || task.id == focus else { continue }
            let want = ReadFindings(round: review.round, v: review.findingsVersion(of: task))
            guard have[task.id] != want, hydrating[task.id] != want else { continue }
            hydrating[task.id] = want
            await request(.reviewRound(task: task.id, round: review.round))
        }
    }

    /// A watched task the overview says has events this phone hasn't: the push of the last ones went missing (dropped as
    /// too late on the computer, docs/design/realtime-sync.md A5), and nothing after them would show the gap. Asked for
    /// what follows what is kept, once a while for the same gap: the overview says where a task is, the events are pulled
    /// (as Orca's phone does).
    private func fetchMissing() async {
        guard let tasks = (try? store.overview(computer.id))?.tasks else { return }
        for task in watching() {
            guard let seq = tasks.first(where: { $0.id == task })?.seq, opening[task] == nil,
                  let last = try? store.lastSeq(computer.id, task), last > 0, seq > last else { continue }
            if let asked = missing[task], asked.after == last, now() - asked.at < Self.missingAgain { continue }
            missing[task] = (last, now())
            await request(.fetch(task: task, after: last))
        }
    }

    /// The tasks whose new events this phone wants pushed: the one open, and Duolo Bot's.
    private func watching() -> [Int64] {
        let bot = (try? store.overview(computer.id))?.bot
        return Array(Set([focus, bot].compactMap { $0 })).sorted()
    }

    /// Acknowledges a message applied; they go together, a few at a time (D3).
    private func ack(_ id: String) async {
        acks.append(id)
        if acks.count >= Self.ackBatch { return await flushAcks() }
        guard acking == nil else { return }
        acking = Task { [weak self, delay = timing.ackDelay] in
            try? await Task.sleep(for: delay)
            await self?.flushAcks()
        }
    }

    private func flushAcks() async {
        acking?.cancel()
        acking = nil
        guard !acks.isEmpty else { return }
        let ids = acks
        acks = []
        await transmit(.ack(ids))
    }

    // MARK: 收

    private func handle(_ text: String) async {
        guard let message = try? JSONDecoder().decode(RelayIncoming.self, from: Data(text.utf8)) else { return }
        switch message {
        case .hello(let peers):
            attempt = 0
            let peer = peers.first { $0.id == computer.id }
            if let name = peer?.name, name != computer.name { try? store.rename(computer.id, to: name) }
            set(.connected(computerOnline: peer?.online ?? false))
            pump(all: true)
            if peer?.online == true { await catchUp() }
        case .presence(let device, let online):
            guard device == computer.id else { return }
            set(.connected(computerOnline: online))
            if online {
                pump(all: true)
                await catchUp()
            }
        case .message(let id, let from, let body):
            // 同一账号的其他设备发来的不归这里管，但要确认掉，不然会一直补发。
            guard from == computer.id, let plaintext = try? channel.open(body, id: id, from: from, to: computer.deviceId) else {
                await ack(id)
                return
            }
            do {
                try await apply(plaintext)
                await ack(id)
            } catch {
                #if DEBUG
                print("duolo: message \(id) not applied: \(error)")
                #endif
                // 没存成（例如手机满了）：不确认，以后补发。
                emit(.failure(.storage))
            }
        case .sent(let id):
            if (try? store.outbox(computer.id))?.contains(where: { $0.id == id && $0.state == .queued }) == true {
                try? store.mark(id, .sent)
                emit(.outbox)
            }
        case .error(let code, let id):
            guard let id else { return }
            if await localhost.fail(id, code == "offline" ? .computerOffline : .network) { return }
            // A full mailbox passes, and the server may have taken it before without saying so (cut off before `sent`),
            // as it did if it is marked sent: the computer may have run it. It stays and goes again with its own id, not
            // failed for a retry with a new one (rule 2).
            let kept = (try? store.outbox(computer.id))?.first { $0.id == id }
            if let kept, code != "unknownDevice", code == "mailboxFull" || kept.state == .sent { return }
            let error = code == "offline" ? AppError.computerOffline : AppError(code == "unknownDevice" ? "unauthorized" : "server")
            finishLive(id, .failure(error))
            try? store.mark(id, .failed, error: error.code)
            emit(.outbox)
        case .other:
            break
        }
    }

    private func apply(_ plaintext: Data) async throws {
        if let frame = LocalhostFrame.decode(plaintext) {
            await localhost.receive(frame)
            return
        }
        // 读不懂的（更新的格式）当作没有，不能卡住后面的消息。
        let message: DesktopMessage
        do {
            message = try JSONDecoder().decode(DesktopMessage.self, from: plaintext)
        } catch {
            #if DEBUG
            print("duolo: cannot read a message from the computer: \(error)")
            #endif
            return
        }
        switch message {
        case .overview(let overview):
            resyncing = false
            let saved = try store.save(overview, for: computer.id)
            if saved, overview.older != nil {
                // The pages read before go on from where this window ends now: read them again.
                try store.clearOlder(for: computer.id)
                pageCursors = [:]
                pagesAsked = []
                olderAt = [:]
                planStates = [:]
                emit(.olderReset)
            }
            computerFeatures = overview.features
            await ackOverview(overview.rev)
            if saved {
                emit(.overview)
                await warmUp()
                await fetchMissing()
                await hydrate()
            }
        case .overviewPatch(let patch):
            switch try store.apply(patch, for: computer.id) {
            case .applied:
                try store.forget(patch.deleted, for: computer.id)
                try keepPlanStates(patch)
                if !pagesAsked.isEmpty {
                    for task in patch.deleted + patch.removed { olderAt[task] = (patch.rev, nil) }
                    for row in patch.olderTasks { olderAt[row.id] = (patch.rev, row) }
                }
                if patch.whole && !patch.keepOlder {
                    // From a computer that doesn't know what it sent: what was read in pages may be stale.
                    try store.clearOlder(for: computer.id)
                    pageCursors = [:]
                    pagesAsked = []
                    olderAt = [:]
                    planStates = [:]
                    emit(.olderReset)
                }
                if case .array(let features)? = patch.set["features"] {
                    computerFeatures = features.compactMap { if case .string(let f) = $0 { f } else { nil } }
                }
                await ackOverview(patch.rev)
                emit(.overview)
                await warmUp()
                await fetchMissing()
                await hydrate()
            case .stale:
                await ackOverview(patch.rev)
            case .missing(let rev):
                // A patch went missing: the computer sends the whole overview for the one this phone has.
                guard !resyncing else { return }
                resyncing = true
                await sync(rev: .some(rev))
            }
        case .events(let task, let events, let latest):
            // 没打开过、也没在预先取的任务不存事件，列表用总览就够了。
            let known = try store.lastSeq(computer.id, task)
            guard task == focus || known > 0 || opening[task] != nil else { return }
            if known == 0 {
                // 还没有这个任务的事件：只认刚才要的那一段（从 `after` 的下一条开始），推来的新事件等它回来再补。
                guard let after = opening[task], events.min(by: { $0.seq < $1.seq })?.seq == after + 1 else { return }
                opening[task] = nil
            }
            switch try store.append(events, task: task, latest: latest, for: computer.id) {
            case .applied(let more):
                emit(.task(task))
                if more, !events.isEmpty { await fetch(task) }
            case .gap(let after):
                emit(.task(task))
                // From the start again: only the answer to this counts, as on a first open.
                if after == 0 { opening[task] = 0 }
                await request(.fetch(task: task, after: after))
            }
        case .review(let task, let finishedAt, let output):
            try store.saveReview(output, finishedAt: finishedAt, task: task, for: computer.id)
            emit(.task(task))
        case .result(let id, let result):
            let queued = try store.outbox(computer.id).first { $0.id == id }
            let sent = liveSent.removeValue(forKey: id) ?? queued?.command
            if case .handoff(let from, _, .fork, _, _) = sent, let to = result.task { emit(.forked(from: from, to: to)) }
            // A computer that no longer remembers a command it got (rule 2) can't tell whether it ran it.
            let expired = result.error == "commandExpired" && queued?.state == .sent
            let error = expired ? AppError.noReply : AppError(result.error ?? "internal")
            // Gone from the server meanwhile (the computer was away too long): they go up again with a retry.
            if result.error == "imageUnavailable" { sent?.images.forEach { uploaded[$0.id] = nil } }
            if result.ok {
                try store.dequeue(id)
                finishLive(id, .success(()))
            } else if result.task != nil {
                // Made, but not all the way (its agent didn't start): it isn't made again.
                try store.dequeue(id)
                if live[id] != nil { finishLive(id, .failure(error)) } else { emit(.failure(error)) }
            } else {
                try store.mark(id, .failed, error: error.code)
                finishLive(id, .failure(error))
            }
            emit(.outbox)
        case .reviewRound(let task, let round, let review, let output, let unavailable):
            wantedRounds.remove(RoundKey(task: task, round: round))
            if let asked = hydrating[task], asked.round == round {
                hydrating[task] = nil
                if let review, !unavailable {
                    try store.saveFullReview(review, v: asked.v, task: task, for: computer.id)
                    readFindings?[task] = asked
                    emit(.overview)
                }
            }
            if unavailable {
                emit(.roundUnavailable(task: task, round: round))
            } else {
                try store.saveReviewRound(review, output: output, round: round, task: task, for: computer.id)
                emit(.task(task))
            }
        case .accounts(let accounts):
            emit(.accounts(accounts))
        case .changes(let task, let changes, let error):
            emit(.changes(task: task, changes: changes, error: error))
        case .fileDiff(let task, let path, let to, let diff, let error):
            emit(.fileDiff(task: task, path: path, to: to, diff: diff, error: error))
        case .taskPage(let project, let tasks, let more, let rev, let request):
            // The pages start over from the new window's end: there are more to read.
            guard answered(request) else {
                emit(.olderTasks(project: project, more: true))
                break
            }
            try store.saveOlder(fresh(tasks, rev), for: computer.id)
            settle()
            if let oldest = tasks.last { pageCursors[project ?? ""] = TaskCursor(at: oldest.updatedAt, id: oldest.id) }
            emit(.olderTasks(project: project, more: more))
            emit(.overview)
        case .planHistory(let plans, let tasks, let states, let more, let rev, let request):
            // Asked for again, as the history is once the pages start over (`Change.olderReset`).
            guard answered(request) else { break }
            // Their tasks, for how far each plan got: kept as rows read in pages; those it had no room for as their states,
            // or as a patch since had them.
            var newer: [TaskOverview] = []
            for (task, state) in states {
                if rev != 0, let later = olderAt[task], later.rev > rev {
                    if let row = later.row { newer.append(row) }
                } else {
                    planStates[task] = state
                }
            }
            try store.saveOlder(fresh(tasks, rev) + newer, for: computer.id)
            settle()
            emit(.planHistory(plans: plans, more: more))
            if !states.isEmpty { emit(.planStates(planStates)) }
            if !tasks.isEmpty || !newer.isEmpty { emit(.overview) }
        case .branches(let project, let branch, let branches):
            emit(.branches(project: project, branch: branch, branches: branches))
        case .syncAgain:
            // The heartbeat said a rev other than the one last sent: the rows it has, for what it missed.
            await sync()
        case .notify, .unknown:
            // 通知只走推送；连接上收到的忽略（开着应用时界面已经显示了）。
            break
        }
    }

    // MARK: 要

    /// 电脑在线了：要最新的总览，接着补打开着的任务。
    private func catchUp() async {
        resyncing = false
        // Asked before and maybe lost with the connection: asked again as needed.
        hydrating = [:]
        await sync()
        if let focus { await fetch(focus) }
        for wanted in wantedRounds { await request(.reviewRound(task: wanted.task, round: wanted.round)) }
    }

    private func fetch(_ task: Int64) async {
        guard let last = try? store.lastSeq(computer.id, task) else { return }
        var after = last
        if last == 0, let overview = try? store.overview(computer.id), let seq = overview.tasks.first(where: { $0.id == task })?.seq {
            // 第一次打开：只要最近的一段，很长的任务不从头拉。
            after = max(0, seq - 400)
        }
        if last == 0 { opening[task] = after }
        await request(.fetch(task: task, after: after))
    }

    /// 最近有动静的几个任务先把最近的对话取回来（之后电脑推来的新事件也存着），点进去马上有内容，不用等网络。
    /// 每个任务只取一次；已经存着的靠电脑推来的新事件跟上。
    private func warmUp() async {
        guard link == .connected(computerOnline: true), let overview = try? store.overview(computer.id) else { return }
        let recent = overview.tasks.sorted { $0.updatedAt > $1.updatedAt }.prefix(Self.warmTasks)
        for task in recent where task.seq > 0 && task.id != focus && opening[task.id] == nil && !warmed.contains(task.id) {
            guard (try? store.lastSeq(computer.id, task.id)) == 0 else { continue }
            warmed.insert(task.id)
            await fetch(task.id)
        }
    }

    /// A task opened, or left (nil). The computer hears which task is open, to push only its new events.
    public func open(_ task: Int64?) async {
        let changed = focus != task
        focus = task
        guard link == .connected(computerOnline: true) else { return }
        if changed { await sync() }
        if let task { await fetch(task) }
        if changed { await hydrate() }
    }

    /// Asks for the next page of tasks older than the window, `project`'s only when given (they arrive as
    /// `.olderTasks` and in the overview). False while the computer is away.
    @discardableResult
    public func loadOlderTasks(project: String?) async -> Bool {
        guard link == .connected(computerOnline: true) else { return false }
        await request(.taskPage(project: project, before: pageCursors[project ?? ""], request: askPages()))
        return true
    }

    /// Asks for plans left out of the window, older than `before` (the oldest this phone has: (createdAt, id)); they
    /// arrive as `.planHistory`. False while the computer is away.
    @discardableResult
    public func requestPlanHistory(before: PlanOverview?) async -> Bool {
        guard link == .connected(computerOnline: true) else { return false }
        await request(.planHistory(before: before?.createdAt, beforeId: before?.id, request: askPages()))
        return true
    }

    /// Asks for a project's branches (they arrive as `.branches`). False while the computer is away.
    @discardableResult
    public func requestBranches(project: String) async -> Bool {
        guard link == .connected(computerOnline: true) else { return false }
        await request(.branches(project: project))
        return true
    }

    /// Asks for an earlier round of a task's review (it arrives as a `.task` change, or `.roundUnavailable`); while the
    /// computer is away, once it is back.
    public func requestReviewRound(task: Int64, round: Int) async {
        wantedRounds.insert(RoundKey(task: task, round: round))
        if link == .connected(computerOnline: true) { await request(.reviewRound(task: task, round: round)) }
    }

    /// Asks for the agents' accounts and usage (they arrive as `.accounts`, twice: at once, then once checked); `force`
    /// asks the providers again. False while the computer is away.
    @discardableResult
    public func requestAccounts(force: Bool = false, request named: String? = nil) async -> Bool {
        guard link == .connected(computerOnline: true) else { return false }
        await request(.accounts(force: force, request: named))
        return true
    }

    /// Asks for the files a task changed (they arrive as `.changes`). False while the computer is away.
    @discardableResult
    public func requestChanges(task: Int64) async -> Bool {
        guard link == .connected(computerOnline: true) else { return false }
        await request(.changes(task: task))
        return true
    }

    /// Asks for a file's diff, `from` and `to` as the changes gave them (it arrives as `.fileDiff`). False while the
    /// computer is away.
    @discardableResult
    public func requestFileDiff(task: Int64, from: String, to: String, path: String, oldPath: String?) async -> Bool {
        guard link == .connected(computerOnline: true) else { return false }
        await request(.fileDiff(task: task, from: from, to: to, path: path, oldPath: oldPath))
        return true
    }

    /// Pull to refresh, and back in the foreground: a connection that went quiet meanwhile is found within `timing.pong`.
    public func refresh() async {
        if case .connected = link { await probe() }
        if link == .connected(computerOnline: true) { await catchUp() } else { nudge() }
    }

    // MARK: 发

    /// Has the computer do something. Decisions (`Command.isLive`) wait for the computer's result and throw when it is offline, refuses
    /// or doesn't answer in time (`noReply`: it may have been done); intents are stored first and reach it once online.
    public func submit(_ command: Command) async throws {
        let item = OutboxItem(id: UUID().uuidString.lowercased(), command: command, at: now(), state: .queued)
        if command.isLive {
            guard link == .connected(computerOnline: true) else { throw AppError.computerOffline }
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                live[item.id] = continuation
                liveSent[item.id] = command
                Task {
                    // Handed over from here on, even while still being sent: cut off now, it may have arrived.
                    liveTransmitted.insert(item.id)
                    if await !transmit(item) { finishLive(item.id, .failure(AppError.network)) }
                }
                Task {
                    try? await Task.sleep(for: timing.reply)
                    guard live[item.id] != nil else { return }
                    finishLive(item.id, .failure(AppError.noReply))
                    // Whatever it did shows in the overview.
                    await catchUp()
                }
            }
            return
        }
        // Tapped again before its result: the one waiting is enough.
        if command.isOnce, (try? store.outbox(computer.id))?.contains(where: { $0.command == command && $0.state != .failed }) == true { return }
        do { try store.enqueue(item, for: computer.id) } catch { throw AppError.storage }
        emit(.outbox)
        pump()
    }

    /// Answers that don't say whether a task was made: retried with the same id, so the computer finds it rather than
    /// making a second one (docs/design/mobile-architecture-rules.md, rule 2).
    private static let uncertainCreationErrors = ["commandUnconfirmed", "hostNotConnected", "hostDisconnected", "hostNotResponding", "noReply"]

    public func retry(_ id: String) async throws {
        guard let item = try store.outbox(computer.id).first(where: { $0.id == id && $0.state == .failed }) else { return }
        // The server may no longer have its images: they go up again (one still there is taken as it is).
        item.command.images.forEach { uploaded[$0.id] = nil }
        if case .createTask = item.command, Self.uncertainCreationErrors.contains(item.error ?? "") {
            try store.mark(id, .sent)
            emit(.outbox)
            pumped.remove(id)
            pump()
            return
        }
        try store.dequeue(id)
        try await submit(item.command)
    }

    public func discard(_ id: String) throws {
        try store.dequeue(id)
        emit(.outbox)
    }

    /// Sends the outbox in the background, so receiving goes on meanwhile (an image may take a while to go up). `all`
    /// sends every intent without a result again (see `sendOutbox`); otherwise only those not sent on this connection.
    private func pump(all: Bool = false) {
        if all { pumpAll = true }
        pumpAgain = true
        guard pumping == nil else { return }
        pumping = Task { [weak self] in await self?.drainOutbox() }
    }

    private func drainOutbox() async {
        while pumpAgain && !Task.isCancelled {
            pumpAgain = false
            if pumpAll {
                pumpAll = false
                pumped.removeAll()
            }
            await sendOutbox()
        }
        pumping = nil
    }

    /// On reconnecting, every intent without a result goes again with its own id (rule 2), not only those the server
    /// hadn't taken: the computer may have taken one from its mailbox and quit before answering. It runs each id once.
    /// A task's messages go in the order they were written: one whose images aren't up yet holds back those after it
    /// for the same task (and new tasks behind a new task). Its images go up on their own (`startUpload`), so the pass
    /// doesn't wait for them: other tasks' messages, and ones written while they go up, go meanwhile
    /// (docs/design/realtime-sync.md, D4).
    private func sendOutbox() async {
        guard case .connected = link else { return }
        var held: Set<Int64?> = []
        for item in (try? store.outbox(computer.id)) ?? [] where item.state != .failed && !pumped.contains(item.id) {
            // A decision an older version of the app queued: not sent late (rule 1).
            if item.command.isLive {
                try? store.mark(item.id, .failed, error: "commandUnconfirmed")
                emit(.outbox)
                continue
            }
            let lane = item.command.task
            if held.contains(lane) { continue }
            if !imagesToUpload(item).isEmpty {
                held.insert(lane)
                startUpload(item)
                continue
            }
            guard await transmitQueued(item) else { return }
        }
    }

    /// Puts a queued message's images up on the side. Once they are up, or it failed for good, the outbox goes again: it
    /// goes, or what waited behind it does.
    private func startUpload(_ item: OutboxItem) {
        guard uploads[item.id] == nil else { return }
        uploads[item.id] = Task {
            let result = await upload(item)
            uploads[item.id] = nil
            if result == .later { retryUploadsLater() } else { pump() }
        }
    }

    private func transmitQueued(_ item: OutboxItem) async -> Bool {
        guard await send(.command(id: item.id, at: item.at, command: item.command), id: item.id, ttl: remaining(item)) else { return false }
        pumped.insert(item.id)
        return true
    }

    /// The images of a queued message not on the server yet.
    private func imagesToUpload(_ item: OutboxItem) -> [MessageImage] {
        item.command.images.filter { image in
            image.key != nil && uploaded[image.id].map { ContinuousClock.now - $0 < Self.uploadKept } != true
        }
    }

    /// Tries the images again after a wait that grows with each try in a row that couldn't, with the same ids.
    private func retryUploadsLater() {
        guard uploadRetry == nil else { return }
        let delay = timing.backoff(uploadAttempt)
        uploadAttempt += 1
        uploadRetry = Task { [weak self] in
            try? await Task.sleep(for: delay)
            await self?.retryUploads()
        }
    }

    private func retryUploads() {
        uploadRetry = nil
        pump()
    }

    @discardableResult
    private func transmit(_ item: OutboxItem) async -> Bool {
        await send(.command(id: item.id, at: item.at, command: item.command), id: item.id, transient: item.command.isLive, ttl: remaining(item))
    }

    enum Upload { case ready, later, failed }

    /// Seals the images of a queued message onto the server, one after another, before the message goes: the computer
    /// fetches them when it runs it. `later` while they can't all go yet (offline, the server busy); when the server
    /// won't keep one, or this phone no longer has it, the message fails with why.
    private func upload(_ item: OutboxItem) async -> Upload {
        let waiting = imagesToUpload(item)
        if waiting.isEmpty { return .ready }
        let total = item.command.images.count
        uploading[item.id] = total - waiting.count
        emit(.outbox)
        defer {
            uploading[item.id] = nil
            emit(.outbox)
        }
        for image in waiting {
            do {
                guard let data = images?.data(image), let key = image.key.flatMap({ Data(base64Encoded: $0) }) else {
                    throw AppError("imageUnavailable")
                }
                let sealed = try ImageSeal.seal(data, key: key, id: image.id)
                try await api.putImage(id: image.id, sealed: sealed, to: computer.id, token: token)
                uploaded[image.id] = .now
                uploadAttempt = 0
                uploading[item.id] = (uploading[item.id] ?? 0) + 1
                emit(.outbox)
            } catch let error as AppError where error != .network {
                try? store.mark(item.id, .failed, error: error.code)
                return .failed
            } catch {
                return .later
            }
        }
        return .ready
    }

    /// Tells the computer this phone has the overview at `rev`, when it waits for that (docs/design/push-pacing.md, P2):
    /// not kept on the server, as one late is no use.
    private func ackOverview(_ rev: Int64) async {
        guard computerReads(Feature.overviewAck) else { return }
        await send(.overviewAck(rev: rev), id: UUID().uuidString.lowercased(), transient: true)
    }

    /// Whether the computer can do `feature`, as its last overview said.
    private func computerReads(_ feature: String) -> Bool {
        if computerFeatures == nil { computerFeatures = (try? store.overview(computer.id))?.features ?? [] }
        return computerFeatures?.contains(feature) == true
    }

    private func request(_ message: PhoneMessage) async {
        await send(message, id: UUID().uuidString.lowercased(), ttl: Self.requestTTL)
    }

    /// `ttl`: how long the server may keep it for a computer that is away.
    @discardableResult
    private func send(_ message: PhoneMessage, id: String, transient: Bool = false, ttl: Int64? = nil) async -> Bool {
        guard let plaintext = try? JSONEncoder().encode(message),
            let body = try? channel.seal(plaintext, id: id, from: computer.deviceId, to: computer.id)
        else { return false }
        return await transmit(.send(to: computer.id, id: id, body: body, transient: transient, ttl: transient ? nil : ttl))
    }

    /// What is left of an intent's time to run (at least a second: the computer answers one too late itself).
    private func remaining(_ item: OutboxItem) -> Int64 { max(1000, item.at + Self.commandTTL - now()) }

    /// 不进离线信箱的消息（打开电脑本机网页的请求）。
    func sendTransient(_ plaintext: Data, id: String) async -> Bool {
        guard let body = try? channel.seal(plaintext, id: id, from: computer.deviceId, to: computer.id) else { return false }
        return await transmit(.send(to: computer.id, id: id, body: body, transient: true))
    }

    @discardableResult
    private func transmit(_ message: RelayOutgoing) async -> Bool {
        guard let connection, let data = try? JSONEncoder().encode(message) else { return false }
        do {
            try await connection.send(String(decoding: data, as: UTF8.self))
            return true
        } catch {
            // 发不出去就是断了，接收那边会发现并重连。
            connection.close()
            return false
        }
    }

    private func finishLive(_ id: String, _ result: Result<Void, AppError>) {
        // A result after the wait gave up finds nothing to say what it was for: the overview shows what it did.
        liveSent[id] = nil
        liveTransmitted.remove(id)
        guard let continuation = live.removeValue(forKey: id) else { return }
        switch result {
        case .success: continuation.resume()
        case .failure(let error): continuation.resume(throwing: error)
        }
    }

    private func failLive(_ error: AppError) {
        for id in Array(live.keys) { finishLive(id, .failure(liveTransmitted.contains(id) ? .noReply : error)) }
    }
}

import CryptoKit
import Foundation
import Testing

@testable import DuoloKit

/// 假的服务器和电脑：手机发来的记下来，想让手机收到什么就 `push`。
final class FakeRelay: RelayTransport, RelayConnection, @unchecked Sendable {
    private let lock = NSLock()
    private var inbox: [Result<String, RelayClosed>] = []
    private var waiter: CheckedContinuation<String, any Error>?
    private var sentFrames: [JSONValue] = []
    private var opens = 0
    private var greeted = 0
    var refuse = false
    /// Answers pings as the server does; off for a connection that went dead.
    var answersPings = true

    var openCount: Int { lock.withLock { opens } }
    var sent: [JSONValue] { lock.withLock { sentFrames } }

    func open(server: URL, token: String) async throws -> any RelayConnection {
        lock.withLock {
            opens += 1
            inbox = []
        }
        if refuse { throw RelayClosed(code: 0) }
        return self
    }

    func send(_ text: String) async throws {
        let frame = try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
        lock.withLock { sentFrames.append(frame) }
        // As the server does.
        if frame["type"].string == "ping" && answersPings { push(.object(["type": .string("pong")])) }
    }

    func receive() async throws -> String {
        try await withCheckedThrowingContinuation { c in
            lock.withLock {
                if inbox.isEmpty { waiter = c } else { c.resume(with: inbox.removeFirst().mapError { $0 as any Error }) }
            }
        }
    }

    /// 等手机连上（上次打过招呼之后新的一条连接）。
    func waitForConnection() async throws {
        try await until("a new connection") { lock.withLock { opens > greeted } }
        lock.withLock { greeted = opens }
    }

    func close() { deliver(.failure(RelayClosed(code: 1001))) }
    func drop(_ code: Int) { deliver(.failure(RelayClosed(code: code))) }

    func push(_ frame: JSONValue) {
        deliver(.success(String(decoding: try! JSONEncoder().encode(frame), as: UTF8.self)))
    }

    private func deliver(_ result: Result<String, RelayClosed>) {
        lock.withLock {
            if let c = waiter {
                waiter = nil
                c.resume(with: result.mapError { $0 as any Error })
            } else {
                inbox.append(result)
            }
        }
    }
}

/// 手机和假电脑的一整套。
struct Rig {
    let relay = FakeRelay()
    let store: LocalStore
    let engine: SyncEngine
    let computer: Computer
    let toPhone: SymmetricKey
    let fromPhone: SymmetricKey

    init(
        timing: (inout SyncEngine.Timing) -> Void = { _ in }, store existing: LocalStore? = nil, images: ImageStore? = nil,
        session: URLSession = .shared
    ) throws {
        let desktop = Curve25519.KeyAgreement.PrivateKey()
        let phone = DeviceKey()
        let secret = Data((0..<32).map { UInt8($0) })
        store = try existing ?? LocalStore(path: nil)
        computer = Computer(
            id: "mac", name: "MacBook Pro", platform: "mac", server: URL(string: "https://relay.test")!, deviceId: "phone",
            desktopKey: desktop.publicKey.rawRepresentation)
        try store.add(computer, now: 0)
        var t = SyncEngine.Timing()
        t.backoff = { _ in .milliseconds(5) }
        timing(&t)
        engine = try SyncEngine(
            computer: computer, secrets: Secrets(token: "t", privateKey: phone.privateKey, secret: secret), store: store, transport: relay,
            timing: t, images: images, session: session, now: { 1000 })
        let shared = try desktop.sharedSecretFromKeyAgreement(with: .init(rawRepresentation: phone.publicKey))
        func key(_ d: String) -> SymmetricKey {
            shared.hkdfDerivedSymmetricKey(
                using: SHA256.self, salt: secret,
                sharedInfo: Data("duolo/v1 \(d)".utf8) + desktop.publicKey.rawRepresentation + phone.publicKey, outputByteCount: 32)
        }
        toPhone = key("desktop->phone")
        fromPhone = key("phone->desktop")
    }

    func hello(online: Bool) async throws {
        try await relay.waitForConnection()
        relay.push(.object([
            "type": .string("hello"),
            "peers": .array([
                .object(["id": .string("mac"), "name": .string("MacBook Pro"), "platform": .string("mac"), "online": .bool(online)])
            ]),
        ]))
    }

    /// 电脑发来一条消息。
    func desktop(_ json: String, id: String = UUID().uuidString) {
        let aad = Data("duolo/v1\n\(id)\nmac\nphone".utf8)
        let box = try! ChaChaPoly.seal(Data(json.utf8), using: toPhone, authenticating: aad)
        raw(id, (Data([1]) + box.combined).base64EncodedString())
    }

    func raw(_ id: String, _ body: String) {
        relay.push(.object(["type": .string("message"), "id": .string(id), "from": .string("mac"), "body": .string(body), "at": .string("")]))
    }

    /// 手机发给电脑的，解开之后的内容。
    var received: [JSONValue] {
        relay.sent.filter { $0["type"].string == "send" }.map { f in
            let data = Data(base64Encoded: f["body"].string)!
            let aad = Data("duolo/v1\n\(f["id"].string)\nphone\nmac".utf8)
            let plain = try! ChaChaPoly.open(.init(combined: data.dropFirst()), using: fromPhone, authenticating: aad)
            return try! JSONDecoder().decode(JSONValue.self, from: plain)
        }
    }

    var acked: [String] { relay.sent.filter { $0["type"].string == "ack" }.flatMap { $0["ids"].array.map(\.string) } }

    func online() async throws {
        await engine.start()
        try await hello(online: true)
        try await until("online") { await engine.link == .connected(computerOnline: true) }
    }
}

func until(_ what: String, _ done: () async throws -> Bool) async throws {
    for _ in 0..<400 {
        if try await done() { return }
        try await Task.sleep(for: .milliseconds(5))
    }
    Issue.record("timed out waiting for \(what)")
    throw CancellationError()
}

func overview(rev: Int, tasks: [(id: Int, seq: Int)], state: String = "writing") -> String {
    let list = tasks.map {
        #"{"id":\#($0.id),"project":"shop","title":"T","status":"\#(state == "written" ? "idle" : "running")","state":"\#(state)","writer":{"kind":"claude","name":"Claude"},"reviewer":{"kind":"codex","name":"Codex"},"updatedAt":1,"seq":\#($0.seq)}"#
    }
    return #"{"v":1,"type":"overview","rev":\#(rev),"tasks":[\#(list.joined(separator: ","))]}"#
}

func events(_ range: ClosedRange<Int>, latest: Int, task: Int = 3, request: String? = nil) -> String {
    let list = range.map { #"{"task":\#(task),"seq":\#($0),"at":1,"type":"message","speaker":"agent","agent":0,"text":"m\#($0)"}"# }
    let named = request.map { #","request":"\#($0)""# } ?? ""
    return #"{"v":1,"type":"events","task":\#(task),"events":[\#(list.joined(separator: ","))],"latest":\#(latest)\#(named)}"#
}

@Suite(.timeLimit(.minutes(1))) struct SyncTests {
    /// A window's row.
    func task(_ id: Int, v: String, state: String = "written", review: String = "") -> String {
        #"{"id":\#(id),"project":"shop","title":"T\#(id)","status":"idle","state":"\#(state)","writer":{"kind":"claude","name":"Claude"},"reviewer":{"kind":"codex","name":"Codex"},"updatedAt":\#(id),"seq":2,"v":"\#(v)"\#(review)}"#
    }

    /// A window of the overview (docs/design/overview-size.md): a task that only left it keeps its conversation, a
    /// deleted one doesn't; findings waiting for a decision are read and filled in; older tasks come in pages; a sync
    /// says which rows the phone has.
    @Test func keepsAWindowOfTheOverview() async throws {
        let rig = try Rig()
        let brief = #","review":{"finishedAt":1,"ok":false,"verdict":"issues","round":2,"brief":{"findings":2,"waiting":1,"unlooked":1,"v":"f1"}}"#
        let window = #"{"v":1,"type":"overview","rev":1,"older":{"shop":1},"tasks":[\#(task(5, v: "a")),\#(task(6, v: "b")),\#(task(7, v: "c", state: "issues", review: brief))]}"#
        for id: Int64 in [5, 6] {
            _ = try rig.store.append([try JSONDecoder().decode(TaskEvent.self, from: Data(#"{"task":\#(id),"seq":1,"at":1,"type":"message","speaker":"agent","agent":0,"text":"m"}"#.utf8))], task: id, latest: 1, for: "mac")
        }
        try await rig.online()
        rig.desktop(window, id: "w1")
        // Findings waiting for a decision are read for the round the window counted them in.
        try await until("findings asked") { rig.received.contains { $0["type"].string == "review_round" && $0["task"].int == 7 && $0["round"].int == 2 } }
        let finding = #"{"id":1,"severity":"critical","text":"Amounts use floats","fixed":false,"open":true}"#
        rig.desktop(#"{"v":1,"type":"review_round","task":7,"round":2,"review":{"finishedAt":1,"ok":false,"verdict":"issues","round":2,"findings":[\#(finding)]},"output":"x"}"#)
        try await until("filled in") { try rig.store.overview("mac")?.tasks.first { $0.id == 7 }?.review?.findings.count == 1 }
        #expect(try rig.store.overview("mac")?.tasks.first { $0.id == 7 }?.review?.waitingCount == 1)
        // The task changes, its findings don't: they stay, and aren't asked for again.
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":2,"base":1,"tasks":[\#(task(7, v: "c2", state: "issues", review: brief))]}"#)
        try await until("task changed") { try rig.store.overview("mac")?.rev == 2 }
        await rig.engine.refresh()
        #expect(try rig.store.overview("mac")?.tasks.first { $0.id == 7 }?.review?.findings.count == 1)
        #expect(rig.received.filter { $0["type"].string == "review_round" }.count == 1)

        // 5 is older now, 6 is gone from the computer.
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":3,"base":2,"removed":[5,6],"deleted":[6]}"#, id: "p2")
        // The engine saves the revision before it forgets the deleted task's events.
        try await until("patched and deleted") { try rig.store.overview("mac")?.rev == 3 && rig.store.lastSeq("mac", 6) == 0 }
        #expect(try rig.store.lastSeq("mac", 5) == 1 && rig.store.lastSeq("mac", 6) == 0)
        // The one that left is still listed, as a page's row: the pages go on from older ones.
        #expect(try rig.store.overview("mac")?.tasks.map(\.id) == [7, 5])

        // Older tasks in pages, after the window's.
        Task { await rig.engine.loadOlderTasks(project: nil) }
        try await until("page asked") { rig.received.contains { $0["type"].string == "task_page" } }
        rig.desktop(#"{"v":1,"type":"task_page","tasks":[\#(task(2, v: "d"))],"more":true}"#)
        try await until("page kept") { try rig.store.overview("mac")?.tasks.contains { $0.id == 2 } == true }
        Task { await rig.engine.loadOlderTasks(project: nil) }
        try await until("next page") { rig.received.last { $0["type"].string == "task_page" }?["before"]["id"].int == 2 }

        // Tasks outside the window: 2 renamed, 5 gone from the computer; 9 was never read, and stays out.
        let renamed = task(2, v: "d2").replacingOccurrences(of: #""T2""#, with: #""Renamed""#)
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":4,"base":3,"deleted":[5],"olderTasks":[\#(renamed),\#(task(9, v: "e"))]}"#)
        try await until("older patched") { try rig.store.overview("mac")?.rev == 4 }
        #expect(try rig.store.overview("mac")?.tasks.map(\.id) == [7, 2])
        #expect(try rig.store.overview("mac")?.tasks.last?.title == "Renamed")

        // Back again: the phone says which rows it has, in the window and outside it (docs/design/push-pacing.md, P5).
        await rig.engine.refresh()
        try await until("rows") { rig.received.last { $0["type"].string == "sync" }?["rows"].array.map { $0["id"].int } == [7] }
        let older = rig.received.last { $0["type"].string == "sync" }?["older"].array.map { "\($0["id"].int ?? 0) \($0["v"].string)" }
        #expect(older == ["2 d2"])

        // A computer that doesn't know what it sent: the pages read before may be stale, and are read again.
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":5,"base":4,"set":{"older":{"shop":2}},"whole":true}"#)
        try await until("whole patch") { try rig.store.overview("mac")?.rev == 5 }
        #expect(try rig.store.overview("mac")?.tasks.map(\.id) == [7])
        Task { await rig.engine.loadOlderTasks(project: nil) }
        try await until("from the window's end") {
            rig.received.last { $0["type"].string == "task_page" }.map { $0["before"] == .null } == true
        }

        // So does a whole window: they go on from where it ends now.
        rig.desktop(#"{"v":1,"type":"task_page","tasks":[\#(task(2, v: "d2"))],"more":true}"#)
        try await until("page kept again") { try rig.store.overview("mac")?.tasks.contains { $0.id == 2 } == true }
        rig.desktop(#"{"v":1,"type":"overview","rev":6,"older":{"shop":2},"tasks":[\#(task(7, v: "c"))]}"#)
        try await until("window") { try rig.store.overview("mac")?.rev == 6 }
        #expect(try rig.store.overview("mac")?.tasks.map(\.id) == [7])
    }

    /// The states the plan history gave of tasks it had no rows for follow the patches: one gone is dropped (closed), one
    /// with a new row is kept as that row.
    @Test func planStatesFollowPatches() async throws {
        actor Seen {
            var last: [Int64: PlanTaskState]?
            func add(_ states: [Int64: PlanTaskState]) { last = states }
        }
        let rig = try Rig()
        let seen = Seen()
        let changes = await rig.engine.changes()
        let collect = Task { for await change in changes { if case .planStates(let states) = change { await seen.add(states) } } }
        defer { collect.cancel() }
        try await rig.online()
        rig.desktop(#"{"v":1,"type":"overview","rev":10,"older":{"shop":3},"tasks":[\#(task(7, v: "a"))]}"#)
        try await until("window") { try rig.store.overview("mac")?.rev == 10 }
        Task { await rig.engine.requestPlanHistory(before: nil) }
        try await until("asked") { rig.received.contains { $0["type"].string == "plan_history" } }
        let request = rig.received.last { $0["type"].string == "plan_history" }?["request"].string ?? ""
        let agent = #"{"kind":"claude","name":"Claude"}"#
        let plan = #"{"id":1,"title":"P","createdAt":1,"items":[{"title":"x","writer":\#(agent),"reviewer":\#(agent),"created":5},{"title":"y","writer":\#(agent),"reviewer":\#(agent),"created":6}],"status":"approved"}"#
        rig.desktop(#"{"v":1,"type":"plan_history","plans":[\#(plan)],"states":{"5":"issues","6":"writing"},"issues":{"5":3},"more":false,"rev":10,"request":"\#(request)"}"#)
        try await until("states") { await seen.last == [5: PlanTaskState("issues", issues: 3), 6: PlanTaskState("writing")] }
        // Said with each sync, for the computer to tell it when they change or go.
        await rig.engine.refresh()
        try await until("said") { rig.received.last { $0["type"].string == "sync" }?["olderStates"]["5"].string == "issues" }
        #expect(rig.received.last { $0["type"].string == "sync" }?["olderStates"]["6"].string == "writing")
        // With how many issues: a review again with as many found but other ones still says issues.
        #expect(rig.received.last { $0["type"].string == "sync" }?["olderIssues"] == .object(["5": .int(3)]))
        // A page gives 6's row: the sync says the row and not the state as well, so each task counts once.
        Task { await rig.engine.loadOlderTasks(project: nil) }
        try await until("page asked") { rig.received.contains { $0["type"].string == "task_page" } }
        rig.desktop(#"{"v":1,"type":"task_page","tasks":[\#(task(6, v: "w"))],"more":true}"#)
        try await until("page kept") { try rig.store.overview("mac")?.tasks.contains { $0.id == 6 } == true }
        await rig.engine.refresh()
        try await until("row said") { rig.received.last { $0["type"].string == "sync" }?["older"].array.contains { $0["id"].int == 6 } == true }
        #expect(rig.received.last { $0["type"].string == "sync" }?["olderStates"] == .object(["5": .string("issues")]))
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":11,"base":10,"deleted":[5],"olderTasks":[\#(task(6, v: "b", state: "passed"))]}"#)
        try await until("followed") { await seen.last == [:] }
        #expect(try rig.store.overview("mac")?.tasks.first { $0.id == 6 }?.state == "passed")
    }

    /// To a computer that waits for it, the phone says it has each overview and patch (docs/design/push-pacing.md, P2);
    /// to one that doesn't, it says nothing.
    @Test func saysItHasEachOverview() async throws {
        let rig = try Rig()
        func acks() -> [Int64?] { rig.received.filter { $0["type"].string == "overview_ack" }.map { $0["rev"].int } }
        try await rig.online()
        rig.desktop(#"{"v":1,"type":"overview","rev":1,"features":["overview_ack"],"tasks":[\#(task(7, v: "a"))]}"#)
        try await until("acked") { acks() == [1] }
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":2,"base":1,"tasks":[\#(task(7, v: "b"))]}"#)
        try await until("patch acked") { acks() == [1, 2] }
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":3,"base":2,"set":{"features":[]}}"#)
        try await until("patched") { try rig.store.overview("mac")?.rev == 3 }
        rig.desktop(#"{"v":1,"type":"overview","rev":4,"tasks":[\#(task(7, v: "c"))]}"#)
        try await until("saved") { try rig.store.overview("mac")?.rev == 4 }
        #expect(acks() == [1, 2], "a computer that doesn't wait for them")
    }

    /// A round that finds what the last one did has findings of the same version: they are read for it all the same.
    @Test func aRoundThatFindsTheSameIsReadForItself() async throws {
        let rig = try Rig()
        func brief(_ round: Int) -> String {
            #","review":{"finishedAt":1,"ok":false,"verdict":"issues","round":\#(round),"brief":{"findings":1,"waiting":1,"unlooked":1,"v":"f1"}}"#
        }
        func answer(_ round: Int) -> String {
            let finding = #"{"id":1,"severity":"critical","text":"Amounts use floats","fixed":false,"open":true}"#
            return #"{"v":1,"type":"review_round","task":7,"round":\#(round),"review":{"finishedAt":1,"ok":false,"verdict":"issues","round":\#(round),"findings":[\#(finding)]},"output":"x"}"#
        }
        func asked(_ round: Int64) -> Bool { rig.received.contains { $0["type"].string == "review_round" && $0["round"].int == round } }
        func findings() throws -> Int? { try rig.store.overview("mac")?.tasks.first { $0.id == 7 }?.review?.findings.count }
        try await rig.online()
        rig.desktop(#"{"v":1,"type":"overview","rev":1,"older":{},"tasks":[\#(task(7, v: "a", state: "issues", review: brief(1)))]}"#)
        try await until("round 1 asked") { asked(1) }
        rig.desktop(answer(1))
        try await until("round 1 filled in") { try findings() == 1 }
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":2,"base":1,"tasks":[\#(task(7, v: "b", state: "issues", review: brief(2)))]}"#)
        try await until("round 2 asked") { asked(2) }
        rig.desktop(answer(2))
        try await until("round 2 filled in") { try findings() == 1 }
    }

    /// A page read before a patch doesn't undo it: a task the patch had gone stays gone, one it changed is as it had it
    /// (read before or not). One read after is kept; ones asked for before a whole window aren't, whenever read.
    @Test func aPageReadBeforeAPatchDoesNotUndoIt() async throws {
        let rig = try Rig()
        var asked = 0
        /// The name of the next page or plan history the phone asks for.
        func ask(_ type: String) async throws -> String {
            try await until("asked") { rig.received.filter { $0["type"].string == "task_page" || $0["type"].string == "plan_history" }.count > asked }
            asked += 1
            let request = rig.received.last { $0["type"].string == type }?["request"].string
            #expect(request != nil)
            return request ?? ""
        }
        try await rig.online()
        rig.desktop(#"{"v":1,"type":"overview","rev":10,"older":{"shop":3},"tasks":[\#(task(7, v: "a"))]}"#)
        try await until("window") { try rig.store.overview("mac")?.rev == 10 }
        Task { await rig.engine.loadOlderTasks(project: nil) }
        var request = try await ask("task_page")
        rig.desktop(#"{"v":1,"type":"task_page","tasks":[\#(task(5, v: "b")),\#(task(4, v: "c"))],"more":true,"rev":10,"request":"\#(request)"}"#)
        try await until("page") { try rig.store.overview("mac")?.tasks.count == 3 }
        // Plans asked for; meanwhile 5 is gone, 4 and 6 (not read yet) renamed; then the plans, read before that.
        Task { await rig.engine.requestPlanHistory(before: nil) }
        request = try await ask("plan_history")
        let renamed = task(4, v: "c2").replacingOccurrences(of: #""T4""#, with: #""Renamed""#)
        let six = task(6, v: "f2").replacingOccurrences(of: #""T6""#, with: #""Six""#)
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":12,"base":10,"deleted":[5],"olderTasks":[\#(renamed),\#(six)]}"#)
        try await until("patched") { try rig.store.overview("mac")?.rev == 12 }
        let plan = #"{"id":1,"title":"P","createdAt":1,"items":[{"title":"x","writer":{"kind":"claude","name":"Claude"},"reviewer":{"kind":"codex","name":"Codex"},"created":5},{"title":"y","writer":{"kind":"claude","name":"Claude"},"reviewer":{"kind":"codex","name":"Codex"},"created":4}],"status":"approved"}"#
        rig.desktop(#"{"v":1,"type":"plan_history","plans":[\#(plan)],"tasks":[\#(task(5, v: "b")),\#(task(4, v: "c")),\#(task(6, v: "f"))],"more":false,"rev":11,"request":"\#(request)"}"#)
        Task { await rig.engine.loadOlderTasks(project: nil) }
        request = try await ask("task_page")
        rig.desktop(#"{"v":1,"type":"task_page","tasks":[\#(task(3, v: "d"))],"more":false,"rev":12,"request":"\#(request)"}"#)
        try await until("later page") { try rig.store.overview("mac")?.tasks.contains { $0.id == 3 } == true }
        #expect(try Set(rig.store.overview("mac")?.tasks.map(\.id) ?? []) == [7, 4, 6, 3])
        #expect(try rig.store.overview("mac")?.tasks.first { $0.id == 4 }?.title == "Renamed")
        #expect(try rig.store.overview("mac")?.tasks.first { $0.id == 6 }?.title == "Six")

        // Asked for, then a whole window: those answers are dropped, though read after it, and the pages go on from its
        // end.
        Task { await rig.engine.loadOlderTasks(project: nil) }
        let page = try await ask("task_page")
        Task { await rig.engine.requestPlanHistory(before: nil) }
        let plans = try await ask("plan_history")
        rig.desktop(#"{"v":1,"type":"overview","rev":20,"older":{"shop":3},"tasks":[\#(task(7, v: "a"))]}"#)
        try await until("whole window") { try rig.store.overview("mac")?.rev == 20 }
        rig.desktop(#"{"v":1,"type":"task_page","tasks":[\#(task(2, v: "g"))],"more":false,"rev":21,"request":"\#(page)"}"#)
        rig.desktop(#"{"v":1,"type":"plan_history","plans":[\#(plan)],"tasks":[\#(task(8, v: "h"))],"more":false,"rev":21,"request":"\#(plans)"}"#)
        Task { await rig.engine.loadOlderTasks(project: nil) }
        request = try await ask("task_page")
        #expect(rig.received.last { $0["type"].string == "task_page" }?["before"] == .null)
        rig.desktop(#"{"v":1,"type":"task_page","tasks":[\#(task(1, v: "i"))],"more":true,"rev":21,"request":"\#(request)"}"#)
        try await until("page after it") { try rig.store.overview("mac")?.tasks.contains { $0.id == 1 } == true }
        #expect(try Set(rig.store.overview("mac")?.tasks.map(\.id) ?? []) == [7, 1])
        Task { await rig.engine.loadOlderTasks(project: nil) }
        try await until("from the page after it") { rig.received.last { $0["type"].string == "task_page" }?["before"]["id"].int == 1 }
    }

    @Test func asksForAnOverviewWhenTheComputerIsOnline() async throws {
        let rig = try Rig()
        try await rig.online()
        try await until("sync request") { rig.received.contains { $0["type"].string == "sync" } }
        rig.desktop(overview(rev: 1, tasks: [(3, 0)]), id: "o1")
        try await until("ack") { rig.acked.contains("o1") }
        #expect(try rig.store.overview("mac")?.tasks.map(\.id) == [3])
    }

    @Test func doesNotQueueRequestsForAComputerThatIsOffline() async throws {
        let rig = try Rig()
        await rig.engine.start()
        try await rig.hello(online: false)
        try await until("connected") { await rig.engine.link == .connected(computerOnline: false) }
        try await Task.sleep(for: .milliseconds(50))
        #expect(rig.received.isEmpty)
        rig.relay.push(.object(["type": .string("presence"), "device": .string("mac"), "online": .bool(true)]))
        try await until("sync request") { rig.received.contains { $0["type"].string == "sync" } }
    }

    @Test func heartbeatChecksTheStoredRevision() async throws {
        let rig = try Rig { $0.ping = .milliseconds(25) }
        try await rig.online()
        rig.desktop(overview(rev: 5, tasks: [(3, 0)]))
        try await until("check stored revision") {
            rig.received.contains { $0["type"].string == "sync" && $0["rev"].int == 5 }
        }
        // What it keeps outside the window goes with the other syncs, not the heartbeat's (docs/design/push-pacing.md, P5).
        #expect(rig.received.first { $0["type"].string == "sync" }?["older"] == .array([]))
        #expect(rig.received.filter { $0["type"].string == "sync" && $0["rev"].int == 5 }.allSatisfy { $0["older"] == .null })
        rig.desktop(overview(rev: 7, tasks: [(3, 0)], state: "written"), id: "done")
        rig.desktop(overview(rev: 6, tasks: [(3, 0)]), id: "delayed")
        try await until("delayed snapshot handled") { rig.acked.contains("delayed") }
        #expect(try rig.store.overview("mac")?.tasks.first?.state == "written")
        rig.desktop(overview(rev: 8, tasks: [(3, 0)]), id: "resumed")
        try await until("resumed") { rig.acked.contains("resumed") }
        #expect(try rig.store.overview("mac")?.tasks.first?.state == "writing")
        await rig.engine.stop()
    }

    /// To a computer that asks again (docs/design/push-pacing.md, P6), the heartbeat's sync says only the rev and isn't
    /// kept on the server; told to sync again, the phone says the rows it has and what it keeps. To one that doesn't,
    /// the heartbeat's has the window's rows.
    @Test func heartbeatSaysOnlyTheRevToAComputerThatAsksAgain() async throws {
        let rig = try Rig { $0.ping = .milliseconds(25) }
        try await rig.online()
        rig.desktop(#"{"v":1,"type":"overview","rev":4,"older":{},"tasks":[\#(task(3, v: "a"))]}"#, id: "w")
        try await until("a heartbeat's sync with the rows") {
            rig.received.contains { $0["type"].string == "sync" && $0["rev"].int == 4 && $0["older"] == .null && $0["rows"].array.count == 1 }
        }
        let asks = #"{"v":1,"type":"overview","rev":5,"older":{},"features":["overview_ack","sync_again"],"tasks":[\#(task(3, v: "a"))]}"#
        rig.desktop(asks, id: "o")
        try await until("a heartbeat's sync") {
            rig.received.contains { $0["type"].string == "sync" && $0["rev"].int == 5 && $0["older"] == .null }
        }
        let frames = rig.relay.sent.filter { $0["type"].string == "send" }
        for (frame, message) in zip(frames, rig.received) where message["type"].string == "sync" && message["older"] == .null {
            #expect(frame["transient"].bool && frame["ttl"] == .null)
            if message["rev"].int == 5 { #expect(message["rows"] == .null) }
        }
        let before = rig.received.count
        rig.desktop(#"{"v":1,"type":"sync_again"}"#, id: "again")
        try await until("a sync in full") {
            rig.received.dropFirst(before).contains { $0["type"].string == "sync" && $0["older"] == .array([]) }
        }
        let full = rig.received.dropFirst(before).first { $0["type"].string == "sync" && $0["older"] != .null }
        #expect(full?["rows"].array.map { $0["v"].string } == ["a"])
        await rig.engine.stop()
    }

    @Test func olderOverviewsAreIgnored() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.desktop(overview(rev: 5, tasks: [(3, 0)]), id: "new")
        rig.desktop(overview(rev: 4, tasks: [(9, 0)]), id: "old")
        try await until("acks") { rig.acked.contains("new") && rig.acked.contains("old") }
        #expect(try rig.store.overview("mac")?.tasks.map(\.id) == [3])
    }

    @Test func eventsSurviveDuplicatesGapsAndPaging() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 6)]), id: "o")
        try await until("overview") { rig.acked.contains("o") }
        await rig.engine.open(3)
        try await until("fetch") { rig.received.contains { $0["type"].string == "fetch" && $0["after"].int == 0 } }
        rig.desktop(events(1...2, latest: 6), id: "a")
        // 没到头，接着要。
        try await until("next page") { rig.received.contains { $0["after"].int == 2 } }
        rig.desktop(events(1...3, latest: 6), id: "dup")
        rig.desktop(events(6...6, latest: 6), id: "gap")
        try await until("refetch") { rig.received.contains { $0["after"].int == 3 } }
        #expect(try rig.store.lastSeq("mac", 3) == 3, "跳号的不能存")
        rig.desktop(events(4...6, latest: 6), id: "rest")
        try await until("all") { try rig.store.lastSeq("mac", 3) == 6 }
        #expect(try rig.store.events("mac", 3).map(\.seq) == Array(1...6))
    }

    @Test func aNewEventPushedBeforeTheFirstPageDoesNotHideTheHistory() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 6)]), id: "o")
        try await until("overview") { rig.acked.contains("o") }
        await rig.engine.open(3)
        try await until("fetch") { rig.received.contains { $0["type"].string == "fetch" && $0["after"].int == 0 } }
        // Agent 正在写：要的那一段回来之前，电脑先推来一条新的。
        rig.desktop(events(7...7, latest: 7), id: "push")
        try await until("push acked") { rig.acked.contains("push") }
        #expect(try rig.store.lastSeq("mac", 3) == 0, "先不存，免得把前面的当成旧的丢掉")
        rig.desktop(events(1...6, latest: 7), id: "page")
        try await until("the rest") { rig.received.contains { $0["type"].string == "fetch" && $0["after"].int == 6 } }
        rig.desktop(events(7...7, latest: 7), id: "rest")
        try await until("all") { try rig.store.lastSeq("mac", 3) == 7 }
        #expect(try rig.store.events("mac", 3).map(\.seq) == Array(1...7))
    }

    /// The first page of the open task can be lost on the way (the computer drops what it can't send at once): with
    /// nothing stored there is no gap to find, so it is asked for again until it comes, and no more after.
    @Test func aLostFirstPageIsAskedForAgain() async throws {
        let rig = try Rig { $0.fetchAgain = .milliseconds(50) }
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 6)]), id: "o")
        try await until("overview") { rig.acked.contains("o") }
        func asked() -> Int { rig.received.filter { $0["type"].string == "fetch" && $0["task"].int == 3 }.count }
        await rig.engine.open(3)
        try await until("fetch") { asked() >= 1 }
        try await until("asked again") { asked() >= 2 }
        rig.desktop(events(1...6, latest: 6), id: "page")
        try await until("stored") { try rig.store.lastSeq("mac", 3) == 6 }
        let after = asked()
        try await Task.sleep(for: .milliseconds(200))
        #expect(asked() == after, "answered: not asked again")
    }

    /// A first page names the fetch it answers: the answer to an earlier ask for the task is taken too, events pushed
    /// meanwhile aren't, nor a page named for an ask this phone didn't make.
    @Test func aFirstPageIsKnownByTheNameOfItsFetch() async throws {
        let rig = try Rig { $0.fetchAgain = .milliseconds(50) }
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 6)]), id: "o")
        try await until("overview") { rig.acked.contains("o") }
        func names() -> [String] { rig.received.filter { $0["type"].string == "fetch" && $0["task"].int == 3 }.map { $0["request"].string } }
        await rig.engine.open(3)
        try await until("asked twice") { names().count >= 2 }
        let first = names()[0]
        #expect(!first.isEmpty && names()[1] != first, "each ask has its own name")
        rig.desktop(events(6...6, latest: 6), id: "push")
        rig.desktop(events(1...6, latest: 6, request: "x9"), id: "stranger")
        try await until("both acked") { rig.acked.contains("push") && rig.acked.contains("stranger") }
        #expect(try rig.store.lastSeq("mac", 3) == 0)
        rig.desktop(events(1...6, latest: 6, request: first), id: "page")
        try await until("stored") { try rig.store.lastSeq("mac", 3) == 6 }
        let asked = names().count
        try await Task.sleep(for: .milliseconds(200))
        #expect(names().count == asked, "answered: not asked again")
    }

    @Test func recentTasksAreFetchedBeforeTheyAreOpened() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 6), (4, 0)]), id: "o")
        // 没打开也先取回来，点进去马上有内容；还没有事件的不要。
        try await until("warm fetch") { rig.received.contains { $0["type"].string == "fetch" && $0["task"].int == 3 } }
        rig.desktop(events(1...6, latest: 6), id: "page")
        try await until("stored") { try rig.store.lastSeq("mac", 3) == 6 }
        #expect(!rig.received.contains { $0["type"].string == "fetch" && $0["task"].int == 4 })
        // 之后推来的新事件接着存。
        rig.desktop(events(7...7, latest: 7), id: "push")
        try await until("kept up") { try rig.store.lastSeq("mac", 3) == 7 }
    }

    @Test func startsOverWhenTheComputerLostItsHistory() async throws {
        let rig = try Rig()
        try await rig.online()
        await rig.engine.open(3)
        rig.desktop(events(1...9, latest: 9), id: "a")
        try await until("first") { try rig.store.lastSeq("mac", 3) == 9 }
        rig.desktop(events(1...2, latest: 2), id: "b")
        try await until("reset") { try rig.store.lastSeq("mac", 3) == 2 }
        rig.desktop(events(3...9, latest: 9), id: "c")
        try await until("grew") { try rig.store.lastSeq("mac", 3) == 9 }
        // Started over again, and the phone missed the start: it asks from the first, and takes the answer.
        rig.desktop(events(4...4, latest: 4), id: "d")
        try await until("asked from the start") { rig.received.contains { $0["type"].string == "fetch" && $0["after"].int == 0 } }
        rig.desktop(events(1...4, latest: 4), id: "e")
        try await until("filled") { try rig.store.lastSeq("mac", 3) == 4 }
    }

    @Test func aNewReviewNeedsItsBodyEvenWhenTheEventsAreCurrent() async throws {
        let rig = try Rig()
        try await rig.online()
        await rig.engine.open(3)
        try rig.store.saveReview("Old", finishedAt: 10, task: 3, for: "mac")
        rig.desktop(events(1...2, latest: 2), id: "e")
        try await until("events") { try rig.store.lastSeq("mac", 3) == 2 }
        let review = #","review":{"finishedAt":20,"ok":true,"verdict":"pass","issues":0,"summary":"New","round":2}"#
        let row = task(3, v: "b", state: "passed", review: review)
        func push(_ rev: Int) {
            rig.desktop(#"{"v":1,"type":"overview","rev":\#(rev),"tasks":[\#(row)]}"#, id: "o\(rev)")
        }
        func requests() -> Int { rig.received.filter { $0["type"].string == "fetch" && $0["after"].int == 2 }.count }
        push(1)
        try await until("new review body requested") { requests() == 1 }
        push(2)
        try await until("o2") { rig.acked.contains("o2") }
        #expect(requests() == 1)
        rig.desktop(#"{"v":1,"type":"review","task":3,"finishedAt":20,"output":"New"}"#, id: "r")
        try await until("new review") { try rig.store.review("mac", 3)?.output == "New" }
    }

    @Test func aWatchedTaskBehindTheOverviewAsksForWhatItMissed() async throws {
        let rig = try Rig()
        try await rig.online()
        await rig.engine.open(3)
        rig.desktop(events(1...2, latest: 2), id: "e")
        try await until("events") { try rig.store.lastSeq("mac", 3) == 2 }
        // The push of the third was dropped on the computer: the overview says there is one.
        func asked() -> Int { rig.received.filter { $0["type"].string == "fetch" && $0["after"].int == 2 }.count }
        let before = asked()
        rig.desktop(overview(rev: 1, tasks: [(3, 3)]), id: "o1")
        try await until("asked") { asked() == before + 1 }
        // Asked once for the same gap while the answer may be on its way.
        rig.desktop(overview(rev: 2, tasks: [(3, 3)], state: "written"), id: "o2")
        try await until("o2") { rig.acked.contains("o2") }
        #expect(asked() == before + 1)
    }

    @Test func closedTasksAreForgotten() async throws {
        let rig = try Rig()
        try await rig.online()
        await rig.engine.open(3)
        rig.desktop(overview(rev: 1, tasks: [(3, 2)]), id: "o1")
        rig.desktop(events(1...2, latest: 2), id: "e")
        try await until("events") { try rig.store.lastSeq("mac", 3) == 2 }
        rig.desktop(overview(rev: 2, tasks: []), id: "o2")
        try await until("gone") { try rig.store.lastSeq("mac", 3) == 0 }
    }

    @Test func tamperedMessagesAreDroppedAndAcknowledged() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.raw("bad", "AQAAAA==")
        rig.desktop(overview(rev: 1, tasks: [(3, 0)]), id: "good")
        try await until("both acked") { rig.acked.contains("bad") && rig.acked.contains("good") }
        #expect(try rig.store.overview("mac") != nil)
    }

    @Test func unknownMessagesDoNotStopTheStream() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.desktop(#"{"v":1,"type":"hologram"}"#, id: "x")
        rig.desktop(#"not json"#, id: "y")
        rig.desktop(overview(rev: 1, tasks: [(3, 0)]), id: "good")
        try await until("acked") { Set(["x", "y", "good"]).isSubset(of: rig.acked) }
    }

    @Test func intentsGoOutWithTheSameIdUntilAnswered() async throws {
        let rig = try Rig()
        try await rig.engine.submit(.sendMessage(task: 3, text: "hi"))
        let id = try rig.store.outbox("mac")[0].id
        await rig.engine.start()
        try await rig.hello(online: false)
        try await until("sent") { rig.relay.sent.contains { $0["id"].string == id } }
        // 还没收到 sent 就断了：重连后用同一个编号再发。
        rig.relay.drop(1006)
        try await until("reconnect") { rig.relay.openCount == 2 }
        try await rig.hello(online: false)
        try await until("resent") { rig.relay.sent.filter { $0["id"].string == id }.count == 2 }
        rig.relay.push(.object(["type": .string("sent"), "id": .string(id)]))
        try await until("marked") { try rig.store.outbox("mac")[0].state == .sent }
        // The server took it but no result came: the computer may have quit after taking it from its mailbox. Sent
        // again with the same id on the next connection (it runs each id once), until the result comes.
        rig.relay.push(.object(["type": .string("presence"), "device": .string("mac"), "online": .bool(true)]))
        try await until("resent once more") { rig.relay.sent.filter { $0["id"].string == id }.count == 3 }
        // The mailbox is full this time: the first one may still have been run, so it isn't failed but goes again.
        rig.relay.push(.object(["type": .string("error"), "code": .string("mailboxFull"), "id": .string(id)]))
        rig.relay.push(.object(["type": .string("presence"), "device": .string("mac"), "online": .bool(true)]))
        try await until("still sent") { rig.relay.sent.filter { $0["id"].string == id }.count == 4 }
        #expect(try rig.store.outbox("mac")[0].state == .sent)
        rig.desktop(#"{"v":1,"type":"result","id":"\#(id)","result":{"ok":true}}"#)
        try await until("done") { try rig.store.outbox("mac").isEmpty }
        #expect(rig.relay.sent.filter { $0["id"].string == id }.count == 4)
    }

    /// A full mailbox on a task to make, with no word whether an earlier sending got through: kept with its id, never
    /// failed for a retry that would make a second one.
    @Test func aFullMailboxDoesNotFailATaskToMake() async throws {
        let rig = try Rig()
        try await rig.online()
        try await rig.engine.submit(.createTask(project: "p", prompt: "go", base: nil, writer: nil, reviewer: nil))
        let id = try rig.store.outbox("mac")[0].id
        try await until("sent") { rig.relay.sent.contains { $0["id"].string == id } }
        rig.relay.push(.object(["type": .string("error"), "code": .string("mailboxFull"), "id": .string(id)]))
        rig.relay.push(.object(["type": .string("presence"), "device": .string("mac"), "online": .bool(true)]))
        try await until("sent again") { rig.relay.sent.filter { $0["id"].string == id }.count == 2 }
        #expect(try rig.store.outbox("mac")[0].state != .failed)
    }

    @Test func rejectedCommandsStayVisibleAndCanBeRetried() async throws {
        let rig = try Rig()
        try await rig.online()
        try await rig.engine.submit(.closeTask(task: 3))
        let id = try rig.store.outbox("mac")[0].id
        rig.desktop(#"{"v":1,"type":"result","id":"\#(id)","result":{"ok":false,"error":"taskNotFound"}}"#)
        try await until("failed") { try rig.store.outbox("mac").first?.state == .failed }
        #expect(try rig.store.outbox("mac")[0].error == "taskNotFound")
        try await rig.engine.retry(id)
        let again = try rig.store.outbox("mac")
        #expect(again.count == 1 && again[0].id != id && again[0].state == .queued)
    }

    /// A task made whose agent didn't start isn't made again; a command the computer took and then forgot can't be
    /// called done or expired.
    @Test func madeButNotStartedIsKeptAndForgottenIsUnsure() async throws {
        let rig = try Rig()
        try await rig.online()
        try await rig.engine.submit(.createTask(project: "p", prompt: "go", base: nil, writer: nil, reviewer: nil))
        let made = try rig.store.outbox("mac")[0].id
        rig.desktop(#"{"v":1,"type":"result","id":"\#(made)","result":{"ok":false,"task":9,"error":"internal"}}"#)
        try await until("kept") { try rig.store.outbox("mac").isEmpty }

        try await rig.engine.submit(.closeTask(task: 3))
        let id = try rig.store.outbox("mac")[0].id
        rig.relay.push(.object(["type": .string("sent"), "id": .string(id)]))
        try await until("marked") { try rig.store.outbox("mac")[0].state == .sent }
        rig.desktop(#"{"v":1,"type":"result","id":"\#(id)","result":{"ok":false,"error":"commandExpired"}}"#)
        try await until("unsure") { try rig.store.outbox("mac").first?.state == .failed }
        #expect(try rig.store.outbox("mac")[0].error == "noReply")
    }

    /// A task with nothing yet answers its first fetch with no events: not asked again, and what is pushed next is its
    /// first page.
    @Test func anEmptyFirstPageIsNotAskedForAgain() async throws {
        let rig = try Rig { $0.fetchAgain = .milliseconds(50) }
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 0)]), id: "o")
        try await until("overview") { rig.acked.contains("o") }
        func names() -> [String] { rig.received.filter { $0["type"].string == "fetch" && $0["task"].int == 3 }.map { $0["request"].string } }
        await rig.engine.open(3)
        try await until("fetch") { names().count == 1 }
        rig.desktop(#"{"v":1,"type":"events","task":3,"events":[],"latest":0,"request":"\#(names()[0])"}"#, id: "empty")
        try await until("acked") { rig.acked.contains("empty") }
        try await Task.sleep(for: .milliseconds(200))
        #expect(names().count == 1, "answered: not asked again")
        rig.desktop(events(1...1, latest: 1), id: "push")
        try await until("stored") { try rig.store.lastSeq("mac", 3) == 1 }
    }

    /// So does one from a computer that doesn't name its answers: nothing is pushed empty.
    @Test func anUnnamedEmptyFirstPageIsNotAskedForAgain() async throws {
        let rig = try Rig { $0.fetchAgain = .milliseconds(50) }
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 0)]), id: "o")
        try await until("overview") { rig.acked.contains("o") }
        func asked() -> Int { rig.received.filter { $0["type"].string == "fetch" && $0["task"].int == 3 }.count }
        await rig.engine.open(3)
        try await until("fetch") { asked() == 1 }
        rig.desktop(#"{"v":1,"type":"events","task":3,"events":[],"latest":0}"#, id: "empty")
        try await until("acked") { rig.acked.contains("empty") }
        try await Task.sleep(for: .milliseconds(200))
        #expect(asked() == 1, "answered: not asked again")
    }

    /// An empty first page from a computer that has more by then (pushed while it read) asks for those.
    @Test func anEmptyFirstPageBehindTheComputerAsksAgain() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 0)]), id: "o")
        try await until("overview") { rig.acked.contains("o") }
        func names() -> [String] { rig.received.filter { $0["type"].string == "fetch" && $0["task"].int == 3 }.map { $0["request"].string } }
        await rig.engine.open(3)
        try await until("fetch") { names().count == 1 }
        rig.desktop(#"{"v":1,"type":"events","task":3,"events":[],"latest":1,"request":"\#(names()[0])"}"#)
        try await until("asked again") { names().count == 2 }
        rig.desktop(events(1...1, latest: 1, request: names()[1]))
        try await until("stored") { try rig.store.lastSeq("mac", 3) == 1 }
    }

    /// After an empty first page, a push past what comes next (the one before it lost) asks for the ones between.
    @Test func aPushPastAnEmptyFirstPageAsksForTheGap() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 0)]), id: "o")
        try await until("overview") { rig.acked.contains("o") }
        func names() -> [String] { rig.received.filter { $0["type"].string == "fetch" && $0["task"].int == 3 }.map { $0["request"].string } }
        await rig.engine.open(3)
        try await until("fetch") { names().count == 1 }
        rig.desktop(#"{"v":1,"type":"events","task":3,"events":[],"latest":0,"request":"\#(names()[0])"}"#)
        rig.desktop(events(2...2, latest: 2))
        try await until("asked again") { names().count == 2 }
        rig.desktop(events(1...2, latest: 2, request: names()[1]))
        try await until("stored") { try rig.store.lastSeq("mac", 3) == 2 }
    }

    /// A request whose asker stopped waiting returns at once and isn't sent again on the next connection.
    @Test func aCancelledRequestIsNotSentAgain() async throws {
        let rig = try Rig()
        try await rig.online()
        let waiting = Task { await rig.engine.requestTokenUsage(days: 7, request: "t-1") }
        try await until("asked") { rig.received.contains { $0["type"].string == "token_usage" } }
        waiting.cancel()
        #expect(await waiting.value != nil)
        rig.relay.drop(1006)
        try await until("reconnect") { rig.relay.openCount == 2 }
        try await rig.hello(online: true)
        try await until("synced again") { rig.received.filter { $0["type"].string == "sync" }.count >= 2 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.received.filter { $0["type"].string == "token_usage" }.count == 1)
    }

    /// Unlinked, what waits is told at once.
    @Test func unlinkingEndsWhatWaits() async throws {
        let rig = try Rig()
        try await rig.online()
        let waiting = Task { await rig.engine.requestChanges(task: 4) }
        try await until("asked") { rig.received.contains { $0["type"].string == "changes" } }
        rig.relay.drop(4401)
        #expect(await waiting.value == .offlineToView)
    }

    /// A first page that comes once the task was left isn't kept: the task wasn't fetched ahead.
    @Test func aFirstPageAfterLeavingIsNotKept() async throws {
        let rig = try Rig()
        try await rig.online()
        // Opened before an overview came: not one of the recent tasks fetched ahead.
        await rig.engine.open(3)
        try await until("fetch") { rig.received.contains { $0["type"].string == "fetch" } }
        let name = rig.received.last { $0["type"].string == "fetch" }?["request"].string ?? ""
        await rig.engine.open(nil)
        rig.desktop(events(1...6, latest: 6, request: name), id: "late")
        try await until("acked") { rig.acked.contains("late") }
        #expect(try rig.store.lastSeq("mac", 3) == 0)
    }

    /// A round waiting when the connection comes back is asked for once, not again as a wanted round too.
    @Test func aWaitingRoundIsAskedForOnceOnReconnect() async throws {
        let rig = try Rig()
        Task { await rig.engine.requestReviewRound(task: 4, round: 1) }
        try await Task.sleep(for: .milliseconds(50))
        try await rig.online()
        try await until("asked") { rig.received.contains { $0["type"].string == "review_round" } }
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.received.filter { $0["type"].string == "review_round" }.count == 1)
    }

    /// Accounts from a computer that doesn't name its answers answer every accounts request waiting.
    @Test func unnamedAccountsAnswerAllThatWait() async throws {
        let rig = try Rig()
        try await rig.online()
        let first = Task { await rig.engine.requestAccounts() }
        let second = Task { await rig.engine.requestAccounts(force: true) }
        try await until("asked") { rig.received.filter { $0["type"].string == "accounts" }.count == 2 }
        rig.desktop(#"{"v":1,"type":"accounts","at":1,"autoSwitch":false,"agents":[]}"#)
        #expect(await first.value == nil)
        #expect(await second.value == nil)
    }

    /// A request made before the connection is up waits for it and goes then; it returns once its answer came, known by
    /// its name.
    @Test func aRequestWaitsForTheConnectionAndItsAnswer() async throws {
        let rig = try Rig()
        let answered = Task { await rig.engine.requestChanges(task: 4) }
        try await Task.sleep(for: .milliseconds(50))
        #expect(rig.received.isEmpty, "not sent before the connection is up")
        try await rig.online()
        try await until("asked") { rig.received.contains { $0["type"].string == "changes" } }
        let name = rig.received.last { $0["type"].string == "changes" }?["request"].string ?? ""
        #expect(!name.isEmpty)
        rig.desktop(#"{"v":1,"type":"changes","task":4,"error":"needsGit","request":"\#(name)"}"#)
        #expect(await answered.value == nil)
    }

    /// An answer from a computer that doesn't give names back answers the oldest request of its kind; one named for
    /// another request doesn't.
    @Test func anUnnamedAnswerAnswersTheOldestOfItsKind() async throws {
        let rig = try Rig { $0.answer = .milliseconds(300) }
        try await rig.online()
        let first = Task { await rig.engine.requestModels(agent: "claude") }
        let other = Task { await rig.engine.requestModels(agent: "codex") }
        try await until("asked") { rig.received.filter { $0["type"].string == "models" }.count == 2 }
        rig.desktop(#"{"v":1,"type":"models","agent":"claude","models":[],"request":"someone-else"}"#)
        rig.desktop(#"{"v":1,"type":"models","agent":"claude","models":[]}"#)
        #expect(await first.value == nil)
        #expect(await other.value == .noAnswer, "codex's wasn't answered")
    }

    /// Unanswered, a request gives up and says why: no answer, or the computer away all along.
    @Test func aRequestGivesUpAndSaysWhy() async throws {
        let rig = try Rig { $0.answer = .milliseconds(100) }
        #expect(await rig.engine.requestFileDiff(task: 4, from: "a", to: "b", path: "x", oldPath: nil) == .offlineToView)
        try await rig.online()
        #expect(await rig.engine.requestFileDiff(task: 4, from: "a", to: "b", path: "x", oldPath: nil) == .noAnswer)
        rig.relay.push(.object(["type": .string("presence"), "device": .string("mac"), "online": .bool(false)]))
        try await until("away") { await rig.engine.link == .connected(computerOnline: false) }
        #expect(await rig.engine.requestFileDiff(task: 4, from: "a", to: "b", path: "x", oldPath: nil) == .offlineToView, "said at once")
    }

    /// The connection drops before the answer: the request goes again on the next one.
    @Test func aRequestCutOffGoesAgain() async throws {
        let rig = try Rig()
        try await rig.online()
        let answered = Task { await rig.engine.requestBranches(project: "shop") }
        func asked() -> [String] { rig.received.filter { $0["type"].string == "branches" }.map { $0["request"].string } }
        try await until("asked") { asked().count == 1 }
        rig.relay.drop(1006)
        try await until("reconnect") { rig.relay.openCount == 2 }
        try await rig.hello(online: true)
        try await until("asked again") { asked().count == 2 }
        #expect(asked()[0] == asked()[1], "under the same name")
        rig.desktop(#"{"v":1,"type":"branches","project":"shop","branch":"main","branches":["main"],"request":"\#(asked()[0])"}"#)
        #expect(await answered.value == nil)
    }

    /// A round asked for while the computer is away is asked for once it is back; a host that couldn't be asked keeps
    /// nothing and says so.
    @Test func roundsAskedOfflineAreAskedOnceBack() async throws {
        let rig = try Rig()
        let changes = await rig.engine.changes()
        Task { await rig.engine.requestReviewRound(task: 4, round: 1) }
        try await rig.online()
        try await until("asked") { rig.received.contains { $0["type"].string == "review_round" && $0["round"].int == 1 } }
        rig.desktop(#"{"v":1,"type":"review_round","task":4,"round":1,"unavailable":true}"#)
        for await change in changes where change == .roundUnavailable(task: 4, round: 1) { break }
        #expect(try rig.store.reviewRound("mac", 4, 1) == nil)
    }

    /// A folder listing asked for before the last one is dropped when it comes later: it would show the wrong folder.
    @Test func anEarlierFolderListingIsDropped() async throws {
        let rig = try Rig()
        let changes = await rig.engine.changes()
        try await rig.online()
        Task { await rig.engine.requestFolders(path: "/slow") }
        // One after the other: tasks started together may reach the engine in either order.
        try await until("asked first") { rig.received.contains { $0["type"].string == "folders" } }
        Task { await rig.engine.requestFolders() }
        try await until("asked") { rig.received.filter { $0["type"].string == "folders" }.count == 2 }
        let asked = rig.received.filter { $0["type"].string == "folders" }.compactMap { $0["request"].string }
        #expect(asked.count == 2 && asked[0] != asked[1])
        rig.desktop(#"{"v":1,"type":"folders","path":"/slow","folders":[],"request":"\#(asked[0])"}"#)
        rig.desktop(#"{"v":1,"type":"folders","path":"/home","folders":[],"request":"\#(asked[1])"}"#)
        for await change in changes {
            guard case .folders(let path, _, _, _) = change else { continue }
            #expect(path == "/home")
            break
        }
    }

    /// A task gone from the overview takes its stored review rounds with it, as on Android.
    @Test func roundsOfAGoneTaskAreCleared() async throws {
        let rig = try Rig()
        try rig.store.saveReviewRound(nil, output: "", round: 1, task: 4, for: "mac")
        _ = try rig.store.save(try JSONDecoder().decode(Overview.self, from: Data(overview(rev: 5, tasks: [(3, 1)]).utf8)), for: "mac")
        #expect(try rig.store.reviewRound("mac", 4, 1) == nil)
    }

    @Test func answersAreNeverQueued() async throws {
        let rig = try Rig()
        await #expect(throws: AppError.computerOffline) { try await rig.engine.submit(.answer(task: 3, option: 0, prompt: 7)) }
        #expect(try rig.store.outbox("mac").isEmpty)

        try await rig.online()
        async let answer: CommandResult = rig.engine.submit(.answer(task: 3, option: 0, prompt: 7))
        try await until("answer sent") { rig.received.contains { $0["command"]["prompt"].int == 7 } }
        let id = rig.received.first { $0["type"].string == "command" }!["id"].string
        #expect(rig.relay.sent.contains { $0["id"].string == id && $0["transient"].bool })
        rig.desktop(#"{"v":1,"type":"result","id":"\#(id)","result":{"ok":false,"error":"promptChanged"}}"#)
        do {
            _ = try await answer
            Issue.record("should fail")
        } catch {
            #expect(error as? AppError == AppError("promptChanged"))
        }
        #expect(try rig.store.outbox("mac").isEmpty)
    }

    /// A fork is a decision like the rest: one that times out says so and stays out of the outbox; the overview shows
    /// whether it was made.
    @Test func aTimedOutForkIsUnsureAndNotQueued() async throws {
        let rig = try Rig { $0.reply = .milliseconds(80) }
        try await rig.online()
        let fork = Command.handoff(task: 3, to: "test", mode: .fork, request: "", seen: nil)
        await #expect(throws: AppError.noReply) { try await rig.engine.submit(fork) }
        #expect(try rig.store.outbox("mac").isEmpty)
    }

    @Test func answersFailWhenTheConnectionDropsOrNobodyReplies() async throws {
        let rig = try Rig { $0.reply = .milliseconds(80) }
        try await rig.online()
        // Sent, but no result in time: it may have been done.
        await #expect(throws: AppError.noReply) { try await rig.engine.submit(.interrupt(task: 3)) }

        let slow = try Rig()
        try await slow.online()
        async let answer: CommandResult = slow.engine.submit(.interrupt(task: 3))
        try await until("sent") { slow.received.contains { $0["type"].string == "command" } }
        // Cut off after it was sent: it may have been done too, not something to just try again.
        slow.relay.drop(1006)
        do {
            _ = try await answer
            Issue.record("should fail")
        } catch { #expect(error as? AppError == .noReply) }
    }

    /// Stopped (in the background), the link isn't said to be up: a request made then waits, and goes out once started
    /// again.
    @Test func aStoppedLinkIsNotConnected() async throws {
        let rig = try Rig()
        try await rig.online()
        await rig.engine.stop()
        #expect(await rig.engine.link == .connecting)
        let answered = Task { await rig.engine.requestChanges(task: 4) }
        try await Task.sleep(for: .milliseconds(50))
        #expect(!rig.received.contains { $0["type"].string == "changes" }, "nothing sent while stopped")
        await rig.engine.start()
        try await until("reconnect") { rig.relay.openCount == 2 }
        try await rig.hello(online: true)
        try await until("asked") { rig.received.contains { $0["type"].string == "changes" } }
        let name = rig.received.last { $0["type"].string == "changes" }?["request"].string ?? ""
        rig.desktop(#"{"v":1,"type":"changes","task":4,"error":"needsGit","request":"\#(name)"}"#)
        #expect(await answered.value == nil)
    }

    @Test func stopsWhenUnlinked() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.relay.drop(4401)
        try await until("unlinked") { await rig.engine.link == .unlinked }
        try await Task.sleep(for: .milliseconds(50))
        #expect(rig.relay.openCount == 1, "登录失效后不再重连")
    }

    @Test func keepsReconnecting() async throws {
        let rig = try Rig()
        rig.relay.refuse = true
        await rig.engine.start()
        try await until("several attempts") { rig.relay.openCount >= 4 }
        rig.relay.refuse = false
        let before = rig.relay.openCount
        try await until("reopened") { rig.relay.openCount > before }
        try await rig.hello(online: true)
        try await until("online") { await rig.engine.link == .connected(computerOnline: true) }
        await rig.engine.stop()
    }

    @Test func noticesADeadConnection() async throws {
        let rig = try Rig {
            $0.ping = .milliseconds(20)
            $0.silence = .milliseconds(60)
        }
        rig.relay.answersPings = false
        try await rig.online()
        try await until("ping") { rig.relay.sent.contains { $0["type"].string == "ping" } }
        try await until("reconnect") { rig.relay.openCount >= 2 }
        await rig.engine.stop()
    }

    @Test func appliesWhatChangedInTheOverviewAndAsksForAllOfItWhenOneWentMissing() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.desktop(overview(rev: 1, tasks: [(3, 6), (4, 2)]), id: "o")
        try await until("overview") { rig.acked.contains("o") }
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":2,"base":1,"tasks":[{"id":4,"project":"shop","title":"Renamed","status":"idle","state":"written","writer":{"kind":"claude","name":"Claude"},"reviewer":{"kind":"codex","name":"Codex"},"updatedAt":2,"seq":3}],"removed":[3]}"#, id: "p")
        try await until("patched") { try rig.store.overviewRevision("mac") == 2 }
        let tasks = try #require(try rig.store.overview("mac")).tasks
        #expect(tasks.map(\.id) == [4] && tasks[0].title == "Renamed")
        // One went missing: the next doesn't fit, and the phone asks once for all of it, saying what it has.
        let asked = { rig.received.filter { $0["type"].string == "sync" && $0["rev"].int == 2 }.count }
        let before = asked()
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":5,"base":4,"set":{"writer":"codex"}}"#, id: "p5")
        rig.desktop(#"{"v":1,"type":"overview_patch","rev":6,"base":5,"set":{"writer":"aider"}}"#, id: "p6")
        try await until("asked") { rig.acked.contains("p6") && asked() > before }
        #expect(asked() == before + 1)
        #expect(try rig.store.overviewRevision("mac") == 2)
        rig.desktop(overview(rev: 6, tasks: [(4, 3)]), id: "whole")
        try await until("whole") { try rig.store.overviewRevision("mac") == 6 }
        await rig.engine.stop()
    }

    @Test func tellsTheComputerWhichTaskIsOpenAndAcknowledgesTogether() async throws {
        let rig = try Rig { $0.ackDelay = .milliseconds(50) }
        try await rig.online()
        #expect(rig.received.contains { $0["type"].string == "sync" && $0["features"].array.contains(.string("overview_patch")) })
        await rig.engine.open(3)
        try await until("watching") { rig.received.contains { $0["type"].string == "sync" && $0["watching"] == .array([.int(3)]) } }
        await rig.engine.open(nil)
        try await until("left") { rig.received.contains { $0["type"].string == "sync" && $0["watching"] == .array([]) } }
        for id in ["a", "b", "c"] { rig.desktop(overview(rev: 1, tasks: [(3, 6)]), id: id) }
        try await until("acked") { rig.acked.count == 3 }
        #expect(rig.relay.sent.filter { $0["type"].string == "ack" }.count == 1, "one acknowledgement for the three")
        // Requests wait for an absent computer only a little; intents as long as they may run.
        #expect(rig.relay.sent.contains { $0["type"].string == "send" && $0["ttl"].int == 30_000 })
        await rig.engine.stop()
    }

    @Test func anIntentTappedAgainBeforeItsResultGoesOnce() async throws {
        let rig = try Rig()
        try await rig.engine.submit(.newBotConversation)
        try await rig.engine.submit(.newBotConversation)
        try await rig.engine.submit(.sendMessage(task: 3, text: "yes"))
        try await rig.engine.submit(.sendMessage(task: 3, text: "yes"))
        #expect(try rig.store.outbox("mac").map(\.command.name) == ["new_bot_conversation", "send_message", "send_message"])
    }

    @Test func aPingNotAnsweredSoonReconnects() async throws {
        let rig = try Rig {
            $0.ping = .seconds(60)
            $0.silence = .seconds(60)
            $0.pong = .milliseconds(50)
        }
        try await rig.online()
        // Back in the foreground on a connection that went dead meanwhile: found long before the silence runs out.
        rig.relay.answersPings = false
        await rig.engine.refresh()
        try await until("reconnect") { rig.relay.openCount >= 2 }
        await rig.engine.stop()
    }

    @Test func reconnectsRightAwayWhenTheNetworkChanges() async throws {
        let rig = try Rig { $0.backoff = { _ in .milliseconds(5) } }
        try await rig.online()
        await rig.engine.reconnect()
        try await until("reconnect") { rig.relay.openCount >= 2 }
        await rig.engine.stop()
    }

    @Test func dataSurvivesARestart() async throws {
        let path = FileManager.default.temporaryDirectory.appending(path: "duolo-\(UUID().uuidString).sqlite").path
        defer { try? FileManager.default.removeItem(atPath: path) }
        do {
            let rig = try Rig(store: LocalStore(path: path))
            try await rig.engine.submit(.sendMessage(task: 3, text: "hi"))
            try await rig.online()
            await rig.engine.open(3)
            rig.desktop(events(1...2, latest: 2), id: "e")
            try await until("events") { try rig.store.lastSeq("mac", 3) == 2 }
            await rig.engine.stop()
        }
        let again = try LocalStore(path: path)
        #expect(try again.computers().map(\.id) == ["mac"])
        #expect(try again.events("mac", 3).count == 2)
        #expect(try again.outbox("mac").count == 1)
        try again.remove("mac")
        #expect(try again.events("mac", 3).isEmpty && again.outbox("mac").isEmpty, "断开后全部清掉")
    }

    @Test func backoffMatchesTheContract() throws {
        let delays = try Repo.json("mobile/contract/behavior.json")["backoff"]["delays"].array.compactMap(\.int)
        #expect(delays.indices.map { Backoff.delay($0) } == delays)
    }
}

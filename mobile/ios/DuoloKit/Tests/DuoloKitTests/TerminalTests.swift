import Foundation
import Testing

@testable import DuoloKit

/// mobile/contract/terminal.json: the same samples as the computer and Android.
@Suite struct TerminalContract {
    let contract = try! Repo.json("mobile/contract/terminal.json")

    @Test func limitsMatchTheComputer() {
        let limits = contract["limits"]
        #expect(limits["heartbeatMs"].int == Int64(TerminalLimits.heartbeat.components.seconds * 1000))
        #expect(limits["resendMs"].int == Int64(TerminalLimits.resend.components.seconds * 1000))
        #expect(limits["maxInput"].int == Int64(TerminalLimits.maxInput))
    }

    @Test func phoneMessagesMatchTheComputer() throws {
        let samples = contract["phone"].array
        func json(_ data: Data) throws -> JSONValue { try JSONDecoder().decode(JSONValue.self, from: data) }
        #expect(try json(TerminalWire.open(id: "t-1", at: 1_767_225_600_000, task: 7)) == samples[0])
        #expect(try json(TerminalWire.input(id: "t-1", seq: 1, data: "ls -la\r")) == samples[1])
        #expect(try json(TerminalWire.input(id: "t-1", seq: 2, data: "\u{1b}[A")) == samples[2])
        #expect(try json(TerminalWire.input(id: "t-1", seq: 3, data: "\u{1b}[<64;10;5M", scroll: true)) == samples[3])
        #expect(try json(TerminalWire.ack(id: "t-1", seq: 3)) == samples[4])
        #expect(try json(TerminalWire.ack(id: "t-1", seq: 3, resync: true)) == samples[5])
        #expect(try json(TerminalWire.close(id: "t-1")) == samples[6])
        #expect(try json(TerminalWire.fit(id: "t-1", cols: 44, rows: 30)) == samples[7])
        #expect(try json(TerminalWire.fit(id: "t-1", cols: 0, rows: 0)) == samples[8])
    }

    @Test func computerMessagesAreUnderstood() throws {
        let messages = try contract["desktop"].array.map { TerminalIncoming.decode(try JSONEncoder().encode($0))! }
        #expect(messages[0] == .output(TerminalOutput(id: "t-1", seq: 1, reset: true, cols: 80, rows: 24, data: "JCA=")))
        #expect(messages[1] == .output(TerminalOutput(id: "t-1", seq: 2, data: "bHMNCg==", input: 1)))
        #expect(messages[2] == .output(TerminalOutput(id: "t-1", seq: 3, cols: 120, rows: 30)))
        #expect(messages[3] == .end(id: "t-1", error: "terminalEnded"))
        #expect(messages[4] == .end(id: "t-2", error: nil))
        // Other messages aren't the terminal's.
        #expect(TerminalIncoming.decode(Data(#"{"v":1,"type":"http_response","id":"x","part":0,"last":0}"#.utf8)) == nil)
        #expect(TerminalIncoming.decode(Data(#"{"v":2,"type":"terminal_end","id":"x"}"#.utf8)) == nil)
    }

    @Test func framesApplyInOrder() throws {
        var frames = TerminalFrames()
        for step in contract["frames"]["steps"].array {
            let output = try step["frame"].decoded(TerminalOutput.self)
            let got = frames.apply(output)
            var want: [TerminalStep] = []
            if step["resync"].bool { want.append(.resync) }
            let write = step["write"]
            if step["reset"].array.count == 2 {
                want.append(.reset(cols: Int(step["reset"].array[0].int!), rows: Int(step["reset"].array[1].int!), data: Data(write.string.utf8)))
            } else if write != .null {
                if step["resize"].array.count == 2 {
                    want.append(.resize(cols: Int(step["resize"].array[0].int!), rows: Int(step["resize"].array[1].int!)))
                }
                want.append(.write(Data(write.string.utf8)))
            }
            #expect(got == want, "frame \(output.seq)")
            if let ack = step["ack"].int { #expect(frames.seq == ack) }
        }
    }

    @Test func keysTypeWhatTheContractSays() {
        let keys = contract["keys"]
        guard case .object(let plain) = keys["plain"] else { Issue.record("no keys"); return }
        for (name, text) in plain {
            #expect(TerminalKeys.key(name) == text.string, "\(name)")
        }
        guard case .object(let app) = keys["app"] else { return }
        for (name, text) in app {
            #expect(TerminalKeys.key(name, app: true) == text.string, "app \(name)")
        }
        for c in keys["modified"].array {
            let modifiers = TerminalModifiers(ctrl: c["ctrl"].bool, alt: c["alt"].bool, shift: c["shift"].bool)
            #expect(TerminalKeys.key(c["key"].string, modifiers: modifiers, app: c["app"].bool) == c["types"].string, "\(c)")
        }
        for c in keys["text"].array {
            let modifiers = TerminalModifiers(ctrl: c["ctrl"].bool, alt: c["alt"].bool)
            #expect(TerminalKeys.text(c["text"].string, modifiers: modifiers) == c["types"].string, "\(c)")
        }
    }

    @Test func repliesAreNotTyped() {
        for text in contract["replies"]["drop"].array {
            #expect(TerminalReplies.isReply(text.string), "\(text.string.debugDescription)")
        }
        for text in contract["replies"]["keep"].array {
            #expect(!TerminalReplies.isReply(text.string), "\(text.string.debugDescription)")
        }
    }
}

@Suite struct TerminalInput {
    @Test func numbersInputAndSendsAgainWhatWasNotTyped() {
        var queue = TerminalInputQueue()
        let start = ContinuousClock.now
        let sent = queue.add("ls", now: start)
        #expect(sent.map(\.seq) == [1])
        _ = queue.add("\r", now: start)
        #expect(queue.due(now: start + .seconds(1)).isEmpty)
        #expect(queue.due(now: start + .seconds(3)).map(\.seq) == [1, 2])
        queue.acknowledge(1)
        #expect(queue.due(now: start + .seconds(7)).map(\.seq) == [2])
        queue.acknowledge(2)
        #expect(queue.unacked.isEmpty)
        queue.restart()
        #expect(queue.add("x", now: start).map(\.seq) == [1])
    }

    @Test func scrollingIsSentAgainAsScrolling() {
        var queue = TerminalInputQueue()
        let start = ContinuousClock.now
        _ = queue.add("\u{1b}[A", now: start, scroll: true)
        _ = queue.add("x", now: start)
        #expect(queue.due(now: start + .seconds(3)).map(\.scroll) == [true, false])
    }

    @Test func splitsALongPasteWithoutBreakingCharacters() {
        let text = String(repeating: "中", count: TerminalLimits.maxInput)
        let pieces = TerminalInputQueue.split(text)
        #expect(pieces.count > 1)
        #expect(pieces.allSatisfy { $0.utf8.count <= TerminalLimits.maxInput })
        #expect(pieces.joined() == text)
    }
}

/// Collects a session's events for a test.
private actor Seen {
    var events: [TerminalEvent] = []
    func add(_ event: TerminalEvent) { events.append(event) }
}

@Suite(.timeLimit(.minutes(1))) struct TerminalSync {
    private func sent(_ rig: Rig, _ type: String) -> [JSONValue] {
        rig.received.filter { $0["type"].string == type }
    }

    @Test func mirrorsTheTerminalAndTypesIntoIt() async throws {
        let rig = try Rig()
        try await rig.online()
        let session = await rig.engine.openTerminal(task: 7)
        let seen = Seen()
        let reader = Task { for await event in session.events { await seen.add(event) } }
        defer { reader.cancel() }
        try await until("open") { !sent(rig, "terminal_open").isEmpty }
        let open = sent(rig, "terminal_open")[0]
        #expect(open["task"].int == 7 && open["at"].int == 1000)
        // Sent without a mailbox: a terminal that waits for later is no use.
        let id = open["id"].string
        #expect(rig.relay.sent.filter { $0["type"].string == "send" }.contains { $0["transient"].bool })

        // Before the snapshot, frames are ignored; the snapshot resets.
        rig.desktop(#"{"v":1,"type":"terminal_output","id":"\#(id)","seq":1,"reset":true,"cols":80,"rows":24,"data":"JCA=","input":0}"#)
        try await until("snapshot") { await seen.events.contains(.step(.reset(cols: 80, rows: 24, data: Data("$ ".utf8)), seq: 1)) }
        #expect(await seen.events.contains(.state(.live)))
        await session.drawn(1)
        try await until("ack") { sent(rig, "terminal_ack").contains { $0["seq"].int == 1 } }

        await session.type("ls")
        await session.key("enter")
        await session.type("\u{1b}[?1;2c")  // the phone's own answer: not typed
        try await until("input") { sent(rig, "terminal_input").count == 2 }
        #expect(sent(rig, "terminal_input").map(\.["data"].string) == ["ls", "\r"])
        #expect(sent(rig, "terminal_input").map { $0["seq"].int! } == [1, 2])

        // A gap asks for a fresh snapshot.
        rig.desktop(#"{"v":1,"type":"terminal_output","id":"\#(id)","seq":3,"data":"","input":2}"#)
        try await until("resync") { sent(rig, "terminal_ack").contains { $0["resync"].bool } }

        rig.desktop(#"{"v":1,"type":"terminal_end","id":"\#(id)","error":"terminalEnded"}"#)
        try await until("ended") { await seen.events.contains(.ended(AppError("terminalEnded"))) }
        await session.close()
    }

    /// Opened while the computer is away: offline, not connecting, until it is back; live only once it has a snapshot.
    @Test func openedWhileTheComputerIsAwayItWaitsOffline() async throws {
        let rig = try Rig()
        try await rig.online()
        rig.relay.push(.object(["type": .string("presence"), "device": .string("mac"), "online": .bool(false)]))
        try await until("away") { await rig.engine.link == .connected(computerOnline: false) }
        let session = await rig.engine.openTerminal(task: 7)
        let seen = Seen()
        let reader = Task { for await event in session.events { await seen.add(event) } }
        defer { reader.cancel() }
        try await until("offline") { await seen.events.contains(.state(.offline)) }
        #expect(sent(rig, "terminal_open").isEmpty)
        rig.relay.push(.object(["type": .string("presence"), "device": .string("mac"), "online": .bool(true)]))
        try await until("opened") { sent(rig, "terminal_open").count == 1 }
        let id = sent(rig, "terminal_open")[0]["id"].string

        rig.desktop(#"{"v":1,"type":"terminal_output","id":"\#(id)","seq":2,"data":"bHM="}"#)
        try await Task.sleep(for: .milliseconds(200))
        #expect(await !seen.events.contains(.state(.live)), "nothing to show yet")
        rig.desktop(#"{"v":1,"type":"terminal_output","id":"\#(id)","seq":3,"reset":true,"cols":80,"rows":24,"data":"JCA="}"#)
        try await until("live") { await seen.events.contains(.state(.live)) }
        await session.close()
    }

    @Test func aReconnectOpensANewStream() async throws {
        let rig = try Rig()
        try await rig.online()
        let session = await rig.engine.openTerminal(task: 7)
        try await until("open") { sent(rig, "terminal_open").count == 1 }
        let first = sent(rig, "terminal_open")[0]["id"].string
        rig.relay.push(.object(["type": .string("presence"), "device": .string("mac"), "online": .bool(false)]))
        try await until("offline") { await rig.engine.link == .connected(computerOnline: false) }
        rig.relay.push(.object(["type": .string("presence"), "device": .string("mac"), "online": .bool(true)]))
        try await until("reopened") { sent(rig, "terminal_open").count == 2 }
        #expect(sent(rig, "terminal_open")[1]["id"].string != first)
        await session.close()
        try await until("closed") { !sent(rig, "terminal_close").isEmpty }
    }
}

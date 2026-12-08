import Foundation
import Testing

@testable import DuoloKit

private func taskEvents(_ range: ClosedRange<Int>, task: Int = 3, text: String = "m") throws -> [TaskEvent] {
    let list = range.map { #"{"task":\#(task),"seq":\#($0),"at":1,"type":"message","speaker":"agent","agent":0,"text":"\#(text)\#($0)"}"# }
    return try JSONDecoder().decode([TaskEvent].self, from: Data("[\(list.joined(separator: ","))]".utf8))
}

private func store(at path: String? = nil) throws -> LocalStore {
    let store = try LocalStore(path: path)
    let computer = Computer(
        id: "mac", name: "Mac", platform: "mac", server: URL(string: "https://duolo.test")!, deviceId: "phone", desktopKey: Data())
    try store.add(computer, now: 1)
    return store
}

private func texts(_ timeline: Timeline) -> [String] {
    timeline.items.compactMap { if case .agent(_, let text) = $0 { text } else { nil } }
}

struct StoreTests {
    @Test func anOpenTaskReadsOnlyTheEventsThatAreNew() throws {
        let store = try store()
        _ = try store.append(taskEvents(1...3), task: 3, latest: 3, for: "mac")
        var live = LiveTimeline(task: 3)
        #expect(try live.refresh(from: store, computer: "mac"))
        #expect(texts(live.timeline) == ["m1", "m2", "m3"])
        #expect(try !live.refresh(from: store, computer: "mac"), "nothing new")
        _ = try store.append(taskEvents(4...5), task: 3, latest: 5, for: "mac")
        #expect(try store.events("mac", 3, after: 3).map(\.seq) == [4, 5])
        #expect(try live.refresh(from: store, computer: "mac"))
        #expect(texts(live.timeline) == ["m1", "m2", "m3", "m4", "m5"])
        #expect(live.timeline == Timeline(try store.events("mac", 3)), "the same as reading it all")
    }

    @Test func anOpenTaskReadsItAllAgainWhenTheComputerStartedOver() throws {
        let store = try store()
        _ = try store.append(taskEvents(4...6), task: 3, latest: 6, for: "mac")
        var live = LiveTimeline(task: 3)
        try live.refresh(from: store, computer: "mac")
        // The computer's log is shorter than what the phone kept: the phone's go, and it starts again from the first.
        _ = try store.append(taskEvents(1...2), task: 3, latest: 2, for: "mac")
        #expect(try live.refresh(from: store, computer: "mac"))
        #expect(texts(live.timeline) == ["m1", "m2"])
        _ = try store.save(JSONDecoder().decode(Overview.self, from: Data(#"{"rev":2,"tasks":[]}"#.utf8)), for: "mac")
        #expect(try live.refresh(from: store, computer: "mac"), "gone with its task")
        #expect(live.timeline.items.isEmpty)
    }

    @Test func anOpenTaskNoticesALogThatStartedOverAndGrewBack() throws {
        let store = try store()
        _ = try store.append(taskEvents(1...2, text: "old"), task: 3, latest: 2, for: "mac")
        var live = LiveTimeline(task: 3)
        try live.refresh(from: store, computer: "mac")
        _ = try store.append(taskEvents(1...1, text: "new"), task: 3, latest: 1, for: "mac")
        _ = try store.append(taskEvents(2...2, text: "new"), task: 3, latest: 2, for: "mac")
        #expect(try live.refresh(from: store, computer: "mac"))
        #expect(texts(live.timeline) == ["new1", "new2"])
    }

    @Test func readsOnTheirOwnConnectionSeeWhatWasJustWritten() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let store = try store(at: dir.appending(path: "duolo.sqlite").path)
        #expect(try store.computers().map(\.id) == ["mac"])
        _ = try store.append(taskEvents(1...2), task: 3, latest: 2, for: "mac")
        #expect(try store.lastSeq("mac", 3) == 2)
        #expect(try store.eventRange("mac", 3) == 1...2)
        #expect(try store.eventRange("mac", 4) == nil)
    }
}

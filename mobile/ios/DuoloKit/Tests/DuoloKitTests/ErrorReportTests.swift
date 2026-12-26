import Foundation
import Testing

@testable import DuoloKit

@Suite struct ErrorReportTests {
    let record = ErrorReport.Record(version: "0.3.0", arch: "arm64", exception: "SIGSEGV", frames: [])

    private func queue() -> (ErrorReportQueue, URL) {
        let file = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString)/reports.json")
        return (ErrorReportQueue(file: file), file)
    }

    @Test func matchesTheContract() throws {
        let contract = try Repo.json("mobile/contract/reports.json")
        let ours = contract["accepted"].array.filter { $0["record"]["os"].string == "ios" }
        #expect(!ours.isEmpty)
        for json in ours { #expect(try JSONValue(encoding: json.decoded(ErrorReport.self)) == json) }
        #expect(contract["officialServers"].array.map(\.string) == ErrorReport.officialServers)
    }

    @Test func readsTheCrashedThread() {
        let json = """
            {"callStackPerThread":true,"callStacks":[
              {"threadAttributed":false,"callStackRootFrames":[{"binaryName":"UIKitCore","offsetIntoBinaryTextSegment":1}]},
              {"threadAttributed":true,"callStackRootFrames":[{"binaryName":"Duolo","offsetIntoBinaryTextSegment":4096,"address":7,
                "subFrames":[{"binaryName":"libdyld.dylib","offsetIntoBinaryTextSegment":20}]}]}]}
            """
        let crash = ErrorReport.crash(version: "0.3.0", arch: "arm64e", signal: 11, exceptionType: 1, callStacks: Data(json.utf8))
        #expect(crash.exception == "SIGSEGV")
        #expect(crash.frames == [.init(module: "Duolo", offset: 4096), .init(module: "libdyld.dylib", offset: 20)])
        #expect(ErrorReport.crash(version: "1", arch: "arm64", signal: nil, exceptionType: 6, callStacks: Data()).exception == "exception 6")
    }

    @Test func countsAndSendsOnceADay() async {
        let (queue, file) = queue()
        await queue.add(record, day: "2026-12-26")
        await queue.add(record, day: "2026-12-27")
        #expect(await ErrorReportQueue(file: file).pending == [ErrorReport(day: "2026-12-26", count: 2, record: record)])
        await queue.send(today: "2026-12-27") { _ in .later }
        #expect(await queue.pending.count == 1)
        await queue.send(today: "2026-12-27") { _ in .taken }
        #expect(await queue.pending.isEmpty)
        #expect(await queue.sent.count == 1)
        await queue.add(record, day: "2026-12-27")
        await queue.send(today: "2026-12-27") { _ in Issue.record("sent twice on a day"); return .taken }
        await queue.send(today: "2026-12-28") { _ in .refused }
        #expect(await queue.pending.isEmpty)
        #expect(await queue.sent.count == 1)
    }

    @Test func onlyOfficialServers() {
        #expect(ErrorReport.isOfficial(URL(string: "https://duolo.io/")!))
        #expect(!ErrorReport.isOfficial(URL(string: "https://duolo.example.com")!))
    }
}

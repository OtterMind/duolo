import Foundation

/// An error as it goes to Duolo's developers (docs/error-reporting.md, samples in mobile/contract/reports.json): what
/// failed and where in the app, nothing of the user's.
public struct ErrorReport: Codable, Hashable, Sendable {
    public struct Frame: Codable, Hashable, Sendable {
        public var module: String?
        /// From where the module is loaded.
        public var offset: UInt64?

        public init(module: String?, offset: UInt64?) {
            self.module = module
            self.offset = offset
        }
    }

    public struct Record: Codable, Hashable, Sendable {
        public let version, os, arch, program, kind, exception: String
        public let frames: [Frame]

        /// A crash of this app.
        public init(version: String, arch: String, exception: String, frames: [Frame]) {
            self.version = version
            os = "ios"
            self.arch = arch
            program = "phone"
            kind = "native"
            self.exception = exception
            self.frames = frames
        }
    }

    public let day: String
    public var count: Int
    public let record: Record

    /// Servers run by Duolo's developers: with another one, nothing is sent.
    public static let officialServers = ["https://duolo.ottermind.cn", "https://duo.ottermind.cn", "https://duolo.io"]

    public static func isOfficial(_ server: URL) -> Bool {
        officialServers.contains(server.absoluteString.trimmingCharacters(in: ["/"]))
    }

    /// The calendar day `date` is on in UTC.
    public static func day(_ date: Date) -> String {
        String(date.ISO8601Format().prefix(10))
    }

    private static let signals = [4: "SIGILL", 5: "SIGTRAP", 6: "SIGABRT", 8: "SIGFPE", 9: "SIGKILL", 10: "SIGBUS", 11: "SIGSEGV"]
    private static let maxFrames = 64

    /// A crash as the system describes it (MetricKit): `callStacks` is its `MXCallStackTree` as JSON.
    public static func crash(version: String, arch: String, signal: Int?, exceptionType: Int?, callStacks: Data) -> Record {
        struct Tree: Decodable { let callStacks: [Stack] }
        struct Stack: Decodable { let threadAttributed: Bool?; let callStackRootFrames: [Node]? }
        struct Node: Decodable { let binaryName: String?; let offsetIntoBinaryTextSegment: UInt64?; let subFrames: [Node]? }

        let stacks = (try? JSONDecoder().decode(Tree.self, from: callStacks))?.callStacks ?? []
        // The thread that crashed.
        var node = (stacks.first { $0.threadAttributed == true } ?? stacks.first)?.callStackRootFrames?.first
        var frames: [Frame] = []
        while let at = node, frames.count < maxFrames {
            frames.append(Frame(module: at.binaryName, offset: at.offsetIntoBinaryTextSegment))
            node = at.subFrames?.first
        }
        let exception = signal.map { signals[$0] ?? "signal \($0)" } ?? exceptionType.map { "exception \($0)" } ?? "unknown"
        return Record(version: version, arch: arch, exception: exception, frames: frames)
    }
}

/// The errors waiting on this phone to be sent and the ones sent, in a file. Sends at most once a day.
public actor ErrorReportQueue {
    public enum Answer: Sendable { case taken, refused, later }

    private struct Saved: Codable {
        var pending: [ErrorReport] = []
        var sent: [ErrorReport] = []
        var sentOn: String?
    }

    /// What one request takes, and what is kept of each.
    private static let most = 20

    private let file: URL
    private var saved: Saved

    public init(file: URL) {
        self.file = file
        saved = (try? JSONDecoder().decode(Saved.self, from: Data(contentsOf: file))) ?? Saved()
    }

    public var pending: [ErrorReport] { saved.pending }
    /// Latest first.
    public var sent: [ErrorReport] { saved.sent }

    public func add(_ record: ErrorReport.Record, day: String) {
        if let same = saved.pending.firstIndex(where: { $0.record == record }) {
            saved.pending[same].count += 1
        } else if saved.pending.count < Self.most {
            saved.pending.append(ErrorReport(day: day, count: 1, record: record))
        }
        save()
    }

    public func send(today: String, post: @Sendable ([ErrorReport]) async -> Answer) async {
        let due = saved.pending
        guard !due.isEmpty, saved.sentOn != today else { return }
        // Before asking: another call meanwhile finds it done.
        let before = saved.sentOn
        saved.sentOn = today
        switch await post(due) {
        case .taken: saved.sent = Array((due.reversed() + saved.sent).prefix(Self.most))
        case .refused: break
        case .later:
            saved.sentOn = before
            return
        }
        saved.pending.removeAll(where: due.contains)
        save()
    }

    public func clear() {
        saved.pending = []
        save()
    }

    private func save() {
        try? FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? JSONEncoder().encode(saved).write(to: file, options: .atomic)
    }
}

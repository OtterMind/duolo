import Foundation

/// 配对过的一台电脑。令牌和密钥在钥匙串里（`SecretStore`），不在数据库里。
public struct Computer: Hashable, Sendable, Identifiable {
    public let id: String
    public var name: String
    public var platform: String
    public let server: URL
    /// 这台手机在服务器上的设备编号。
    public let deviceId: String
    public let desktopKey: Data

    public init(id: String, name: String, platform: String, server: URL, deviceId: String, desktopKey: Data) {
        self.id = id
        self.name = name
        self.platform = platform
        self.server = server
        self.deviceId = deviceId
        self.desktopKey = desktopKey
    }
}

/// 还没有结果的命令，或者没成功的。成功的就删掉了。
public struct OutboxItem: Hashable, Sendable, Identifiable {
    public enum State: String, Sendable { case queued, sent, failed }

    public let id: String
    public let command: Command
    public let at: Int64
    public var state: State
    public var error: String?
}

extension OutboxItem {
    /// Past this long a message waiting for the computer also says the network is slow.
    static let slowAfter: Int64 = 15_000

    /// What it says while not answered (mobile/contract/behavior.json `outboxStatus`): locale keys, joined with " · ".
    public func status(computerOnline: Bool, now: Int64) -> [String] {
        guard computerOnline else { return ["mobile.pending"] }
        let first = state == .queued ? "mobile.sending" : "mobile.awaitingComputer"
        return now - at > Self.slowAfter ? [first, "mobile.slowNetwork"] : [first]
    }
}

/// The findings a window left out, read for a review's round and their version.
public struct ReadFindings: Hashable, Sendable {
    public let round: Int
    public let v: String
}

/// What the phone keeps. Writes go one at a time, each in a transaction: all of it or none. Reads go on a connection of
/// their own and don't wait behind writes (WAL lets them run side by side, docs/design/realtime-sync.md, D2).
public final class LocalStore: @unchecked Sendable {
    private let queue = DispatchQueue(label: "duolo.store")
    private let db: Database
    /// The connection reads go on; the same one in memory, where a second connection would be another database.
    private let reader: Database
    private let readQueue: DispatchQueue
    /// The tasks each computer's stored overview has, to clean up after only when they change. Used on `queue`.
    private var kept: [String: Set<Int64>] = [:]
    /// How many times each task's events were replaced from the start, by "computer/task" (`restarts`); under `countLock`.
    private var restartCounts: [String: Int64] = [:]
    private let countLock = NSLock()

    public init(path: String?) throws {
        db = try Database(path: path)
        reader = try path.map { try Database(path: $0) } ?? db
        readQueue = path == nil ? queue : DispatchQueue(label: "duolo.store.read")
        try migrate()
    }

    /// 数据库的版本只往上加，每一步都能从上一步升级。
    private func migrate() throws {
        let steps: [[String]] = [
            [
                """
                create table computer (
                  id text primary key, name text not null, platform text not null, server text not null,
                  device_id text not null, desktop_key text not null, added_at integer not null)
                """,
                """
                create table overview (
                  computer text primary key references computer(id) on delete cascade, rev integer not null, json text not null)
                """,
                """
                create table event (
                  computer text not null references computer(id) on delete cascade,
                  task integer not null, seq integer not null, json text not null, primary key (computer, task, seq))
                """,
                """
                create table review (
                  computer text not null references computer(id) on delete cascade,
                  task integer not null, finished_at integer not null, output text not null, primary key (computer, task))
                """,
                """
                create table outbox (
                  id text primary key, computer text not null references computer(id) on delete cascade,
                  json text not null, at integer not null, state text not null, error text)
                """,
            ],
            [
                // Earlier rounds of a task's review, asked for once; `json` is null when the computer no longer kept it.
                """
                create table review_round (
                  computer text not null references computer(id) on delete cascade,
                  task integer not null, round integer not null, json text, output text not null, primary key (computer, task, round))
                """
            ],
            [
                // Tasks read in pages, left out of the overview's window (docs/design/overview-size.md).
                """
                create table older_task (
                  computer text not null references computer(id) on delete cascade,
                  task integer not null, json text not null, primary key (computer, task))
                """,
                // A window's review findings, read for the version `v` they were asked for (`findingsVersion`).
                """
                create table review_full (
                  computer text not null references computer(id) on delete cascade,
                  task integer not null, v text not null, json text not null, primary key (computer, task))
                """,
            ],
        ]
        for (i, statements) in steps.enumerated() where db.version <= Int64(i) {
            try db.transaction {
                for sql in statements { try db.run(sql) }
                try db.run("pragma user_version = \(i + 1)")
            }
        }
    }

    private func sync<T>(_ body: () throws -> T) rethrows -> T { try queue.sync(execute: body) }

    private func read<T>(_ body: (Database) throws -> T) rethrows -> T { try readQueue.sync { try body(reader) } }

    // MARK: 电脑

    public func computers() throws -> [Computer] {
        try read { db in
            try db.query("select id, name, platform, server, device_id, desktop_key from computer order by added_at, id") { r in
                Computer(
                    id: r.text(0), name: r.text(1), platform: r.text(2), server: URL(string: r.text(3)) ?? URL(filePath: "/"),
                    deviceId: r.text(4), desktopKey: Data(base64Encoded: r.text(5)) ?? Data())
            }
        }
    }

    /// 加一台电脑。重新配对同一台时换成新的，以前的任务缓存留着，没送出的命令作废（旧设备已经失效）。
    public func add(_ c: Computer, now: Int64) throws {
        try sync {
            try db.transaction {
                try db.run("delete from outbox where computer = ?", .text(c.id))
                try db.run(
                    """
                    insert into computer (id, name, platform, server, device_id, desktop_key, added_at) values (?, ?, ?, ?, ?, ?, ?)
                    on conflict (id) do update set name = excluded.name, platform = excluded.platform, server = excluded.server,
                      device_id = excluded.device_id, desktop_key = excluded.desktop_key
                    """,
                    .text(c.id), .text(c.name), .text(c.platform), .text(c.server.absoluteString), .text(c.deviceId),
                    .text(c.desktopKey.base64EncodedString()), .int(now))
            }
        }
    }

    public func rename(_ computer: String, to name: String) throws {
        try sync { try db.run("update computer set name = ? where id = ?", .text(name), .text(computer)) }
    }

    public func remove(_ computer: String) throws {
        try sync { try db.run("delete from computer where id = ?", .text(computer)) }
    }

    // MARK: 总览

    private func storedRevision(_ computer: String, in db: Database) throws -> Int64? {
        try db.query("select rev from overview where computer = ?", .text(computer)) { $0.int(0) }.first
    }

    func overviewRevision(_ computer: String) throws -> Int64? { try read { try storedRevision(computer, in: $0) } }

    /// The overview as the list shows it: in a window, with the older tasks read in pages after it and the findings read
    /// for its reviews filled in.
    public func overview(_ computer: String) throws -> Overview? {
        try read { db in
            let decoder = JSONDecoder()
            guard
                var overview = try db.query("select json from overview where computer = ?", .text(computer)) { $0.text(0) }.first
                    .flatMap({ try? decoder.decode(Overview.self, from: Data($0.utf8)) })
            else { return nil }
            guard overview.older != nil else { return overview }
            let shown = Set(overview.tasks.map(\.id))
            let older = try db.query("select json from older_task where computer = ?", .text(computer)) { $0.text(0) }
            overview.tasks += older.compactMap { try? decoder.decode(TaskOverview.self, from: Data($0.utf8)) }.filter { !shown.contains($0.id) }
            let full = try db.query("select task, json from review_full where computer = ?", .text(computer)) { ($0.int(0), $0.text(1)) }
            let kept = Dictionary(
                full.compactMap { task, json in (try? decoder.decode(ReviewOverview.self, from: Data(json.utf8))).map { (task, $0) } },
                uniquingKeysWith: { a, _ in a })
            // The round's findings, even when some changed since (read again meanwhile): shown as they were till then.
            for i in overview.tasks.indices {
                guard let review = overview.tasks[i].review, review.findingsLeftOut, let read = kept[overview.tasks[i].id],
                    read.round == review.round
                else { continue }
                overview.tasks[i].review?.findings = read.findings
            }
            return overview
        }
    }

    /// The tasks in the window this phone has and their versions, for `PhoneMessage.sync`; none outside a window.
    public func windowRows(_ computer: String) throws -> [RowVersion] {
        try read { db in
            guard
                let overview = try db.query("select json from overview where computer = ?", .text(computer)) { $0.text(0) }.first
                    .flatMap({ try? JSONDecoder().decode(Overview.self, from: Data($0.utf8)) }),
                overview.older != nil
            else { return [] }
            return overview.tasks.filter { !$0.v.isEmpty }.map { RowVersion(id: $0.id, v: $0.v) }
        }
    }

    /// The tasks kept outside the window and their versions, the latest first and `limit` at most, for
    /// `PhoneMessage.sync`: the computer patches them by it (docs/design/push-pacing.md, P5).
    public func olderRows(_ computer: String, limit: Int = 2048) throws -> [RowVersion] {
        struct Head: Decodable {
            var id: Int64
            var v: String?
            var updatedAt: Int64?
        }
        return try read { db in
            let decoder = JSONDecoder()
            let rows = try db.query("select json from older_task where computer = ?", .text(computer)) { $0.text(0) }
            return rows.compactMap { try? decoder.decode(Head.self, from: Data($0.utf8)) }
                .filter { !($0.v ?? "").isEmpty }
                .sorted { ($0.updatedAt ?? 0, $0.id) > ($1.updatedAt ?? 0, $1.id) }
                .prefix(limit)
                .map { RowVersion(id: $0.id, v: $0.v ?? "") }
        }
    }

    /// Keeps tasks read in a page (older than the window).
    public func saveOlder(_ tasks: [TaskOverview], for computer: String) throws {
        let rows = try tasks.map { ($0.id, try Self.encode($0)) }
        try sync {
            try db.transaction {
                for (task, json) in rows {
                    try db.run("insert or replace into older_task (computer, task, json) values (?, ?, ?)", .text(computer), .int(task), .text(json))
                }
            }
        }
    }

    /// Drops the tasks read in pages: a whole window came, and the pages are read again from its end.
    public func clearOlder(for computer: String) throws {
        try sync { try db.run("delete from older_task where computer = ?", .text(computer)) }
    }

    /// Keeps a review's findings, read for their version `v` (a window left them out).
    public func saveFullReview(_ review: ReviewOverview, v: String, task: Int64, for computer: String) throws {
        let json = try Self.encode(review)
        try sync {
            try db.run(
                "insert or replace into review_full (computer, task, v, json) values (?, ?, ?, ?)", .text(computer), .int(task), .text(v),
                .text(json))
        }
    }

    /// The round and version each task's findings were read for (two rounds may find the same).
    public func fullReviewVersions(_ computer: String) throws -> [Int64: ReadFindings] {
        try read { db in
            let decoder = JSONDecoder()
            let rows = try db.query("select task, v, json from review_full where computer = ?", .text(computer)) {
                ($0.int(0), $0.text(1), $0.text(2))
            }
            return Dictionary(
                rows.compactMap { task, v, json in
                    (try? decoder.decode(ReviewOverview.self, from: Data(json.utf8))).map { (task, ReadFindings(round: $0.round, v: v)) }
                },
                uniquingKeysWith: { a, _ in a })
        }
    }

    /// Drops what is kept of tasks gone from the computer.
    public func forget(_ tasks: [Int64], for computer: String) throws {
        guard !tasks.isEmpty else { return }
        let list = tasks.map(String.init).joined(separator: ",")
        try sync {
            try db.transaction {
                for table in ["event", "review", "review_round", "older_task", "review_full"] {
                    try db.run("delete from \(table) where computer = ? and task in (\(list))", .text(computer))
                }
            }
        }
    }

    /// 换成新的总览；比现有的旧就不动，返回 false。已经没有的任务，它的事件一起清掉。
    public func save(_ overview: Overview, for computer: String) throws -> Bool {
        let json = try Self.encode(overview)
        return try sync {
            try db.transaction {
                let current = try storedRevision(computer, in: db)
                if let current, current >= overview.rev { return false }
                try replace(overview, json: json, for: computer)
                return true
            }
        }
    }

    public enum Patched: Equatable, Sendable {
        case applied
        /// The phone has this one or a newer one already.
        case stale
        /// The phone's overview isn't the patch's base (it has `rev`, nil for none): the whole one is needed.
        case missing(rev: Int64?)
    }

    /// Applies what changed in the overview, when the stored one is what it changed from.
    public func apply(_ patch: OverviewPatch, for computer: String) throws -> Patched {
        try sync {
            try db.transaction {
                let stored = try db.query("select rev, json from overview where computer = ?", .text(computer)) { ($0.int(0), $0.text(1)) }.first
                guard let (rev, json) = stored else { return .missing(rev: nil) }
                if rev >= patch.rev { return .stale }
                if rev != patch.base { return .missing(rev: rev) }
                let decoder = JSONDecoder()
                let base = try decoder.decode(JSONValue.self, from: Data(json.utf8))
                let overview = try decoder.decode(Overview.self, from: JSONEncoder().encode(patch.apply(to: base)))
                // A task that only left the window stays in the list as a page's row, as last sent: the pages read go
                // on from older ones, and would never bring it back.
                let left = Set(patch.removed).subtracting(patch.deleted)
                if overview.older != nil, !left.isEmpty {
                    for task in try decoder.decode(Overview.self, from: Data(json.utf8)).tasks where left.contains(task.id) {
                        try db.run(
                            "insert or replace into older_task (computer, task, json) values (?, ?, ?)", .text(computer), .int(task.id),
                            .text(try Self.encode(task)))
                    }
                }
                // Tasks outside the window that changed: in place of the rows read in pages, the others left out.
                for task in patch.olderTasks {
                    try db.run(
                        "update older_task set json = ? where computer = ? and task = ?", .text(try Self.encode(task)), .text(computer),
                        .int(task.id))
                }
                try replace(overview, json: try Self.encode(overview), for: computer)
                return .applied
            }
        }
    }

    /// Stores `overview` in place of the one there, inside a transaction on `queue`.
    private func replace(_ overview: Overview, json: String, for computer: String) throws {
        try db.run("insert or replace into overview (computer, rev, json) values (?, ?, ?)", .text(computer), .int(overview.rev), .text(json))
        // Most overviews have the same tasks as the one before: nothing to clean up after. A window's tasks aren't all
        // there are: what is kept of the others goes only when the computer says they are gone (`forget`).
        let tasks = Set(overview.tasks.map(\.id))
        if kept[computer] != tasks, overview.older == nil {
            let keep = tasks.map(String.init).joined(separator: ",")
            for table in ["event", "review", "review_round"] {
                try db.run("delete from \(table) where computer = ? and task not in (\(keep))", .text(computer))
            }
        }
        kept[computer] = tasks
    }

    // MARK: 事件

    public enum Append: Equatable, Sendable {
        /// 接上了；`more` 为真时电脑上还有后面的。
        case applied(more: Bool)
        /// 中间缺了，要从 `after` 之后重新要。
        case gap(after: Int64)
    }

    public func lastSeq(_ computer: String, _ task: Int64) throws -> Int64 {
        try read { try Self.lastSeq(computer, task, in: $0) }
    }

    private static func lastSeq(_ computer: String, _ task: Int64, in db: Database) throws -> Int64 {
        try db.query("select coalesce(max(seq), 0) from event where computer = ? and task = ?", .text(computer), .int(task)) { $0.int(0) }.first ?? 0
    }

    /// 存事件。只接连续的；电脑上最后的编号比手机上的还小，说明那边重来过，手机上的作废。
    public func append(_ events: [TaskEvent], task: Int64, latest: Int64, for computer: String) throws -> Append {
        let rows = try events.sorted { $0.seq < $1.seq }.map { ($0.seq, try Self.encode($0)) }
        return try sync {
            try db.transaction {
                var last = try Self.lastSeq(computer, task, in: db)
                // Less than what is kept: the task's log started over on the computer. (A fetch's answer read before events
                // pushed since says as much as they do: the computer sees to it, `Link::send_fetched`.)
                if latest < last {
                    try db.run("delete from event where computer = ? and task = ?", .text(computer), .int(task))
                    countLock.withLock { restartCounts["\(computer)/\(task)", default: 0] += 1 }
                    last = 0
                    if rows.first?.0 != 1 { return .gap(after: 0) }
                }
                if last > 0, let first = rows.first(where: { $0.0 > last })?.0, first != last + 1 { return .gap(after: last) }
                for (seq, json) in rows where seq > last {
                    if last > 0, seq != last + 1 { return .gap(after: last) }
                    try db.run(
                        "insert or ignore into event (computer, task, seq, json) values (?, ?, ?, ?)", .text(computer), .int(task), .int(seq), .text(json))
                    last = seq
                }
                return .applied(more: last < latest)
            }
        }
    }

    /// A task's stored events, or only those after `after`.
    public func events(_ computer: String, _ task: Int64, after: Int64 = 0) throws -> [TaskEvent] {
        let rows = try read { db in
            try db.query(
                "select json from event where computer = ? and task = ? and seq > ? order by seq", .text(computer), .int(task), .int(after)
            ) { $0.text(0) }
        }
        let decoder = JSONDecoder()
        return rows.compactMap { try? decoder.decode(TaskEvent.self, from: Data($0.utf8)) }
    }

    /// The first and last of a task's stored events; nil when it has none. Two lookups on the key, not a scan.
    public func eventRange(_ computer: String, _ task: Int64) throws -> ClosedRange<Int64>? {
        try read { db in
            func end(_ order: String) throws -> Int64? {
                try db.query(
                    "select seq from event where computer = ? and task = ? order by seq \(order) limit 1", .text(computer), .int(task)
                ) { $0.int(0) }.first
            }
            guard let first = try end("asc") else { return nil }
            return first...(try end("desc") ?? first)
        }
    }

    /// Changes each time a task's events are replaced from the start (its log started over on the computer): what was
    /// read of it before no longer holds, even where the seqs are the same (`LiveTimeline`).
    public func restarts(_ computer: String, _ task: Int64) -> Int64 {
        countLock.withLock { restartCounts["\(computer)/\(task)"] ?? 0 }
    }

    // MARK: 审阅全文

    public func saveReview(_ output: String, finishedAt: Int64, task: Int64, for computer: String) throws {
        try sync {
            try db.run(
                "insert or replace into review (computer, task, finished_at, output) values (?, ?, ?, ?)", .text(computer), .int(task),
                .int(finishedAt), .text(output))
        }
    }

    public func review(_ computer: String, _ task: Int64) throws -> (finishedAt: Int64, output: String)? {
        try read { db in
            try db.query("select finished_at, output from review where computer = ? and task = ?", .text(computer), .int(task)) {
                ($0.int(0), $0.text(1))
            }.first
        }
    }

    // MARK: Earlier review rounds

    public func saveReviewRound(_ review: ReviewOverview?, output: String, round: Int, task: Int64, for computer: String) throws {
        let json = try review.map(Self.encode)
        try sync {
            try db.run(
                "insert or replace into review_round (computer, task, round, json, output) values (?, ?, ?, ?, ?)", .text(computer),
                .int(task), .int(Int64(round)), json.map(Database.Value.text) ?? .null, .text(output))
        }
    }

    /// A round asked for before: `.some(nil)` when the computer no longer had it; nil when never asked.
    public func reviewRound(_ computer: String, _ task: Int64, _ round: Int) throws -> (review: ReviewOverview?, output: String)? {
        try read { db in
            try db.query(
                "select json, output from review_round where computer = ? and task = ? and round = ?", .text(computer), .int(task),
                .int(Int64(round))
            ) { row in
                (row.optionalText(0).flatMap { try? JSONDecoder().decode(ReviewOverview.self, from: Data($0.utf8)) }, row.text(1))
            }.first
        }
    }

    // MARK: 待发送

    public func enqueue(_ item: OutboxItem, for computer: String) throws {
        let json = try Self.encode(item.command)
        try sync {
            try db.run(
                "insert or replace into outbox (id, computer, json, at, state, error) values (?, ?, ?, ?, ?, ?)", .text(item.id),
                .text(computer), .text(json), .int(item.at), .text(item.state.rawValue), item.error.map { .text($0) } ?? .null)
        }
    }

    public func outbox(_ computer: String) throws -> [OutboxItem] {
        try read { db in
            // In the order queued: the row's own number orders those of the same millisecond.
            try db.query("select id, json, at, state, error from outbox where computer = ? order by at, rowid", .text(computer)) { r in
                (r.text(0), r.text(1), r.int(2), r.text(3), r.optionalText(4))
            }.compactMap { id, json, at, state, error in
                guard let command = try? JSONDecoder().decode(Command.self, from: Data(json.utf8)), let state = OutboxItem.State(rawValue: state)
                else { return nil }
                return OutboxItem(id: id, command: command, at: at, state: state, error: error)
            }
        }
    }

    public func mark(_ id: String, _ state: OutboxItem.State, error: String? = nil) throws {
        try sync {
            try db.run("update outbox set state = ?, error = ? where id = ?", .text(state.rawValue), error.map { .text($0) } ?? .null, .text(id))
        }
    }

    public func dequeue(_ id: String) throws {
        try sync { try db.run("delete from outbox where id = ?", .text(id)) }
    }

    private static func encode(_ value: some Encodable) throws -> String {
        String(decoding: try JSONEncoder().encode(value), as: UTF8.self)
    }
}

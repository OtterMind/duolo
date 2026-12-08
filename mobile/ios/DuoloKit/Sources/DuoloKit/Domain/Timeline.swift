import Foundation

/// 任务详情里的内容，由事件推导。规则和 Android 一致，样例在 mobile/contract/behavior.json。
public struct Timeline: Hashable, Sendable {
    public enum StepKind: String, Sendable { case read, edit, run, search, other }

    public struct Step: Hashable, Sendable {
        public let seq: Int64
        public let kind: StepKind
        public let tool: String
        public let target: String
    }

    public enum Item: Hashable, Sendable, Identifiable {
        case user(seq: Int64, text: String)
        case agent(seq: Int64, text: String)
        /// 两句话之间的工具调用合成一组。
        case steps([Step])
        case review(seq: Int64, reviewer: String, ok: Bool, verdict: String, issues: Int, summary: String)
        /// 换账号时上下文太大，开了新会话接着做。`current`：之后没再换过写代码的 Agent，还能改为接回原会话。
        case fresh(seq: Int64, tokens: Int64, window: Int64, current: Bool)

        public var id: Int64 {
            switch self {
            case .user(let seq, _), .agent(let seq, _), .review(let seq, _, _, _, _, _), .fresh(let seq, _, _, _): seq
            case .steps(let steps): steps.first?.seq ?? 0
            }
        }
    }

    /// The current conversation: what came after Duolo Bot last started over (`earlier` has the rest).
    public private(set) var items: [Item] = []
    /// Earlier conversations of Duolo Bot, oldest first; shown when asked for.
    public private(set) var earlier: [Item] = []
    /// 每段内容是什么时候的（段的编号 → Unix 毫秒）：调度 bot 的方案卡按时间插进对话。
    public private(set) var times: [Int64: Int64] = [:]
    /// The images sent with the user's messages (message's seq → images).
    public private(set) var images: [Int64: [MessageImage]] = [:]
    /// 最后一次工具调用；之后说过话就没有了。
    public private(set) var activity: Step?
    public private(set) var diff: DiffOverview?
    public private(set) var closed = false
    private var reviewer = ""

    public init(_ events: [TaskEvent] = []) {
        for event in events { add(event) }
    }

    public var steps: [Step] {
        items.flatMap { item -> [Step] in
            if case .steps(let steps) = item { return steps }
            return []
        }
    }

    public mutating func add(_ event: TaskEvent) {
        switch event.kind {
        case .message(let fromUser, let text):
            activity = nil
            items.append(fromUser ? .user(seq: event.seq, text: text) : .agent(seq: event.seq, text: text))
            times[event.seq] = event.at
            if fromUser, !event.images.isEmpty { images[event.seq] = event.images }
        case .tool(let name, let target):
            let step = Step(seq: event.seq, kind: Self.kind(of: name), tool: name, target: target)
            activity = step
            if case .steps(let steps) = items.last {
                items[items.count - 1] = .steps(steps + [step])
            } else {
                items.append(.steps([step]))
                times[event.seq] = event.at
            }
        case .reviewStarted(let name):
            reviewer = name
        case .reviewFinished(let ok, let verdict, let issues, let summary):
            items.append(.review(seq: event.seq, reviewer: reviewer, ok: ok, verdict: verdict, issues: issues, summary: summary))
            times[event.seq] = event.at
        case .diff(let stat):
            diff = stat
        case .writerChanged:
            settleFresh()
        case .freshSession(let tokens, let window):
            settleFresh()
            items.append(.fresh(seq: event.seq, tokens: tokens, window: window, current: true))
            times[event.seq] = event.at
        case .taskClosed:
            closed = true
        case .conversationStarted:
            earlier += items
            items = []
            activity = nil
        case .taskCreated, .taskRenamed, .status, .prompt, .unknown:
            break
        }
    }

    /// 又换了写代码的 Agent：之前开的新会话不再能改为接回原会话。
    private mutating func settleFresh() {
        for (i, item) in items.enumerated() {
            if case .fresh(let seq, let tokens, let window, true) = item {
                items[i] = .fresh(seq: seq, tokens: tokens, window: window, current: false)
            }
        }
    }

    static func kind(of tool: String) -> StepKind {
        switch tool.lowercased() {
        case "read", "notebookread", "view_image": .read
        case "edit", "multiedit", "write", "notebookedit", "apply_patch": .edit
        case "bash", "shell", "exec_command", "local_shell", "unified_exec": .run
        case "grep", "glob", "ls", "websearch", "webfetch", "web_search": .search
        default: .other
        }
    }

    /// 一组里读了、改了几个文件（同一个文件只算一次），运行了几次，其他几次。
    public struct Counts: Hashable, Sendable {
        public let read, edit, run, other: Int

        public init(_ steps: [Step]) {
            func files(_ kind: StepKind) -> Int { Set(steps.filter { $0.kind == kind }.map(\.target)).count }
            read = files(.read)
            edit = files(.edit)
            run = steps.filter { $0.kind == .run }.count
            other = steps.filter { $0.kind == .search || $0.kind == .other }.count
        }
    }
}

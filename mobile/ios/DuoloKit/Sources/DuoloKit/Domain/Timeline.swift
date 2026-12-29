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
        /// How the agent went on when its account couldn't: `note` is `switched`, `signedOut` (switched, as the sign-in
        /// expired), `back`, `failed`, `waiting` or `waitingSignedOut` (`resetsAt`: Unix ms, when known). A switch to a new session is said by `fresh`.
        case account(seq: Int64, note: String, resetsAt: Int64?)
        /// What Duolo told Duolo Bot on its own, back to back, with the bot's answers until the user spoke: one item,
        /// folded, so the conversation stays the user's (mobile/contract/behavior.json `timeline`).
        case notices(NoticeGroup)
        /// One of them, in its group's `items`.
        case notice(seq: Int64, text: String)
        /// Why the agent couldn't do the user's turn, in its own words.
        case error(seq: Int64, text: String)

        public var id: Int64 {
            switch self {
            case .user(let seq, _), .agent(let seq, _), .review(let seq, _, _, _, _, _), .fresh(let seq, _, _, _), .notice(let seq, _),
                .account(let seq, _, _), .error(let seq, _): seq
            case .steps(let steps): steps.first?.seq ?? 0
            case .notices(let group): group.seq
            }
        }
    }

    /// See `Item.notices`.
    public struct NoticeGroup: Hashable, Sendable {
        public var seq: Int64
        /// The notices (`Item.notice`) and the bot's answers to them (its messages and steps), in the order they came.
        public var items: [Item]

        /// The notices' texts, oldest first.
        public var notices: [String] {
            items.compactMap { item in
                if case .notice(_, let text) = item { return text }
                return nil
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
            if case .notices(let group) = item {
                return group.items.flatMap { reply -> [Step] in
                    if case .steps(let steps) = reply { return steps }
                    return []
                }
            }
            return []
        }
    }

    /// Where the bot's words and steps go: into the notice group that ends the conversation, while there is one.
    private mutating func place(_ change: (inout [Item]) -> Void) {
        if case .notices(var group) = items.last {
            change(&group.items)
            items[items.count - 1] = .notices(group)
        } else {
            change(&items)
        }
    }

    /// Adds a step to the steps that end `list`, or as new steps; whether they are new.
    private static func add(_ step: Step, to list: inout [Item]) -> Bool {
        if case .steps(let steps) = list.last {
            list[list.count - 1] = .steps(steps + [step])
            return false
        }
        list.append(.steps([step]))
        return true
    }

    public mutating func add(_ event: TaskEvent) {
        switch event.kind {
        case .message(let fromUser, let text):
            activity = nil
            // The user speaking ends the notices; the bot's words answer them.
            if fromUser { items.append(.user(seq: event.seq, text: text)) } else { place { $0.append(.agent(seq: event.seq, text: text)) } }
            times[event.seq] = event.at
            if fromUser, !event.images.isEmpty { images[event.seq] = event.images }
        case .tool(let name, let target):
            let step = Step(seq: event.seq, kind: Self.kind(of: name), tool: name, target: target)
            activity = step
            var new = false
            place { new = Self.add(step, to: &$0) }
            if new { times[event.seq] = event.at }
        case .notice(let text):
            if case .notices = items.last {
                place { $0.append(.notice(seq: event.seq, text: text)) }
            } else {
                items.append(.notices(NoticeGroup(seq: event.seq, items: [.notice(seq: event.seq, text: text)])))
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
        // A new session that started is said by `fresh`; one that didn't is said here.
        case .accountSwitched(let from, let to, let fresh, let resumed, let signedOut) where !fresh || !resumed:
            let note = !resumed ? "failed" : from == to ? "back" : signedOut ? "signedOut" : "switched"
            items.append(.account(seq: event.seq, note: note, resetsAt: nil))
            times[event.seq] = event.at
        case .agentError(let text):
            activity = nil
            // Some agents emit the same diagnostic as a reply and as the failed turn's error.
            if case .agent(let seq, let reply) = items.last, reply == text {
                items.removeLast()
                times.removeValue(forKey: seq)
            }
            items.append(.error(seq: event.seq, text: text))
            times[event.seq] = event.at
        case .noAccountLeft(let resetsAt, let signedOut):
            items.append(.account(seq: event.seq, note: signedOut ? "waitingSignedOut" : "waiting", resetsAt: resetsAt))
            times[event.seq] = event.at
        case .rewound(let to):
            activity = nil
            items = items.compactMap { item in
                switch item {
                case .user(let seq, _), .agent(let seq, _), .error(let seq, _): return seq < to ? item : nil
                case .steps(let steps):
                    let left = steps.filter { $0.seq < to }
                    return left.isEmpty ? nil : .steps(left)
                // What happened to the task itself stays.
                case .review, .fresh, .account, .notices, .notice: return item
                }
            }
        case .taskClosed:
            closed = true
        case .conversationStarted:
            earlier += items
            items = []
            activity = nil
        case .taskCreated, .taskRenamed, .status, .prompt, .accountSwitched, .unknown:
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

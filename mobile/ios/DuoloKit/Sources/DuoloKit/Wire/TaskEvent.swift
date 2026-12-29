import Foundation

/// 任务里发生的一件事，和 crates/duolo-core/src/event.rs 一致。
public struct TaskEvent: Codable, Hashable, Sendable {
    public var task: Int64
    /// 任务内从 1 开始连续递增。
    public var seq: Int64
    /// Unix 毫秒。
    public var at: Int64
    public var kind: Kind
    public struct PromptTransform: Codable, Hashable, Sendable {
        public let sent: String
        public let plugins: [String]
    }
    public let transform: PromptTransform?
    /// The images the user sent with a message.
    public let images: [MessageImage]

    public enum Kind: Hashable, Sendable {
        case taskCreated(title: String, branch: String)
        case taskRenamed(title: String, branch: String)
        case taskClosed
        case message(fromUser: Bool, text: String)
        case tool(name: String, target: String)
        case status(String)
        case prompt(question: String, detail: String, options: [String])
        case reviewStarted(reviewer: String)
        case reviewFinished(ok: Bool, verdict: String, issues: Int, summary: String)
        case diff(DiffOverview)
        /// 换了写代码的 Agent（或者接回了换账号前的会话）。
        case writerChanged
        /// 换账号时上下文太大，开了新会话接着做：原来会话的上下文和模型窗口（token）。
        case freshSession(tokens: Int64, window: Int64)
        /// An account ran out and the agent went on with `to` (tokens, `""` is the default account); `from == to` when it
        /// waited for that account's usage. `fresh`: in a new session. `resumed`: false when it couldn't start.
        /// `signedOut`: `from` didn't run out, its sign-in expired.
        case accountSwitched(from: String, to: String, fresh: Bool, resumed: Bool, signedOut: Bool)
        /// Every account ran out: it waits for usage and goes on by itself. `resetsAt`: Unix ms, when known.
        /// `signedOut`: the sign-in of the one it used expired, the others ran out.
        case noAccountLeft(resetsAt: Int64?, signedOut: Bool)
        /// Duolo Bot started over in a new conversation: what came before is an earlier one.
        case conversationStarted
        /// Something Duolo told Duolo Bot on its own (a task stopped, a summary, a patrol), not the user.
        case notice(text: String)
        /// The agent couldn't do the user's turn, in its own words (a missing API key, a refused request).
        case agentError(text: String)
        /// The chat went back to before the event `to`: what was said and done from there on is undone.
        case rewound(to: Int64)
        /// 更新版本的电脑发来的、这个版本还不认识的事件，或者字段对不上的。
        case unknown
    }

    /// 收到时的原样。保存的是它，所以升级之后能重新读出以前不认识的事件。
    public let raw: JSONValue

    private enum Keys: String, CodingKey {
        case task, seq, at, type, title, branch, speaker, text, tool, target, status, question, detail, options
        case transform, reviewer, ok, verdict, issues, summary, files, insertions, deletions, tokens, window, images
        case from, to, fresh, resumed
        case resetsAt = "resets_at"
        case signedOut = "signed_out"
    }

    public init(from decoder: Decoder) throws {
        raw = try JSONValue(from: decoder)
        let c = try decoder.container(keyedBy: Keys.self)
        task = try c.decode(Int64.self, forKey: .task)
        seq = try c.decode(Int64.self, forKey: .seq)
        at = try c.value(.at, or: 0)
        transform = try? c.decode(PromptTransform.self, forKey: .transform)
        images = (try? c.decode([MessageImage].self, forKey: .images)) ?? []
        kind = (try? Self.kind(c)) ?? .unknown
    }

    public func encode(to encoder: Encoder) throws {
        try raw.encode(to: encoder)
    }

    private static func kind(_ c: KeyedDecodingContainer<Keys>) throws -> Kind {
        func text(_ key: Keys) throws -> String { try c.decode(String.self, forKey: key) }
        switch try text(.type) {
        case "task_created": return .taskCreated(title: try text(.title), branch: try text(.branch))
        case "task_renamed": return .taskRenamed(title: try text(.title), branch: try text(.branch))
        case "task_closed": return .taskClosed
        case "conversation_started": return .conversationStarted
        case "notice": return .notice(text: try text(.text))
        case "rewound": return .rewound(to: try c.decode(Int64.self, forKey: .to))
        case "agent_error": return .agentError(text: try text(.text))
        case "message": return .message(fromUser: try text(.speaker) == "user", text: try text(.text))
        case "tool": return .tool(name: try text(.tool), target: try text(.target))
        case "status": return .status(try text(.status))
        case "prompt":
            return .prompt(question: try text(.question), detail: try text(.detail), options: try c.decode([String].self, forKey: .options))
        case "review_started": return .reviewStarted(reviewer: try text(.reviewer))
        case "writer_changed": return .writerChanged
        case "fresh_session":
            return .freshSession(tokens: try c.decode(Int64.self, forKey: .tokens), window: try c.decode(Int64.self, forKey: .window))
        case "account_switched":
            return .accountSwitched(
                from: try text(.from), to: try text(.to), fresh: try c.decodeIfPresent(Bool.self, forKey: .fresh) ?? false,
                resumed: try c.decodeIfPresent(Bool.self, forKey: .resumed) ?? true,
                signedOut: try c.decodeIfPresent(Bool.self, forKey: .signedOut) ?? false)
        case "no_account_left":
            return .noAccountLeft(
                resetsAt: try c.decodeIfPresent(Int64.self, forKey: .resetsAt),
                signedOut: try c.decodeIfPresent(Bool.self, forKey: .signedOut) ?? false)
        case "review_finished":
            return .reviewFinished(
                ok: try c.decode(Bool.self, forKey: .ok), verdict: try text(.verdict),
                issues: try c.decode(Int.self, forKey: .issues), summary: try text(.summary))
        case "diff":
            return .diff(DiffOverview(
                files: try c.decode(Int.self, forKey: .files), insertions: try c.decode(Int.self, forKey: .insertions),
                deletions: try c.decode(Int.self, forKey: .deletions)))
        default: return .unknown
        }
    }
}

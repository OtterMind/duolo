import Foundation

/// 调度 bot 的方案进度，规则和电脑一样（mobile/contract/behavior.json 的 plans）：批准后每个建好的任务一行，
/// Reviewed counts as done, tasks needing no review count once written, closed ones count as archived; actions count once they have an outcome (done, failed), skipped ones don't;
/// cancelled and fully done plans go under "Done" in the request history.
public struct PlanProgress: Sendable {
    /// 方案里一个建好的任务；`task` 为空时已经关闭。
    public struct Row: Identifiable, Sendable {
        public var id: Int64
        public var title: String
        public var task: TaskOverview?
        public var review: Bool
        public var done: Bool
        /// The task's state code; `closed` for one closed.
        public var state: String
        /// How many issues its review found, for `issues`.
        public var issues: Int
    }

    public enum Group: String, Sendable { case active, done }

    public var rows: [Row]
    /// Finished task rows and actions with an outcome.
    public var done: Int
    /// Task rows plus actions not skipped.
    public var total: Int
    public var finished: Bool
    public var group: Group

    /// `states`: those of tasks not among `tasks` that the computer told of with the plan history (they didn't fit its
    /// page); a task in neither is closed.
    public init(_ plan: PlanOverview, tasks: [TaskOverview], states: [Int64: PlanTaskState] = [:]) {
        rows = plan.items.compactMap { item in
            guard let id = item.created else { return nil }
            let task = tasks.first { $0.id == id }
            let state = task?.state ?? states[id]?.state ?? "closed"
            let issues = task.map { $0.review?.issues ?? 0 } ?? states[id]?.issues ?? 0
            let done = ["closed", "passed", "reviewed"].contains(state) || (!item.review && ["written", "ended"].contains(state))
            return Row(id: id, title: item.title, task: task, review: item.review, done: done, state: state, issues: issues)
        }
        let actions = plan.actions.filter { $0.status != "skipped" }
        done = rows.filter(\.done).count + actions.filter { $0.status != nil }.count
        total = rows.count + actions.count
        finished = plan.status == "approved" && total > 0 && done == total
        group = plan.status == "discarded" || finished ? .done : .active
    }
}

/// A task's state as the plan history told of it, having no room for its row: the code, and how many issues for
/// `issues`.
public struct PlanTaskState: Hashable, Sendable {
    public var state: String
    public var issues: Int

    public init(_ state: String, issues: Int = 0) {
        self.state = state
        self.issues = issues
    }
}

/// One thing waiting for you in Duolo Bot (the entry above its input): a plan to approve, a task the bot dispatched that
/// waits for your choice, or a review of such a task waiting for your decision. The same rule as the computer's
/// (mobile/contract/behavior.json, `pending`).
public enum Pending: Identifiable, Sendable {
    case plan(PlanOverview)
    case ask(BotAskOverview)
    case choice(TaskOverview)
    case review(TaskOverview)

    public var id: String {
        switch self {
        case .plan(let plan): "plan-\(plan.id)"
        case .ask(let ask): "ask-\(ask.at)"
        case .choice(let task): "choice-\(task.id)"
        case .review(let task): "review-\(task.id)"
        }
    }

    /// What waits for you: plans (oldest first), the bot's question, then tasks waiting for you (a choice it can read, or
    /// only its screen to answer from), then reviews waiting for a decision, both in the order of `tasks`. Tasks count whether
    /// the bot dispatched them or you made them; `tasks` leaves out Duolo Bot's own. The computer counts the app icon by the
    /// same rule (`duolo_core::pending::count`).
    public static func items(plans: [PlanOverview], tasks: [TaskOverview], ask: BotAskOverview? = nil) -> [Pending] {
        let proposed = plans.filter { $0.status == "proposed" && !$0.direct }.sorted { $0.createdAt < $1.createdAt }
        let waiting = tasks.filter { $0.state == "needs_you" }
        let deciding = tasks.filter { task in
            task.state != "needs_you" && (task.review?.unlookedCount ?? 0) > 0
        }
        return proposed.map(Pending.plan) + (ask.map { [Pending.ask($0)] } ?? []) + waiting.map(Pending.choice) + deciding.map(Pending.review)
    }
}

/// Duolo Bot asks you to pick one of a few options with a last line `> option | option` (contract `botAsk`). The computer
/// parses it into the overview's `botAsk`; the chat only drops that line.
public enum BotAsk {
    public static func shown(_ text: String) -> String {
        let trimmed = text.replacingOccurrences(of: "\\s+$", with: "", options: .regularExpression)
        let start = trimmed.lastIndex(of: "\n").map { trimmed.index(after: $0) } ?? trimmed.startIndex
        let line = trimmed[start...].trimmingCharacters(in: .whitespaces)
        guard line.hasPrefix(">") else { return text }
        let options = line.dropFirst().split(separator: "|", omittingEmptySubsequences: false).map { $0.trimmingCharacters(in: .whitespaces) }
        let fits = (2...4).contains(options.count) && options.allSatisfy { !$0.isEmpty && $0.count <= 40 }
        guard fits else { return text }
        return String(trimmed[..<start]).replacingOccurrences(of: "\\s+$", with: "", options: .regularExpression)
    }
}

/// What Duolo Bot greets you with before the first message, by the phone's local hour (contract `greeting`).
public enum BotGreeting {
    public static func key(hour: Int) -> String {
        switch hour {
        case 5...11: "bot.greetMorning"
        case 12...17: "bot.greetAfternoon"
        default: "bot.greetEvening"
        }
    }
}

extension BotHomeOverview {
    /// The shortcuts (`quick` names entries by id), in the computer's order: the things to say above the input of an empty chat.
    public var shortcuts: [BotEntryOverview] {
        let entries = groups.flatMap(\.entries)
        return quick.compactMap { id in entries.first { $0.id == id } }
    }
}

/// The phone icon for one of Duolo Bot's capabilities: the computer names icons from the shared set, the phone carries a
/// small Octicons set (mobile/contract/behavior.json, `botIcons`).
public enum BotIcon {
    static let map: [String: String] = [
        "activity": "sync", "bell": "alert", "book-open": "repo", "bug": "issue-opened", "check": "check", "clock": "clock",
        "cloud": "browser", "code": "repo", "database": "repo", "external-link": "link", "eye": "eye", "file-diff": "pencil",
        "folder": "file-directory", "git-branch": "git-merge", "git-pull-request": "git-merge", "globe": "browser", "link": "link",
        "list-checks": "check-circle", "message-square": "ask", "refresh-cw": "sync", "search": "search", "send": "arrow-up",
        "upload": "arrow-up", "rocket": "arrow-up", "server": "device-desktop", "terminal": "device-desktop", "settings": "gear",
        "wrench": "gear", "sparkles": "dependabot", "zap": "dependabot", "x": "x",
    ]

    public static func phone(_ name: String) -> String { map[name] ?? "gear" }
}

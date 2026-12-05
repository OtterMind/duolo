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
        /// 任务的状态码，关闭了的是 `closed`。
        public var state: String { task?.state ?? "closed" }
    }

    public enum Group: String, Sendable { case active, done }

    public var rows: [Row]
    /// Finished task rows and actions with an outcome.
    public var done: Int
    /// Task rows plus actions not skipped.
    public var total: Int
    public var finished: Bool
    public var group: Group

    public init(_ plan: PlanOverview, tasks: [TaskOverview]) {
        rows = plan.items.compactMap { item in
            guard let id = item.created else { return nil }
            let task = tasks.first { $0.id == id }
            let state = task?.state ?? "closed"
            let done = ["closed", "passed", "reviewed"].contains(state) || (!item.review && ["written", "ended"].contains(state))
            return Row(id: id, title: item.title, task: task, review: item.review, done: done)
        }
        let actions = plan.actions.filter { $0.status != "skipped" }
        done = rows.filter(\.done).count + actions.filter { $0.status != nil }.count
        total = rows.count + actions.count
        finished = plan.status == "approved" && total > 0 && done == total
        group = plan.status == "discarded" || finished ? .done : .active
    }
}

/// One thing waiting for you in Duolo Bot (the entry above its input): a plan to approve, a task the bot dispatched that
/// waits for your choice, or a review of such a task waiting for your decision. The same rule as the computer's
/// (mobile/contract/behavior.json, `pending`).
public enum Pending: Identifiable, Sendable {
    case plan(PlanOverview)
    case choice(TaskOverview)
    case review(TaskOverview)

    public var id: String {
        switch self {
        case .plan(let plan): "plan-\(plan.id)"
        case .choice(let task): "choice-\(task.id)"
        case .review(let task): "review-\(task.id)"
        }
    }

    /// What waits for you, oldest first: plans, then tasks waiting for a choice, then reviews waiting for a decision.
    public static func items(plans: [PlanOverview], tasks: [TaskOverview]) -> [Pending] {
        let created = Set(plans.flatMap { $0.items.compactMap(\.created) })
        let mine = tasks.filter { created.contains($0.id) }
        let proposed = plans.filter { $0.status == "proposed" && !$0.direct }.sorted { $0.createdAt < $1.createdAt }
        let deciding = mine.filter { task in
            task.prompt == nil && (task.review?.findings.contains(where: \.awaitsYou) ?? false)
        }
        return proposed.map(Pending.plan) + mine.filter { $0.prompt != nil }.map(Pending.choice) + deciding.map(Pending.review)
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

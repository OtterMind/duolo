import Foundation

/// 列表上的一行。状态由电脑算好，这里只决定第二行写什么和怎么排；规则和 Android 一致，样例在 mobile/contract/behavior.json。
public struct TaskRow: Hashable, Sendable, Identifiable {
    public enum Group: String, Sendable, CaseIterable {
        case attention, active, done

        var order: Int { Self.allCases.firstIndex(of: self)! }
    }

    public enum State: Hashable, Sendable {
        case needsYou, issues(Int), reviewFailed, crashed
        case writing, reviewing
        case passed, reviewed, written, ended, notStarted

        /// 电脑发来的状态码（`TaskState`）；不认识的（更新版本的电脑）当作未启动。
        public init(code: String, issues: Int) {
            switch code {
            case "needs_you": self = .needsYou
            case "issues": self = .issues(issues)
            case "review_failed": self = .reviewFailed
            case "crashed": self = .crashed
            case "writing": self = .writing
            case "reviewing": self = .reviewing
            case "passed": self = .passed
            case "reviewed": self = .reviewed
            case "written": self = .written
            case "ended": self = .ended
            default: self = .notStarted
            }
        }

        /// 状态码，文案是 `state.<code>`。
        public var code: String {
            switch self {
            case .needsYou: "needs_you"
            case .issues: "issues"
            case .reviewFailed: "review_failed"
            case .crashed: "crashed"
            case .writing: "writing"
            case .reviewing: "reviewing"
            case .passed: "passed"
            case .reviewed: "reviewed"
            case .written: "written"
            case .ended: "ended"
            case .notStarted: "not_started"
            }
        }

        public var group: Group {
            switch self {
            case .needsYou, .issues, .reviewFailed, .crashed: .attention
            case .writing, .reviewing: .active
            case .passed, .reviewed, .written, .ended, .notStarted: .done
            }
        }
    }

    public let task: TaskOverview
    public let state: State
    /// 第二行：最能说明现在情况的一句话。
    public let detail: String

    public var id: Int64 { task.id }
    public var group: Group { state.group }

    /// 进行中的显示做了多久，其他的显示多久以前。
    public var since: Int64? {
        switch state {
        case .reviewing: task.reviewingSince
        case .writing: task.since > 0 ? task.since : nil
        default: nil
        }
    }

    public init(_ task: TaskOverview) {
        self.task = task
        state = State(code: task.state, issues: task.review?.issues ?? 0)
        let source: String
        switch state {
        case .needsYou:
            source = task.prompt.map { $0.detail.isEmpty ? $0.question : $0.detail } ?? task.last
            // 要运行的命令照原样显示第一行，不当成 Markdown。
            if task.prompt != nil {
                detail = source.split(separator: "\n").first.map(String.init) ?? ""
                return
            }
        case .issues, .reviewFailed, .passed, .reviewed:
            source = task.review.map(\.summary).flatMap { $0.isEmpty ? nil : $0 } ?? task.last
        default:
            source = task.last
        }
        detail = Excerpt.first(source)
    }

    /// The tasks at work, behind the line under the home screen's title: everything waiting for you or in progress, and what
    /// finished within the last day (`now` in Unix milliseconds), in the order of `rows` (contract `crew`).
    public static func crew(_ rows: [TaskRow], now: Int64) -> [TaskRow] {
        rows.filter { $0.group != .done || now - $0.task.updatedAt < crewKeepsDone }
    }

    /// How long a finished task stays among the tasks at work: a day, in milliseconds.
    public static let crewKeepsDone: Int64 = 86_400_000

    /// The line under the home screen's title about the tasks at work (`crew`): how many are writing or reviewing, else
    /// how many need you, else how many just finished; nil when there are none (contract `crew.summaries`).
    public enum CrewSummary: Hashable, Sendable {
        case active(Int), attention(Int), done(Int)
    }

    public static func crewSummary(_ crew: [TaskRow]) -> CrewSummary? {
        let active = crew.filter { $0.group == .active }.count
        let attention = crew.filter { $0.group == .attention }.count
        if active > 0 { return .active(active) }
        if attention > 0 { return .attention(attention) }
        return crew.isEmpty ? nil : .done(crew.count)
    }

    /// The tasks an automation started, folded together so its runs don't bury the rest of the list (contract `folds`).
    public struct Fold: Hashable, Sendable, Identifiable {
        /// The project its tasks are in: automations of different projects may share a name.
        public let project: String
        /// The automation's name (`TaskOverview.automation`).
        public let name: String
        /// Its tasks, in the order of `rows`.
        public let rows: [TaskRow]

        public var id: String { project + "\u{1f}" + name }
        /// How many of them are writing or reviewing.
        public var active: Int { rows.filter { $0.group == .active }.count }
        /// When the newest of them changed (Unix milliseconds).
        public var updatedAt: Int64 { rows.map(\.task.updatedAt).max() ?? 0 }
    }

    /// Takes the tasks automations started out of `rows` (sorted by `rows`): an automation (its name in its project) with
    /// two or more of them that don't need you gets one fold; the ones that need you (their group, or review findings
    /// waiting for your decision as `Pending` counts them), and an automation's only task, stay where they were. Folds come newest first, then by name, then by project (contract `folds`).
    public static func fold(_ rows: [TaskRow]) -> (rows: [TaskRow], folds: [Fold]) {
        struct Key: Hashable { let project: String, name: String }
        func key(_ row: TaskRow) -> Key? {
            guard row.group != .attention, (row.task.review?.unlookedCount ?? 0) == 0, let name = row.task.automation, !name.isEmpty
            else { return nil }
            return Key(project: row.task.project, name: name)
        }
        var byKey: [Key: [TaskRow]] = [:]
        for row in rows { if let k = key(row) { byKey[k, default: []].append(row) } }
        byKey = byKey.filter { $0.value.count >= 2 }
        guard !byKey.isEmpty else { return (rows, []) }
        let kept = rows.filter { row in key(row).map { byKey[$0] == nil } ?? true }
        let folds = byKey.map { Fold(project: $0.key.project, name: $0.key.name, rows: $0.value) }.sorted { a, b in
            if a.updatedAt != b.updatedAt { return a.updatedAt > b.updatedAt }
            return a.name != b.name ? a.name < b.name : a.project < b.project
        }
        return (kept, folds)
    }

    public static func rows(_ tasks: [TaskOverview]) -> [TaskRow] {
        tasks.map(TaskRow.init).sorted { a, b in
            if a.group != b.group { return a.group.order < b.group.order }
            if a.task.updatedAt != b.task.updatedAt { return a.task.updatedAt > b.task.updatedAt }
            return a.id > b.id
        }
    }
}

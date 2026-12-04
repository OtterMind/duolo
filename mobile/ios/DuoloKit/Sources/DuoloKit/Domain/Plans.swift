import Foundation

/// 调度 bot 的方案进度，规则和电脑一样（mobile/contract/behavior.json 的 plans）：批准后每个建好的任务一行，
/// 审阅通过算做完，不用审阅的写完也算，关闭了的算归档；动作有了结果（做完、失败）算做完，没勾上跳过的不算；
/// 取消了的和全部做完的在需求记录的「已完成」。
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
    /// 做完的任务行和有了结果的动作。
    public var done: Int
    /// 任务行和没跳过的动作一共几件。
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

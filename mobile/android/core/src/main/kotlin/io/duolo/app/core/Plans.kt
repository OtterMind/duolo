package io.duolo.app.core

/**
 * 调度 bot 的方案进度，规则和电脑一样（mobile/contract/behavior.json 的 plans）：批准后每个建好的任务一行，
 * 审阅通过算做完，不用审阅的写完也算，关闭了的算归档；动作有了结果（做完、失败）算做完，没勾上跳过的不算；
 * 取消了的和全部做完的在需求记录的「已完成」。[done] 是做完的任务行和有了结果的动作，[total] 是任务行和没跳过的动作。
 */
data class PlanProgress(val rows: List<Row>, val done: Int, val total: Int, val finished: Boolean, val group: Group) {
    /** 方案里一个建好的任务；[task] 为空时已经关闭。 */
    data class Row(val id: Long, val title: String, val task: TaskOverview?, val review: Boolean, val done: Boolean) {
        /** 任务的状态码，关闭了的是 `closed`。 */
        val state: String get() = task?.state ?: "closed"
    }

    enum class Group { Active, Done }

    companion object {
        fun of(plan: PlanOverview, tasks: List<TaskOverview>): PlanProgress {
            val rows = plan.items.mapNotNull { item ->
                val id = item.created ?: return@mapNotNull null
                val task = tasks.firstOrNull { it.id == id }
                val state = task?.state ?: "closed"
                val done = state == "closed" || state == "passed" || state == "reviewed" ||
                    (!item.review && (state == "written" || state == "ended"))
                Row(id, item.title, task, item.review, done)
            }
            val actions = plan.actions.filter { it.status != "skipped" }
            val done = rows.count { it.done } + actions.count { it.status != null }
            val total = rows.size + actions.size
            val finished = plan.status == "approved" && total > 0 && done == total
            val group = if (plan.status == "discarded" || finished) Group.Done else Group.Active
            return PlanProgress(rows, done, total, finished, group)
        }
    }
}

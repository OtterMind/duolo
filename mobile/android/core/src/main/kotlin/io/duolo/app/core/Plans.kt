package io.duolo.app.core

/**
 * 调度 bot 的方案进度，规则和电脑一样（mobile/contract/behavior.json 的 plans）：批准后每个建好的任务一行，
  * Reviewed counts as done, tasks needing no review count once written, closed ones count as archived; actions count once they have an outcome (done, failed), skipped ones don't;
  * cancelled and fully done plans go under "Done" in the request history. [done] is finished task rows plus actions with an outcome, [total] is task rows plus actions not skipped.
 */
data class PlanProgress(val rows: List<Row>, val done: Int, val total: Int, val finished: Boolean, val group: Group) {
    /** A task the plan made; [task] is null when its row isn't here (closed, or only its [state] is known). [state] is
     *  its state code, `closed` for one closed; [issues] how many issues its review found, for `issues`. */
    data class Row(
        val id: Long,
        val title: String,
        val task: TaskOverview?,
        val review: Boolean,
        val done: Boolean,
        val state: String,
        val issues: Int = 0,
    )

    enum class Group { Active, Done }

    companion object {
        /** [states]: those of tasks not among [tasks] that the computer told of with the plan history (they didn't fit its
         *  page); a task in neither is closed. */
        fun of(plan: PlanOverview, tasks: List<TaskOverview>, states: Map<Long, PlanTaskState> = emptyMap()): PlanProgress {
            val rows = plan.items.mapNotNull { item ->
                val id = item.created ?: return@mapNotNull null
                val task = tasks.firstOrNull { it.id == id }
                val state = task?.state ?: states[id]?.state ?: "closed"
                val issues = if (task != null) task.review?.issues ?: 0 else states[id]?.issues ?: 0
                val done = state == "closed" || state == "passed" || state == "reviewed" ||
                    (!item.review && (state == "written" || state == "ended"))
                Row(id, item.title, task, item.review, done, state, issues)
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

/** A task's state as the plan history told of it, having no room for its row: the code, and how many issues for `issues`. */
data class PlanTaskState(val state: String, val issues: Int = 0)

/**
 * One thing waiting for you in Duolo Bot (the entry above its input): a plan to approve, a task the bot dispatched that
 * waits for your choice, or a review of such a task waiting for your decision. The same rule as the computer's
 * (mobile/contract/behavior.json, `pending`).
 */
sealed interface Pending {
    val key: String

    data class Plan(val plan: PlanOverview) : Pending {
        override val key get() = "plan-${plan.id}"
    }

    data class Ask(val ask: BotAskOverview) : Pending {
        override val key get() = "ask-${ask.at}"
    }

    data class Choice(val task: TaskOverview) : Pending {
        override val key get() = "choice-${task.id}"
    }

    data class Review(val task: TaskOverview) : Pending {
        override val key get() = "review-${task.id}"
    }

    companion object {
        /**
         * What waits for you: plans (oldest first), the bot's question, then tasks waiting for a choice, then reviews waiting for a
         * decision, both in the order of [tasks]. Tasks count whether the bot dispatched them or you made them; [tasks] leaves out
         * Duolo Bot's own.
         */
        fun of(plans: List<PlanOverview>, tasks: List<TaskOverview>, ask: BotAskOverview? = null): List<Pending> {
            val proposed = plans.filter { it.status == "proposed" && !it.direct }.sortedBy { it.createdAt }
            // Waiting for you: a choice it can read, or only its screen to answer from (as the computer counts the icon).
            val deciding = tasks.filter { t -> t.state != "needs_you" && (t.review?.unlookedCount ?: 0) > 0 }
            return proposed.map(::Plan) + listOfNotNull(ask?.let(::Ask)) + tasks.filter { it.state == "needs_you" }.map(::Choice) +
                deciding.map(::Review)
        }
    }
}

/** What Duolo Bot greets you with before the first message, by the phone's local hour (contract `greeting`). */
object BotGreeting {
    fun key(hour: Int): String = when (hour) {
        in 5..11 -> "bot.greetMorning"
        in 12..17 -> "bot.greetAfternoon"
        else -> "bot.greetEvening"
    }
}

/** The shortcuts ([BotHomeOverview.quick] names entries by id), in the computer's order: the things to say above the input of an empty chat. */
val BotHomeOverview.shortcuts: List<BotEntryOverview>
    get() {
        val entries = groups.flatMap { it.entries }
        return quick.mapNotNull { id -> entries.firstOrNull { it.id == id } }
    }

/**
 * Duolo Bot asks you to pick one of a few options with a last line `> option | option` (contract `botAsk`). The computer
 * parses it into the overview's `botAsk`; the chat only drops that line.
 */
object BotAsk {
    fun shown(text: String): String {
        val trimmed = text.trimEnd()
        val start = trimmed.lastIndexOf('\n') + 1
        val line = trimmed.substring(start).trim()
        if (!line.startsWith(">")) return text
        val options = line.drop(1).split('|').map { it.trim() }
        val fits = options.size in 2..4 && options.all { it.isNotEmpty() && it.codePointCount(0, it.length) <= 40 }
        return if (fits) trimmed.substring(0, start).trimEnd() else text
    }
}

/**
 * The phone icon for one of Duolo Bot's capabilities: the computer names icons from the shared set, the phone carries a
 * small Octicons set (mobile/contract/behavior.json, `botIcons`).
 */
object BotIcon {
    internal val map = mapOf(
        "activity" to "sync", "bell" to "alert", "book-open" to "repo", "bug" to "issue-opened", "check" to "check", "clock" to "clock",
        "cloud" to "browser", "code" to "repo", "database" to "repo", "external-link" to "link", "eye" to "eye", "file-diff" to "pencil",
        "folder" to "file-directory", "git-branch" to "git-merge", "git-pull-request" to "git-merge", "globe" to "browser", "link" to "link",
        "list-checks" to "check-circle", "message-square" to "ask", "refresh-cw" to "sync", "search" to "search", "send" to "arrow-up",
        "upload" to "arrow-up", "rocket" to "arrow-up", "server" to "device-desktop", "terminal" to "device-desktop", "settings" to "gear",
        "wrench" to "gear", "sparkles" to "dependabot", "zap" to "dependabot", "x" to "x",
    )

    fun phone(name: String): String = map[name] ?: "gear"
}

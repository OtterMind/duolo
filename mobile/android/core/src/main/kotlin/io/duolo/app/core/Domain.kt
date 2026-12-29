package io.duolo.app.core

// 列表和时间线的推导。规则和 iOS 一致，样例在 mobile/contract/behavior.json。

object Excerpt {
    private val marker = Regex("""^(#{1,6}|>|[-*+]|\d+[.)])\s+""")
    private val link = Regex("""\[([^\]]+)]\([^)]*\)""")
    private val sentence = Regex("""[。！？]|[.!?](?=\s)""")

    /** 一段 Markdown 的第一句话，去掉格式。 */
    fun first(markdown: String): String {
        var inCode = false
        for (raw in markdown.lines()) {
            var line = raw.trim()
            if (line.startsWith("```")) {
                inCode = !inCode
                continue
            }
            if (inCode || line.isEmpty()) continue
            while (true) line = line.removeRange(marker.find(line)?.range ?: break)
            line = line.replace(link, "$1")
            for (mark in listOf("**", "`", "~~")) line = line.replace(mark, "")
            if (line.isEmpty()) continue
            return sentence.find(line)?.let { line.substring(0, it.range.last + 1) } ?: line
        }
        return ""
    }
}

/** 列表上的一行。状态由电脑算好，这里只决定第二行写什么和怎么排；规则和 iOS 一致，样例在 mobile/contract/behavior.json。 */
data class TaskRow(val task: TaskOverview) {
    enum class Group { Attention, Active, Done }

    sealed class State(val group: Group) {
        data object NeedsYou : State(Group.Attention)
        data class Issues(val count: Int) : State(Group.Attention)
        data object ReviewFailed : State(Group.Attention)
        data object Crashed : State(Group.Attention)
        data object Writing : State(Group.Active)
        data object Reviewing : State(Group.Active)
        data object Passed : State(Group.Done)
        data object Reviewed : State(Group.Done)
        data object Written : State(Group.Done)
        data object Ended : State(Group.Done)
        data object NotStarted : State(Group.Done)

        /** 状态码，文案是 `state.<code>`。 */
        val code: String
            get() = when (this) {
                NeedsYou -> "needs_you"
                is Issues -> "issues"
                ReviewFailed -> "review_failed"
                Crashed -> "crashed"
                Writing -> "writing"
                Reviewing -> "reviewing"
                Passed -> "passed"
                Reviewed -> "reviewed"
                Written -> "written"
                Ended -> "ended"
                NotStarted -> "not_started"
            }

        companion object {
            /** 电脑发来的状态码（`TaskState`）；不认识的（更新版本的电脑）当作未启动。 */
            fun of(code: String, issues: Int): State = when (code) {
                "needs_you" -> NeedsYou
                "issues" -> Issues(issues)
                "review_failed" -> ReviewFailed
                "crashed" -> Crashed
                "writing" -> Writing
                "reviewing" -> Reviewing
                "passed" -> Passed
                "reviewed" -> Reviewed
                "written" -> Written
                "ended" -> Ended
                else -> NotStarted
            }
        }
    }

    val id: Long get() = task.id
    val state: State = State.of(task.state, task.review?.issues ?: 0)
    val group: Group get() = state.group

    /** 第二行：最能说明现在情况的一句话。 */
    val detail: String = when (state) {
        // 要运行的命令照原样显示第一行，不当成 Markdown。
        State.NeedsYou -> task.prompt?.let { p -> p.detail.ifEmpty { p.question }.lines().firstOrNull { it.isNotEmpty() }.orEmpty() }
            ?: Excerpt.first(task.last)
        is State.Issues, State.ReviewFailed, State.Passed, State.Reviewed -> Excerpt.first(task.review?.summary?.ifEmpty { null } ?: task.last)
        else -> Excerpt.first(task.last)
    }

    /** 进行中的显示做了多久，其他的显示多久以前。 */
    val since: Long?
        get() = when (state) {
            State.Reviewing -> task.reviewingSince
            State.Writing -> task.since.takeIf { it > 0 }
            else -> null
        }

    companion object {
        /**
         * Takes the tasks automations started out of [rows] (sorted by [rows]): an automation (its name in its project) with
         * two or more of them that don't need you gets one fold; the ones that need you (their group, or review findings
         * waiting for your decision as [Pending] counts them), and an automation's only task, stay where they were. Folds come newest first, then by name, then by project (contract `folds`).
         */
        fun fold(rows: List<TaskRow>): Pair<List<TaskRow>, List<Fold>> {
            fun key(row: TaskRow) = row.task.automation
                ?.takeIf { row.group != Group.Attention && (row.task.review?.unlookedCount ?: 0) == 0 && it.isNotEmpty() }
                ?.let { row.task.project to it }
            val byKey = rows.mapNotNull { row -> key(row)?.let { it to row } }.groupBy({ it.first }, { it.second }).filterValues { it.size >= 2 }
            if (byKey.isEmpty()) return rows to emptyList()
            val kept = rows.filter { key(it) !in byKey }
            val folds = byKey.map { (key, rows) -> Fold(key.first, key.second, rows) }
                .sortedWith(compareByDescending<Fold> { it.updatedAt }.thenBy { it.name }.thenBy { it.project })
            return kept to folds
        }

        fun rows(tasks: List<TaskOverview>): List<TaskRow> =
            tasks.map(::TaskRow).sortedWith(compareBy<TaskRow> { it.group }.thenByDescending { it.task.updatedAt }.thenByDescending { it.id })

        /**
         * The tasks at work, behind the line under the home screen's title: everything waiting for you or in progress, and what
         * finished within the last day ([now] in Unix milliseconds), in the order of [rows] (contract `crew`).
         */
        fun crew(rows: List<TaskRow>, now: Long): List<TaskRow> = rows.filter { it.group != Group.Done || now - it.task.updatedAt < CREW_KEEPS_DONE }

        /** How long a finished task stays among the tasks at work: a day, in milliseconds. */
        const val CREW_KEEPS_DONE = 86_400_000L

        /**
         * The line under the home screen's title about the tasks at work ([crew]): how many are writing or reviewing, else
         * how many need you, else how many just finished; null when there are none (contract `crew.summaries`).
         */
        fun crewSummary(crew: List<TaskRow>): CrewSummary? {
            val active = crew.count { it.group == Group.Active }
            val attention = crew.count { it.group == Group.Attention }
            return when {
                active > 0 -> CrewSummary(CrewSummary.Kind.Active, active)
                attention > 0 -> CrewSummary(CrewSummary.Kind.Attention, attention)
                crew.isEmpty() -> null
                else -> CrewSummary(CrewSummary.Kind.Done, crew.size)
            }
        }
    }
}

/** The tasks an automation started, folded together so its runs don't bury the rest of the list: see [TaskRow.fold]. */
data class Fold(
    /** The project its tasks are in: automations of different projects may share a name. */
    val project: String,
    /** The automation's name ([TaskOverview.automation]). */
    val name: String,
    /** Its tasks, in the order of [TaskRow.rows]. */
    val rows: List<TaskRow>,
) {
    /** How many of them are writing or reviewing. */
    val active: Int get() = rows.count { it.group == TaskRow.Group.Active }

    /** When the newest of them changed (Unix milliseconds). */
    val updatedAt: Long get() = rows.maxOf { it.task.updatedAt }

    /** Tells it apart from another project's automation of the same name. */
    val id: String get() = project + "\u001f" + name
}

/** What the line under the home screen's title says about the tasks at work: see [TaskRow.crewSummary]. */
data class CrewSummary(val kind: Kind, val count: Int) {
    enum class Kind { Active, Attention, Done }
}

/** 任务详情里的内容，由事件推导。 */
class Timeline(events: List<TaskEvent> = emptyList()) {
    enum class StepKind { Read, Edit, Run, Search, Other }

    data class Step(val seq: Long, val kind: StepKind, val tool: String, val target: String)

    sealed interface Item {
        val seq: Long

        data class User(override val seq: Long, val text: String) : Item
        data class Agent(override val seq: Long, val text: String) : Item

        /** 两句话之间的工具调用合成一组。 */
        data class Steps(val steps: List<Step>) : Item {
            override val seq get() = steps.first().seq
        }

        data class Review(
            override val seq: Long,
            val reviewer: String,
            val ok: Boolean,
            val verdict: String,
            val issues: Int,
            val summary: String,
        ) : Item

        /** 换账号时上下文太大，开了新会话接着做。[current]：之后没再换过写代码的 Agent，还能改为接回原会话。 */
        data class Fresh(override val seq: Long, val tokens: Long, val window: Long, val current: Boolean) : Item

        /** What Duolo told Duolo Bot on its own, back to back, with the bot's answers (its messages and steps) until the
         *  user spoke: one item, folded, so the conversation stays the user's (mobile/contract/behavior.json `timeline`).
         *  [items] has them in the order they came. */
        data class Notices(override val seq: Long, val items: List<Item>) : Item {
            /** The notices' texts, oldest first. */
            val notices get() = items.filterIsInstance<Notice>().map { it.text }
        }

        /**
         * How the agent went on when its account couldn't: [note] is `switched`, `signedOut` (switched, as the sign-in
         * expired), `back`, `failed`, `waiting` or `waitingSignedOut` ([resetsAt]: Unix ms, when known). A switch to a new session is said by [Fresh].
         */
        data class Account(override val seq: Long, val note: String, val resetsAt: Long?) : Item

        /** One of them, in its group's [Notices.items]. */
        data class Notice(override val seq: Long, val text: String) : Item

        /** Why the agent couldn't do the user's turn, in its own words. */
        data class Error(override val seq: Long, val text: String) : Item
    }

    /** 一组里读了、改了几个文件（同一个文件只算一次），运行了几次，其他几次。 */
    data class Counts(val read: Int, val edit: Int, val run: Int, val other: Int) {
        companion object {
            fun of(steps: List<Step>): Counts {
                fun files(kind: StepKind) = steps.filter { it.kind == kind }.map { it.target }.toSet().size
                return Counts(
                    files(StepKind.Read),
                    files(StepKind.Edit),
                    steps.count { it.kind == StepKind.Run },
                    steps.count { it.kind == StepKind.Search || it.kind == StepKind.Other },
                )
            }
        }
    }

    /** The current conversation: what came after Duolo Bot last started over ([earlier] has the rest). */
    val items: List<Item>

    /** Earlier conversations of Duolo Bot, oldest first; shown when asked for. */
    val earlier: List<Item>

    /** 每段内容是什么时候的（段的编号 → Unix 毫秒）：调度 bot 的方案卡按时间插进对话。 */
    val times: Map<Long, Long>

    /** The images sent with the user's messages (message's seq → images). */
    val images: Map<Long, List<MessageImage>>

    /** 最后一次工具调用；之后说过话就没有了。 */
    var activity: Step? = null
        private set
    var diff: DiffOverview? = null
        private set
    var closed = false
        private set

    init {
        val list = mutableListOf<Item>()
        val before = mutableListOf<Item>()
        val at = mutableMapOf<Long, Long>()
        val sent = mutableMapOf<Long, List<MessageImage>>()
        val run = mutableListOf<Step>()
        var reviewer = ""
        // The notices that end the conversation, with the bot's answers so far; the user speaking ends them.
        var group: Pair<Long, MutableList<Item>>? = null
        fun target() = group?.second ?: list
        fun endRun() {
            if (run.isNotEmpty()) target() += Item.Steps(run.toList())
            run.clear()
        }
        fun endGroup() {
            endRun()
            group?.let { (seq, items) -> list += Item.Notices(seq, items.toList()) }
            group = null
        }
        // 又换了写代码的 Agent：之前开的新会话不再能改为接回原会话。
        fun settleFresh() = list.replaceAll { if (it is Item.Fresh) it.copy(current = false) else it }
        for (event in events) {
            when (val kind = event.kind) {
                is TaskEvent.Kind.Message -> {
                    if (kind.fromUser) endGroup() else endRun()
                    activity = null
                    if (kind.fromUser) list += Item.User(event.seq, kind.text) else target() += Item.Agent(event.seq, kind.text)
                    at[event.seq] = event.at
                    if (kind.fromUser && event.images.isNotEmpty()) sent[event.seq] = event.images
                }
                is TaskEvent.Kind.Tool -> Step(event.seq, kindOf(kind.name), kind.name, kind.target).let {
                    if (run.isEmpty()) at[event.seq] = event.at
                    activity = it
                    run += it
                }
                is TaskEvent.Kind.ReviewStarted -> reviewer = kind.reviewer
                is TaskEvent.Kind.Notice -> {
                    endRun()
                    if (group == null) {
                        group = event.seq to mutableListOf()
                        at[event.seq] = event.at
                    }
                    target() += Item.Notice(event.seq, kind.text)
                }
                is TaskEvent.Kind.ReviewFinished -> {
                    endGroup()
                    list += Item.Review(event.seq, reviewer, kind.ok, kind.verdict, kind.issues, kind.summary)
                    at[event.seq] = event.at
                }
                is TaskEvent.Kind.Diff -> diff = kind.stat
                TaskEvent.Kind.WriterChanged -> settleFresh()
                is TaskEvent.Kind.FreshSession -> {
                    endGroup()
                    settleFresh()
                    list += Item.Fresh(event.seq, kind.tokens, kind.window, current = true)
                    at[event.seq] = event.at
                }
                // A new session that started is said by Fresh; one that didn't is said here.
                is TaskEvent.Kind.AccountSwitched -> if (!kind.fresh || !kind.resumed) {
                    endGroup()
                    val note = when {
                        !kind.resumed -> "failed"
                        kind.from == kind.to -> "back"
                        kind.signedOut -> "signedOut"
                        else -> "switched"
                    }
                    list += Item.Account(event.seq, note, null)
                    at[event.seq] = event.at
                }
                is TaskEvent.Kind.AgentError -> {
                    endGroup()
                    activity = null
                    // Some agents emit the same diagnostic as a reply and as the failed turn's error.
                    if ((list.lastOrNull() as? Item.Agent)?.text == kind.text) {
                        at.remove(list.removeAt(list.lastIndex).seq)
                    }
                    list += Item.Error(event.seq, kind.text)
                    at[event.seq] = event.at
                }
                is TaskEvent.Kind.NoAccountLeft -> {
                    endGroup()
                    list += Item.Account(event.seq, if (kind.signedOut) "waitingSignedOut" else "waiting", kind.resetsAt)
                    at[event.seq] = event.at
                }
                is TaskEvent.Kind.Rewound -> {
                    endGroup()
                    activity = null
                    val left = list.mapNotNull { item ->
                        when (item) {
                            is Item.User, is Item.Agent, is Item.Error -> item.takeIf { it.seq < kind.to }
                            is Item.Steps -> item.steps.filter { it.seq < kind.to }.takeIf { it.isNotEmpty() }?.let { Item.Steps(it) }
                            // What happened to the task itself stays.
                            else -> item
                        }
                    }
                    list.clear()
                    list += left
                }
                TaskEvent.Kind.TaskClosed -> closed = true
                TaskEvent.Kind.ConversationStarted -> {
                    endGroup()
                    before += list
                    list.clear()
                    activity = null
                }
                else -> Unit
            }
        }
        endGroup()
        items = list
        earlier = before
        times = at
        images = sent
    }

    val steps: List<Step>
        get() = items.flatMap { item ->
            when (item) {
                is Item.Steps -> item.steps
                is Item.Notices -> item.items.filterIsInstance<Item.Steps>().flatMap { it.steps }
                else -> emptyList()
            }
        }

    private fun kindOf(tool: String) = when (tool.lowercase()) {
        "read", "notebookread", "view_image" -> StepKind.Read
        "edit", "multiedit", "write", "notebookedit", "apply_patch" -> StepKind.Edit
        "bash", "shell", "exec_command", "local_shell", "unified_exec" -> StepKind.Run
        "grep", "glob", "ls", "websearch", "webfetch", "web_search" -> StepKind.Search
        else -> StepKind.Other
    }
}

/** 审阅全文去掉第一行的判断标记（`[ISSUES 2] …`）。 */
fun reviewBody(output: String): String {
    val text = output.trim()
    val end = if (text.startsWith("[")) text.indexOf(']') else -1
    return if (end < 0) text else text.substring(end + 1).trim()
}

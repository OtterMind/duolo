package io.duolo.app.core

import kotlin.math.roundToInt

/** The phone's handoff sheet, worked out like the desktop's HandoffDialog (contract `handoff`). Same as iOS (Handoff.swift). */
object Handoff {
    /** Who a task goes to by default: its reviewer, unless that is the one writing or this computer lacks it; then the first other agent. */
    fun defaultAgent(task: TaskOverview, agents: List<AgentOption>): String {
        val writer = task.writer.kind
        if (task.reviewer.kind != writer && agents.any { it.kind == task.reviewer.kind }) return task.reviewer.kind
        return agents.firstOrNull { it.kind != writer }?.kind ?: writer
    }

    /**
     * What the sheet says for handing a task to an agent this way; every text is a localization key. [blocked] is why it
     * can't be done; [confirm]: the writer is working or waiting for the user, so ask before stopping it.
     */
    data class Check(val blocked: String?, val foot: String?, val action: String, val confirm: Boolean)

    fun check(task: TaskOverview, to: AgentOption, mode: HandoffMode): Check = when (mode) {
        HandoffMode.REVIEW -> {
            val blocked = if (task.inPlace) "error.needsGit" else if (to.reviews == false) "handoff.cantReview" else null
            Check(blocked, if (blocked == null) "handoff.reviewFoot" else null, "handoff.startReview", false)
        }
        HandoffMode.FORK -> {
            val blocked = if (task.inPlace) "error.needsGit" else null
            Check(blocked, if (blocked == null) "handoff.forkFoot" else null, "handoff.forkAction", false)
        }
        HandoffMode.RELAY ->
            if (to.kind == task.writer.kind) {
                Check("handoff.alreadyWriting", null, "handoff.relayAction", false)
            } else {
                val foot = if (to.kind in task.resumable) "handoff.relayBackFoot" else "handoff.relayFoot"
                Check(null, foot, "handoff.relayAction", task.status == "running" || task.status == "needs_input")
            }
    }
}

/** How usage reads, like the desktop's (app/src/lib/usage.ts; contract `usage`). Same as iOS. */
object Usage {
    /** "5 hours", "Weekly", "Opus · Weekly". */
    fun windowName(t: Localizer, minutes: Int, model: String?): String {
        val span = when {
            minutes == 10080 -> t("usage.windowWeek")
            minutes % 1440 == 0 -> t("usage.windowDays", "n" to minutes / 1440)
            else -> t("usage.windowHours", "n" to (minutes / 60.0).roundToInt())
        }
        return if (model == null) span else t("usage.windowModel", "model" to model, "window" to span)
    }

    /** "3d 4h", "2h 14m", "9 min". */
    fun duration(t: Localizer, seconds: Long): String {
        val s = seconds.coerceAtLeast(0)
        return when {
            s >= 86_400 -> t("usage.durationDays", "d" to s / 86_400, "h" to s % 86_400 / 3600)
            s >= 3600 -> t("usage.durationHours", "h" to s / 3600, "m" to s % 3600 / 60)
            else -> t("usage.durationMinutes", "m" to ((s + 59) / 60).coerceAtLeast(1))
        }
    }
}

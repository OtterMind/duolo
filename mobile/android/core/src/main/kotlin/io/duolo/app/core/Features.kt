package io.duolo.app.core

// What a computer can do beyond the first version of the messages (`Overview.features`, crates/duolo-core/src/wire.rs
// `feature`). The phone greys out what the computer lacks rather than sending it. Same rules as iOS (contract `features`).

object Feature {
    const val REVIEW_WITH = "review_with"
    const val CANCEL_REVIEW = "cancel_review"
    const val SEND_FINDINGS = "send_findings"
    const val REVIEW_ROUNDS = "review_rounds"
    const val HANDOFF = "handoff"
    const val ACCOUNTS = "accounts"
}

/** What this phone can read beyond the first version, told to the computer with every sync. */
object PhoneFeature {
    /** A push that sums up several ([Notice.reason] is `summary`). */
    const val SUMMARY = "summary"
    val ALL = listOf(SUMMARY)
}

/** Whether something can be done on a task, and if not, why. */
sealed interface Availability {
    data object Available : Availability

    /** The computer's Duolo doesn't know it yet. */
    data object ComputerTooOld : Availability

    /** The computer does; the remote host the task is on ([host]) doesn't yet. */
    data class HostTooOld(val host: String) : Availability

    val isAvailable: Boolean get() = this == Available

    /** What to say under a greyed-out entry; null when it is available. */
    fun explanation(t: Localizer): String? = when (this) {
        Available -> null
        ComputerTooOld -> t("mobile.needsNewerComputer")
        is HostTooOld -> t("mobile.needsNewerHost", "host" to host)
    }
}

/** Whether [feature] can be used, on [task] when given (its project's host may be older than the computer). */
fun Overview.availability(feature: String, task: TaskOverview? = null): Availability {
    if (feature !in features) return Availability.ComputerTooOld
    val project = task?.let { t -> projects.firstOrNull { it.id == t.project } } ?: return Availability.Available
    return if (feature in project.missing) Availability.HostTooOld(project.host ?: task.host ?: "") else Availability.Available
}

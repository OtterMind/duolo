package io.duolo.app.core

// What a computer can do beyond the first version of the messages (`Overview.features`, crates/duolo-core/src/wire.rs
// `feature`). The phone greys out what the computer lacks rather than sending it. Same rules as iOS (contract `features`).

object Feature {
    const val REVIEW_WITH = "review_with"
    const val CANCEL_REVIEW = "cancel_review"
    const val SEND_FINDINGS = "send_findings"
    /** `send_findings` with a `fixer`: another agent takes the task over to fix them. */
    const val SEND_FINDINGS_TO = "send_findings_to"
    const val REVIEW_ROUNDS = "review_rounds"
    const val HANDOFF = "handoff"
    const val ACCOUNTS = "accounts"
    const val DECIDE_SEEN = "decide_seen"
    /** The files a task changed and their diffs ([PhoneMessage.Changes], [PhoneMessage.FileDiff]). */
    const val CHANGES = "changes"
    /** Images with messages and new tasks, sealed onto the server first. */
    const val IMAGES = "images"
    /** Spending one of an account's usage-limit resets ([Command.ResetUsageLimit]). */
    const val RESET_LIMITS = "reset_limits"
    /** Saying the user looked at a review's findings ([Command.FindingsLooked]). */
    const val FINDINGS_LOOKED = "findings_looked"

    /** An account for a task ([Command.CreateTask] with an `account`, [Command.SetTaskAccount], [TaskOverview.accountPinned]). */
    const val TASK_ACCOUNT = "task_account"

    /** Going on now after running out of usage ([Command.RestartAgent]). */
    const val RESTART_AGENT = "restart_agent"
    /** The messages an agent has not read yet ([TaskOverview.unread]), taking one back or having it read now
     *  ([Command.WithdrawMessage], [Command.SendMessageNow]), and stopping the agent without dropping them
     *  ([Command.Interrupt.keep]). */
    const val WAITING_MESSAGES = "waiting_messages"

    /** Switching the writer between its terminal and chat mode ([Command.SetSurface]). */
    const val SET_SURFACE = "set_surface"

    /** Opening a pull request and merging from the phone ([Command.CreatePr], [Command.MergeTask]). */
    const val DELIVER = "deliver"

    /** Mirroring a task's terminal and typing into it ([SyncEngine.openTerminal]). */
    const val TERMINAL = "terminal"

    /** Waits for [PhoneMessage.OverviewAck] before the next overview. */
    const val OVERVIEW_ACK = "overview_ack"

    /** Answers a heartbeat's `sync` with only the rev with [DesktopMessage.SyncAgain] when it isn't the one last sent. */
    const val SYNC_AGAIN = "sync_again"

    /** The tokens the agents used ([PhoneMessage.TokenUsage]); only while the computer's token usage plugin is on. */
    const val TOKEN_USAGE = "token_usage"

    /** A project's repositories ([ProjectOverview.repos]): a new task in one or across several, each one's branches, and a
     *  new task's branch name ([Command.CreateTask]'s `repo`, `repos`, `branch`). */
    const val MULTI_REPO = "multi_repo"

    /** The models an agent offers ([PhoneMessage.Models]) and a new task's ([Command.CreateTask.model]). */
    const val TASK_MODEL = "task_model"

    /** A project added from the phone ([Command.CreateProject], [Overview.adding]). */
    const val CREATE_PROJECT = "create_project"

    /** The branch each repository of a new task starts from ([Command.CreateTask.bases]), and each repository's default
     *  ([ProjectOverview.repoBases]). */
    const val REPO_BASES = "repo_bases"

    /** More ways to add a project: several repositories cloned as one ([Command.CreateProject.urls]), or a folder on the
     *  computer ([Command.CreateProject.path]), found by browsing it ([PhoneMessage.Folders]). */
    const val PROJECT_SOURCES = "project_sources"
}

/** What this phone can read beyond the first version, told to the computer with every sync. */
object PhoneFeature {
    /** A push that sums up several ([Notice.reason] is `summary`). */
    const val SUMMARY = "summary"
    const val PUSH_KEY = "push_key"

    /** Only what changed in the overview ([DesktopMessage.OverviewPatched]). */
    const val OVERVIEW_PATCH = "overview_patch"

    /** A bounded window of the overview, each row cut to what the list shows; the rest is asked for
     *  (docs/design/overview-size.md). */
    const val OVERVIEW_WINDOW = "overview_window"

    /** Messages past a few KB deflated before they are sealed (a body starting with 2). */
    const val DEFLATE = "deflate"

    /** Says it has each overview ([PhoneMessage.OverviewAck]) to a computer with [Feature.OVERVIEW_ACK]. */
    const val OVERVIEW_ACK = "overview_ack"

    /** Says in each `sync` the tasks it keeps outside the window and their versions ([PhoneMessage.Sync.older]), all of
     *  them. */
    const val OLDER_VERSIONS = "older_versions"

    /** To a computer with [Feature.SYNC_AGAIN], the heartbeat's `sync` has only the rev; it syncs in full when told to. */
    const val SYNC_AGAIN = "sync_again"
    val ALL = listOf(SUMMARY, PUSH_KEY, OVERVIEW_PATCH, OVERVIEW_WINDOW, DEFLATE, OVERVIEW_ACK, OLDER_VERSIONS, SYNC_AGAIN)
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

/** The agents [task] can be reviewed by or handed to: those on the host it runs on, as that host knows them
 *  (docs/design/mobile-architecture-rules.md, rule 3). An old computer doesn't tell them apart: all of them. Same as iOS. */
fun Overview.agentsFor(task: TaskOverview): List<AgentOption> {
    val project = projects.firstOrNull { it.id == task.project }
    if (task.host != null) project?.agents?.let { return it }
    return agents.filterNot { it.elsewhere }
}

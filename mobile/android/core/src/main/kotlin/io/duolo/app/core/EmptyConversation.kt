package io.duolo.app.core

/**
 * What an open task shows when there is nothing in its conversation. An agent that fails to start leaves only its state
 * behind, so having no items doesn't mean they are still coming. Same rules as iOS's `EmptyConversation`, with the cases
 * in mobile/contract/behavior.json.
 */
enum class EmptyConversation(val code: String) {
    /** Nothing to say: a task just made, or what is below the conversation says it. */
    None("none"),

    /** Its events are on their way. */
    Loading("loading"),

    /** They didn't come within [WAIT_MS]. */
    NotLoaded("notLoaded"),

    /** The agent stopped before it said anything. */
    Crashed("crashed"),

    /** Nobody said anything. */
    Nothing("nothing");

    companion object {
        /** How long the events may take before the page says they didn't come (they are still asked for meanwhile). */
        const val WAIT_MS = 15_000L

        /** [seq]: the overview's last event of the task. [stored]: the last one on the phone (0: none); behind [seq], the rest
         *  is still to come and may hold the conversation. [waited]: it was waited for [WAIT_MS]. [sending]: a message of the
         *  user's shows below. */
        fun of(seq: Long, stored: Long, state: TaskRow.State, waited: Boolean, sending: Boolean): EmptyConversation {
            if (stored < seq) return if (waited) NotLoaded else Loading
            if (stored == 0L) return None
            return when (state) {
                TaskRow.State.Crashed -> Crashed
                TaskRow.State.NeedsYou, TaskRow.State.Writing, TaskRow.State.Reviewing -> None
                else -> if (sending) None else Nothing
            }
        }
    }
}

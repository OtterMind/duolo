package io.duolo.app.core

/**
 * What the task page's empty input says, one line at a time: first what the input is for, then one thing the task
 * panel behind its apps button can do, the most useful now first. Same as iOS's, cases in
 * mobile/contract/behavior.json `composerHints`.
 */
enum class ComposerHint(val wire: String) {
    SAY("say"), TERMINAL("terminal"), HANDOFF("handoff"), CHANGES("changes"), DELIVER("deliver"), IMAGES("images");

    companion object {
        /** Opened this many times, the panel is known: the input only says what it is for. */
        const val LEARNED_AFTER = 3

        /** [working]: the agent is at work; [changes]: the task has changes; [deliver]: they can be put in a pull request
         *  or merged from here; [learned]: the user knows the panel; the others: the panel offers them now. */
        fun order(
            working: Boolean,
            changes: Boolean,
            terminal: Boolean,
            handoff: Boolean,
            images: Boolean,
            deliver: Boolean = false,
            learned: Boolean = false,
        ): List<ComposerHint> {
            if (learned) return listOf(SAY)
            val first = when {
                working -> listOf(TERMINAL, HANDOFF, CHANGES)
                changes -> listOf(CHANGES, TERMINAL, HANDOFF)
                else -> listOf(HANDOFF, TERMINAL, CHANGES)
            }
            val offered = mapOf(TERMINAL to terminal, HANDOFF to handoff, CHANGES to changes, IMAGES to images)
            return listOf(SAY) + (first + IMAGES).filter { offered[it] == true }.map { if (it == CHANGES && deliver) DELIVER else it }
        }
    }
}

/** The line above a task's input saying what comes next once the agent is done (its changes, and a pull request). Same
 *  as iOS's, cases in mobile/contract/behavior.json `nextStep`. */
object NextStep {
    /** [dismissed]: closed by the user for the changes as they are now, or delivered from this phone since. */
    fun shows(changes: Boolean, deliver: Boolean, working: Boolean, reviewing: Boolean, typing: Boolean, dismissed: Boolean): Boolean =
        changes && deliver && !working && !reviewing && !typing && !dismissed
}

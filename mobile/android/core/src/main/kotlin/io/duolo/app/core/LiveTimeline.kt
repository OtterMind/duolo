package io.duolo.app.core

/** An open task's timeline, kept up to date by reading only the events stored since the last read
 *  (docs/design/realtime-sync.md, D1). Same rules as iOS's `LiveTimeline`. Safe to refresh from any thread. */
class LiveTimeline(val task: Long) {
    /** The stored events read so far, in order. */
    private val events = mutableListOf<TaskEvent>()

    /** [LocalStore.restarts] when they were read. */
    private var restarts = 0L

    @Volatile
    var timeline = Timeline()
        private set

    /** The last event read, whether or not it shows in the conversation; 0 when there is none. */
    @Volatile
    var last = 0L
        private set

    /** Reads what was stored since the last time. Reads it all again when the stored events no longer go on from what was
     *  read: the task started over on the computer, or earlier events came. Returns whether the timeline changed. */
    @Synchronized
    fun refresh(store: LocalStore, computer: String): Boolean {
        // Read first: a start-over after it shows at the next refresh.
        val restarted = store.restarts(computer, task)
        val stored = store.eventRange(computer, task)
        if (stored == null) {
            if (events.isEmpty()) return false
            events.clear()
            timeline = Timeline()
            last = 0
            return true
        }
        val first = events.firstOrNull()?.seq
        val until = events.lastOrNull()?.seq
        if (first != null && until != null && restarted == restarts && stored.first == first && stored.last >= until) {
            if (stored.last == until) return false
            val added = store.events(computer, task, after = until)
            if (added.isEmpty()) return false
            events += added
        } else {
            events.clear()
            events += store.events(computer, task)
            restarts = restarted
        }
        // Built again from the events in memory: no reading or decoding of what was there before.
        timeline = Timeline(events.toList())
        last = events.lastOrNull()?.seq ?: 0
        return true
    }
}

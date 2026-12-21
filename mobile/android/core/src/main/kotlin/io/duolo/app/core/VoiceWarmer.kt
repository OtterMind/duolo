package io.duolo.app.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import java.util.concurrent.TimeUnit

/**
 * Keeps one voice connection open while a microphone button is on screen, so pressing it doesn't wait for a new one.
 * On mobile networks a new TLS handshake to the server is sometimes reset over and over for 10–20 seconds while
 * connections already open carry on; a connection made before the user speaks rides that out.
 *
 * Idle, the connection is pinged every 15 seconds and replaced after 10 minutes (the new one first, so there's always
 * one); a failed connect is tried again after 2, 4 … 30 seconds. One the server refuses (voice not set up, the day's
 * quota used, signed out) isn't: it is tried again once kept anew after a [release] (back in the foreground) or for
 * another server or token, and pressing the microphone says why. Same rules as iOS's `VoiceWarmer`, in [VoiceTiming].
 * The connections are made in [scope].
 */
class VoiceWarmer(http: OkHttpClient, private val scope: CoroutineScope) {
    /** Also used once taken, where the pings do no harm. */
    private val http = http.newBuilder().pingInterval(VoiceTiming.WARM_PING_MS, TimeUnit.MILLISECONDS).build()
    private var route: Pair<String, String>? = null
    private var ready: VoiceStream? = null
    private var openedAt = 0L
    private var loop: Job? = null

    /** The route the server refused: not tried again till kept anew. */
    private var refused: Pair<String, String>? = null

    /** Keeps a connection to [server] ready; a different server or token replaces the one kept. */
    @Synchronized
    fun keep(server: String, token: String) {
        val next = server to token
        if (next == route && (loop?.isActive == true || refused == next)) return
        release()
        route = next
        loop = scope.launch { run(next) }
    }

    /** Closes the connection kept and stops making new ones. */
    @Synchronized
    fun release() {
        loop?.cancel()
        loop = null
        ready?.cancel()
        ready = null
        route = null
        refused = null
    }

    /** The ready connection, if there's one to [server] that's still open; a new one is made for next time. */
    @Synchronized
    fun take(server: String, token: String): VoiceStream? {
        if (route != server to token) return null
        val stream = ready ?: return null
        ready = null
        return stream.takeIf { it.isOpen }
    }

    private suspend fun run(route: Pair<String, String>) {
        var failures = 0
        while (currentCoroutineContext().isActive) {
            val fresh = synchronized(this) {
                if (ready?.isOpen == false) ready = null
                ready != null && System.nanoTime() - openedAt < VoiceTiming.WARM_LIFETIME_MS * 1_000_000
            }
            if (fresh) {
                delay(VoiceTiming.WARM_CHECK_MS)
                continue
            }
            try {
                val stream = VoiceStream.connect(route.first, route.second, http)
                val active = currentCoroutineContext().isActive
                synchronized(this) {
                    if (this.route != route || !active) return stream.cancel()
                    // The old one, past its lifetime, stays usable until the new one is ready.
                    ready?.cancel()
                    ready = stream
                    openedAt = System.nanoTime()
                }
                failures = 0
            } catch (e: AppError) {
                if (e.code in VoiceTiming.REFUSALS) {
                    // Tried again it would only be refused again.
                    synchronized(this) { if (this.route == route) refused = route }
                    return
                }
                delay(VoiceTiming.warmRetryMs(failures++))
            }
        }
    }
}

/** How long voice input waits on the network; iOS's `VoiceTiming` has the same numbers. */
object VoiceTiming {
    /** Not connected this long after the microphone opened: the panel says the network is slow and it's still trying. */
    const val SLOW_AFTER_MS = 1_500L

    /** Not connected this long after the microphone opened: give up and say the server can't be reached. */
    const val GIVE_UP_AFTER_MS = 30_000L

    /** Between connects while the user is talking; what they say is kept meanwhile. */
    const val RETRY_MS = 1_000L

    /** What the server says when it won't recognize for this account at all, now: the kept connection isn't tried again. */
    internal val REFUSALS = setOf("voiceUnavailable", "voiceQuotaExceeded", AppError.unauthorized.code)

    internal const val WARM_CHECK_MS = 1_000L
    internal const val WARM_PING_MS = 15_000L
    internal const val WARM_LIFETIME_MS = 600_000L

    /** Before trying again to make the kept connection, after [failures] failed tries in a row: 2, 4, 8, 16, then 30 s. */
    fun warmRetryMs(failures: Int): Long = minOf(30_000L, 2_000L shl minOf(failures, 4))

    /**
     * After the user stops, how long to wait for the server's final result. Once something was [heard] live it is on
     * screen already and goes as it is when the final one is late; with nothing heard yet, longer than the server
     * waits itself (mobile/contract/behavior.json, `voiceFinalWaitMs`).
     */
    fun finalWaitMs(heard: Boolean): Long = if (heard) 3_000L else 20_000L

    /**
     * What was heard live, when the final result doesn't come: the [latest] result, unless it lost a fifth or more
     * of the [longest] one so far (the service dropped earlier sentences, not just corrected a word). As on the
     * desktop (mobile/contract/behavior.json, `voiceHeardLive`).
     */
    fun heardLive(latest: String, longest: String): String = if (latest.length * 5 < longest.length * 4) longest else latest
}

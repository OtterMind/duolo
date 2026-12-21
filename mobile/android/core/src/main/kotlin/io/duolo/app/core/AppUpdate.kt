package io.duolo.app.core

import kotlinx.serialization.Serializable
import java.net.URI

/** Offering a newer phone app (`appUpdate` in mobile/contract/behavior.json; the server's `GET /v1/app/latest`). */
object AppUpdate {
    /** How often the server is asked while the app is in the foreground, and how soon again after a failed try. */
    const val EVERY_MS = 86_400_000L
    const val RETRY_MS = 3_600_000L

    /** Whether to ask the server now: [askedAt] is when it was last asked (null for never), [answered] whether it answered. */
    fun isDue(askedAt: Long?, answered: Boolean, now: Long): Boolean {
        if (askedAt == null || askedAt > now) return true
        return now >= askedAt + if (answered) EVERY_MS else RETRY_MS
    }

    /** The newest app for each system, as the server gives it. */
    @Serializable
    data class Latest(val ios: Release? = null, val android: Release? = null)

    @Serializable
    data class Release(val version: String, val url: String)

    /** A newer app to offer: the version and where to get it. */
    @Serializable
    data class Offer(val version: String, val url: String)

    /** The version as numbers (x.y.z, missing parts 0, anything after `-` or `+` dropped); null when it doesn't parse. */
    internal fun parts(version: String): List<Int>? {
        val pieces = version.split('-', '+').first().split('.')
        if (pieces.size !in 1..3) return null
        val numbers = pieces.map { p -> p.takeIf { it.isNotEmpty() && it.all { c -> c in '0'..'9' } }?.toIntOrNull() ?: return null }
        return numbers + List(3 - numbers.size) { 0 }
    }

    /** Whether [latest] is a newer version than [installed]. */
    fun isNewer(latest: String, installed: String): Boolean {
        val a = parts(latest) ?: return false
        val b = parts(installed) ?: return false
        for (i in 0 until 3) if (a[i] != b[i]) return a[i] > b[i]
        return false
    }

    /** What to offer this phone: [platform] is `ios` or `android`; an Android app installed by Google Play gets nothing. */
    fun offer(platform: String, fromPlay: Boolean, installed: String, latest: Latest, dismissed: String?): Offer? {
        val release = when (platform) {
            "ios" -> latest.ios
            "android" -> if (fromPlay) null else latest.android
            else -> null
        } ?: return null
        if (!isNewer(release.version, installed) || release.version == dismissed) return null
        val scheme = runCatching { URI(release.url).scheme?.lowercase() }.getOrNull()
        if (scheme != "https" && scheme != "http") return null
        return Offer(release.version, release.url)
    }

    /** Whether a scanned text is the install QR (`<server>/app`) rather than a pairing code. */
    fun isInstallLink(text: String): Boolean = runCatching {
        val uri = URI(text.trim())
        val scheme = uri.scheme?.lowercase()
        (scheme == "https" || scheme == "http") && !uri.host.isNullOrEmpty() && (uri.rawPath == "/app" || uri.rawPath == "/app/")
    }.getOrDefault(false)
}

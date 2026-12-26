package io.duolo.app.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File

/**
 * An error as it goes to Duolo's developers (docs/error-reporting.md, samples in mobile/contract/reports.json): what
 * failed and where in the app, nothing of the user's.
 */
@Serializable
data class ErrorReport(val day: String, val count: Int, val record: Record) {
    @Serializable
    data class Frame(val name: String, val file: String, val line: Int, val column: Int)

    /** `ui`: an exception ([source], [name]); `native`: a crash the system saw ([exception]). */
    @Serializable
    data class Record(
        val version: String,
        val os: String,
        val arch: String,
        val program: String,
        val kind: String,
        val source: String? = null,
        val name: String? = null,
        val exception: String? = null,
        val frames: List<Frame> = emptyList(),
    )

    companion object {
        /** Servers run by Duolo's developers: with another one, nothing is sent. */
        val officialServers = listOf("https://duolo.ottermind.cn", "https://duo.ottermind.cn", "https://duolo.io")

        fun isOfficial(server: String) = server.trimEnd('/') in officialServers

        private const val MAX_FRAMES = 64
        private const val MAX_NAME = 200

        /** The architecture as the server takes it: `arm64-v8a` has a dash. */
        private fun arch(abi: String) = abi.replace('-', '_').take(20)

        /** An exception nothing caught: its class and where it came from, without its message. */
        fun uncaught(error: Throwable, version: String, abi: String): Record {
            // What the others were wrapped around; a cause may lead back to itself.
            val root = generateSequence(error) { it.cause }.take(20).last()
            val frames = root.stackTrace.take(MAX_FRAMES).map {
                Frame("${it.className}.${it.methodName}".take(MAX_NAME), (it.fileName ?: "?").substringAfterLast('/').take(MAX_NAME), maxOf(it.lineNumber, 0), 0)
            }
            return Record(
                version, "android", arch(abi), "phone", "ui", source = "uncaught",
                name = root.javaClass.name.substringAfterLast('.').take(MAX_NAME), frames = frames,
            )
        }

        /** The app ended by the system: `ANR`, or a crash in native code. */
        fun ended(exception: String, version: String, abi: String) =
            Record(version, "android", arch(abi), "phone", "native", exception = exception)
    }
}

/** The errors waiting on this phone to be sent and the ones sent, in a file. Sends at most once a day. */
class ErrorReportQueue(private val file: File) {
    enum class Answer { Taken, Refused, Later }

    @Serializable
    private data class Saved(val pending: List<ErrorReport> = emptyList(), val sent: List<ErrorReport> = emptyList(), val sentOn: String? = null)

    // Read when first asked for: nothing here is worth a file at startup.
    private var saved: Saved? = null

    private fun load() = saved ?: runCatching { json.decodeFromString<Saved>(file.readText()) }.getOrDefault(Saved()).also { saved = it }

    private fun save(next: Saved) {
        saved = next
        runCatching {
            file.parentFile?.mkdirs()
            val whole = File("${file.path}.new")
            whole.writeText(json.encodeToString(next))
            whole.renameTo(file)
        }
    }

    val pending: List<ErrorReport> get() = synchronized(this) { load().pending }

    /** Latest first. */
    val sent: List<ErrorReport> get() = synchronized(this) { load().sent }

    /** On disk when it returns: the app may be about to end. */
    fun add(record: ErrorReport.Record, day: String) = synchronized(this) {
        val now = load()
        val same = now.pending.any { it.record == record }
        val pending = when {
            same -> now.pending.map { if (it.record == record) it.copy(count = it.count + 1) else it }
            now.pending.size < MOST -> now.pending + ErrorReport(day, 1, record)
            else -> return
        }
        save(now.copy(pending = pending))
    }

    suspend fun send(today: String, post: suspend (String) -> Answer) {
        val (due, before) = synchronized(this) {
            val now = load()
            if (now.pending.isEmpty() || now.sentOn == today) return
            // Before asking: another call meanwhile finds it done.
            saved = now.copy(sentOn = today)
            now.pending to now.sentOn
        }
        val answer = post(json.encodeToString(mapOf("reports" to due)))
        synchronized(this) {
            val now = load()
            if (answer == Answer.Later) {
                saved = now.copy(sentOn = before)
                return
            }
            val sent = if (answer == Answer.Taken) (due.reversed() + now.sent).take(MOST) else now.sent
            save(now.copy(pending = now.pending - due.toSet(), sent = sent))
        }
    }

    fun clear() = synchronized(this) { save(load().copy(pending = emptyList())) }

    private companion object {
        /** What one request takes, and what is kept of each. */
        const val MOST = 20

        /** The server refuses a field that isn't the kind's: those without a value are left out. */
        val json = Json {
            explicitNulls = false
            encodeDefaults = true
            ignoreUnknownKeys = true
        }
    }
}

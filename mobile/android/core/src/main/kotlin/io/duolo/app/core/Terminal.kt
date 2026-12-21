package io.duolo.app.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import java.util.Base64
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * The terminal on the phone (docs/mobile.md, "Terminal on the phone"): the phone mirrors a task's terminal and types
 * into it. Messages and rules in mobile/contract/terminal.json and crates/duolo-link/src/terminal.rs, the same as
 * iOS; modeled on Orca's mobile terminal stream. The page that draws it is mobile/terminal/ (xterm.js).
 */
object TerminalLimits {
    /** A phone showing a terminal acknowledges at least this often, also when nothing came (its heartbeat). */
    const val HEARTBEAT_MS = 15_000L

    /** Input not acknowledged in this long goes again. */
    const val RESEND_MS = 3_000L

    /** Bytes in one `terminal_input` at most. */
    const val MAX_INPUT = 32 * 1024
}

/** The phone's terminal messages. */
object TerminalWire {
    fun open(id: String, at: Long, task: Long): JsonObject = buildJsonObject {
        put("v", WIRE_VERSION); put("type", "terminal_open"); put("id", id); put("at", at); put("task", task)
    }

    /** [scroll]: what scrolling a program that scrolls itself sends, not typing (it doesn't take over its input box). */
    fun input(id: String, seq: Long, data: String, scroll: Boolean = false): JsonObject = buildJsonObject {
        put("v", WIRE_VERSION); put("type", "terminal_input"); put("id", id); put("seq", seq); put("data", data)
        if (scroll) put("scroll", true)
    }

    fun ack(id: String, seq: Long, resync: Boolean = false): JsonObject = buildJsonObject {
        put("v", WIRE_VERSION); put("type", "terminal_ack"); put("id", id); put("seq", seq)
        if (resync) put("resync", true)
    }

    fun close(id: String): JsonObject = buildJsonObject {
        put("v", WIRE_VERSION); put("type", "terminal_close"); put("id", id)
    }

    /** The terminal at the phone's size ([cols] x [rows]); 0 x 0: at the desktop's. */
    fun fit(id: String, cols: Int, rows: Int): JsonObject = buildJsonObject {
        put("v", WIRE_VERSION); put("type", "terminal_fit"); put("id", id); put("cols", cols); put("rows", rows)
    }
}

/** A frame of the computer's output (`terminal_output`); [data] is base64. [input] is the last `terminal_input` typed. */
data class TerminalOutput(
    val id: String = "",
    val seq: Long,
    val reset: Boolean = false,
    val cols: Int? = null,
    val rows: Int? = null,
    val data: String = "",
    val input: Long = 0,
)

/** A terminal message from the computer. */
sealed interface TerminalIncoming {
    val id: String

    data class Output(val output: TerminalOutput) : TerminalIncoming {
        override val id: String get() = output.id
    }

    /** The stream is over; [error] is a code (`error.<code>`), null when it just ended. */
    data class End(override val id: String, val error: String?) : TerminalIncoming

    companion object {
        /** Reads it when it is one; other messages return null (they are [DesktopMessage]s or the localhost tunnel's). */
        fun parse(json: JsonObject): TerminalIncoming? {
            if (json["v"]?.jsonPrimitive?.intOrNull != WIRE_VERSION) return null
            fun str(key: String) = json[key]?.jsonPrimitive?.contentOrNull
            return when (str("type")) {
                "terminal_output" -> {
                    val seq = json["seq"]?.jsonPrimitive?.longOrNull ?: return null
                    Output(
                        TerminalOutput(
                            id = str("id") ?: "",
                            seq = seq,
                            reset = json["reset"]?.jsonPrimitive?.booleanOrNull ?: false,
                            cols = json["cols"]?.jsonPrimitive?.intOrNull,
                            rows = json["rows"]?.jsonPrimitive?.intOrNull,
                            data = str("data") ?: "",
                            input = json["input"]?.jsonPrimitive?.longOrNull ?: 0,
                        ),
                    )
                }
                "terminal_end" -> End(str("id") ?: return null, str("error"))
                else -> null
            }
        }
    }
}

/** What to do with the next frame (contract `frames`). */
sealed interface TerminalStep {
    /** Clear the terminal, size it, then write. */
    data class Reset(val cols: Int, val rows: Int, val data: ByteArray) : TerminalStep {
        override fun equals(other: Any?) = other is Reset && cols == other.cols && rows == other.rows && data.contentEquals(other.data)
        override fun hashCode() = 31 * (31 * cols + rows) + data.contentHashCode()
    }

    data class Resize(val cols: Int, val rows: Int) : TerminalStep

    data class Write(val data: ByteArray) : TerminalStep {
        override fun equals(other: Any?) = other is Write && data.contentEquals(other.data)
        override fun hashCode() = data.contentHashCode()
    }

    /** A frame was missed: ask for a fresh snapshot (`terminal_ack` with `resync`), ignore frames until a reset. */
    data object Resync : TerminalStep
}

/**
 * Applies frames in order: numbered from 1 with no gaps; a gap means one was missed (a reconnect), so the phone asks
 * for a fresh snapshot and waits for its reset.
 */
class TerminalFrames {
    /** The last frame applied. */
    var seq = 0L
        private set

    /** Waiting for a reset (at the start, and after a gap). */
    var waiting = true
        private set

    fun apply(frame: TerminalOutput): List<TerminalStep> {
        val data = runCatching { Base64.getDecoder().decode(frame.data) }.getOrDefault(ByteArray(0))
        if (frame.reset && frame.cols != null && frame.rows != null) {
            seq = frame.seq
            waiting = false
            return listOf(TerminalStep.Reset(frame.cols, frame.rows, data))
        }
        if (waiting) return emptyList()
        if (frame.seq != seq + 1) {
            waiting = true
            return listOf(TerminalStep.Resync)
        }
        seq = frame.seq
        val steps = mutableListOf<TerminalStep>()
        if (frame.cols != null && frame.rows != null) steps += TerminalStep.Resize(frame.cols, frame.rows)
        steps += TerminalStep.Write(data)
        return steps
    }
}

/** Modifiers held on the key bar, used up by the next key (Orca's sticky modifiers). */
data class TerminalModifiers(val ctrl: Boolean = false, val alt: Boolean = false, val shift: Boolean = false) {
    val any: Boolean get() = ctrl || alt || shift

    /** The xterm modifier parameter: 1 + Shift 1 + Alt 2 + Ctrl 4. */
    internal val parameter: Int get() = 1 + (if (shift) 1 else 0) + (if (alt) 2 else 0) + (if (ctrl) 4 else 0)
}

/** What the key bar's keys type (contract `keys`, as Orca's terminal-key-definitions). */
object TerminalKeys {
    private const val ESC = "\u001b"

    /** The keys with a fixed text, by name. */
    val plain: Map<String, String> = mapOf(
        "escape" to ESC, "tab" to "\t", "shiftTab" to "$ESC[Z", "enter" to "\r", "backspace" to "\u007f", "delete" to "$ESC[3~",
        "space" to " ", "arrowUp" to "$ESC[A", "arrowDown" to "$ESC[B", "arrowRight" to "$ESC[C", "arrowLeft" to "$ESC[D",
        "home" to "$ESC[H", "end" to "$ESC[F", "pageUp" to "$ESC[5~", "pageDown" to "$ESC[6~", "insert" to "$ESC[2~",
        "f1" to "${ESC}OP", "f2" to "${ESC}OQ", "f3" to "${ESC}OR", "f4" to "${ESC}OS", "f5" to "$ESC[15~", "f6" to "$ESC[17~",
        "f7" to "$ESC[18~", "f8" to "$ESC[19~", "f9" to "$ESC[20~", "f10" to "$ESC[21~", "f11" to "$ESC[23~", "f12" to "$ESC[24~",
        "ctrlC" to "\u0003", "ctrlD" to "\u0004", "ctrlZ" to "\u001a", "ctrlL" to "\u000c", "ctrlR" to "\u0012", "ctrlA" to "\u0001",
        "ctrlE" to "\u0005", "ctrlW" to "\u0017", "ctrlU" to "\u0015", "ctrlK" to "\u000b", "ctrlO" to "\u000f", "ctrlB" to "\u0002",
    )

    /** In application cursor mode (DECCKM) the arrows, Home and End type their SS3 form. */
    private val app = mapOf(
        "arrowUp" to "${ESC}OA", "arrowDown" to "${ESC}OB", "arrowRight" to "${ESC}OC", "arrowLeft" to "${ESC}OD",
        "home" to "${ESC}OH", "end" to "${ESC}OF",
    )

    /** The final byte of keys whose CSI form takes a modifier parameter as `ESC [ 1 ; m X`. */
    private val letters = mapOf(
        "arrowUp" to "A", "arrowDown" to "B", "arrowRight" to "C", "arrowLeft" to "D", "home" to "H", "end" to "F",
        "f1" to "P", "f2" to "Q", "f3" to "R", "f4" to "S",
    )

    /** Keys of the form `ESC [ n ~`, by their number (modified as `ESC [ n ; m ~`). */
    private val tildes = mapOf(
        "delete" to 3, "insert" to 2, "pageUp" to 5, "pageDown" to 6, "f5" to 15, "f6" to 17, "f7" to 18, "f8" to 19,
        "f9" to 20, "f10" to 21, "f11" to 23, "f12" to 24,
    )

    /** What the key named [key] types with [modifiers] held, [appCursor] when the terminal is in application cursor mode. */
    fun key(key: String, modifiers: TerminalModifiers = TerminalModifiers(), appCursor: Boolean = false): String? {
        val text = plain[key] ?: return null
        if (!modifiers.any) return if (appCursor) app[key] ?: text else text
        letters[key]?.let { return "$ESC[1;${modifiers.parameter}$it" }
        tildes[key]?.let { return "$ESC[$it;${modifiers.parameter}~" }
        return when {
            key == "tab" && modifiers.shift -> "$ESC[Z"
            key == "backspace" && modifiers.ctrl && !modifiers.alt -> "\b"
            else -> (if (modifiers.alt) ESC else "") + text
        }
    }

    /** What typed [text] types with [modifiers] held: Ctrl turns its first character into a control character (when it
     *  has one), Alt prefixes ESC. */
    fun text(text: String, modifiers: TerminalModifiers): String {
        if (!(modifiers.ctrl || modifiers.alt) || text.isEmpty()) return text
        val first = text.codePointAt(0)
        val width = Character.charCount(first)
        var head = String(Character.toChars(first))
        if (modifiers.ctrl) control(first)?.let { head = it.toString() }
        return (if (modifiers.alt) ESC else "") + head + text.substring(width)
    }

    private fun control(c: Int): Char? = when (c) {
        in 0x61..0x7a -> (c - 0x60).toChar()
        in 0x40..0x5f -> (c - 0x40).toChar()
        0x20 -> 0.toChar()
        0x2f -> 0x1f.toChar()
        0x3f -> 0x7f.toChar()
        else -> null
    }
}

/**
 * What the phone's terminal says by itself (answers to the program's queries, focus reports): not typed, the
 * computer's own terminal answers (contract `replies`; Orca routes these with a query-reply flag).
 */
object TerminalReplies {
    fun isReply(text: String): Boolean {
        val esc = "\u001b"
        if (!text.startsWith(esc)) return false
        // OSC (colors and the like) and DCS (DECRQSS) answers.
        if (text.startsWith("$esc]") || text.startsWith("${esc}P")) return true
        if (!text.startsWith("$esc[") || text.length < 3) return false
        val last = text.last()
        val body = text.substring(2, text.length - 1)
        val number = { s: String, extra: String -> s.all { it.isDigit() || it == ';' || it in extra } }
        return when (last) {
            // Focus in and out.
            'I', 'O' -> body.isEmpty()
            // Device attributes, cursor position, device status.
            'c', 'R', 'n' -> number(body, "?>")
            // DECRPM (mode reports) and window reports.
            'y' -> '$' in body
            't' -> body.isNotEmpty() && number(body, "")
            else -> false
        }
    }
}

/** Typed text in order, numbered from 1; what the computer hasn't said it typed goes again (contract `limits.resendMs`). */
class TerminalInputQueue {
    data class Piece(val seq: Long, val data: String, var sentAt: Long, val scroll: Boolean = false)

    var next = 1L
        private set
    val unacked = mutableListOf<Piece>()

    /** Numbers [data] (split into pieces the computer takes); the pieces to send now. */
    fun add(data: String, now: Long, scroll: Boolean = false): List<Piece> = split(data).map { piece ->
        Piece(next++, piece, now, scroll).also { unacked += it }
    }

    /** The computer typed everything up to [seq]. */
    fun acknowledge(seq: Long) {
        unacked.removeAll { it.seq <= seq }
    }

    /** What to send again now. */
    fun due(now: Long): List<Piece> = unacked.filter { now - it.sentAt >= TerminalLimits.RESEND_MS }.onEach { it.sentAt = now }

    /** A new stream (after a reconnect): what was sent may or may not have been typed, so none of it goes again. */
    fun restart() {
        next = 1
        unacked.clear()
    }

    companion object {
        /** Pieces of at most [TerminalLimits.MAX_INPUT] bytes, not splitting a character. */
        fun split(text: String): List<String> {
            if (text.isEmpty()) return emptyList()
            if (text.toByteArray().size <= TerminalLimits.MAX_INPUT) return listOf(text)
            val pieces = mutableListOf<String>()
            val current = StringBuilder()
            var size = 0
            var i = 0
            while (i < text.length) {
                val cp = text.codePointAt(i)
                val ch = String(Character.toChars(cp))
                val n = ch.toByteArray().size
                if (size + n > TerminalLimits.MAX_INPUT && current.isNotEmpty()) {
                    pieces += current.toString()
                    current.clear()
                    size = 0
                }
                current.append(ch)
                size += n
                i += Character.charCount(cp)
            }
            if (current.isNotEmpty()) pieces += current.toString()
            return pieces
        }
    }
}

/** What a terminal on the phone shows next. */
sealed interface TerminalEvent {
    /** Draw this; once drawn, call [TerminalSession.drawn] (the computer sends more as the phone keeps up). */
    data class Step(val step: TerminalStep, val seq: Long) : TerminalEvent

    data class State(val state: TerminalSession.State) : TerminalEvent

    /** The stream ended: the agent exited or restarted, typing was turned off on the computer, the task runs in chat
     *  mode (`terminalInChat`), and the like. [error] is null when it just ended. */
    data class Ended(val error: AppError?) : TerminalEvent
}

/**
 * A task's terminal mirrored on the phone, made by [SyncEngine.openTerminal]; the screen draws its [events] and types
 * through it. Reconnects open a new stream on their own (Orca's terminal-stream-resume): the computer forgets a
 * phone's streams when it goes offline.
 */
class TerminalSession internal constructor(
    val task: Long,
    private val engine: SyncEngine,
    private val scope: CoroutineScope,
    private val now: () -> Long,
) {
    enum class State { Connecting, Live, Offline }

    private val channel = Channel<TerminalEvent>(Channel.UNLIMITED)
    val events: Flow<TerminalEvent> = channel.receiveAsFlow()
    private val lock = Mutex()
    internal var id = ""
        private set
    private var frames = TerminalFrames()
    private val input = TerminalInputQueue()
    private var drawnSeq = 0L
    private var ackedSeq = 0L
    private var state = State.Connecting
    private var open = false
    private var closed = false
    private var ticker: Job? = null
    /** The phone's size the terminal should take (`terminal_fit`), sent again with every new stream; null: the desktop's. */
    private var fitted: Pair<Int, Int>? = null

    /** Opens a new stream (also after it ended, or after a reconnect). */
    suspend fun reopen() {
        lock.withLock {
            if (closed) return
            if (open) send(TerminalWire.close(id))
            engine.terminals.forget(id)
            id = UUID.randomUUID().toString()
            frames = TerminalFrames()
            input.restart()
            drawnSeq = 0
            ackedSeq = 0
            open = true
            set(State.Connecting)
            engine.terminals.register(this, id)
            // Not sent (the computer is offline): shown offline, and opened again when it is back (relinked).
            if (!send(TerminalWire.open(id, now(), task))) {
                set(State.Offline)
            } else {
                fitted?.let { send(TerminalWire.fit(id, it.first, it.second)) }
            }
            startTicker()
        }
    }

    /** The screen is gone. */
    suspend fun close() {
        lock.withLock {
            if (closed) return
            closed = true
            ticker?.cancel()
            if (open) send(TerminalWire.close(id))
            open = false
            engine.terminals.forget(id)
            channel.close()
        }
    }

    /**
     * Shows the terminal at the phone's size, [cols] x [rows] (programs lay themselves out for it); 0 x 0: at the
     * desktop's. A computer from before this keeps its own size, and the screen fits that to the phone's width.
     */
    suspend fun fit(cols: Int, rows: Int) {
        lock.withLock {
            val next = if (cols > 0 && rows > 0) cols to rows else null
            if (next == fitted) return
            fitted = next
            if (open) send(TerminalWire.fit(id, next?.first ?: 0, next?.second ?: 0))
        }
    }

    /** The screen drew the frame [seq]: acknowledge it, so the computer sends more. */
    suspend fun drawn(seq: Long) {
        lock.withLock {
            if (seq <= drawnSeq) return
            drawnSeq = seq
            acknowledge()
        }
    }

    /** Types text from the phone's keyboard or a paste, with the key bar's held modifiers. What the phone's own
     *  terminal answered by itself ([TerminalReplies]) is not typed. */
    suspend fun type(text: String, modifiers: TerminalModifiers = TerminalModifiers()) {
        if (TerminalReplies.isReply(text)) return
        typeRaw(TerminalKeys.text(text, modifiers))
    }

    /** Scrolls a program that scrolls itself: what the page made of a swipe (wheel reports, or arrows). Not typing,
     *  so also while the phone only watches. */
    suspend fun scroll(text: String) {
        typeRaw(text, scroll = true)
    }

    /** Types a key bar key ([TerminalKeys.plain]'s names). */
    suspend fun key(name: String, modifiers: TerminalModifiers = TerminalModifiers(), appCursor: Boolean = false) {
        typeRaw(TerminalKeys.key(name, modifiers, appCursor) ?: return)
    }

    private suspend fun typeRaw(text: String, scroll: Boolean = false) {
        lock.withLock {
            if (!open || text.isEmpty()) return
            for (piece in input.add(text, now(), scroll)) send(TerminalWire.input(id, piece.seq, piece.data, piece.scroll))
        }
    }

    internal suspend fun receive(message: TerminalIncoming) {
        lock.withLock {
            if (!open || message.id != id) return
            when (message) {
                is TerminalIncoming.Output -> {
                    val output = message.output
                    if (output.input > 0) input.acknowledge(output.input)
                    for (step in frames.apply(output)) {
                        if (step == TerminalStep.Resync) {
                            send(TerminalWire.ack(id, frames.seq, resync = true))
                        } else {
                            channel.trySend(TerminalEvent.Step(step, output.seq))
                        }
                    }
                    // Live once it has a screen to show: from the first reset on.
                    if (!frames.waiting) set(State.Live)
                }
                is TerminalIncoming.End -> {
                    open = false
                    ticker?.cancel()
                    engine.terminals.forget(id)
                    channel.trySend(TerminalEvent.Ended(message.error?.let(::AppError)))
                }
            }
        }
    }

    /** The connection came back with the computer online: a new stream (the computer dropped the old one). */
    internal suspend fun relinked() {
        val again = lock.withLock { !closed && (open || state == State.Offline) }
        if (again) reopen()
    }

    internal suspend fun wentOffline() {
        lock.withLock { if (open) set(State.Offline) }
    }

    private fun set(next: State) {
        if (state == next) return
        state = next
        channel.trySend(TerminalEvent.State(next))
    }

    private suspend fun acknowledge(force: Boolean = false) {
        if (!open || !(force || drawnSeq > ackedSeq)) return
        ackedSeq = drawnSeq
        send(TerminalWire.ack(id, drawnSeq))
    }

    /** The heartbeat (an acknowledgement at least every [TerminalLimits.HEARTBEAT_MS]) and input sent again. */
    private fun startTicker() {
        ticker?.cancel()
        ticker = scope.launch {
            var beat = System.currentTimeMillis()
            while (isActive) {
                delay(1_000)
                lock.withLock {
                    if (System.currentTimeMillis() - beat >= TerminalLimits.HEARTBEAT_MS) {
                        beat = System.currentTimeMillis()
                        acknowledge(force = true)
                    }
                    if (open && state == State.Live) {
                        for (piece in input.due(now())) send(TerminalWire.input(id, piece.seq, piece.data, piece.scroll))
                    }
                }
            }
        }
    }

    private suspend fun send(json: JsonObject): Boolean = engine.sendTransient(json)
}

/** The open terminals, by stream id, for messages from the computer and the connection's changes. */
class TerminalHub {
    private val sessions = ConcurrentHashMap<String, TerminalSession>()

    internal fun register(session: TerminalSession, id: String) {
        sessions[id] = session
    }

    internal fun forget(id: String) {
        sessions.remove(id)
    }

    internal suspend fun receive(message: TerminalIncoming) {
        sessions[message.id]?.receive(message)
    }

    /** The link changed: online again reopens the streams; anything else shows them offline. */
    internal suspend fun linkChanged(online: Boolean) {
        for (session in sessions.values.toSet()) if (online) session.relinked() else session.wentOffline()
    }
}

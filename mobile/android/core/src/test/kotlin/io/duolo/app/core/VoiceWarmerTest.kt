package io.duolo.app.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.DataInputStream
import java.net.ServerSocket
import java.net.Socket
import java.security.MessageDigest
import java.util.Base64
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.concurrent.thread

/** Voice connections made before the user speaks ([VoiceWarmer]) and how long voice input waits ([VoiceTiming]). */
class VoiceWarmerTest {
    @Test
    fun warmRetryBacksOffToThirtySeconds() {
        assertEquals(listOf(2_000L, 4_000L, 8_000L, 16_000L, 30_000L, 30_000L), (0..5).map(VoiceTiming::warmRetryMs))
    }

    /** Connected and told "ready" before anyone speaks; recognition starts only once the connection is taken. */
    @Test
    fun keepsAConnectionReadyUntilTaken() = runBlocking {
        val server = FakeVoiceServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val warmer = VoiceWarmer(defaultHttp(), scope)
            warmer.keep(server.url, "t")
            withTimeout(5_000) { while (server.ready == 0) delay(20) }
            delay(100)
            assertTrue("nothing is started before speaking", server.texts.isEmpty())
            assertNull("another token gets nothing", warmer.take(server.url, "other"))
            val stream = withTimeout(5_000) {
                var taken: VoiceStream? = null
                while (taken == null) taken = warmer.take(server.url, "t").also { if (it == null) delay(20) }
                taken
            }
            assertNotNull(stream)
            stream.begin(VoiceHints())
            withTimeout(5_000) { while (server.texts.isEmpty()) delay(20) }
            assertTrue(server.texts.first().contains("\"type\":\"start\""))
            // A new one is made for next time.
            withTimeout(5_000) { while (server.ready < 2) delay(20) }
            stream.cancel()
            warmer.release()
        } finally {
            scope.cancel()
            server.close()
        }
    }

    /** A server that refuses (the day's quota used) isn't asked again every 30 seconds: only once kept anew. */
    @Test
    fun aRefusalIsNotTriedAgain() = runBlocking {
        val server = FakeVoiceServer("""{"type":"error","error":"voiceQuotaExceeded"}""")
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val warmer = VoiceWarmer(defaultHttp(), scope)
            warmer.keep(server.url, "t")
            withTimeout(5_000) { while (server.ready == 0) delay(20) }
            delay(2_500)
            warmer.keep(server.url, "t")
            delay(300)
            assertEquals("past the first retry, and kept again on the same screen", 1, server.ready)
            warmer.release()
            warmer.keep(server.url, "t")
            withTimeout(5_000) { while (server.ready < 2) delay(20) }
            warmer.release()
        } finally {
            scope.cancel()
            server.close()
        }
    }
}

/** Answers every WebSocket with `{"type":"ready"}` (or [answer]), like the server's `/v1/voice`, and records the text
 *  it's sent. */
private class FakeVoiceServer(private val answer: String = """{"type":"ready"}""") {
    private val socket = ServerSocket(0)
    val url = "http://127.0.0.1:${socket.localPort}"
    @Volatile var ready = 0
    val texts = CopyOnWriteArrayList<String>()

    init {
        thread(isDaemon = true) {
            while (!socket.isClosed) {
                val client = runCatching { socket.accept() }.getOrNull() ?: break
                thread(isDaemon = true) { runCatching { serve(client) } }
            }
        }
    }

    private fun serve(client: Socket) {
        val input = DataInputStream(client.getInputStream())
        val headers = generateSequence { readLine(input).takeIf { it.isNotEmpty() } }.toList()
        val key = headers.first { it.startsWith("Sec-WebSocket-Key:", ignoreCase = true) }.substringAfter(':').trim()
        val accept = Base64.getEncoder().encodeToString(
            MessageDigest.getInstance("SHA-1").digest((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").toByteArray()),
        )
        val out = client.getOutputStream()
        out.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: $accept\r\n\r\n".toByteArray())
        val hello = answer.toByteArray()
        out.write(byteArrayOf(0x81.toByte(), hello.size.toByte()) + hello)
        out.flush()
        ready++
        while (true) {
            val head = input.readUnsignedByte()
            var length = (input.readUnsignedByte() and 0x7f).toLong()
            if (length == 126L) length = input.readUnsignedShort().toLong() else if (length == 127L) length = input.readLong()
            val mask = ByteArray(4).also(input::readFully)
            val payload = ByteArray(length.toInt()).also(input::readFully)
            for (i in payload.indices) payload[i] = (payload[i].toInt() xor mask[i % 4].toInt()).toByte()
            when (head and 0x0f) {
                0x1 -> texts.add(String(payload))
                0x8 -> return client.close()
                0x9 -> out.write(byteArrayOf(0x8a.toByte(), payload.size.toByte()) + payload)
            }
        }
    }

    private fun readLine(input: DataInputStream): String {
        val line = StringBuilder()
        while (true) {
            val c = input.read()
            if (c == -1 || c == '\n'.code) return line.toString().trimEnd('\r')
            line.append(c.toChar())
        }
    }

    fun close() = socket.close()
}

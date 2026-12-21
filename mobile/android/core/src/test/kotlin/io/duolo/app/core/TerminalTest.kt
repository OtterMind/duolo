package io.duolo.app.core

import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.longOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** mobile/contract/terminal.json: the same samples as the computer and iOS. */
class TerminalContractTest {
    private val contract = Repo.json("mobile/contract/terminal.json")

    private fun JsonObject.flag(key: String) = this[key]?.jsonPrimitive?.booleanOrNull == true

    @Test
    fun limitsMatchTheComputer() {
        val limits = contract.at("limits")
        assertEquals(TerminalLimits.HEARTBEAT_MS, limits.at("heartbeatMs").jsonPrimitive.long)
        assertEquals(TerminalLimits.RESEND_MS, limits.at("resendMs").jsonPrimitive.long)
        assertEquals(TerminalLimits.MAX_INPUT, limits.at("maxInput").jsonPrimitive.int)
    }

    @Test
    fun phoneMessagesMatchTheComputer() {
        val samples = contract.at("phone").jsonArray
        assertEquals(samples[0], TerminalWire.open("t-1", 1_767_225_600_000, 7))
        assertEquals(samples[1], TerminalWire.input("t-1", 1, "ls -la\r"))
        assertEquals(samples[2], TerminalWire.input("t-1", 2, "\u001b[A"))
        assertEquals(samples[3], TerminalWire.input("t-1", 3, "\u001b[<64;10;5M", scroll = true))
        assertEquals(samples[4], TerminalWire.ack("t-1", 3))
        assertEquals(samples[5], TerminalWire.ack("t-1", 3, resync = true))
        assertEquals(samples[6], TerminalWire.close("t-1"))
        assertEquals(samples[7], TerminalWire.fit("t-1", 44, 30))
        assertEquals(samples[8], TerminalWire.fit("t-1", 0, 0))
    }

    @Test
    fun computerMessagesAreUnderstood() {
        val messages = contract.at("desktop").jsonArray.map { TerminalIncoming.parse(it.jsonObject)!! }
        assertEquals(TerminalIncoming.Output(TerminalOutput("t-1", 1, reset = true, cols = 80, rows = 24, data = "JCA=")), messages[0])
        assertEquals(TerminalIncoming.Output(TerminalOutput("t-1", 2, data = "bHMNCg==", input = 1)), messages[1])
        assertEquals(TerminalIncoming.Output(TerminalOutput("t-1", 3, cols = 120, rows = 30)), messages[2])
        assertEquals(TerminalIncoming.End("t-1", "terminalEnded"), messages[3])
        assertEquals(TerminalIncoming.End("t-2", null), messages[4])
        // Other messages aren't the terminal's.
        assertNull(TerminalIncoming.parse(WireJson.parseToJsonElement("""{"v":1,"type":"http_response","id":"x","part":0,"last":0}""").jsonObject))
        assertNull(TerminalIncoming.parse(WireJson.parseToJsonElement("""{"v":2,"type":"terminal_end","id":"x"}""").jsonObject))
    }

    @Test
    fun framesApplyInOrder() {
        val frames = TerminalFrames()
        for (element in contract.at("frames").at("steps").jsonArray) {
            val step = element.jsonObject
            val f = step.getValue("frame").jsonObject
            val output = TerminalIncoming.parse(
                JsonObject(f + mapOf("v" to kotlinx.serialization.json.JsonPrimitive(1), "type" to kotlinx.serialization.json.JsonPrimitive("terminal_output"))),
            ) as TerminalIncoming.Output
            val got = frames.apply(output.output)
            val want = mutableListOf<TerminalStep>()
            if (step.flag("resync")) want += TerminalStep.Resync
            val write = step["write"]
            val reset = step["reset"]?.jsonArray
            if (reset != null && reset.size == 2) {
                want += TerminalStep.Reset(reset[0].jsonPrimitive.int, reset[1].jsonPrimitive.int, write!!.jsonPrimitive.content.toByteArray())
            } else if (write != null && write != JsonNull) {
                val resize = step["resize"]?.jsonArray
                if (resize != null && resize.size == 2) want += TerminalStep.Resize(resize[0].jsonPrimitive.int, resize[1].jsonPrimitive.int)
                want += TerminalStep.Write(write.jsonPrimitive.content.toByteArray())
            }
            assertEquals("frame ${output.output.seq}", want, got)
            step["ack"]?.jsonPrimitive?.longOrNull?.let { assertEquals(it, frames.seq) }
        }
    }

    @Test
    fun keysTypeWhatTheContractSays() {
        val keys = contract.at("keys")
        for ((name, text) in keys.at("plain").jsonObject) assertEquals(name, text.jsonPrimitive.content, TerminalKeys.key(name))
        for ((name, text) in keys.at("app").jsonObject) assertEquals("app $name", text.jsonPrimitive.content, TerminalKeys.key(name, appCursor = true))
        for (c in keys.at("modified").jsonArray) {
            val o = c.jsonObject
            val modifiers = TerminalModifiers(o.flag("ctrl"), o.flag("alt"), o.flag("shift"))
            assertEquals("$o", o.getValue("types").jsonPrimitive.content, TerminalKeys.key(o.getValue("key").jsonPrimitive.content, modifiers, o.flag("app")))
        }
        for (c in keys.at("text").jsonArray) {
            val o = c.jsonObject
            val modifiers = TerminalModifiers(o.flag("ctrl"), o.flag("alt"))
            assertEquals("$o", o.getValue("types").jsonPrimitive.content, TerminalKeys.text(o.getValue("text").jsonPrimitive.content, modifiers))
        }
    }

    @Test
    fun repliesAreNotTyped() {
        for (t in contract.at("replies").at("drop").jsonArray) assertTrue(t.toString(), TerminalReplies.isReply(t.jsonPrimitive.content))
        for (t in contract.at("replies").at("keep").jsonArray) assertFalse(t.toString(), TerminalReplies.isReply(t.jsonPrimitive.content))
    }
}

class TerminalInputTest {
    @Test
    fun numbersInputAndSendsAgainWhatWasNotTyped() {
        val queue = TerminalInputQueue()
        assertEquals(listOf(1L), queue.add("ls", 0).map { it.seq })
        queue.add("\r", 0)
        assertTrue(queue.due(1_000).isEmpty())
        assertEquals(listOf(1L, 2L), queue.due(3_000).map { it.seq })
        queue.acknowledge(1)
        assertEquals(listOf(2L), queue.due(7_000).map { it.seq })
        queue.acknowledge(2)
        assertTrue(queue.unacked.isEmpty())
        queue.restart()
        assertEquals(listOf(1L), queue.add("x", 0).map { it.seq })
    }

    @Test
    fun scrollingIsSentAgainAsScrolling() {
        val queue = TerminalInputQueue()
        queue.add("\u001b[A", 0, scroll = true)
        queue.add("x", 0)
        assertEquals(listOf(true, false), queue.due(3_000).map { it.scroll })
    }

    @Test
    fun splitsALongPasteWithoutBreakingCharacters() {
        val text = "中".repeat(TerminalLimits.MAX_INPUT)
        val pieces = TerminalInputQueue.split(text)
        assertTrue(pieces.size > 1)
        assertTrue(pieces.all { it.toByteArray().size <= TerminalLimits.MAX_INPUT })
        assertEquals(text, pieces.joinToString(""))
    }
}

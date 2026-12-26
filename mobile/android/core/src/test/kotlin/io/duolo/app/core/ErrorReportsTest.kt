package io.duolo.app.core

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class ErrorReportsTest {
    private val file = File(Files.createTempDirectory("reports").toFile(), "reports.json")
    private val record = ErrorReport.ended("ANR", "0.3.0", "arm64-v8a")

    @Test
    fun matchesTheContract() = runBlocking {
        val contract = Repo.json("mobile/contract/reports.json")
        val ours = contract.at("accepted").jsonArray.filter { it.at("record").at("os").jsonPrimitive.content == "android" }
        assertEquals(2, ours.size)
        for (sample in ours) {
            val report = Json.decodeFromJsonElement(ErrorReport.serializer(), sample)
            val queue = ErrorReportQueue(File(file.parentFile, "${sample.hashCode()}.json"))
            repeat(report.count) { queue.add(report.record, report.day) }
            queue.send("2026-12-27") { body ->
                assertEquals(sample, Json.parseToJsonElement(body).at("reports").jsonArray.single())
                ErrorReportQueue.Answer.Taken
            }
            assertEquals(listOf(report), queue.sent)
        }
        assertEquals(contract.at("officialServers").jsonArray.map { it.jsonPrimitive.content }, ErrorReport.officialServers)
    }

    @Test
    fun anExceptionKeepsItsPlaceAndNotItsText() {
        val error = RuntimeException("outer", IllegalStateException("cannot open /sdcard/private"))
        val record = ErrorReport.uncaught(error, "0.3.0", "arm64-v8a")
        assertEquals("IllegalStateException", record.name)
        assertEquals("ErrorReportsTest.kt", record.frames.first().file)
        assertFalse(record.toString().contains("private"))
    }

    @Test
    fun countsAndSendsOnceADay() = runBlocking {
        val queue = ErrorReportQueue(file)
        queue.add(record, "2026-12-26")
        queue.add(record, "2026-12-27")
        assertEquals(listOf(ErrorReport("2026-12-26", 2, record)), ErrorReportQueue(file).pending)
        queue.send("2026-12-27") { ErrorReportQueue.Answer.Later }
        assertEquals(1, queue.pending.size)
        queue.send("2026-12-27") { ErrorReportQueue.Answer.Taken }
        assertTrue(queue.pending.isEmpty())
        queue.add(record, "2026-12-27")
        queue.send("2026-12-27") { throw AssertionError("sent twice on a day") }
        queue.send("2026-12-28") { ErrorReportQueue.Answer.Refused }
        assertTrue(queue.pending.isEmpty())
        assertEquals(1, queue.sent.size)
    }

    @Test
    fun onlyOfficialServers() {
        assertTrue(ErrorReport.isOfficial("https://duolo.io/"))
        assertFalse(ErrorReport.isOfficial("https://duolo.example.com"))
    }
}

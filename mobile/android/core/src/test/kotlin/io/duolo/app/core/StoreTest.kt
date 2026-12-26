package io.duolo.app.core

import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.file.Files

private fun taskEvents(range: IntRange, task: Int = 3, text: String = "m"): List<TaskEvent> =
    WireJson.parseToJsonElement(
        range.joinToString(",", "[", "]") { """{"task":$task,"seq":$it,"at":1,"type":"message","speaker":"agent","agent":0,"text":"$text$it"}""" },
    ).jsonArray.map { TaskEvent.parse(it.jsonObject) }

private fun store(db: Db = JdbcDb()): LocalStore =
    LocalStore(db).also { it.add(Computer("mac", "Mac", "mac", "https://duolo.test", "phone", ""), 1) }

private fun texts(timeline: Timeline) = timeline.items.mapNotNull { (it as? Timeline.Item.Agent)?.text }

class StoreTest {
    @Test
    fun iconsAreKeptByTheirHash() {
        val store = store()
        val icon = AgentIcon("toy", "3f2a9c0b1d4e5f60", 16.0, 16.0, listOf(IconPath("M0 0h4v4z", evenOdd = true)))
        assertNull(store.agentIcon(icon.icon))
        store.saveAgentIcon(icon)
        assertEquals(icon, store.agentIcon(icon.icon))
    }

    @Test
    fun anOpenTaskReadsOnlyTheEventsThatAreNew() {
        val store = store()
        store.append(taskEvents(1..3), 3, 3, "mac")
        val live = LiveTimeline(3)
        assertTrue(live.refresh(store, "mac"))
        assertEquals(listOf("m1", "m2", "m3"), texts(live.timeline))
        assertFalse("nothing new", live.refresh(store, "mac"))
        store.append(taskEvents(4..5), 3, 5, "mac")
        assertEquals(listOf(4L, 5L), store.events("mac", 3, after = 3).map { it.seq })
        assertTrue(live.refresh(store, "mac"))
        assertEquals(listOf("m1", "m2", "m3", "m4", "m5"), texts(live.timeline))
        assertEquals("the same as reading it all", Timeline(store.events("mac", 3)).items, live.timeline.items)
    }

    /** An agent that failed to start leaves only its state: read, with nothing to show. */
    @Test
    fun aTaskWithNothingSaidIsReadAllTheSame() {
        val store = store()
        val live = LiveTimeline(3)
        live.refresh(store, "mac")
        assertEquals(0L, live.last)
        val events = WireJson.parseToJsonElement(
            """[{"task":3,"seq":1,"at":1,"type":"task_created","title":"t","branch":"b"},{"task":3,"seq":2,"at":2,"type":"status","agent":0,"status":"failed"}]""",
        ).jsonArray.map { TaskEvent.parse(it.jsonObject) }
        store.append(events, 3, 2, "mac")
        assertTrue("the page hears of it", live.refresh(store, "mac"))
        assertEquals(2L, live.last)
        assertTrue(live.timeline.items.isEmpty())
    }

    @Test
    fun emptyConversationsAreTheContracts() {
        val contract = Repo.json("mobile/contract/behavior.json").at("emptyConversation")
        assertEquals(contract.at("waitMs").jsonPrimitive.content.toLong(), EmptyConversation.WAIT_MS)
        for (c in contract.at("cases").jsonArray) {
            val text = { key: String -> c.at(key).jsonPrimitive.content }
            val shown = EmptyConversation.of(
                text("seq").toLong(), text("stored").toLong(), TaskRow.State.of(text("state"), 0), text("waited").toBoolean(), text("sending").toBoolean(),
            )
            assertEquals(text("name"), text("out"), shown.code)
        }
    }

    @Test
    fun anOpenTaskReadsItAllAgainWhenTheComputerStartedOver() {
        val store = store()
        store.append(taskEvents(4..6), 3, 6, "mac")
        val live = LiveTimeline(3)
        live.refresh(store, "mac")
        // The computer's log is shorter than what the phone kept: the phone's go, and it starts again from the first.
        store.append(taskEvents(1..2), 3, 2, "mac")
        assertTrue(live.refresh(store, "mac"))
        assertEquals(listOf("m1", "m2"), texts(live.timeline))
        store.save(WireJson.decodeFromString<Overview>("""{"rev":2,"tasks":[]}"""), "mac")
        assertTrue("gone with its task", live.refresh(store, "mac"))
        assertTrue(live.timeline.items.isEmpty())
    }

    @Test
    fun anOpenTaskNoticesALogThatStartedOverAndGrewBack() {
        val store = store()
        store.append(taskEvents(1..2, text = "old"), 3, 2, "mac")
        val live = LiveTimeline(3)
        live.refresh(store, "mac")
        store.append(taskEvents(1..1, text = "new"), 3, 1, "mac")
        store.append(taskEvents(2..2, text = "new"), 3, 2, "mac")
        assertTrue(live.refresh(store, "mac"))
        assertEquals(listOf("new1", "new2"), texts(live.timeline))
    }

    @Test
    fun readsSeeWhatWasJustWritten() {
        val dir = Files.createTempDirectory("duolo")
        val db = JdbcDb(dir.resolve("duolo.sqlite").toString())
        try {
            val store = store(db)
            assertEquals(listOf("mac"), store.computers().map { it.id })
            store.append(taskEvents(1..2), 3, 2, "mac")
            assertEquals(2L, store.lastSeq("mac", 3))
            assertEquals(1L..2L, store.eventRange("mac", 3))
            assertNull(store.eventRange("mac", 4))
        } finally {
            db.close()
            dir.toFile().deleteRecursively()
        }
    }
}

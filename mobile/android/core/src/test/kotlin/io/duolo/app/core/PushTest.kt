package io.duolo.app.core

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

/** 推送通知：解开电脑加密的内容、按契约里的样例显示。和 iOS 的 PushTests 一样。 */
class PushTest {
    private val crypto = Repo.json("mobile/contract/crypto.json")
    private val behavior = Repo.json("mobile/contract/behavior.json")
    private val JsonElement.string get() = jsonPrimitive.content
    private fun bytes(v: JsonElement) = Base64.getDecoder().decode(v.string)
    private val channel = SecureChannel(bytes(crypto.at("phone").at("privateKey")), bytes(crypto.at("desktop").at("publicKey")), bytes(crypto.at("secret")))

    @Test
    fun opensTheSealedNotice() {
        val body = crypto.at("messages").jsonArray.first { it.at("id").string == "p-1" }.at("body").string
        val notice = PushEnvelope("p-1", "desktop-1", body).open(channel, "phone-1")
        assertEquals(3L, notice?.task)
        assertEquals("Export orders as CSV", notice?.title)
        // 改过编号的、发给别的手机的、不是通知的都不显示。
        assertNull(PushEnvelope("p-2", "desktop-1", body).open(channel, "phone-1"))
        assertNull(PushEnvelope("p-1", "desktop-1", body).open(channel, "phone-2"))
        val result = crypto.at("messages").jsonArray[1]
        assertNull(PushEnvelope(result.at("id").string, "desktop-1", result.at("body").string).open(channel, "phone-1"))
    }

    @Test
    fun readsTheEnvelopeFromTheData() {
        assertEquals(PushEnvelope("p-1", "desktop-1", "x"), PushEnvelope.of(mapOf("id" to "p-1", "from" to "desktop-1", "body" to "x")))
        assertNull(PushEnvelope.of(mapOf("id" to "p-1")))
    }

    @Test
    fun displaysLikeTheContract() {
        val dir = Repo.root.resolve("locales")
        val t = Localizer("en") { dir.resolve(it).inputStream() }
        val notifications = behavior.at("notifications")
        assertTrue(t(notifications.at("fallback").string) != notifications.at("fallback").string)
        for (c in notifications.at("cases").jsonArray) {
            val (title, body) = WireJson.decodeFromJsonElement<Notice>(c.at("notice")).display(t)
            assertEquals(c.at("name").string, c.at("title").string, title)
            assertEquals(c.at("name").string, c.at("body").string, body)
        }
    }

    /** Which delivered notifications an overview from the computer withdraws. Same as iOS's. */
    @Test
    fun withdrawsLikeTheContract() {
        for (c in behavior.at("withdraw").at("cases").jsonArray) {
            val n = c.at("notification")
            val task = c.at("task")
            val now = if (task is JsonNull) null else task.at("state").jsonPrimitive.content to task.at("waiting").jsonArray.map { it.jsonPrimitive.content }
            val keys = n.at("keys").jsonArray.map { it.jsonPrimitive.content }
            assertEquals(c.at("name").toString(), c.at("stale").jsonPrimitive.content == "true", Notice.isStale(n.at("state").jsonPrimitive.content, keys, now))
        }
    }

    /** Which pushes go to the "Needs you" channel: what needs the user now. */
    @Test
    fun urgencyLikeTheContract() {
        for (c in behavior.at("pushLevels").at("cases").jsonArray) {
            val notice = WireJson.decodeFromJsonElement<Notice>(kotlinx.serialization.json.buildJsonObject {
                put("task", kotlinx.serialization.json.JsonPrimitive(1))
                c.at("notice").jsonObject.forEach { (key, value) -> put(key, value) }
            })
            assertEquals(c.at("notice").toString(), c.at("urgent").jsonPrimitive.content == "true", notice.isUrgent)
        }
    }
}

/** What a computer, or the host a task is on, can do (contract `features`). Same as iOS's FeatureTests. */
class FeatureTest {
    private val behavior = Repo.json("mobile/contract/behavior.json")

    @Test
    fun availabilityLikeTheContract() {
        for (c in behavior.at("features").at("cases").jsonArray) {
            val project = c.at("project").jsonObject
            val overview = Overview(
                rev = 1,
                features = c.at("features").jsonArray.map { it.jsonPrimitive.content },
                projects = listOf(
                    ProjectOverview(
                        id = "p", name = "shop",
                        host = project["host"]?.jsonPrimitive?.content,
                        missing = project.getValue("missing").jsonArray.map { it.jsonPrimitive.content },
                    ),
                ),
            )
            val task = TaskOverview(id = 3, project = "p", title = "t", status = "idle", writer = AgentOption("claude", "Claude"), reviewer = AgentOption("codex", "Codex"), updatedAt = 1)
            val out = when (overview.availability(c.at("feature").jsonPrimitive.content, task)) {
                Availability.Available -> "available"
                Availability.ComputerTooOld -> "computerTooOld"
                is Availability.HostTooOld -> "hostTooOld"
            }
            assertEquals(c.at("name").jsonPrimitive.content, c.at("out").jsonPrimitive.content, out)
        }
    }

    @Test
    fun hostAgentsLikeTheContract() {
        val contract = behavior.at("hostAgents")
        val all = WireJson.decodeFromJsonElement<List<AgentOption>>(contract.at("agents"))
        for (c in contract.at("cases").jsonArray) {
            val project = c.at("task").at("project").jsonPrimitive.content
            val host = c.at("task").jsonObject["host"]?.jsonPrimitive?.content
            val own = c.jsonObject["projectAgents"]?.let { WireJson.decodeFromJsonElement<List<AgentOption>>(it) }
            val overview = Overview(rev = 1, agents = all, projects = listOf(ProjectOverview(id = project, name = "shop", host = host, agents = own)))
            val task = TaskOverview(id = 3, project = project, host = host, title = "t", status = "idle", writer = AgentOption("claude", "Claude"), reviewer = AgentOption("codex", "Codex"), updatedAt = 1)
            val out = c.at("out").jsonArray.map { it.jsonPrimitive.content }
            assertEquals(c.at("name").jsonPrimitive.content, out, overview.agentsFor(task).map { it.kind })
        }
    }
}

/** The handoff sheet and how usage reads (contract `handoff`, `usage`). Same as iOS's HandoffTests. */
class HandoffTest {
    private val behavior = Repo.json("mobile/contract/behavior.json")
    private val handoff = behavior.at("handoff")

    private fun JsonElement.text(key: String) = jsonObject[key]?.takeIf { it !is JsonNull }?.jsonPrimitive?.content

    private fun task(o: JsonElement) = TaskOverview(
        id = 3, project = "p", title = "t", status = o.text("status") ?: "idle", updatedAt = 1,
        writer = AgentOption(o.text("writer") ?: "claude", "W"),
        reviewer = AgentOption(o.text("reviewer") ?: "codex", "R"),
        state = o.text("state") ?: "not_started",
        inPlace = o.text("inPlace") == "true",
        resumable = o.jsonObject["resumable"]?.jsonArray?.map { it.jsonPrimitive.content } ?: emptyList(),
    )

    @Test
    fun likeTheContract() {
        val agents = WireJson.decodeFromJsonElement<List<AgentOption>>(handoff.at("agents"))
        val onlyWriter = task(handoff.at("defaults").jsonArray.first())
        assertEquals(onlyWriter.writer.kind, Handoff.defaultAgent(onlyWriter, listOf(onlyWriter.writer)))
        for (c in handoff.at("defaults").jsonArray) {
            assertEquals(c.text("name"), c.text("out"), Handoff.defaultAgent(task(c), agents))
        }
        for (c in handoff.at("cases").jsonArray) {
            val to = agents.first { it.kind == c.text("to") }
            val mode = HandoffMode.valueOf(c.text("mode")!!.uppercase())
            val out = c.at("out")
            val expected = Handoff.Check(out.text("blocked"), out.text("foot"), out.text("action")!!, out.text("confirm") == "true")
            assertEquals(c.text("name"), expected, Handoff.check(task(c.at("task")), to, mode))
        }
    }

    @Test
    fun usageReadsLikeTheDesktop() {
        val dir = Repo.root.resolve("locales")
        val t = Localizer("en") { dir.resolve(it).inputStream() }
        for (c in behavior.at("usage").at("windows").jsonArray) {
            assertEquals(c.text("out"), Usage.windowName(t, c.text("minutes")!!.toInt(), c.text("model")))
        }
        for (c in behavior.at("usage").at("durations").jsonArray) {
            assertEquals(c.text("out"), Usage.duration(t, c.text("seconds")!!.toLong()))
        }
    }
}

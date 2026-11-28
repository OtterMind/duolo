package io.duolo.app.core

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonArray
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
}

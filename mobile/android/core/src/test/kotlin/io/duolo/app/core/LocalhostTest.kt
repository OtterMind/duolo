package io.duolo.app.core

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

private val JsonElement.string get() = jsonPrimitive.content

/** mobile/contract/localhost.json：和电脑、iOS 用同一组样例。 */
class LocalhostContractTest {
    private val contract = Repo.json("mobile/contract/localhost.json")

    private fun target(o: JsonObject): LocalhostTarget? =
        o["port"]?.takeIf { it != JsonNull }?.let { LocalhostTarget(it.jsonPrimitive.int, o.getValue("path").string) }

    @Test
    fun limitsMatchTheDesktop() {
        assertEquals(Localhost.MAX_RESPONSE, contract.at("limits").at("maxResponse").jsonPrimitive.int)
        assertEquals(Localhost.MAX_REQUEST_BODY, contract.at("limits").at("maxRequestBody").jsonPrimitive.int)
    }

    @Test
    fun requestsMatchTheDesktop() {
        for (c in contract.at("wire").at("phone").jsonArray) {
            val json = c.at("json").jsonObject
            val request = LocalhostRequest(
                target(json)!!,
                json.getValue("method").string,
                json.getValue("headers").jsonArray.map { it.jsonArray[0].string to it.jsonArray[1].string },
                Base64.getDecoder().decode(json.getValue("body").string),
                json.getValue("id").string,
                json.getValue("at").jsonPrimitive.long,
            )
            assertEquals(c.at("name").string, json, request.toJson())
        }
    }

    @Test
    fun responsesAreUnderstood() {
        val frames = contract.at("wire").at("desktop").jsonArray.map { LocalhostFrame.parse(it.at("json").jsonObject)!! }
        assertEquals(200, frames[0].status)
        assertEquals(3, frames[0].headers?.size)
        assertEquals(null, frames[1].status)
        assertEquals("localhostUnreachable", frames[2].error)
        assertNull(LocalhostFrame.parse(WireJson.parseToJsonElement("""{"v":1,"type":"sync"}""").jsonObject))
    }

    @Test
    fun parsesLinksAndInput() {
        for (c in contract.at("links").jsonArray) assertEquals(c.at("input").string, target(c.jsonObject), LocalhostTarget.link(c.at("input").string))
        for (c in contract.at("inputs").jsonArray) assertEquals(c.at("input").string, target(c.jsonObject), LocalhostTarget.input(c.at("input").string))
        for (c in contract.at("addresses").jsonArray) {
            val t = target(c.jsonObject)!!
            assertEquals(c.at("url").string, t.url)
            assertEquals(c.at("local").string, t.local)
        }
    }

    @Test
    fun findsLinksInText() {
        for (c in contract.at("find").jsonArray) {
            assertEquals(c.at("text").string, c.at("found").jsonArray.map { it.string }, LocalhostTarget.find(c.at("text").string))
        }
    }

    @Test
    fun followsRedirectsOnlyOnThisComputer() {
        for (c in contract.at("redirects").jsonArray) {
            val from = target(c.jsonObject)!!
            val to = c.at("to").takeIf { it != JsonNull }?.let { target(it.jsonObject) }
            assertEquals(c.at("location").string, to, from.redirect(c.at("location").string))
        }
    }

    @Test
    fun assemblesParts() {
        for (c in contract.at("assembly").jsonArray) {
            val name = c.at("name").string
            val assembler = LocalhostAssembler()
            var done: LocalhostAssembler.Done? = null
            var error: AppError? = null
            for (f in c.at("frames").jsonArray) {
                try {
                    assembler.add(LocalhostFrame.parse(f.jsonObject)!!)?.let { done = it }
                } catch (e: AppError) {
                    error = e
                }
            }
            val expect = c.at("expect").jsonObject
            when {
                "pending" in expect -> assertTrue(name, done == null && error == null)
                "error" in expect -> assertEquals(name, expect.getValue("error").string, error?.code)
                else -> {
                    assertEquals(name, expect.getValue("status").jsonPrimitive.int, done!!.status)
                    assertEquals(name, expect.getValue("headers").jsonArray.map { it.jsonArray[0].string to it.jsonArray[1].string }, done!!.headers)
                    assertArrayEquals(name, Base64.getDecoder().decode(expect.getValue("body").string), done!!.body)
                }
            }
        }
    }
}

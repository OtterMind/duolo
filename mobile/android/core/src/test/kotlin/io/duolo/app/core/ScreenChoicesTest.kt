package io.duolo.app.core

import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Test

/** The question and options read off a terminal's screen, as the contract has them. Same as iOS's. */
class ScreenChoicesTest {
    private val behavior = Repo.json("mobile/contract/behavior.json")

    @Test
    fun readsLikeTheContract() {
        for (c in behavior.at("screenChoices").at("cases").jsonArray) {
            fun strings(key: String) = c.at(key).jsonArray.map { it.jsonPrimitive.content }
            val got = ScreenChoices.read(c.at("screen").jsonPrimitive.content)
            val options = c.at("options").jsonArray.map {
                ScreenChoices.Option(
                    it.at("key").jsonPrimitive.content, it.at("text").jsonPrimitive.content,
                    it.at("detail").jsonArray.map { d -> d.jsonPrimitive.content }, it.at("current").jsonPrimitive.content == "true",
                )
            }
            val name = c.at("name").toString()
            assertEquals(name, strings("question"), got.question)
            assertEquals(name, options, got.options)
            assertEquals(name, strings("footer"), got.footer)
        }
    }
}

package io.duolo.app.core

import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Test

/** The task page's rotating input hints and its next-step line, as the contract has them. Same as iOS's. */
class ComposerHintTest {
    private val behavior = Repo.json("mobile/contract/behavior.json")

    @Test
    fun ordersLikeTheContract() {
        assertEquals(ComposerHint.LEARNED_AFTER.toString(), behavior.at("composerHints").at("learnedAfter").jsonPrimitive.content)
        for (c in behavior.at("composerHints").at("cases").jsonArray) {
            fun flag(key: String) = c.at(key).jsonPrimitive.content == "true"
            val hints = ComposerHint.order(
                flag("working"), flag("changes"), flag("terminal"), flag("handoff"), flag("images"), flag("deliver"), flag("learned"),
            )
            assertEquals(c.at("name").toString(), c.at("hints").jsonArray.map { it.jsonPrimitive.content }, hints.map { it.wire })
        }
    }

    @Test
    fun nextStepLikeTheContract() {
        for (c in behavior.at("nextStep").at("cases").jsonArray) {
            fun flag(key: String) = c.at(key).jsonPrimitive.content == "true"
            val shows = NextStep.shows(flag("changes"), flag("deliver"), flag("working"), flag("reviewing"), flag("typing"), flag("dismissed"))
            assertEquals(c.at("name").toString(), flag("out"), shows)
        }
    }
}

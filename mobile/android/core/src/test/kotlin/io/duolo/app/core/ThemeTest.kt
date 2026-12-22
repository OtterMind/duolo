package io.duolo.app.core

import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Legacy desktop theme decoding: the cases in mobile/contract/wire.json (`theme`), shared with iOS ThemeTests. */
class ThemeTest {
    private val contract = Repo.json("mobile/contract/wire.json").at("theme")

    @Test
    fun readsOnlyHexColors() {
        for (pair in contract.at("hex").at("valid").jsonArray) {
            val (hex, rgb) = pair.jsonArray.map { it.jsonPrimitive.content }
            assertEquals(hex, rgb.toLong(16), PhoneTheme.rgb(hex))
        }
        for (bad in contract.at("hex").at("invalid").jsonArray) {
            assertNull(bad.toString(), PhoneTheme.rgb(bad.jsonPrimitive.content))
        }
    }

    @Test
    fun legacyOverviewsRemainReadable() {
        fun set(colors: JsonObject) = colors.mapValues { PhoneTheme.rgb(it.value.jsonPrimitive.content)!! }
        for (c in contract.at("overviews").jsonArray) {
            val name = c.at("name").jsonPrimitive.content
            val overview = WireJson.decodeFromJsonElement(Overview.serializer(), c.at("overview").jsonObject)
            val colors = c.at("colors")
            if (colors is JsonNull) {
                assertNull(name, overview.theme)
            } else {
                val theme = checkNotNull(overview.theme) { name }
                assertEquals(name, set(colors.at("light").jsonObject), theme.colors(false))
                assertEquals(name, set(colors.at("dark").jsonObject), theme.colors(true))
            }
        }
    }
}

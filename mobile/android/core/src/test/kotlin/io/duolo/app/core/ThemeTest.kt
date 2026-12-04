package io.duolo.app.core

import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** The computer's theme on the phone: the cases in mobile/contract/wire.json (`theme`), shared with iOS ThemeTests. */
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
    fun overviewThemesBecomeTheSameColorsAsOnIos() {
        fun set(colors: JsonObject) = colors.mapValues { PhoneTheme.rgb(it.value.jsonPrimitive.content)!! }
        for (c in contract.at("overviews").jsonArray) {
            val name = c.at("name").jsonPrimitive.content
            val overview = WireJson.decodeFromJsonElement(Overview.serializer(), c.at("overview").jsonObject)
            val expected = (c.at("colors") as? JsonObject)?.let { PhoneTheme.Colors(set(it.at("light").jsonObject), set(it.at("dark").jsonObject)) }
            if (c.at("colors") !is JsonNull) assertEquals(name, true, expected != null)
            assertEquals(name, expected, PhoneTheme.colors(overview.theme, c.at("follow").jsonPrimitive.boolean))
        }
    }
}

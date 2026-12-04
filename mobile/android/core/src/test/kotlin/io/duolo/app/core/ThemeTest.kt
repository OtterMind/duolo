package io.duolo.app.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** The computer's theme on the phone (same cases as iOS ThemeTests). */
class ThemeTest {
    @Test
    fun readsOnlyHexColors() {
        assertEquals(0x07C160L, PhoneTheme.rgb("#07c160"))
        assertEquals(0xFFFFFFL, PhoneTheme.rgb("#FFFFFF"))
        for (bad in listOf("07c160", "#07c16", "#07c1600", "#07c16g", "#+7c160", "#１２３４５６", "#١٢٣٤٥٦", "red", "")) assertNull(bad, PhoneTheme.rgb(bad))
    }

    @Test
    fun picksTheSetForTheAppearance() {
        val theme = PhoneTheme(light = mapOf("bg" to "#ffffff", "text" to "oops"), dark = mapOf("bg" to "#000000"))
        assertEquals(mapOf("bg" to 0xFFFFFFL), theme.colors(false))
        assertEquals(mapOf("bg" to 0x000000L), theme.colors(true))
    }

    @Test
    fun followsTheComputerOnlyWhenAsked() {
        val theme = PhoneTheme(light = mapOf("green" to "#00ff00"), dark = mapOf("green" to "#008800"))
        assertEquals(PhoneTheme.Colors(mapOf("green" to 0x00FF00L), mapOf("green" to 0x008800L)), PhoneTheme.colors(theme, true))
        assertNull(PhoneTheme.colors(theme, false))
        assertNull(PhoneTheme.colors(null, true))
    }

    @Test
    fun aBrokenThemeDoesNotBreakTheOverview() {
        fun overview(json: String) = WireJson.decodeFromJsonElement(Overview.serializer(), Json.parseToJsonElement(json).jsonObject)
        val o = overview("""{"rev": 1, "theme": {"light": 3, "dark": {"bg": "#101010", "text": 7}}}""")
        assertEquals(emptyMap<String, String>(), o.theme?.light)
        assertEquals(mapOf("bg" to 0x101010L), o.theme?.colors(true))
        assertNull(overview("""{"rev": 1}""").theme)
    }
}

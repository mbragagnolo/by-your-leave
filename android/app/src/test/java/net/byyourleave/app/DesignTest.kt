package net.byyourleave.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** #140, Behavior: "Design file shape" and "Bad design files". */
class DesignTest {
    private val full = """
        { "version": 1, "name": "Shoggoth", "icon": "icon.png",
          "colors": { "background": "#101010", "surface": "#202020", "text": "#f0f0f0",
                      "muted": "#808080", "accent": "#ff8800", "on_accent": "#000000",
                      "danger": "#cc0000" } }
    """

    @Test
    fun a_version_1_file_gives_its_name_and_its_seven_colours() {
        val d = Designs.parse(full)
        assertEquals("Shoggoth", d.name)
        assertEquals(0xFF101010, d.colors.background)
        assertEquals(0xFF202020, d.colors.surface)
        assertEquals(0xFFF0F0F0, d.colors.text)
        assertEquals(0xFF808080, d.colors.muted)
        assertEquals(0xFFFF8800, d.colors.accent)
        assertEquals(0xFF000000, d.colors.onAccent)
        assertEquals(0xFFCC0000, d.colors.danger)
    }

    @Test
    fun a_missing_colour_takes_the_default_and_unknown_keys_are_ignored() {
        val d = Designs.parse("""{ "version": 1, "name": "N", "extra": [1], "colors": { "accent": "#123456", "glow": "#ffffff" } }""")
        assertEquals("N", d.name)
        assertEquals(0xFF123456, d.colors.accent)
        assertEquals(Designs.DEFAULT.colors.background, d.colors.background)
        assertEquals(Designs.DEFAULT.colors.danger, d.colors.danger)
    }

    @Test
    fun a_colour_that_is_not_rrggbb_takes_the_default() {
        val d = Designs.parse("""{ "version": 1, "name": "N", "colors": { "accent": "red", "text": "#12345", "muted": "#1234567" } }""")
        assertEquals(Designs.DEFAULT.colors.accent, d.colors.accent)
        assertEquals(Designs.DEFAULT.colors.text, d.colors.text)
        assertEquals(Designs.DEFAULT.colors.muted, d.colors.muted)
    }

    @Test
    fun a_file_that_is_not_json_or_of_another_version_is_the_default() {
        assertEquals(Designs.DEFAULT, Designs.parse("{ not json"))
        assertEquals(Designs.DEFAULT, Designs.parse("""{ "version": 2, "name": "Later" }"""))
        assertEquals(Designs.DEFAULT, Designs.parse("""[1, 2]"""))
        assertEquals(Designs.DEFAULT, Designs.parse(null))
        assertEquals(Designs.DEFAULT, Designs.parse(""))
    }

    @Test
    fun an_empty_or_missing_name_takes_the_default_name() {
        assertEquals(Designs.DEFAULT.name, Designs.parse("""{ "version": 1, "name": "  " }""").name)
        assertEquals(Designs.DEFAULT.name, Designs.parse("""{ "version": 1 }""").name)
    }

    @Test
    fun the_default_is_the_dashboards_built_in_file() {
        // crates/by-your-leave-dashboard/pages/design.json
        val c = Designs.DEFAULT.colors
        assertEquals("By Your Leave", Designs.DEFAULT.name)
        assertEquals(0xFFFFFFFF, c.background)
        assertEquals(0xFFF4F4F5, c.surface)
        assertEquals(0xFF18181B, c.text)
        assertEquals(0xFF888888, c.muted)
        assertEquals(0xFF1D4ED8, c.accent)
        assertEquals(0xFFFFFFFF, c.onAccent)
        assertEquals(0xFFB91C1C, c.danger)
    }

    @Test
    fun colours_are_read_as_rrggbb_only() {
        assertEquals(0xFFABCDEF, Designs.colour("#abcdef"))
        assertEquals(0xFFABCDEF, Designs.colour("#ABCDEF"))
        assertNull(Designs.colour("abcdef"))
        assertNull(Designs.colour("#abcdeg"))
        assertNull(Designs.colour("#abc"))
        assertNull(Designs.colour(null))
    }
}

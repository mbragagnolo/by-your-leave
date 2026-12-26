package net.byyourleave.app

import org.json.JSONObject

/** A design file's colours, as opaque ARGB. */
data class Colors(
    val background: Long,
    val surface: Long,
    val text: Long,
    val muted: Long,
    val accent: Long,
    val onAccent: Long,
    val danger: Long,
)

/** What the app is named and coloured by (D-123): the dashboard's `/design.json`. */
data class Design(val name: String, val colors: Colors)

object Designs {
    /** The dashboard's built-in file, `crates/by-your-leave-dashboard/pages/design.json`. */
    val DEFAULT = Design(
        "By Your Leave",
        Colors(
            background = 0xFFFFFFFF,
            surface = 0xFFF4F4F5,
            text = 0xFF18181B,
            muted = 0xFF888888,
            accent = 0xFF1D4ED8,
            onAccent = 0xFFFFFFFF,
            danger = 0xFFB91C1C,
        ),
    )

    /**
     * The design in [text], a design file of version 1. A file that is not
     * JSON, is of another version, or is missing is the default; a name or a
     * colour it lacks, or gives wrong, is the default's; other keys are
     * ignored (#140).
     */
    fun parse(text: String?): Design {
        val o = try {
            JSONObject(text ?: return DEFAULT)
        } catch (_: Exception) {
            return DEFAULT
        }
        if (o.opt("version") != 1) return DEFAULT
        val name = (o.opt("name") as? String)?.trim()?.takeIf { it.isNotEmpty() } ?: DEFAULT.name
        val c = o.optJSONObject("colors")
        fun pick(key: String, default: Long) = colour(c?.opt(key) as? String) ?: default
        val d = DEFAULT.colors
        return Design(
            name,
            Colors(
                background = pick("background", d.background),
                surface = pick("surface", d.surface),
                text = pick("text", d.text),
                muted = pick("muted", d.muted),
                accent = pick("accent", d.accent),
                onAccent = pick("on_accent", d.onAccent),
                danger = pick("danger", d.danger),
            ),
        )
    }

    private val RRGGBB = Regex("^#[0-9a-fA-F]{6}$")

    /** `#rrggbb` as opaque ARGB, or null. */
    fun colour(s: String?): Long? =
        s?.takeIf { RRGGBB.matches(it) }?.substring(1)?.toLong(16)?.let { 0xFF000000 or it }
}

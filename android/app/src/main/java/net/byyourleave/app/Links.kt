package net.byyourleave.app

import java.net.URI

/** The pairing link and the dashboard it belongs to (D-104, #140). */
object Links {
    private val SESSION = Regex("^#session=([0-9a-f]+)$")

    /** The session in a pairing redirect's fragment, `/#session=<hex>`, or null. */
    fun session(url: String?): String? {
        val hash = url?.indexOf('#')?.takeIf { it >= 0 } ?: return null
        return SESSION.find(url.substring(hash))?.groupValues?.get(1)
    }

    /** A pairing link as typed or scanned, trimmed, or null when it is not an http(s) link with a host. */
    fun pairing(typed: String): URI? {
        val u = try {
            URI(typed.trim())
        } catch (_: Exception) {
            return null
        }
        val scheme = u.scheme?.lowercase()
        if (scheme != "http" && scheme != "https") return null
        if (u.host.isNullOrEmpty()) return null
        return u
    }

    /** The dashboard's origin, `scheme://host[:port]`, of [url], or null. */
    fun origin(url: String): String? {
        val u = pairing(url) ?: return null
        val port = if (u.port >= 0) ":${u.port}" else ""
        return "${u.scheme.lowercase()}://${u.host.lowercase()}$port"
    }

    /** Whether [url] is on the dashboard at [origin]. */
    fun sameOrigin(url: String?, origin: String): Boolean = url != null && origin(url) == origin
}

package net.byyourleave.app

import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

/** The app's own requests to the dashboard, off the main thread (#140). */
object Dashboard {
    /** `GET /design.json`: the file's text, or null when it could not be read. */
    fun design(origin: String): String? = try {
        val c = open("$origin/design.json")
        try {
            if (c.responseCode == 200) c.inputStream.bufferedReader().readText() else null
        } finally {
            c.disconnect()
        }
    } catch (_: Exception) {
        null
    }

    /**
     * `GET /api/me` with the session, as the pages send it: the status, or
     * null when the dashboard could not be reached. 401 means this phone is
     * no longer paired.
     */
    fun me(origin: String, session: String): Int? = try {
        val c = open("$origin/api/me")
        c.setRequestProperty("Authorization", "Bearer $session")
        try {
            c.responseCode
        } finally {
            c.disconnect()
        }
    } catch (_: Exception) {
        null
    }

    /**
     * A read with the session (`/api/status`, `/api/tree?goal=`,
     * `/api/search?…`): its JSON, or null when it could not be read, for
     * whatever reason (#141).
     */
    fun read(origin: String, session: String, path: String): JSONObject? = try {
        val c = open("$origin$path")
        c.setRequestProperty("Authorization", "Bearer $session")
        try {
            if (c.responseCode == 200) JSONObject(c.inputStream.bufferedReader().readText()) else null
        } finally {
            c.disconnect()
        }
    } catch (_: Exception) {
        null
    }

    /**
     * `POST /api/phone/key`: this phone offers its signing key's public part
     * (#142). The status, or null when the dashboard could not be reached.
     */
    fun offerKey(origin: String, session: String, publicKey: ByteArray): Int? = try {
        val c = open("$origin/api/phone/key")
        c.setRequestProperty("Authorization", "Bearer $session")
        c.setRequestProperty("Content-Type", "application/json")
        c.requestMethod = "POST"
        c.doOutput = true
        try {
            val body = JSONObject().put("public_key", Approvals.hex(publicKey)).toString()
            c.outputStream.use { it.write(body.toByteArray()) }
            c.responseCode
        } finally {
            c.disconnect()
        }
    } catch (_: Exception) {
        null
    }

    /**
     * Whether the dashboard says this phone's device is enrolled (`GET
     * /api/me`'s `enrolled`); null when it could not be read.
     */
    fun enrolled(origin: String, session: String): Boolean? =
        read(origin, session, "/api/me")?.let { if (it.has("enrolled")) it.getBoolean("enrolled") else null }

    /**
     * At each start of the app (#142): what the dashboard says is kept, and
     * a key waiting to be enrolled is offered again, since the network
     * dashboard keeps offers only until it restarts.
     */
    fun offerIfWaiting(key: SigningKey, origin: String, session: String) {
        enrolled(origin, session)?.let { key.enrolled = it }
        if (Approvals.offers(key.state())) key.publicKey()?.let { offerKey(origin, session, it) }
    }

    private fun open(url: String): HttpURLConnection =
        (URL(url).openConnection() as HttpURLConnection).apply {
            connectTimeout = 10_000
            readTimeout = 10_000
            instanceFollowRedirects = false
            // One connection per request: the network dashboard answers a
            // connection kept idle past its read limit with 408 and closes it
            // (#126), and a reused one would read that 408 as its own answer.
            setRequestProperty("Connection", "close")
        }
}

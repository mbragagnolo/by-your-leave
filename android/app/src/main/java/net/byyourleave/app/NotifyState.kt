package net.byyourleave.app

import android.content.Context
import android.content.SharedPreferences
import org.json.JSONArray
import org.json.JSONObject

/** An escalation notified and still thought to be waiting: when it was raised and when it fails, if ever. */
data class Waiting(val raisedAtMs: Long, val failsAtMs: Long?)

/**
 * What the notification service remembers about the computer it is paired
 * with (#141): the last event it saw, the ids it has already handled (the
 * last 500), and the escalations it notified that are still waiting. Kept
 * across restarts, and forgotten when the pairing changes. One instance,
 * shared by the service and the reminder alarms.
 */
class NotifyState private constructor(private val prefs: SharedPreferences) {
    private var ids = Ids(strings(prefs.getString(IDS, null)))

    /** Start over when the app is paired with another computer; the escalations dropped, to cancel their reminders. */
    @Synchronized
    fun pairedWith(origin: String): List<String> {
        if (prefs.getString(ORIGIN, null) == origin) return emptyList()
        val dropped = waiting().keys.toList()
        ids = Ids()
        prefs.edit().clear().putString(ORIGIN, origin).apply()
        return dropped
    }

    /** Forget everything: the phone is no longer paired. The escalations dropped, to cancel their reminders. */
    @Synchronized
    fun clear(): List<String> {
        val dropped = waiting().keys.toList()
        ids = Ids()
        prefs.edit().clear().apply()
        return dropped
    }

    /** The seq of the last event seen, none before the first connect. */
    @get:Synchronized
    val lastSeq: Long?
        get() = if (prefs.contains(LAST_SEQ)) prefs.getLong(LAST_SEQ, 0) else null

    @Synchronized
    fun saw(seq: Long) {
        if (seq > (lastSeq ?: Long.MIN_VALUE)) prefs.edit().putLong(LAST_SEQ, seq).apply()
    }

    /** Mark the event [id] handled: whether it was new. */
    @Synchronized
    fun handle(id: String): Boolean {
        if (!ids.add(id)) return false
        prefs.edit().putString(IDS, JSONArray(ids.toList()).toString()).apply()
        return true
    }

    @Synchronized
    fun handled(id: String): Boolean = id in ids.toList()

    @Synchronized
    fun waiting(): Map<String, Waiting> {
        val o = prefs.getString(WAITING, null)?.let { JSONObject(it) } ?: return emptyMap()
        return o.keys().asSequence().associateWith { id ->
            val w = o.getJSONObject(id)
            Waiting(w.getLong("raised"), if (w.has("fails")) w.getLong("fails") else null)
        }
    }

    @Synchronized
    fun wait(id: String, w: Waiting) = editWaiting { it.put(id, JSONObject().put("raised", w.raisedAtMs).apply { w.failsAtMs?.let { f -> put("fails", f) } }) }

    @Synchronized
    fun stopWaiting(id: String) = editWaiting { it.remove(id) }

    private fun editWaiting(change: (JSONObject) -> Unit) {
        val o = prefs.getString(WAITING, null)?.let { JSONObject(it) } ?: JSONObject()
        change(o)
        prefs.edit().putString(WAITING, o.toString()).apply()
    }

    companion object {
        private const val ORIGIN = "origin"
        private const val LAST_SEQ = "last_seq"
        private const val IDS = "ids"
        private const val WAITING = "waiting"

        @Volatile private var one: NotifyState? = null

        fun of(context: Context): NotifyState = one ?: synchronized(this) {
            one ?: NotifyState(context.applicationContext.getSharedPreferences("notify", Context.MODE_PRIVATE)).also { one = it }
        }

        private fun strings(json: String?): List<String> {
            val a = json?.let { JSONArray(it) } ?: return emptyList()
            return List(a.length()) { a.getString(it) }
        }
    }
}

/** The owner's choices for notifications (#141): both on unless turned off in Settings. */
class NotifySettings(context: Context) {
    private val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

    var notifications: Boolean
        get() = prefs.getBoolean("notifications", true)
        set(v) = prefs.edit().putBoolean("notifications", v).apply()

    var startAtBoot: Boolean
        get() = prefs.getBoolean("start_at_boot", true)
        set(v) = prefs.edit().putBoolean("start_at_boot", v).apply()

    /** Whether the app has asked, after pairing, for each permission once. */
    var askedNotifications: Boolean
        get() = prefs.getBoolean("asked_notifications", false)
        set(v) = prefs.edit().putBoolean("asked_notifications", v).apply()

    var askedBattery: Boolean
        get() = prefs.getBoolean("asked_battery", false)
        set(v) = prefs.edit().putBoolean("asked_battery", v).apply()
}

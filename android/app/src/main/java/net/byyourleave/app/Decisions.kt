package net.byyourleave.app

import org.json.JSONArray
import org.json.JSONObject

/**
 * Deciding on the phone (#143, D-124): the rows of "Waiting for you", the
 * requests the app has the kernel prepare, and what the app does after a
 * refusal or a send that got no answer. The dashboard carries the requests
 * and the signature; the kernel checks the signature and decides.
 */
object Decisions {
    /** The kinds' titles, as the pages' `KINDS` (`app.js`). */
    private val KINDS = mapOf(
        "action" to "An action waits for your approval",
        "question" to "A role asks you",
        "review" to "Work failed its checks",
        "task_failed" to "A task failed",
        "need" to "A need no pack could meet",
        "repeat" to "A role keeps repeating the same step",
    )

    /** The reasons the kernel logs for a release and a revocation from the phone: fixed, as the server's are. */
    const val RELEASE_REASON = "released from the phone"
    const val REVOKE_REASON = "revoked from the phone"

    fun title(kind: String): String = KINDS[kind] ?: "Escalation: $kind"

    /** One waiting escalation as "Waiting for you" shows it; [left] is null with no deadline. */
    data class Row(val id: String, val title: String, val pack: String, val age: String, val left: String?)

    /** The escalations the escalations read reports as waiting (`/api/status`), in its order. */
    fun rows(status: JSONObject, nowMs: Long): List<Row> = escalations(status).map { e ->
        val raised = raisedAt(e)
        Row(
            id = e.getString("id"),
            title = title(e.optString("kind")),
            pack = e.optString("pack").takeIf { !e.isNull("pack") && it.isNotEmpty() } ?: "the kernel",
            age = if (raised != null) "${span(nowMs - raised)} ago" else "",
            left = if (e.has("fails_at_ms") && !e.isNull("fails_at_ms")) "${span(e.getLong("fails_at_ms") - nowMs)} left" else null,
        )
    }

    /** The escalation [id] as the read gives it, or null when it does not wait. */
    fun find(status: JSONObject, id: String): JSONObject? = escalations(status).firstOrNull { it.optString("id") == id }

    private fun escalations(status: JSONObject): List<JSONObject> {
        val a = status.optJSONArray("escalations") ?: return emptyList()
        return (0 until a.length()).mapNotNull { a.optJSONObject(it) }
    }

    /** When it was raised: the time of its own event, the last of the events behind it. */
    private fun raisedAt(e: JSONObject): Long? {
        val events = e.optJSONArray("events") ?: return null
        if (events.length() == 0) return null
        return events.optJSONObject(events.length() - 1)?.takeIf { it.has("time_ms") }?.getLong("time_ms")
    }

    /** A length of time as a person reads it at a glance. */
    fun span(ms: Long): String {
        val minutes = ms / 60_000
        return when {
            minutes < 1 -> "less than a minute"
            minutes < 60 -> "$minutes min"
            minutes < 24 * 60 -> "${minutes / 60} h"
            else -> "${minutes / (24 * 60)} d"
        }
    }

    private val UUID = Regex("[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")

    /** Whether the page bridge's argument is an escalation's id, a UUID, and nothing else. */
    fun isEscalationId(s: String): Boolean = UUID.matches(s)

    /** The requests, as the human channel carries them (tagged by `op`). */
    fun answer(escalation: String, option: String): JSONObject =
        JSONObject().put("op", "answer").put("escalation", escalation).put("answer", option)

    fun release(): JSONObject = JSONObject().put("op", "release_kill_switch").put("reason", RELEASE_REASON)

    fun revoke(name: String): JSONObject = JSONObject().put("op", "revoke_device").put("name", name).put("reason", REVOKE_REASON)

    /** The devices "Revoke a device" lists: the devices read's, those not revoked. */
    fun revocable(devices: JSONArray): List<String> = (0 until devices.length()).mapNotNull { devices.optJSONObject(it) }
        .filter { it.isNull("revoked") || !it.has("revoked") }
        .map { it.getString("name") }

    /** What the screen does after the kernel refused a send. */
    enum class After { PREPARE_AGAIN, CLOSE, APPROVALS_OFF }

    /**
     * After a refusal the app reads the kernel's state again, rather than
     * its words: a phone no longer enrolled turns approvals off; a decision
     * no longer waiting (answered elsewhere, released, revoked) closes the
     * screen; else it can be prepared again. Nothing read: prepare again.
     */
    fun afterRefusal(request: JSONObject, status: JSONObject?, enrolled: Boolean?, devices: JSONArray?): After = when {
        enrolled == false -> After.APPROVALS_OFF
        taken(request, status, devices) == true -> After.CLOSE
        else -> After.PREPARE_AGAIN
    }

    /**
     * Whether what [request] decides is no longer waiting, from the reads:
     * the escalation not waiting, the kill switch not engaged, the device
     * revoked. Null when the reads it needs could not be made.
     */
    fun taken(request: JSONObject, status: JSONObject?, devices: JSONArray?): Boolean? = when (request.optString("op")) {
        "answer" -> status?.let { find(it, request.getString("escalation")) == null }
        "release_kill_switch" -> status?.let { it.isNull("kill_switch") || !it.has("kill_switch") }
        "revoke_device" -> devices?.let { request.getString("name") !in revocable(it) }
        else -> null
    }
}

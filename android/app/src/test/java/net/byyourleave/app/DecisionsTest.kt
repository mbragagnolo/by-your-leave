package net.byyourleave.app

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The app's decisions on the phone (#143): the waiting rows, the bridge's ids, the requests, and what follows a refusal. */
class DecisionsTest {
    private val now = 1_800_000_000_000L
    private val minute = 60_000L

    private fun escalation(id: String, kind: String, raisedAt: Long, failsAt: Long? = null, pack: String? = "notes") =
        JSONObject().put("id", id).put("kind", kind).put("pack", pack ?: JSONObject.NULL)
            .put("events", JSONArray().put(JSONObject().put("time_ms", raisedAt - minute)).put(JSONObject().put("time_ms", raisedAt)))
            .apply { if (failsAt != null) put("fails_at_ms", failsAt) }

    private fun status(vararg escalations: JSONObject, killSwitch: Any = JSONObject.NULL) =
        JSONObject().put("escalations", JSONArray(escalations.toList())).put("kill_switch", killSwitch)

    @Test
    fun a_row_has_the_kinds_title_pack_age_and_time_left() {
        val rows = Decisions.rows(status(escalation("e-1", "action", now - 5 * minute, now + 120 * minute)), now)
        assertEquals(
            listOf(Decisions.Row("e-1", "An action waits for your approval", "notes", "5 min ago", "2 h left")),
            rows,
        )
    }

    @Test
    fun a_kind_the_pages_do_not_name_reads_as_theirs_do_and_the_kernels_own_has_no_pack() {
        val row = Decisions.rows(status(escalation("e-2", "budget", now - 30_000, pack = null)), now).single()
        assertEquals("Escalation: budget", row.title)
        assertEquals("the kernel", row.pack)
        assertEquals("less than a minute ago", row.age)
        assertNull("no deadline, no time left", row.left)
    }

    @Test
    fun ages_read_in_minutes_hours_and_days() {
        assertEquals("1 min", Decisions.span(minute))
        assertEquals("59 min", Decisions.span(59 * minute))
        assertEquals("1 h", Decisions.span(60 * minute))
        assertEquals("3 d", Decisions.span(3 * 24 * 60 * minute))
        assertEquals("less than a minute", Decisions.span(-5))
    }

    @Test
    fun the_bridge_takes_an_escalation_id_and_nothing_else() {
        assertTrue(Decisions.isEscalationId("0f8e2c1a-9b7d-4e3f-8a21-5c6d7e8f9a0b"))
        for (bad in listOf(
            "",
            "not-a-uuid",
            "0f8e2c1a-9b7d-4e3f-8a21-5c6d7e8f9a0b extra",
            "0f8e2c1a-9b7d-4e3f-8a21-5c6d7e8f9a0b/../../api/sign/send",
            "{\"escalation\":\"0f8e2c1a-9b7d-4e3f-8a21-5c6d7e8f9a0b\"}",
        )) {
            assertFalse(bad, Decisions.isEscalationId(bad))
        }
    }

    @Test
    fun the_requests_are_the_human_channels_wire_form() {
        assertEquals("{\"op\":\"answer\",\"escalation\":\"e-1\",\"answer\":\"approve\"}".let(::JSONObject).toMap(), Decisions.answer("e-1", "approve").toMap())
        assertEquals("release_kill_switch", Decisions.release().getString("op"))
        val revoke = Decisions.revoke("laptop")
        assertEquals("revoke_device", revoke.getString("op"))
        assertEquals("laptop", revoke.getString("name"))
        assertTrue(revoke.getString("reason").isNotEmpty())
    }

    @Test
    fun the_devices_to_revoke_are_those_not_revoked() {
        val devices = JSONArray()
            .put(JSONObject().put("name", "desktop").put("revoked", JSONObject.NULL))
            .put(JSONObject().put("name", "old").put("revoked", "e-9"))
            .put(JSONObject().put("name", "laptop"))
        assertEquals(listOf("desktop", "laptop"), Decisions.revocable(devices))
    }

    @Test
    fun after_a_refusal_the_screen_closes_when_the_decision_is_no_longer_waiting() {
        val answer = Decisions.answer("e-1", "approve")
        assertEquals(Decisions.After.PREPARE_AGAIN, Decisions.afterRefusal(answer, status(escalation("e-1", "action", now)), enrolled = true, devices = null))
        assertEquals(Decisions.After.CLOSE, Decisions.afterRefusal(answer, status(), enrolled = true, devices = null))
        assertEquals(Decisions.After.PREPARE_AGAIN, Decisions.afterRefusal(answer, null, enrolled = null, devices = null))
        assertEquals(Decisions.After.CLOSE, Decisions.afterRefusal(Decisions.release(), status(), enrolled = true, devices = null))
        assertEquals(Decisions.After.PREPARE_AGAIN, Decisions.afterRefusal(Decisions.release(), status(killSwitch = JSONObject().put("reason", "r")), enrolled = true, devices = null))
        val devices = JSONArray().put(JSONObject().put("name", "laptop").put("revoked", "e-9"))
        assertEquals(Decisions.After.CLOSE, Decisions.afterRefusal(Decisions.revoke("laptop"), status(), enrolled = true, devices = devices))
    }

    @Test
    fun after_a_refusal_a_phone_no_longer_enrolled_turns_approvals_off() {
        val answer = Decisions.answer("e-1", "approve")
        assertEquals(Decisions.After.APPROVALS_OFF, Decisions.afterRefusal(answer, status(escalation("e-1", "action", now)), enrolled = false, devices = null))
    }

    @Test
    fun after_a_send_with_no_answer_the_read_says_whether_it_was_taken() {
        val answer = Decisions.answer("e-1", "approve")
        assertEquals(false, Decisions.taken(answer, status(escalation("e-1", "action", now)), null))
        assertEquals(true, Decisions.taken(answer, status(), null))
        assertNull("nothing read, nothing known", Decisions.taken(answer, null, null))
    }

    private fun JSONObject.toMap(): Map<String, Any?> = keys().asSequence().associateWith { get(it) }
}

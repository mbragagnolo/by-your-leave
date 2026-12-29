package net.byyourleave.app

import org.junit.Assert.assertEquals
import org.junit.Test

/** What Settings says of approving from this phone, from the key and the dashboard's word (#142). */
class ApprovalsTest {
    @Test
    fun no_key_is_no_approvals() {
        assertEquals(Approvals.State.NONE, Approvals.state(hasKey = false, valid = false, enrolled = false))
        assertEquals(Approvals.State.NONE, Approvals.state(hasKey = false, valid = false, enrolled = true))
    }

    @Test
    fun a_key_not_enrolled_waits_and_is_offered() {
        assertEquals(Approvals.State.WAITING, Approvals.state(hasKey = true, valid = true, enrolled = false))
        assertEquals(true, Approvals.offers(Approvals.State.WAITING))
    }

    @Test
    fun an_enrolled_key_is_approvals_on_and_not_offered_again() {
        assertEquals(Approvals.State.ON, Approvals.state(hasKey = true, valid = true, enrolled = true))
        assertEquals(false, Approvals.offers(Approvals.State.ON))
    }

    @Test
    fun an_invalidated_key_is_approvals_off_whatever_the_dashboard_says() {
        assertEquals(Approvals.State.OFF, Approvals.state(hasKey = true, valid = false, enrolled = true))
        assertEquals(Approvals.State.OFF, Approvals.state(hasKey = true, valid = false, enrolled = false))
        assertEquals(false, Approvals.offers(Approvals.State.OFF))
    }

    @Test
    fun a_key_is_offered_in_lowercase_hex() {
        assertEquals("000fff7a", Approvals.hex(byteArrayOf(0, 15, -1, 122)))
    }
}

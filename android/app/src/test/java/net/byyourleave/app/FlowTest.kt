package net.byyourleave.app

import org.junit.Assert.assertEquals
import org.junit.Test

/** #140: pairing, refusal, removal and forgetting, as screens. */
class FlowTest {
    private val link = "http://100.64.0.7:8123/pair?code=abc"
    private val origin = "http://100.64.0.7:8123"
    private val pairing = Screen.Pairing(link, origin)
    private val paired = Screen.Paired(origin, "0a1b")

    @Test
    fun a_stored_pairing_opens_the_pages_and_none_opens_pairing() {
        assertEquals(paired, Flow.start(origin, "0a1b"))
        assertEquals(Screen.Unpaired(), Flow.start(null, null))
        assertEquals(Screen.Unpaired(), Flow.start(origin, null))
        assertEquals(Screen.Unpaired(), Flow.start(null, "0a1b"))
    }

    @Test
    fun a_pairing_link_is_loaded_and_a_bad_one_is_refused_here() {
        assertEquals(pairing, Flow.next(Screen.Unpaired(), Happening.Link(" $link ")))
        assertEquals(Screen.Unpaired(Flow.BAD_LINK), Flow.next(Screen.Unpaired(), Happening.Link("not a link")))
    }

    @Test
    fun the_redirects_session_pairs_the_phone() {
        assertEquals(paired, Flow.next(pairing, Happening.Visited("$origin/#session=0a1b")))
    }

    @Test
    fun a_session_from_another_origin_does_not_pair() {
        assertEquals(pairing, Flow.next(pairing, Happening.Visited("http://evil.example/#session=0a1b")))
    }

    @Test
    fun pages_without_a_session_leave_pairing_as_it_is() {
        assertEquals(pairing, Flow.next(pairing, Happening.Visited(link)))
    }

    @Test
    fun a_refused_link_offers_to_try_again_which_returns_to_pairing() {
        val refused = Flow.next(pairing, Happening.Refused(410))
        assertEquals(pairing.copy(refused = true), refused)
        assertEquals(Screen.Unpaired(), Flow.next(refused, Happening.TryAgain))
    }

    @Test
    fun a_401_when_paired_unpairs_with_a_notice() {
        assertEquals(Screen.Unpaired(Flow.UNPAIRED), Flow.next(paired, Happening.Unauthorized))
    }

    @Test
    fun forgetting_returns_to_pairing() {
        assertEquals(Screen.Unpaired(), Flow.next(paired, Happening.Forget))
    }

    @Test
    fun what_does_not_apply_changes_nothing() {
        assertEquals(paired, Flow.next(paired, Happening.Visited("$origin/#session=ffff")))
        assertEquals(paired, Flow.next(paired, Happening.Refused(500)))
        assertEquals(Screen.Unpaired(), Flow.next(Screen.Unpaired(), Happening.Unauthorized))
        assertEquals(Screen.Unpaired(), Flow.next(pairing, Happening.Forget))
    }
}

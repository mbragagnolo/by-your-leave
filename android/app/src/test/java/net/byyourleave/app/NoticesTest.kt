package net.byyourleave.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.EOFException

/** #141: the notification service's pure parts. */
class NoticesTest {
    private fun frames(vararg lines: String): List<Frame> {
        val p = SseParser()
        return lines.mapNotNull { p.feed(it) }
    }

    @Test
    fun a_frame_ends_at_a_blank_line_with_its_event_and_data() {
        val got = frames("event: log", "data: {\"seq\":1}", "")
        assertEquals(listOf(Frame("log", "{\"seq\":1}")), got)
    }

    @Test
    fun comments_and_keepalives_make_no_frame() {
        assertEquals(emptyList<Frame>(), frames(": keepalive", ""))
    }

    @Test
    fun several_data_lines_are_joined_and_a_frame_without_event_has_none() {
        assertEquals(listOf(Frame(null, "a\nb")), frames("data: a", "data: b", ""))
    }

    private fun log(type: String, goal: String? = "g1") =
        Frame("log", """{"seq":7,"id":"e1","type":"$type","goal":${goal?.let { "\"$it\"" } ?: "null"}}""")

    @Test
    fun only_log_frames_of_the_four_types_notify() {
        assertEquals(Kind.NEEDS_YOU, Frames.read(log("escalation.raised"))?.kind)
        assertEquals(Kind.NEEDS_YOU, Frames.read(log("action.escalated"))?.kind)
        assertEquals(Kind.FINISHED, Frames.read(log("goal.completed"))?.kind)
        assertEquals(Kind.FINISHED, Frames.read(log("goal.failed"))?.kind)
        assertEquals(Kind.ANSWERED, Frames.read(log("escalation.answered"))?.kind)
        assertNull(Frames.read(log("action.approved"))?.kind)
        assertNull(Frames.read(Frame("escalation.raised", log("escalation.raised").data))?.kind)
        assertNull(Frames.read(Frame("log", "not json")))
    }

    @Test
    fun a_log_frame_gives_its_seq_id_and_goal() {
        val e = Frames.read(log("goal.completed"))!!
        assertEquals(7L, e.seq)
        assertEquals("e1", e.id)
        assertEquals("g1", e.goal)
        assertNull(Frames.read(log("killswitch.engaged", goal = null))!!.goal)
    }

    @Test
    fun a_reminder_at_half_the_deadline_and_one_hour_before_when_later() {
        val h = 3_600_000L
        // Raised at 0, failing in 4 h: the half at 2 h, one hour before at 3 h.
        assertEquals(listOf(2 * h, 3 * h), Reminders.times(0, 4 * h, now = 0))
        // Failing in 90 min: one hour before (30 min) is earlier than the half (45 min).
        assertEquals(listOf(45 * 60_000L), Reminders.times(0, 90 * 60_000L, now = 0))
        // Times already past are left out.
        assertEquals(listOf(3 * h), Reminders.times(0, 4 * h, now = 2 * h + 1))
        assertEquals(emptyList<Long>(), Reminders.times(0, 4 * h, now = 4 * h))
    }

    @Test
    fun the_backoff_doubles_from_1_s_to_60_s_and_resets() {
        val b = Backoff()
        assertEquals(listOf(1_000L, 2_000L, 4_000L, 8_000L, 16_000L, 32_000L, 60_000L, 60_000L), List(8) { b.failed() })
        b.reset()
        assertEquals(1_000L, b.failed())
    }

    @Test
    fun ids_keep_the_last_500_and_say_whether_one_is_new() {
        val ids = Ids()
        assertTrue(ids.add("a"))
        assertFalse(ids.add("a"))
        repeat(500) { ids.add("x$it") }
        assertTrue("the oldest is forgotten past 500", ids.add("a"))
        assertEquals(500, ids.toList().size)
        assertEquals(ids.toList(), Ids(ids.toList()).toList())
    }

    private fun chunked(text: String) = ChunkedInput(ByteArrayInputStream(text.toByteArray()))

    @Test
    fun a_chunked_stream_reads_its_chunks_and_ends_cleanly_at_the_last() {
        val c = chunked("5\r\nhello\r\n1\r\n!\r\n0\r\n\r\n")
        assertEquals("hello!", c.readBytes().decodeToString())
        assertEquals(-1, c.read())
    }

    @Test
    fun a_chunked_stream_cut_before_its_last_chunk_is_an_error() {
        val c = chunked("5\r\nhello\r\n")
        try {
            c.readBytes()
            fail("a cut stream read as a clean end")
        } catch (_: EOFException) {
        }
    }

    @Test
    fun a_response_head_gives_its_status_and_headers() {
        val input = ByteArrayInputStream("HTTP/1.1 401 Unauthorized\r\nTransfer-Encoding: chunked\r\n\r\nrest".toByteArray())
        val head = Head.read(input)!!
        assertEquals(401, head.status)
        assertEquals("chunked", head.headers["transfer-encoding"])
        assertEquals('r'.code, input.read())
        assertNull(Head.read(ByteArrayInputStream(ByteArray(0))))
    }
}

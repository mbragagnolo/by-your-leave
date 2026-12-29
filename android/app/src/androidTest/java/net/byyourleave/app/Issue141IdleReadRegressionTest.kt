package net.byyourleave.app

import net.byyourleave.app.Device.NEEDS_YOU
import net.byyourleave.app.Device.await
import net.byyourleave.app.Device.on
import org.junit.After
import org.junit.Before
import org.junit.Test

/**
 * Regression tests for a bug found verifying #141 on the emulator against
 * the real network dashboard: the phone app's reads after an idle gap get
 * the dashboard's stale `408`.
 *
 * The network dashboard (tiny_http) keeps a connection alive after a read
 * and, with its per-read limit (`READ_LIMIT`, 5 s, #126), answers one idle
 * for 5 s `408 Request Timeout` and closes it. Seen: an action escalated
 * more than 5 s after the app's last read raised "Needs you", but the
 * status read made for it came back 408, so no reminder alarm was ever
 * scheduled for it, and when it was answered its "Needs you" stayed.
 * Expected (brief #141): every escalation raised has its reminders
 * scheduled (half its deadline, from its `fails_at_ms`), and the answered
 * escalation's notification and reminders are cancelled.
 *
 * [FakeDashboard] here keeps connections alive as the real server does
 * ([FakeDashboard.keepAliveIdleMs]); the other #141 tests' fake closes each
 * connection after its answer, so they never meet this. Run alone:
 *
 * ```
 * adb -s emulator-5554 shell am instrument -w -e class net.byyourleave.app.Issue141IdleReadRegressionTest \
 *     net.byyourleave.app.test/androidx.test.runner.AndroidJUnitRunner
 * ```
 */
class Issue141IdleReadRegressionTest {
    private lateinit var dash: FakeDashboard

    @Before
    fun setUp() {
        Device.reset()
        Device.grantPermissions()
        dash = FakeDashboard(SESSION)
        dash.keepAliveIdleMs = READ_LIMIT_MS
        Pairings(Device.context).pair(dash.origin, SESSION)
    }

    @After
    fun tearDown() {
        Device.reset()
        dash.close()
    }

    private fun needsYou() = on(NEEDS_YOU)
    private fun now() = System.currentTimeMillis()

    /**
     * Open the app paired, wait for its stream and its first status read,
     * put it in the background (the owner answers from elsewhere, the phone
     * in a pocket), then leave its reads idle for longer than the
     * dashboard's per-read limit, as between any two events on a real day.
     */
    private fun connectThenIdle() {
        Device.openApp()
        await(CONNECT_MS, { "the app opened no stream to the dashboard (requests: ${dash.requests()})" }) {
            dash.openStreams() > 0 && "GET /api/status" in dash.requests()
        }
        Device.shell("input keyevent KEYCODE_HOME")
        var seen = dash.requests().size
        await(10_000, { "the app's reads never went quiet: ${dash.requests()}" }) {
            Thread.sleep(1_000)
            val n = dash.requests().size
            (n == seen).also { seen = n }
        }
        Thread.sleep(READ_LIMIT_MS + 3_000)
    }

    private fun seen() =
        "requests: ${dash.requests()}; idle connections answered 408: ${dash.timeouts().size}; streams opened: ${dash.accepted().size}"

    /**
     * #141 regression: an action escalated after an idle gap raised "Needs
     * you" but no reminder alarm was ever scheduled for it (the status read
     * for its deadline got the stale 408). Expected: its reminder at half
     * its deadline, from its `fails_at_ms`: raised now, failing in two
     * minutes, a reminder a minute from now.
     */
    @Test
    fun regression_an_escalation_after_an_idle_gap_gets_its_reminder_at_half_its_deadline() {
        connectThenIdle()
        val before = Device.alarms().toSet()
        val t0 = now()
        dash.escalateAction(dash.rootGoal(), failsAtMs = t0 + 120_000)
        await(10_000, { "the action escalated was not notified: ${Device.shown()}" }) { needsYou().isNotEmpty() }
        val half = t0 + 60_000
        await(10_000, {
            "#141 regression: an action escalated after ${(READ_LIMIT_MS + 3_000) / 1000} s of idle reads raised " +
                "\"Needs you\" but no reminder alarm was scheduled near half its deadline (${half}): " +
                "new alarms ${Device.alarms() - before}; ${seen()}"
        }) {
            (Device.alarms() - before).any { it in (half - 2_000)..(half + 3_000) }
        }
    }

    /**
     * #141 regression: an action escalated after an idle gap was answered,
     * and its "Needs you" stayed (it never entered the app's escalations
     * waiting, so the answer had nothing to cancel). Expected: the answered
     * escalation's notification is cancelled.
     */
    @Test
    fun regression_an_escalation_after_an_idle_gap_is_cancelled_when_answered() {
        connectThenIdle()
        val e = dash.escalateAction(dash.rootGoal(), failsAtMs = now() + 120_000)
        await(10_000, { "the action escalated was not notified: ${Device.shown()}" }) { needsYou().isNotEmpty() }
        // The app's read for the escalation's deadline, before the answer.
        Thread.sleep(3_000)
        dash.answer(e)
        await(10_000, {
            "#141 regression: an action escalated after ${(READ_LIMIT_MS + 3_000) / 1000} s of idle reads was " +
                "answered and its \"Needs you\" stayed: ${needsYou()}; ${seen()}"
        }) { needsYou().isEmpty() }
    }

    private companion object {
        /** A session token as the dashboard gives one: hex. */
        const val SESSION = "5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee14100141"
        const val CONNECT_MS = 20_000L

        /** The network dashboard's per-read limit, `READ_LIMIT` in `lib.rs` (#126). */
        const val READ_LIMIT_MS = 5_000L
    }
}

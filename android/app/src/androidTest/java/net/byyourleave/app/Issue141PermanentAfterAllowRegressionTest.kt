package net.byyourleave.app

import net.byyourleave.app.Device.await
import net.byyourleave.app.Device.permanentReads
import org.junit.After
import org.junit.Before
import org.junit.Test

/**
 * Regression test for a bug found verifying #141 on the emulator against
 * the real network dashboard: the permanent notification never shows when
 * notifications are allowed after the service started.
 *
 * Seen: a fresh install (no permission to post notifications) is paired;
 * pairing starts the connection service at once ("Notifications" is on by
 * default), and right after the app asks for the permission. The owner
 * taps Allow. The stream is connected (events arrive, and "Needs you"
 * notifications later show), the service runs in the foreground, but no
 * permanent notification is ever in the shade: `dumpsys notification`
 * gives the app `numEnqueuedByApp=1, numPostedByApp=0`. It shows only once
 * the service starts again. Expected (brief #141, "The permanent
 * notification"): while the service runs, the permanent notification reads
 * "Connected to *name*" (or "Reconnecting…" / the can't-reach line) on the
 * channel "Connection".
 *
 * The other #141 tests grant the permission before the app starts
 * ([Device.grantPermissions]), so they never meet this. Run alone:
 *
 * ```
 * adb -s emulator-5554 shell am instrument -w -e class net.byyourleave.app.Issue141PermanentAfterAllowRegressionTest \
 *     net.byyourleave.app.test/androidx.test.runner.AndroidJUnitRunner
 * ```
 */
class Issue141PermanentAfterAllowRegressionTest {
    private lateinit var dash: FakeDashboard
    private var askedBefore = false

    @Before
    fun setUp() {
        Device.reset()
        askedBefore = NotifySettings(Device.context).askedNotifications
        Device.withholdNotifications()
        dash = FakeDashboard(SESSION)
        Pairings(Device.context).pair(dash.origin, SESSION)
    }

    @After
    fun tearDown() {
        Device.reset()
        dash.close()
        // Leave the device as the other tests expect it.
        Device.grantPermissions()
        NotifySettings(Device.context).askedNotifications = askedBefore
    }

    /**
     * #141 regression: the app opened paired without the permission to post
     * notifications starts its service and connects, then asks; the owner
     * taps Allow, and no permanent notification ever shows. Expected: it
     * reads "Connected to *name*" while the stream stays connected.
     */
    @Test
    fun regression_allowing_notifications_after_the_service_started_shows_the_permanent_notification() {
        Device.openApp()
        await(CONNECT_MS, { "the app opened no stream to the dashboard (requests: ${dash.requests()})" }) {
            dash.openStreams() > 0
        }
        // Connected before the answer, and answered after Android has dealt
        // with the service's notification: Android 12+ holds a foreground
        // service's notification back for up to 10 s after startForeground,
        // and a grant inside that window can let the held one show by
        // chance (seen here in 2 of 3 runs). The owner reading the
        // question answers later than that.
        Thread.sleep(FGS_DEFERRAL_MS + 5_000)
        Device.allowNotifications()
        await(10_000, {
            "#141 regression: notifications allowed after the service started and connected, and no permanent " +
                "notification reads \"Connected to …\": permanent reads ${permanentReads()}; shown ${Device.shown()}; " +
                "streams open ${dash.openStreams()}"
        }) {
            permanentReads()?.contains("Connected to ") == true
        }
    }

    private companion object {
        /** A session token as the dashboard gives one: hex. */
        const val SESSION = "5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee14100141"
        const val CONNECT_MS = 20_000L

        /** How long Android holds back a foreground service's notification (`ActiveServices`, 10 s). */
        const val FGS_DEFERRAL_MS = 10_000L
    }
}

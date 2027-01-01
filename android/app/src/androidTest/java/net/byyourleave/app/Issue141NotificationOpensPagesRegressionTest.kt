package net.byyourleave.app

import net.byyourleave.app.Device.NEEDS_YOU
import net.byyourleave.app.Device.await
import net.byyourleave.app.Device.on
import net.byyourleave.app.FakeDashboard.Companion.LOG_VIEW
import net.byyourleave.app.FakeDashboard.Companion.OVERVIEW
import org.junit.After
import org.junit.Before
import org.junit.Test

/**
 * Regression test for a bug found verifying #141 on the emulator against
 * the real network dashboard: tapping a notification reopens whatever
 * screen the app last showed, not the pages.
 *
 * Seen: the app paired; opened, "Settings" tapped (its native Settings
 * screen, with the "Notifications" and "Start at boot" switches), then
 * Home. A "Needs you" notification arrives; the owner opens the shade and
 * taps it. MainActivity comes to the front still on its Settings screen
 * ("Back", "Settings", the switches); the pages are not shown. The same
 * with the pages left on another route, e.g. "Log": the WebView stays
 * where it was. Expected (brief #141, "Tapping a notification"): "Needs
 * you" opens the app on the pages' escalations, the dashboard pages'
 * overview, their default route, which holds the escalations. Since #143
 * ("A "Needs you" notification opens it"), it opens on the app's own
 * "Waiting for you": still a fresh screen, never the one left.
 *
 * The dashboard's pages are a stand-in ([FakeDashboard.pages]): the
 * overview headed "Escalations waiting for you", as the real one is, and a
 * "Log" view, the route held in the page's memory as the real pages hold
 * it. The screen is read and tapped through UiAutomation ([Ui]), the
 * notification in the real shade. Run alone:
 *
 * ```
 * adb -s emulator-5554 shell am force-stop net.byyourleave.app
 * adb -s emulator-5554 shell am instrument -w -e class net.byyourleave.app.Issue141NotificationOpensPagesRegressionTest \
 *     net.byyourleave.app.test/androidx.test.runner.AndroidJUnitRunner
 * ```
 *
 * The force-stop after an install matters: the system keeps the app's
 * PendingIntents across `adb install -r`, and a notification's
 * `getActivity` with `FLAG_UPDATE_CURRENT` and the same intent (flags do
 * not count) gets the kept one, its old flags with it; a force-stop
 * cancels them. Seen while writing this test.
 */
class Issue141NotificationOpensPagesRegressionTest {
    private lateinit var dash: FakeDashboard

    @Before
    fun setUp() {
        Device.reset()
        Device.grantPermissions()
        dash = FakeDashboard(SESSION).apply { pages = true }
        Pairings(Device.context).pair(dash.origin, SESSION)
    }

    @After
    fun tearDown() {
        Device.shell("cmd statusbar collapse")
        Device.reset()
        dash.close()
    }

    /** Open the app paired, on its pages' overview, its stream to the dashboard open. */
    private fun openOnThePages() {
        Device.openApp()
        await(CONNECT_MS, { "the app opened no stream to the dashboard (requests: ${dash.requests()})" }) {
            dash.openStreams() > 0
        }
        await(PAGE_MS, { "setup: the app never showed the pages' overview; it shows ${Ui.appTexts()}" }) {
            Ui.appShows(OVERVIEW)
        }
    }

    /** Home; an escalation raised; the owner opens the shade and taps its "Needs you". */
    private fun tapNeedsYou() {
        Device.shell("input keyevent KEYCODE_HOME")
        await(5_000, { "setup: the app stayed on screen after Home: ${Ui.appTexts()}" }) { Ui.appTexts().isEmpty() }
        dash.raise(dash.rootGoal())
        await(10_000, { "setup: the escalation was not notified: ${Device.shown()}" }) { on(NEEDS_YOU).isNotEmpty() }
        Device.shell("cmd statusbar expand-notifications")
        Ui.tap("Something needs you", pkg = SYSTEM_UI)
    }

    private fun assertOnTheOverview(left: String) {
        await(PAGE_MS, {
            "#141 regression: the app left on $left, Home, then \"Needs you\" tapped in the shade: the app did not " +
                "open on \"$WAITING\" (#143); it shows ${Ui.appTexts()}"
        }) {
            Ui.appShows(WAITING) && !Ui.appShows("Start at boot") && !Ui.appShows(LOG_VIEW)
        }
    }

    /**
     * #141 regression: the app left on its Settings screen; tapping "Needs
     * you" brings it back on Settings. Expected: on the pages' escalations.
     */
    @Test
    fun regression_tapping_needs_you_after_leaving_the_app_on_settings_opens_the_pages_escalations() {
        openOnThePages()
        Ui.tap("Settings", pkg = Device.pkg)
        await(10_000, { "setup: \"Settings\" did not open the Settings screen; it shows ${Ui.appTexts()}" }) {
            Ui.appShows("Start at boot")
        }
        tapNeedsYou()
        assertOnTheOverview("its Settings screen")
    }

    /**
     * #141 regression: the pages left on "Log"; tapping "Needs you" brings
     * the WebView back where it was. Expected: on the pages' escalations.
     */
    @Test
    fun regression_tapping_needs_you_after_leaving_the_pages_on_log_opens_the_pages_escalations() {
        openOnThePages()
        // Tapped again until the Log shows, should a tap be lost.
        await(15_000, { "setup: \"Log\" did not open the pages' Log; it shows ${Ui.appTexts()}" }) {
            if (!Ui.appShows(LOG_VIEW)) Ui.tap("Log", pkg = Device.pkg)
            Device.waitFor(2_000) { Ui.appShows(LOG_VIEW) && !Ui.appShows(OVERVIEW) }
        }
        tapNeedsYou()
        assertOnTheOverview("the pages' Log")
    }

    private companion object {
        /** A session token as the dashboard gives one: hex. */
        const val SESSION = "5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee14100141"
        const val CONNECT_MS = 20_000L
        const val PAGE_MS = 15_000L
        const val SYSTEM_UI = "com.android.systemui"

        /** Where "Needs you" opens the app since #143. */
        const val WAITING = "Waiting for you"
    }
}

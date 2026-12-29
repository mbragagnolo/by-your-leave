package net.byyourleave.app

import android.app.AlarmManager
import android.app.NotificationManager
import android.content.Intent
import android.os.Build
import net.byyourleave.app.Device.NEEDS_YOU
import net.byyourleave.app.Device.await
import net.byyourleave.app.Device.on
import net.byyourleave.app.Device.raised
import org.junit.After
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test

/**
 * Regression test for a bug found verifying #141 on the emulator against
 * the real network dashboard: an escalation's reminders are lost when the
 * phone restarts.
 *
 * Seen: the app paired and connected, "Start at boot" on (the default). An
 * escalation was raised with a 120 s deadline; the app showed "Needs you",
 * kept the escalation in its saved state (`notify.xml`, `waiting`), and the
 * system held its reminder alarm at half the deadline. `adb reboot` 30 s
 * after the raising, the boot done before the half. After the boot the
 * service started on its own and reconnected, the escalation still waited,
 * but the system held no alarm for the app and no reminder came at half
 * the deadline. Expected (brief #141, "Reminders"): an escalation still
 * unanswered at half its deadline raises a reminder.
 *
 * A reboot cannot run inside an instrumented test: these tests run in the
 * app's own process, which a reboot (or `am force-stop`, which clears an
 * app's alarms the same way) kills along with the test. So the test stands
 * in for the reboot with what it does to the app, from inside the process:
 * the service stopped, the app's alarms removed ([AlarmManager.cancelAll],
 * Android 14+, the caller's own alarms, which is what a reboot or a
 * force-stop drops), its notifications gone from the shade, and its saved
 * state kept; then what the boot does, `BOOT_COMPLETED` delivered to the
 * app's receiver for it. What it does not reproduce is the process dying:
 * the app's in-memory objects live on here, but they hold nothing the
 * saved state does not. Run alone:
 *
 * ```
 * adb -s emulator-5554 shell am instrument -w -e class net.byyourleave.app.Issue141RestartRemindersRegressionTest \
 *     net.byyourleave.app.test/androidx.test.runner.AndroidJUnitRunner
 * ```
 */
class Issue141RestartRemindersRegressionTest {
    private lateinit var dash: FakeDashboard

    @Before
    fun setUp() {
        Device.reset()
        Device.grantPermissions()
        dash = FakeDashboard(SESSION)
        Pairings(Device.context).pair(dash.origin, SESSION)
    }

    @After
    fun tearDown() {
        Device.reset()
        dash.close()
    }

    private fun now() = System.currentTimeMillis()

    /**
     * What a restart does to the app: its service stopped, its alarms and
     * its notifications gone, its saved state (pairing, settings, what it
     * notified) kept. Then the boot: `BOOT_COMPLETED` to its receiver.
     */
    private fun restartThePhone() {
        val context = Device.context
        context.stopService(Intent(context, ConnectionService::class.java))
        await(10_000, { "setup: the service's stream stayed open after it was stopped (streams ${dash.openStreams()})" }) {
            dash.openStreams() == 0
        }
        context.getSystemService(AlarmManager::class.java).cancelAll()
        context.getSystemService(NotificationManager::class.java).cancelAll()
        await(5_000, { "setup: the app's alarms outlived the restart's stand-in: ${Device.alarms()}" }) {
            Device.alarms().isEmpty()
        }
        BootReceiver().onReceive(context, Intent(Intent.ACTION_BOOT_COMPLETED))
    }

    /**
     * #141 regression: an escalation raised with a 120 s deadline, the phone
     * restarted 15 s later, before the half; the app starts at boot and
     * reconnects, and the escalation still waits. Expected: a reminder at
     * half its deadline, before the deadline. Actual: none comes, and the
     * system holds no alarm for the app.
     */
    @Test
    fun regression_a_restart_before_half_the_deadline_keeps_the_escalations_reminder() {
        assumeTrue("AlarmManager.cancelAll, the restart's stand-in, needs Android 14+", Build.VERSION.SDK_INT >= 34)
        Device.openApp()
        await(CONNECT_MS, { "the app opened no stream to the dashboard (requests: ${dash.requests()})" }) {
            dash.openStreams() > 0
        }
        val t0 = now()
        dash.raise(dash.rootGoal(), failsAtMs = t0 + 120_000)
        await(10_000, { "the escalation was not notified: ${Device.shown()}" }) { on(NEEDS_YOU).isNotEmpty() }
        await(10_000, { "setup: no reminder alarm before the restart: ${Device.alarms()}" }) {
            Device.alarms().isNotEmpty()
        }

        // After a boot no screen of the app is open.
        Device.shell("input keyevent KEYCODE_HOME")
        Thread.sleep(maxOf(0, t0 + 15_000 - now()))
        restartThePhone()
        await(CONNECT_MS, { "the service did not start at boot and reconnect (requests: ${dash.requests()})" }) {
            dash.openStreams() > 0
        }
        val reconnectedAt = now()
        if (reconnectedAt >= t0 + 55_000) error("setup: reconnected too late to wait for the half (${reconnectedAt - t0} ms)")

        await(t0 + 120_000 - now(), {
            "#141 regression: restarted ${(reconnectedAt - t0) / 1000} s after the raising, before half its 120 s deadline, " +
                "reconnected with the escalation still waiting, and no reminder by the deadline: raised ${raised()}; " +
                "alarms held for the app ${Device.alarms()}"
        }) {
            raised().any { it.postTime >= t0 + 60_000 }
        }
    }

    private companion object {
        /** A session token as the dashboard gives one: hex. */
        const val SESSION = "5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee14100141"
        const val CONNECT_MS = 20_000L
    }
}

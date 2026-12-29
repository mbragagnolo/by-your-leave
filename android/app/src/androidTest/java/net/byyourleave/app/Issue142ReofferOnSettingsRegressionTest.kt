package net.byyourleave.app

import android.app.KeyguardManager
import android.content.Intent
import net.byyourleave.app.Device.await
import net.byyourleave.app.FakeDashboard.Companion.OVERVIEW
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.security.KeyStore

/**
 * Regression test for a bug found verifying #142 on the emulator against
 * the real network dashboard: after the network dashboard restarts, the
 * phone does not offer its key again while the app is on Settings.
 *
 * Seen: the app paired, Settings → "Approve from this phone"; the app
 * shows "Your key: …" and "Waiting to be enrolled", and the dashboard holds
 * the offer. The network dashboard restarts, which loses the offers. Home,
 * then the app opened from the launcher: it comes back on Settings, still
 * "Waiting to be enrolled", and 20 s later the dashboard still holds no
 * offer; only going Back to the pages offers the key again. Expected (brief
 * #142, "One offer per phone": "the phone offers again on its next start
 * while not enrolled"): once the app is back in front while its key waits
 * to be enrolled, the key is offered again, whichever screen the app comes
 * back on.
 *
 * The dashboard is the stand-in [FakeDashboard]; its restart is a stop and
 * a start on the same port, and what matters is whether the phone sends
 * `POST /api/phone/key` again after it ([FakeDashboard.offers]). The app is
 * opened as the launcher opens it, bringing its task back to the front
 * (not [Device.openApp], which clears the task and starts on the pages).
 *
 * It needs a screen lock to make the key: it sets the PIN `1420` only when
 * the phone has no lock, and clears only a lock it set, so it keeps a
 * fingerprint the emulator was prepared with for
 * [Issue142FingerprintKeyTest]. Run on an emulator only, never on a
 * personal phone:
 *
 * ```
 * adb -s emulator-5554 shell am force-stop net.byyourleave.app
 * adb -s emulator-5554 shell am instrument -w -e class net.byyourleave.app.Issue142ReofferOnSettingsRegressionTest \
 *     net.byyourleave.app.test/androidx.test.runner.AndroidJUnitRunner
 * ```
 */
class Issue142ReofferOnSettingsRegressionTest {
    private lateinit var dash: FakeDashboard
    private var setLock = false

    @Before
    fun setUp() {
        Device.reset()
        Device.grantPermissions()
        deleteSigningKeys()
        if (!Device.context.getSystemService(KeyguardManager::class.java).isDeviceSecure) {
            Device.shell("locksettings set-pin $PIN")
            setLock = true
        }
        dash = FakeDashboard(SESSION).apply { pages = true }
        Pairings(Device.context).pair(dash.origin, SESSION)
    }

    @After
    fun tearDown() {
        Device.reset()
        dash.close()
        deleteSigningKeys()
        if (setLock) Device.shell("locksettings clear --old $PIN")
    }

    private fun keystore(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    /** Delete the app's key pairs (the app's own AES key for its session stays). */
    private fun deleteSigningKeys() {
        val store = keystore()
        for (alias in store.aliases().toList()) {
            if (store.getEntry(alias, null) is KeyStore.PrivateKeyEntry) store.deleteEntry(alias)
        }
    }

    private fun screen(): String = Ui.appTexts().joinToString("\n")

    /** Open the app from the launcher, as the owner does: its task back in front, on the screen it was left on. */
    private fun openFromLauncher() {
        val launch = Device.context.packageManager.getLaunchIntentForPackage(Device.pkg)
            ?: error("the app has no launcher activity")
        launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
        Device.context.startActivity(launch)
    }

    /**
     * The network dashboard restarts: it stops listening, then listens again
     * on the same port. The port can be briefly in use after the close
     * (EADDRINUSE), so the start is tried until it binds.
     */
    private fun restartDashboard() {
        dash.unreachable()
        await(10_000, { "setup: the dashboard could not listen again on port ${dash.port}" }) {
            runCatching { dash.reachable() }.isSuccess
        }
    }

    @Test
    fun regression_142_after_the_dashboard_restarts_the_app_back_on_settings_offers_its_key_again() {
        // #142: after the network dashboard restarts, the phone does not
        // offer its key again while the app is on Settings.

        // 1. Paired; Settings → "Approve from this phone": the key, offered, waiting.
        Device.openApp()
        await(PAGE_MS, { "setup: the app never showed the pages' overview; it shows ${screen()}" }) { Ui.appShows(OVERVIEW) }
        Ui.tap("Settings", pkg = Device.pkg)
        await(10_000, { "setup: \"Settings\" did not open the Settings screen; it shows ${screen()}" }) { Ui.appShows("Start at boot") }
        Ui.tap(APPROVE, pkg = Device.pkg)
        await(KEY_MS, { "setup: \"$APPROVE\" offered no key (requests: ${dash.requests()}); the app shows ${screen()}" }) {
            dash.offers().isNotEmpty()
        }
        await(10_000, { "setup: the app does not show \"$WAITING\"; it shows ${screen()}" }) { screen().contains(WAITING) }
        val key = dash.offers().first()

        // 2. The network dashboard restarts: the offers it held are lost.
        restartDashboard()
        val before = dash.offers().size

        // 3. Home, then the app from the launcher: back on Settings, still waiting.
        Device.shell("input keyevent KEYCODE_HOME")
        await(5_000, { "setup: the app stayed on screen after Home: ${screen()}" }) { Ui.appTexts().isEmpty() }
        openFromLauncher()
        await(10_000, { "setup: the app did not come back on Settings, \"$WAITING\"; it shows ${screen()}" }) {
            Ui.appShows("Start at boot") && screen().contains(WAITING)
        }

        // 4. Expected: the key is offered again, on this screen.
        await(
            REOFFER_MS,
            {
                "back in front on Settings, \"$WAITING\", after the dashboard restarted, the app offered its key " +
                    "no second time in ${REOFFER_MS / 1000} s (offers ${dash.offers().size}, ${before} before the " +
                    "restart; requests since: ${dash.requests().takeLast(8)})"
            },
        ) { dash.offers().size > before }
        assertTrue("it offers the same key again, not a new one", dash.offers().last() == key)
    }

    private companion object {
        const val SESSION = "5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee14200143"
        const val PIN = "1420"
        const val APPROVE = "Approve from this phone"
        const val WAITING = "Waiting to be enrolled"
        const val PAGE_MS = 15_000L

        /** Making an RSA-2048 key can take some seconds, in StrongBox above all. */
        const val KEY_MS = 30_000L

        /** The diagnosis waited 20 s on Settings and saw no offer. */
        const val REOFFER_MS = 20_000L
    }
}

package net.byyourleave.app

import android.content.pm.PackageManager
import android.hardware.biometrics.BiometricManager
import android.os.Build
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import net.byyourleave.app.Device.await
import net.byyourleave.app.Device.hold
import net.byyourleave.app.FakeDashboard.Companion.OVERVIEW
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.security.KeyFactory
import java.security.KeyStore
import java.security.MessageDigest

/**
 * Functional tests for #142 on the phone: Settings → "Approve from this
 * phone" makes a key in Android's keystore, shows its fingerprint, offers
 * it to the dashboard, and shows "Approvals on" once the dashboard reports
 * the device enrolled. Written from the brief alone, before the build.
 *
 * The dashboard is the stand-in [FakeDashboard], with its `POST
 * /api/phone/key` (the offers it was sent, [FakeDashboard.offers]) and
 * `GET /api/me`'s `enrolled` ([FakeDashboard.enrolled], settled as
 * `[default]` on #142). The screen is read and tapped through UiAutomation
 * ([Ui]); the key is read back from the app's keystore, in whose process
 * these tests run, by the public key the app offered. Each test starts with
 * no RSA key in the app's keystore and no screen lock, and sets the lock it
 * needs (`locksettings`). Clearing the lock removes any fingerprint with it,
 * so here the phone has none: the key made with a fingerprint enrolled is
 * [Issue142FingerprintKeyTest]'s, which needs the emulator prepared by hand.
 *
 * Run on an emulator, not in CI, and never on a personal phone (it sets and
 * clears the screen lock):
 *
 * ```
 * adb -s emulator-5554 shell am force-stop net.byyourleave.app
 * adb -s emulator-5554 shell am instrument -w -e class net.byyourleave.app.Issue142EnrolmentTest \
 *     net.byyourleave.app.test/androidx.test.runner.AndroidJUnitRunner
 * ```
 *
 * Left to `verify-feature`: the key in a TEE on a phone without StrongBox
 * (an emulator's keystore is in software), a key retired by a fingerprint
 * added ("When retired, the app says approvals are off and offers a new
 * key"), and a fingerprint added later to a screen-lock key ("Settings says
 * so and offers to make a new key"): both need a fingerprint enrolled from
 * the host (`adb emu finger touch`) between two steps of the test.
 */
class Issue142EnrolmentTest {
    private lateinit var dash: FakeDashboard

    @Before
    fun setUp() {
        Device.reset()
        Device.grantPermissions()
        clearLock()
        deleteSigningKeys()
        dash = FakeDashboard(SESSION).apply { pages = true }
        Pairings(Device.context).pair(dash.origin, SESSION)
    }

    @After
    fun tearDown() {
        Device.reset()
        dash.close()
        clearLock()
        deleteSigningKeys()
    }

    // -- the phone ------------------------------------------------------------

    private fun setLock() {
        Device.shell("locksettings set-pin $PIN")
    }

    private fun clearLock() {
        Device.shell("locksettings clear --old $PIN")
    }

    private fun keystore(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    /** The app's key pairs (the app's own AES key for its session stays). */
    private fun signingKeys(): List<KeyStore.PrivateKeyEntry> {
        val store = keystore()
        return store.aliases().toList().mapNotNull { store.getEntry(it, null) as? KeyStore.PrivateKeyEntry }
    }

    private fun deleteSigningKeys() {
        val store = keystore()
        for (alias in store.aliases().toList()) {
            if (store.getEntry(alias, null) is KeyStore.PrivateKeyEntry) store.deleteEntry(alias)
        }
    }

    /** The app paired and open on its pages, then on its Settings screen. */
    private fun openSettings() {
        Device.openApp()
        await(PAGE_MS, { "setup: the app never showed the pages' overview; it shows ${Ui.appTexts()}" }) {
            Ui.appShows(OVERVIEW)
        }
        Ui.tap("Settings", pkg = Device.pkg)
        await(10_000, { "setup: \"Settings\" did not open the Settings screen; it shows ${Ui.appTexts()}" }) {
            Ui.appShows("Start at boot")
        }
    }

    private fun screen(): String = Ui.appTexts().joinToString("\n")

    /** Settings → "Approve from this phone", with a screen lock: the key the app offered, as DER. */
    private fun approved(): ByteArray {
        setLock()
        openSettings()
        Ui.tap(APPROVE, pkg = Device.pkg)
        await(KEY_MS, { "\"$APPROVE\" offered no key to the dashboard (requests: ${dash.requests()}); the app shows ${screen()}" }) {
            dash.offers().isNotEmpty()
        }
        return unhex(dash.offers().first())
    }

    // -- Done when, "The key" ---------------------------------------------------

    /**
     * Done when: ""Approve from this phone" in the app makes a keystore key
     * and shows its fingerprint: the first 8 bytes of SHA-256 over the DER
     * public key, as 4 groups of 4 hex digits." What the user sees:
     * "Otherwise it makes the key, shows "Your key: ab12 cd34 ef56 7890",
     * and says to enrol it on the computer."
     */
    @Test
    fun approve_from_this_phone_makes_a_key_offers_it_and_shows_its_fingerprint() {
        val der = approved()
        val shown = "Your key: ${fingerprint(der)}"
        await(10_000, { "the app does not show \"$shown\" for the key it offered; it shows ${screen()}" }) {
            screen().contains(shown)
        }
        assertTrue(
            "the offered key is not a key of the app's keystore",
            signingKeys().any { it.certificate.publicKey.encoded.contentEquals(der) },
        )
    }

    /** The keystore's account of the key the app offered, [der]. */
    private fun infoOf(der: ByteArray): KeyInfo {
        val entry = signingKeys().firstOrNull { it.certificate.publicKey.encoded.contentEquals(der) }
            ?: throw AssertionError("no key of the app's keystore is the key it offered")
        val key = entry.privateKey
        assertEquals("RSA", key.algorithm)
        return KeyFactory.getInstance(key.algorithm, "AndroidKeyStore").getKeySpec(key, KeyInfo::class.java)
    }

    /**
     * Done when: "The key is RSA-2048, signs RSASSA-PKCS1-v1_5 over
     * SHA-256, and needs the user for each use." Behavior, "The key's
     * settings": "StrongBox when available, else TEE." Which of the user's
     * proofs unlocks it depends on the phone's fingerprint: below, and in
     * [Issue142FingerprintKeyTest].
     */
    @Test
    fun the_key_is_rsa_2048_signing_pkcs1_sha256_and_needs_the_user_for_each_use() {
        val info = infoOf(approved())
        assertEquals(2048, info.keySize)
        assertTrue("it signs", info.purposes and KeyProperties.PURPOSE_SIGN != 0)
        assertTrue("over SHA-256: ${info.digests.toList()}", KeyProperties.DIGEST_SHA256 in info.digests)
        assertTrue(
            "RSASSA-PKCS1-v1_5: ${info.signaturePaddings.toList()}",
            KeyProperties.SIGNATURE_PADDING_RSA_PKCS1 in info.signaturePaddings,
        )
        assertTrue("it needs the user", info.isUserAuthenticationRequired)
        @Suppress("DEPRECATION")
        assertEquals("for each use", 0, info.userAuthenticationValidityDurationSeconds)
        val strongBox = Device.context.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
        if (strongBox && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            assertEquals("in StrongBox, which this phone has", KeyProperties.SECURITY_LEVEL_STRONGBOX, info.securityLevel)
        }
    }

    /**
     * Behavior, "The key's settings": "**With no fingerprint:**
     * `setUserAuthenticationParameters(0, AUTH_DEVICE_CREDENTIAL)`: the
     * screen lock approves." And "the key is one kind or the other": the
     * screen lock alone, not a fingerprint as well.
     */
    @Test
    fun with_no_fingerprint_the_key_is_unlocked_by_the_screen_lock_alone() {
        val der = approved()
        val biometrics = Device.context.getSystemService(BiometricManager::class.java)
        assertTrue(
            "setup: the phone has a fingerprint enrolled, though its lock was cleared",
            biometrics.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) != BiometricManager.BIOMETRIC_SUCCESS,
        )
        val info = infoOf(der)
        assertTrue("it needs the user", info.isUserAuthenticationRequired)
        assertEquals(
            "the screen lock alone",
            KeyProperties.AUTH_DEVICE_CREDENTIAL,
            info.userAuthenticationType,
        )
    }

    // -- What the user sees, Phone ----------------------------------------------

    /** What the user sees: "If the phone has no screen lock, it says one is needed." */
    @Test
    fun with_no_screen_lock_it_says_one_is_needed_and_makes_no_key() {
        openSettings()
        Ui.tap(APPROVE, pkg = Device.pkg)
        await(10_000, { "with no screen lock, the app does not say one is needed; it shows ${screen()}" }) {
            screen().contains("screen lock", ignoreCase = true)
        }
        hold(3_000, { "with no screen lock, the app offered a key: ${dash.offers()}" }) { dash.offers().isNotEmpty() }
        assertTrue("with no screen lock, the app made a key", signingKeys().isEmpty())
        assertTrue("with no screen lock, the app shows a key: ${screen()}", !screen().contains("Your key:"))
    }

    /**
     * What the user sees: "The state shows "Waiting to be enrolled", then
     * "Approvals on" once the dashboard reports the device enrolled."
     */
    @Test
    fun waiting_to_be_enrolled_then_approvals_on_once_the_dashboard_reports_it_enrolled() {
        approved()
        await(10_000, { "the app does not show \"$WAITING\"; it shows ${screen()}" }) { screen().contains(WAITING) }
        hold(3_000, { "\"$APPROVALS_ON\" before the dashboard reports the device enrolled: ${screen()}" }) {
            screen().contains(APPROVALS_ON)
        }
        dash.enrolled = true
        await(ENROLLED_MS, { "the dashboard reports the device enrolled; the app does not show \"$APPROVALS_ON\": ${screen()}" }) {
            screen().contains(APPROVALS_ON)
        }
    }

    // -- Behavior, "One offer per phone" ------------------------------------------

    /** Behavior: "the phone offers again on its next start while not enrolled [default]." */
    @Test
    fun while_not_enrolled_the_app_offers_its_key_again_on_its_next_start() {
        val first = approved()
        Device.shell("input keyevent KEYCODE_HOME")
        await(5_000, { "setup: the app stayed on screen after Home: ${Ui.appTexts()}" }) { Ui.appTexts().isEmpty() }
        Device.openApp()
        await(CONNECT_MS, { "the app started again and offered its key no second time: ${dash.offers()}" }) {
            dash.offers().size >= 2
        }
        assertTrue("it offers the same key again, not a new one", unhex(dash.offers().last()).contentEquals(first))
    }

    /** The counterpart: once enrolled, the next start offers nothing. */
    @Test
    fun once_enrolled_the_app_does_not_offer_again_on_its_next_start() {
        approved()
        dash.enrolled = true
        await(ENROLLED_MS, { "setup: the app never showed \"$APPROVALS_ON\": ${screen()}" }) { screen().contains(APPROVALS_ON) }
        val offered = dash.offers().size
        Device.shell("input keyevent KEYCODE_HOME")
        await(5_000, { "setup: the app stayed on screen after Home: ${Ui.appTexts()}" }) { Ui.appTexts().isEmpty() }
        Device.openApp()
        await(PAGE_MS, { "setup: the app never showed the pages' overview; it shows ${Ui.appTexts()}" }) { Ui.appShows(OVERVIEW) }
        hold(10_000, { "an enrolled phone offered its key again: ${dash.offers()}" }) { dash.offers().size > offered }
    }

    private companion object {
        const val SESSION = "5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee14200142"
        const val PIN = "1420"
        const val APPROVE = "Approve from this phone"
        const val WAITING = "Waiting to be enrolled"
        const val APPROVALS_ON = "Approvals on"
        const val PAGE_MS = 15_000L
        const val CONNECT_MS = 20_000L

        /** Making an RSA-2048 key can take some seconds, in StrongBox above all. */
        const val KEY_MS = 30_000L

        /** How long the app may take to see the dashboard's `enrolled`: it polls. */
        const val ENROLLED_MS = 60_000L

        fun unhex(text: String): ByteArray =
            ByteArray(text.length / 2) { text.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

        /** The brief's rule: the first 8 bytes of SHA-256 over the DER key, as 4 groups of 4 hex digits. */
        fun fingerprint(der: ByteArray): String =
            MessageDigest.getInstance("SHA-256").digest(der).take(8)
                .joinToString("") { "%02x".format(it) }
                .chunked(4).joinToString(" ")
    }
}

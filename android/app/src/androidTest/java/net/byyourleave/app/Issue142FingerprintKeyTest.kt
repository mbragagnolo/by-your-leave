package net.byyourleave.app

import android.app.KeyguardManager
import android.hardware.biometrics.BiometricManager
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import net.byyourleave.app.Device.await
import net.byyourleave.app.FakeDashboard.Companion.OVERVIEW
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.security.KeyFactory
import java.security.KeyStore

/**
 * Functional test for #142 on a phone with a fingerprint enrolled when the
 * key is made: the key only the fingerprint unlocks, retired by a
 * fingerprint added. Written from the brief alone, before the build.
 *
 * Unlike [Issue142EnrolmentTest], it never clears the screen lock: that
 * would remove the fingerprint, which only the host can enrol. So the
 * emulator is prepared by hand first, with the PIN `1420` and one
 * fingerprint:
 *
 * ```
 * adb -s emulator-5554 shell locksettings set-pin 1420
 * adb -s emulator-5554 shell am start -a android.settings.FINGERPRINT_ENROLL
 * #   enter 1420, then touch the sensor until the fingerprint is added:
 * adb -s emulator-5554 emu finger touch 1
 * adb -s emulator-5554 shell am force-stop net.byyourleave.app
 * adb -s emulator-5554 shell am instrument -w -e class net.byyourleave.app.Issue142FingerprintKeyTest \
 *     net.byyourleave.app.test/androidx.test.runner.AndroidJUnitRunner
 * ```
 *
 * Run it before [Issue142EnrolmentTest], whose set-up clears the lock and
 * the fingerprint with it. Run on an emulator only, never on a personal
 * phone.
 */
class Issue142FingerprintKeyTest {
    private lateinit var dash: FakeDashboard

    @Before
    fun setUp() {
        Device.reset()
        Device.grantPermissions()
        deleteSigningKeys()
        dash = FakeDashboard(SESSION).apply { pages = true }
        Pairings(Device.context).pair(dash.origin, SESSION)
    }

    @After
    fun tearDown() {
        Device.reset()
        dash.close()
        deleteSigningKeys()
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

    private fun screen(): String = Ui.appTexts().joinToString("\n")

    /**
     * Behavior, "The key's settings": "**With a fingerprint enrolled** when
     * the key is made: `setUserAuthenticationParameters(0,
     * AUTH_BIOMETRIC_STRONG)` and `setInvalidatedByBiometricEnrollment(true)`.
     * Only the fingerprint approves, and a fingerprint added (or all
     * removed) retires the key." And "the key is one kind or the other": the
     * fingerprint alone, not the screen lock as well.
     */
    @Test
    fun with_a_fingerprint_enrolled_only_the_fingerprint_unlocks_the_key_and_a_new_one_retires_it() {
        assertTrue(
            "setup: the phone has no screen lock; prepare the emulator as this class's comment says",
            Device.context.getSystemService(KeyguardManager::class.java).isDeviceSecure,
        )
        assertEquals(
            "setup: the phone has no fingerprint enrolled; prepare the emulator as this class's comment says",
            BiometricManager.BIOMETRIC_SUCCESS,
            Device.context.getSystemService(BiometricManager::class.java)
                .canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG),
        )

        Device.openApp()
        await(PAGE_MS, { "setup: the app never showed the pages' overview; it shows ${Ui.appTexts()}" }) {
            Ui.appShows(OVERVIEW)
        }
        Ui.tap("Settings", pkg = Device.pkg)
        await(10_000, { "setup: \"Settings\" did not open the Settings screen; it shows ${Ui.appTexts()}" }) {
            Ui.appShows("Start at boot")
        }
        Ui.tap(APPROVE, pkg = Device.pkg)
        await(KEY_MS, { "\"$APPROVE\" offered no key to the dashboard (requests: ${dash.requests()}); the app shows ${screen()}" }) {
            dash.offers().isNotEmpty()
        }
        val der = unhex(dash.offers().first())

        val entry = signingKeys().firstOrNull { it.certificate.publicKey.encoded.contentEquals(der) }
            ?: throw AssertionError("no key of the app's keystore is the key it offered")
        val key = entry.privateKey
        val info = KeyFactory.getInstance(key.algorithm, "AndroidKeyStore").getKeySpec(key, KeyInfo::class.java)
        assertTrue("it needs the user", info.isUserAuthenticationRequired)
        @Suppress("DEPRECATION")
        assertEquals("for each use", 0, info.userAuthenticationValidityDurationSeconds)
        assertEquals(
            "the fingerprint alone",
            KeyProperties.AUTH_BIOMETRIC_STRONG,
            info.userAuthenticationType,
        )
        assertTrue("retired by a fingerprint added", info.isInvalidatedByBiometricEnrollment)
    }

    private companion object {
        const val SESSION = "5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee14200143"
        const val APPROVE = "Approve from this phone"
        const val PAGE_MS = 15_000L

        /** Making an RSA-2048 key can take some seconds, in StrongBox above all. */
        const val KEY_MS = 30_000L

        fun unhex(text: String): ByteArray =
            ByteArray(text.length / 2) { text.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
    }
}

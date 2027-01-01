package net.byyourleave.app

import android.app.KeyguardManager
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.biometrics.BiometricManager
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.Signature
import java.security.spec.RSAKeyGenParameterSpec

/**
 * The phone's signing key (#142), in Android's keystore: RSA-2048, signing
 * RSASSA-PKCS1-v1_5 over SHA-256 as the kernel checks a device's signature
 * (`signing.rs`), usable only with the user, for each use. With a
 * fingerprint enrolled when it is made, only the fingerprint unlocks it,
 * and a fingerprint added (or all removed) retires it; with none, the
 * screen lock unlocks it. Android combines the two only one way: a key the
 * screen lock can also unlock is never retired by a new fingerprint
 * (B-156). In StrongBox when the phone has it, else in the TEE. Only its
 * public part leaves the phone, as the DER `SubjectPublicKeyInfo` the
 * kernel takes.
 */
class SigningKey(private val context: Context) {
    private val prefs = context.getSharedPreferences("signing", Context.MODE_PRIVATE)

    private fun store(): KeyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }

    /** Whether the phone has a screen lock, without which the key cannot need the user. */
    fun lockSet(): Boolean = context.getSystemService(KeyguardManager::class.java).isDeviceSecure

    /** Whether a strong biometric, a fingerprint, is enrolled now. */
    fun fingerprintEnrolled(): Boolean =
        context.getSystemService(BiometricManager::class.java)
            .canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) == BiometricManager.BIOMETRIC_SUCCESS

    /** Whether the key is the fingerprint's (else the screen lock's). */
    val usesFingerprint: Boolean
        get() = prefs.getBoolean("fingerprint", false)

    /** Whether Settings offers a new key so the fingerprint takes over. */
    fun fingerprintTakesOver(): Boolean = Approvals.fingerprintTakesOver(state(), usesFingerprint, fingerprintEnrolled())

    /** The key's public part, DER `SubjectPublicKeyInfo`; null when there is no key. */
    fun publicKey(): ByteArray? = store().getCertificate(ALIAS)?.publicKey?.encoded

    /**
     * Whether the key still works: Android invalidates it for good when a
     * fingerprint is added (`setInvalidatedByBiometricEnrollment`).
     */
    fun valid(): Boolean {
        val key = store().getKey(ALIAS, null) as? PrivateKey ?: return false
        return try {
            Signature.getInstance("SHA256withRSA").initSign(key)
            true
        } catch (_: KeyPermanentlyInvalidatedException) {
            false
        } catch (_: java.security.InvalidKeyException) {
            // Before any use the user must authenticate: the key is there and valid.
            true
        }
    }

    /** Make a new key, replacing any before it, of the kind the phone's proofs allow: its public part. */
    fun create(): ByteArray {
        delete()
        val fingerprint = fingerprintEnrolled()
        val strongBox = context.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
        val der = try {
            generate(strongBox, fingerprint)
        } catch (_: StrongBoxUnavailableException) {
            generate(false, fingerprint)
        }
        prefs.edit().putBoolean("fingerprint", fingerprint).apply()
        return der
    }

    private fun generate(strongBox: Boolean, fingerprint: Boolean): ByteArray {
        val proof = if (fingerprint) KeyProperties.AUTH_BIOMETRIC_STRONG else KeyProperties.AUTH_DEVICE_CREDENTIAL
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
            .setAlgorithmParameterSpec(RSAKeyGenParameterSpec(2048, RSAKeyGenParameterSpec.F4))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .setSignaturePaddings(KeyProperties.SIGNATURE_PADDING_RSA_PKCS1)
            .setUserAuthenticationRequired(true)
            .setUserAuthenticationParameters(0, proof)
            .setInvalidatedByBiometricEnrollment(fingerprint)
            .setIsStrongBoxBacked(strongBox)
            .build()
        val pair = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_RSA, KEYSTORE).apply { initialize(spec) }
            .generateKeyPair()
        enrolled = false
        return pair.public.encoded
    }

    /** The key gone, with what the dashboard said of it: the phone is no longer paired. */
    fun delete() {
        store().deleteEntry(ALIAS)
        enrolled = false
    }

    /**
     * A signer with the key, to be unlocked by the system's prompt and then
     * used once (#143): RSASSA-PKCS1-v1_5 over SHA-256 (D-64). Null when
     * there is no key, or Android retired it.
     */
    fun signer(): Signature? {
        val key = store().getKey(ALIAS, null) as? PrivateKey ?: return null
        return try {
            Signature.getInstance("SHA256withRSA").apply { initSign(key) }
        } catch (_: KeyPermanentlyInvalidatedException) {
            null
        }
    }

    /** What unlocks the key at the system's prompt: the fingerprint, or the screen lock. */
    val authenticators: Int
        get() = if (usesFingerprint) BiometricManager.Authenticators.BIOMETRIC_STRONG else BiometricManager.Authenticators.DEVICE_CREDENTIAL

    /** The dashboard's last word on whether the key is enrolled (`GET /api/me`'s `enrolled`). */
    var enrolled: Boolean
        get() = prefs.getBoolean("enrolled", false)
        set(v) = prefs.edit().putBoolean("enrolled", v).apply()

    /** What Settings says of approving from this phone. */
    fun state(): Approvals.State = Approvals.state(publicKey() != null, valid(), enrolled)

    private companion object {
        const val KEYSTORE = "AndroidKeyStore"
        const val ALIAS = "byleave-signing"
    }
}

package net.byyourleave.app

import android.app.KeyguardManager
import android.content.Context
import android.content.pm.PackageManager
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
 * (`signing.rs`), usable only with the user, for each use, and invalidated
 * when a fingerprint is added. In StrongBox when the phone has it, else in
 * the TEE. Only its public part leaves the phone, as the DER
 * `SubjectPublicKeyInfo` the kernel takes.
 */
class SigningKey(private val context: Context) {
    private val prefs = context.getSharedPreferences("signing", Context.MODE_PRIVATE)

    private fun store(): KeyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }

    /** Whether the phone has a screen lock, without which the key cannot need the user. */
    fun lockSet(): Boolean = context.getSystemService(KeyguardManager::class.java).isDeviceSecure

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

    /** Make a new key, replacing any before it: its public part. */
    fun create(): ByteArray {
        delete()
        val strongBox = context.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
        return try {
            generate(strongBox)
        } catch (_: StrongBoxUnavailableException) {
            generate(false)
        }
    }

    private fun generate(strongBox: Boolean): ByteArray {
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
            .setAlgorithmParameterSpec(RSAKeyGenParameterSpec(2048, RSAKeyGenParameterSpec.F4))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .setSignaturePaddings(KeyProperties.SIGNATURE_PADDING_RSA_PKCS1)
            .setUserAuthenticationRequired(true)
            .setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG or KeyProperties.AUTH_DEVICE_CREDENTIAL)
            .setInvalidatedByBiometricEnrollment(true)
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

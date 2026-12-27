package net.byyourleave.app

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The pairing the app keeps: the dashboard's origin and the session it gave
 * this phone (D-104). The session is encrypted with an AES key that never
 * leaves Android's keystore, so the preferences file alone does not hold it
 * (#140). The last design file read is kept too, in the clear: it holds no
 * secret.
 */
class Pairings(context: Context) {
    private val prefs = context.getSharedPreferences("pairing", Context.MODE_PRIVATE)

    val origin: String? get() = prefs.getString(ORIGIN, null)

    val session: String?
        get() = prefs.getString(SESSION, null)?.let { sealed ->
            try {
                open(sealed)
            } catch (_: Exception) {
                null // the key is gone, or the value was not ours: unpaired
            }
        }

    fun pair(origin: String, session: String) {
        prefs.edit().putString(ORIGIN, origin).putString(SESSION, seal(session)).apply()
    }

    fun forget() {
        prefs.edit().remove(ORIGIN).remove(SESSION).apply()
    }

    var design: String?
        get() = prefs.getString(DESIGN, null)
        set(v) = prefs.edit().putString(DESIGN, v).apply()

    private fun key(): SecretKey {
        val store = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        gen.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return gen.generateKey()
    }

    private fun seal(text: String): String {
        val c = Cipher.getInstance(AES_GCM).apply { init(Cipher.ENCRYPT_MODE, key()) }
        val out = c.iv + c.doFinal(text.toByteArray(Charsets.UTF_8))
        return Base64.encodeToString(out, Base64.NO_WRAP)
    }

    private fun open(sealed: String): String {
        val all = Base64.decode(sealed, Base64.NO_WRAP)
        val c = Cipher.getInstance(AES_GCM)
        c.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, all, 0, IV))
        return String(c.doFinal(all, IV, all.size - IV), Charsets.UTF_8)
    }

    private companion object {
        const val KEYSTORE = "AndroidKeyStore"
        const val ALIAS = "byleave-session"
        const val AES_GCM = "AES/GCM/NoPadding"
        const val IV = 12
        const val ORIGIN = "origin"
        const val SESSION = "session"
        const val DESIGN = "design"
    }
}

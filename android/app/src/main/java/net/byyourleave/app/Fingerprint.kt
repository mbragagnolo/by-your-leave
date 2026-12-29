package net.byyourleave.app

import java.security.MessageDigest

/**
 * The short fingerprint of a public key (#142), which the owner compares on
 * the phone, the Phones view and `byleave`'s window: the first 8 bytes of
 * SHA-256 over the DER `SubjectPublicKeyInfo`, as 4 groups of 4 hex digits.
 * The kernel's `signing::short_fingerprint` is the same rule.
 */
object Fingerprint {
    fun of(der: ByteArray): String =
        Approvals.hex(MessageDigest.getInstance("SHA-256").digest(der).copyOf(8)).chunked(4).joinToString(" ")
}

/** What approving from this phone is, from the key and the dashboard's word (#142). */
object Approvals {
    enum class State {
        /** No key: "Approve from this phone" makes one. */
        NONE,

        /** A key, offered, not yet enrolled on the computer. */
        WAITING,

        /** The key is enrolled: approvals are on. */
        ON,

        /** The key was invalidated (a fingerprint added): approvals are off until a new key. */
        OFF,
    }

    fun state(hasKey: Boolean, valid: Boolean, enrolled: Boolean): State = when {
        !hasKey -> State.NONE
        !valid -> State.OFF
        enrolled -> State.ON
        else -> State.WAITING
    }

    /** Whether the key is offered to the dashboard, at each start of the app. */
    fun offers(state: State): Boolean = state == State.WAITING

    /**
     * Whether Settings offers a new key so the fingerprint takes over: the
     * key is unlocked by the screen lock, and a fingerprint is enrolled now.
     */
    fun fingerprintTakesOver(state: State, keyUsesFingerprint: Boolean, fingerprintEnrolled: Boolean): Boolean =
        (state == State.WAITING || state == State.ON) && !keyUsesFingerprint && fingerprintEnrolled

    fun hex(bytes: ByteArray): String = bytes.joinToString("") { "%02x".format(it) }
}

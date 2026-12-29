package net.byyourleave.app

import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * #142: the fingerprint the app shows for its key ("Your key: ab12 cd34
 * ef56 7890") is the one the desktop shows for the offer and `byleave`
 * shows before it signs: the owner compares them. Written from the brief
 * alone, before the build.
 *
 * Done when: "shows its fingerprint: the first 8 bytes of SHA-256 over the
 * DER public key, as 4 groups of 4 hex digits." Build notes: "A JVM test
 * checks that the app's fingerprint matches the Rust side's for a fixed
 * key." The fixed key and its fingerprint are the ones the dashboard's
 * `crates/by-your-leave-dashboard/tests/issue142_enrolment.rs` holds
 * (`PHONE_KEY`, `PHONE_FINGERPRINT`): `device_b.der`'s public key from
 * `crates/by-your-leave/tests/keys`. The fingerprints were worked out apart
 * from either side's code (Python's `hashlib`).
 *
 * The app's surface, settled as `[default]` on the issue:
 * `Fingerprint.of(der: ByteArray): String`, the DER `SubjectPublicKeyInfo`
 * in, the fingerprint as shown out.
 */
class FingerprintTest {
    private fun unhex(text: String): ByteArray =
        ByteArray(text.length / 2) { text.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

    @Test
    fun the_fixed_keys_fingerprint_is_the_rust_sides() {
        assertEquals("8bc6 1489 471d 176f", Fingerprint.of(unhex(PHONE_KEY)))
    }

    @Test
    fun another_key_has_its_own_fingerprint() {
        assertEquals("dabf c2d0 b4f6 2ced", Fingerprint.of(unhex(DESKTOP_KEY)))
    }

    private companion object {
        /** `device_b.der`'s public key: DER `SubjectPublicKeyInfo`, RSA-2048, in hex. */
        const val PHONE_KEY =
            "30820122300d06092a864886f70d01010105000382010f003082010a0282010100c7a73b3fe11294ef172c333badd3819df9ebb94c0324c9775b8a82de1645b5e9e83046eff09e4ba2ac14840fdb4b779ffa353fe148e316f518a9e883368f5e4c3c20b6eaf14a581a3384d5781efa9abc16802db3889ec0bfdb79f645798b49115db6cb8452b7807945d0090db477c898fe50d9901e2dd06ca310fc7a94cdac483ffc350a5dc86031b6f000154bcd6bf19f0bc72c4539d2083bfc429d1d20ffea1ce8be1cb9a26a4e3a5d7290ff4b9a8e189b850d9a96b8500c9550ab7171a0b5b13a4f066e478c042fe0828772e1ac00df3842ae218e52996f9a0a1c323b7bec819f2415d0045c5e30f22282f61a26b94b3f21a8fd7368af4bc70b70df9dd9c10203010001"

        /** `device_a.der`'s public key, likewise. */
        const val DESKTOP_KEY =
            "30820122300d06092a864886f70d01010105000382010f003082010a0282010100bd9be7944387ab880fd0b574ac590bb8e507f6ab868fa0e09279c7099b1c6342de70895a7d3e35911858f453b542dd0549f7b0b5904d102a0f7e91c8e2495a91f3fb7b7b264a0bbb29e389a94e30c1696682dba1939b048391241761ed8d8982b68154cc2a8c6d0c27ee759414e07973dc1f8240919683520df3bb7aec93ad1aec701c14bb34988238e7f740844bdfdbdaef7218ab34150acabccc50d5d15d5af0676cba943886aeae6476c796c1e5d6df724f8abb1d152d170460233140ef1d4a617443d73777eed1808e14168b6dcfe68cf218995c503e1a25b5759fa817f4c36df6a20e8d6ba409d1d514f32a0aa0ccd50428985eeb21419d232962f19f3f0203010001"
    }
}

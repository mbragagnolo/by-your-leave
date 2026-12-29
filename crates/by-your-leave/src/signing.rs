//! Signatures of owner devices (chat stage B, D-64 to D-67).
//!
//! A device's key is an RSA key that never leaves the device: on the
//! desktop, a Windows Hello key credential in the TPM (D-64). The kernel
//! holds only its public part, as the DER `SubjectPublicKeyInfo` Windows
//! gives, in hex. A signature is RSASSA-PKCS1-v1_5 over SHA-256 of the
//! statement's UTF-8 bytes, in hex.
//!
//! This module checks; it never signs. Nothing in the kernel can sign.

use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::Verifier;
use rsa::traits::PublicKeyParts;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The smallest key accepted, in bits. Windows Hello keys are 2048.
pub const MIN_KEY_BITS: usize = 2048;

/// What a statement says it is, so a signature over one is never mistaken
/// for a signature over anything else.
///
/// It keeps the project's first name (D-72): it is part of every signed
/// statement in the log, and `verify` checks it there, so changing it would
/// make every signature made before the change fail.
pub const STATEMENT_PURPOSE: &str = "prospero authority statement 1";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &str) -> Result<Vec<u8>, String> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("not hex".into());
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}

/// The fingerprint a key is known by: SHA-256 of its DER encoding, in hex.
pub fn fingerprint(public_key_hex: &str) -> Result<String, String> {
    let der = unhex(public_key_hex).map_err(|e| format!("the public key is {e}"))?;
    Ok(hex(&Sha256::digest(&der)))
}

/// The short fingerprint a person compares between two screens (#142):
/// the first 8 bytes of the key's SHA-256, as 4 groups of 4 hex digits.
pub fn short_fingerprint(public_key_hex: &str) -> Result<String, String> {
    let der = unhex(public_key_hex).map_err(|e| format!("the public key is {e}"))?;
    let digest = hex(&Sha256::digest(&der)[..8]);
    Ok(digest
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" "))
}

/// Read a public key, as a device hands it in: DER `SubjectPublicKeyInfo`
/// in hex, RSA of at least `MIN_KEY_BITS`.
pub fn public_key(public_key_hex: &str) -> Result<rsa::PublicKey, String> {
    let der = unhex(public_key_hex).map_err(|e| format!("the public key is {e}"))?;
    let key = rsa::PublicKey::from_public_key_der(&der)
        .map_err(|e| format!("the public key is not an RSA public key: {e}"))?;
    let bits = key.size() * 8;
    if bits < MIN_KEY_BITS {
        return Err(format!(
            "the key has {bits} bits; at least {MIN_KEY_BITS} are needed"
        ));
    }
    Ok(key)
}

/// Check `signature_hex` over `statement` against the key.
pub fn verify(public_key_hex: &str, statement: &str, signature_hex: &str) -> Result<(), String> {
    let key = public_key(public_key_hex)?;
    let bytes = unhex(signature_hex).map_err(|_| "the signature is not hex".to_owned())?;
    let signature = Signature::try_from(bytes.as_slice())
        .map_err(|_| "the signature is malformed".to_owned())?;
    VerifyingKey::<Sha256>::new(key)
        .verify(statement.as_bytes(), &signature)
        .map_err(|_| "the signature does not verify against the device's key".to_owned())
}

/// The devices of a log, as its events enrol and revoke them, for checking
/// the signatures in it in order (FR-AUTH-5). Each signature must be by a
/// device enrolled and not revoked at that point, over a statement for a
/// challenge used nowhere else.
#[derive(Default)]
pub struct Audit {
    /// By name: the public key and whether it has been revoked.
    devices: BTreeMap<String, (String, bool)>,
    challenges: BTreeSet<String>,
    /// Each event's hash so far, by sequence number, for the head a
    /// statement names (B-90).
    hashes: HashMap<u64, [u8; 32]>,
    pub signatures: u64,
}

impl Audit {
    /// Note an event's hash, once its signature, if any, is checked.
    pub fn seen(&mut self, seq: u64, hash: &str) {
        if let Ok(bytes) = unhex(hash)
            && let Ok(h) = <[u8; 32]>::try_from(bytes.as_slice())
        {
            self.hashes.insert(seq, h);
        }
    }

    /// Take in one event, in log order. An error says what is wrong with
    /// its signature.
    pub fn event(&mut self, event_type: &str, payload: &Value) -> Result<(), String> {
        let name = payload["name"].as_str().unwrap_or_default();
        if event_type == "device.enrolled" {
            let key = payload["public_key"].as_str().unwrap_or_default();
            // A device that signs its own enrolment is known from it.
            if payload["signed"]["device"].as_str() == Some(name) {
                self.devices
                    .insert(name.to_owned(), (key.to_owned(), false));
            }
        }
        if let Some(signed) = payload.get("signed") {
            self.check(signed)?;
        }
        match event_type {
            "device.enrolled" => {
                let key = payload["public_key"].as_str().unwrap_or_default();
                self.devices
                    .insert(name.to_owned(), (key.to_owned(), false));
            }
            "device.revoked" => {
                if let Some(d) = self.devices.get_mut(name) {
                    d.1 = true;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn check(&mut self, signed: &Value) -> Result<(), String> {
        let field = |k: &str| {
            signed[k]
                .as_str()
                .ok_or_else(|| format!("its signature has no `{k}`"))
        };
        let (device, statement, signature) =
            (field("device")?, field("statement")?, field("signature")?);
        let Some((key, revoked)) = self.devices.get(device) else {
            return Err(format!("it is signed by `{device}`, which is not enrolled"));
        };
        if *revoked {
            return Err(format!("it is signed by `{device}`, which was revoked"));
        }
        let said: Value = serde_json::from_str(statement)
            .map_err(|_| "its signed statement is not one the kernel writes".to_owned())?;
        if said["purpose"] != STATEMENT_PURPOSE || said["device"] != device {
            return Err("its signed statement is not one the kernel writes".into());
        }
        if said["key"].as_str() != Some(fingerprint(key)?.as_str()) {
            return Err(format!(
                "its statement names a key `{device}` does not have"
            ));
        }
        verify(key, statement, signature)?;
        // The log as it was when the statement was prepared must still be
        // there: a rewrite before a signed decision shows, whoever
        // recomputed the chain (B-90).
        if let Some(seq) = said["log"]["seq"].as_u64() {
            let named = said["log"]["hash"].as_str().unwrap_or_default();
            let held = if seq == 0 {
                Some(crate::log::GENESIS.to_owned())
            } else {
                self.hashes.get(&seq).map(|h| hex(h))
            };
            if held.as_deref() != Some(named) {
                return Err(format!(
                    "its signed statement was made on the log as it stood at event {seq}, which \
                     the log no longer holds: an event at or before it was altered or removed"
                ));
            }
        }
        let challenge = said["challenge"].as_str().unwrap_or_default();
        if !self.challenges.insert(challenge.to_owned()) {
            return Err("its challenge was used before: a signature was spent twice".into());
        }
        self.signatures += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every signed statement in a log written before the rename says this,
    /// and `verify` checks it (D-72): it must never change.
    #[test]
    fn the_statement_purpose_keeps_the_first_name() {
        assert_eq!(STATEMENT_PURPOSE, "prospero authority statement 1");
    }

    #[test]
    fn hex_goes_both_ways() {
        assert_eq!(hex(&[0, 15, 255]), "000fff");
        assert_eq!(unhex("000fff").unwrap(), [0, 15, 255]);
        assert!(unhex("0").is_err());
        assert!(unhex("zz").is_err());
    }

    /// `device_b.der`'s public key, and its short fingerprint worked out
    /// apart from this code (Python's `hashlib`): the first 8 bytes of its
    /// SHA-256, as 4 groups of 4 hex digits (#142).
    const DEVICE_B: &str = "30820122300d06092a864886f70d01010105000382010f003082010a0282010100c7a73b3fe11294ef172c333badd3819df9ebb94c0324c9775b8a82de1645b5e9e83046eff09e4ba2ac14840fdb4b779ffa353fe148e316f518a9e883368f5e4c3c20b6eaf14a581a3384d5781efa9abc16802db3889ec0bfdb79f645798b49115db6cb8452b7807945d0090db477c898fe50d9901e2dd06ca310fc7a94cdac483ffc350a5dc86031b6f000154bcd6bf19f0bc72c4539d2083bfc429d1d20ffea1ce8be1cb9a26a4e3a5d7290ff4b9a8e189b850d9a96b8500c9550ab7171a0b5b13a4f066e478c042fe0828772e1ac00df3842ae218e52996f9a0a1c323b7bec819f2415d0045c5e30f22282f61a26b94b3f21a8fd7368af4bc70b70df9dd9c10203010001";

    #[test]
    fn a_short_fingerprint_is_four_groups_of_the_sha256_s_first_8_bytes() {
        assert_eq!(short_fingerprint(DEVICE_B).unwrap(), "8bc6 1489 471d 176f");
        assert_eq!(
            short_fingerprint(&DEVICE_B.to_uppercase()).unwrap(),
            "8bc6 1489 471d 176f"
        );
        assert!(short_fingerprint("not hex").is_err());
    }

    #[test]
    fn a_key_that_is_not_one_is_refused() {
        assert!(public_key("00ff").is_err());
        assert!(verify("00ff", "x", "00").is_err());
    }
}

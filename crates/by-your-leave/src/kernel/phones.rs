//! Phones paired with the dashboard (stage C part 4, D-104). The owner pairs
//! a phone from the desktop, signed once a device is enrolled; the phone
//! claims the pairing once with its code, within ten minutes; the owner
//! removes it. Only hashes reach the log: the SHA-256 of the code and of the
//! session token the phone keeps. The kernel stores neither secret.

use super::*;
use sha2::{Digest, Sha256};

/// The timer that closes a pairing's claim (D-104).
pub(super) const PHONE_CLAIM: &str = "phone.claim";

/// How long a pairing's code can be claimed.
const CLAIM_MS: i64 = 10 * 60 * 1000;

/// A phone's name: 1 to 40 characters.
const MAX_NAME: usize = 40;

/// The one answer to every failed claim, so that a guess learns nothing.
const NO_PAIRING: &str = "no pairing waits for that code";

/// A SHA-256 in lowercase hex.
pub(super) fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Why a pairing's name or code hash is refused, if it is.
fn pairing_refusal(name: &str, code_hash: &str) -> Option<String> {
    let chars = name.chars().count();
    if name.trim().is_empty() || chars > MAX_NAME {
        return Some(format!("a phone's name is 1 to {MAX_NAME} characters"));
    }
    if !is_hash(code_hash) {
        return Some("`code_hash` is a SHA-256: 64 lowercase hex characters".into());
    }
    None
}

impl Kernel {
    /// What a pairing decides, for the statement a device signs (D-66): the
    /// name and the code's hash. Refused for a name already paired.
    pub(super) fn pairing_subject(&self, name: &str, code_hash: &str) -> Result<Value, String> {
        if let Some(why) = pairing_refusal(name, code_hash) {
            return Err(why);
        }
        if self.state.active_phone(name).is_some() {
            return Err("a phone of that name is paired; remove it first".into());
        }
        Ok(json!({ "phone": name, "code_hash": code_hash }))
    }

    /// Pair a phone (D-104): `phone.paired`, under the signature it was
    /// made with, and a timer from the clock at its `claim_by_ms`.
    pub(super) fn pair_phone(&mut self, name: &str, code_hash: &str) -> Result<Value, String> {
        self.pairing_subject(name, code_hash)?;
        let now = self.clock.now();
        let claim_by = now.saturating_add(CLAIM_MS);
        let event = self.under_signature(
            NewEvent::new(
                "phone.paired",
                Scope::Kernel,
                Actor::Human,
                json!({ "name": name, "code_hash": code_hash, "claim_by_ms": claim_by }),
            ),
            1,
        );
        let paired = self.append_at(event, now).map_err(|e| e.to_string())?;
        self.set_timer_at(&paired, PHONE_CLAIM, claim_by)
            .map_err(|e| e.to_string())?;
        Ok(json!({ "paired": name, "claim_by_ms": claim_by }))
    }

    /// A phone claims its pairing with the code (D-104). One answer for
    /// every refusal: an unknown code, one past its time, one claimed or
    /// removed.
    pub(super) fn claim_phone(&mut self, code: &str, session_hash: &str) -> Result<Value, String> {
        if !is_hash(session_hash) {
            return Err("`session_hash` is a SHA-256: 64 lowercase hex characters".into());
        }
        let code_hash = sha256_hex(code);
        let waiting = self
            .state
            .phones
            .iter()
            .find(|p| p.code_hash == code_hash && p.active() && p.claimed.is_none())
            .filter(|p| {
                self.state
                    .timer_for(p.paired, PHONE_CLAIM)
                    .is_none_or(|(_, t)| t.fired.is_none())
            })
            .map(|p| (p.paired, p.name.clone()));
        let Some((paired, name)) = waiting else {
            return Err(NO_PAIRING.into());
        };
        let mut event = NewEvent::new(
            "phone.claimed",
            Scope::Kernel,
            Actor::Human,
            json!({ "name": name, "session_hash": session_hash }),
        );
        event.caused_by = Some(paired);
        self.append(event).map_err(|e| e.to_string())?;
        Ok(json!({ "claimed": name }))
    }

    /// Remove a phone (D-104). Unsigned: it only takes access away.
    pub(super) fn unpair_phone(&mut self, name: &str, reason: &str) -> Result<Value, String> {
        if reason.trim().is_empty() {
            return Err("give a reason".into());
        }
        let Some(paired) = self.state.active_phone(name).map(|p| p.paired) else {
            return Err(format!("no phone named `{name}` is paired"));
        };
        let mut event = NewEvent::new(
            "phone.unpaired",
            Scope::Kernel,
            Actor::Human,
            json!({ "name": name, "reason": reason }),
        );
        event.caused_by = Some(paired);
        self.append(event).map_err(|e| e.to_string())?;
        Ok(json!({ "removed": name }))
    }

    /// Every phone ever paired (D-104), with its session's hash while it
    /// is claimed and not removed.
    pub(super) fn phones_view(&self) -> Value {
        Value::Array(
            self.state
                .phones
                .iter()
                .map(|p| {
                    let mut v = json!({
                        "name": p.name,
                        "paired_at": p.paired_at,
                        "claimed": p.claimed.is_some(),
                        "removed": p.removed.is_some(),
                    });
                    if let (Some((_, hash)), true) = (&p.claimed, p.active()) {
                        v["session_hash"] = json!(hash);
                    }
                    v
                })
                .collect(),
        )
    }

    /// A pairing's claim time is over: log it. The pairing stays, unclaimed,
    /// until it is removed.
    pub(super) fn phone_claim_due(&mut self, timer: EventId) -> Result<(), KernelError> {
        let Some(t) = self.state.timers.get(&timer).cloned() else {
            return Ok(());
        };
        if let Some(set) = self.log.get(timer)? {
            self.append(kernel_event(
                &set,
                "timer.fired",
                json!({ "timer_id": t.timer_id }),
            ))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_is_64_lowercase_hex_characters() {
        let good = sha256_hex("code");
        assert!(is_hash(&good));
        assert!(!is_hash(&good.to_uppercase()));
        assert!(!is_hash(&good[..63]));
        assert!(!is_hash(&format!("{good}0")));
        assert!(!is_hash(&format!("{}g", &good[..63])));
        assert!(!is_hash(""));
    }

    #[test]
    fn sha256_hex_is_the_known_digest() {
        // SHA-256 of "abc" (FIPS 180-2, appendix B.1).
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_pairing_names_a_phone_in_1_to_40_characters() {
        let h = sha256_hex("c");
        assert!(pairing_refusal("", &h).is_some());
        assert!(pairing_refusal("   ", &h).is_some());
        assert!(pairing_refusal(&"p".repeat(41), &h).is_some());
        assert!(pairing_refusal(&"p".repeat(40), &h).is_none());
        assert!(pairing_refusal(&"é".repeat(40), &h).is_none());
        assert!(pairing_refusal("pixel", "not a hash").is_some());
    }
}

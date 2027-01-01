//! The approval view for the phone app, through JNI (#143).
//!
//! The app draws what a phone is about to sign with the same library the
//! desktop's `byleave` uses, `by-your-leave-approval`, built for Android
//! with `cargo-ndk`: [`by_your_leave_approval::relayed`], since the phone
//! reaches the kernel through the network dashboard. What decides comes
//! from the statement alone; the rest from the prepare's view.
//!
//! The app calls `net.byyourleave.app.ApprovalView.relayed(view,
//! statement)`: the prepare's `view` as JSON text and its statement as the
//! kernel wrote it. It gets the parts back as a JSON array of
//! `{ "key", "label", "text", "decides" }`, in the order they are shown.

use jni::EnvUnowned;
use jni::objects::{JClass, JString};
use serde_json::{Value, json};

/// The parts of the relayed view of `statement` beside the prepare's
/// `view` (JSON text; not JSON reads as no view), as a JSON array.
pub fn parts_json(view: &str, statement: &str) -> String {
    let view: Value = serde_json::from_str(view).unwrap_or(Value::Null);
    let parts: Vec<Value> = by_your_leave_approval::relayed(&view, statement)
        .into_iter()
        .map(|p| json!({ "key": p.key, "label": p.label, "text": p.text, "decides": p.decides }))
        .collect();
    Value::Array(parts).to_string()
}

/// `ApprovalView.relayed(view, statement)` in the app (a static method of
/// its Kotlin object): [`parts_json`].
#[unsafe(no_mangle)]
pub extern "system" fn Java_net_byyourleave_app_ApprovalView_relayed<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    view: JString<'caller>,
    statement: JString<'caller>,
) -> JString<'caller> {
    unowned_env
        .with_env(|env| -> Result<_, jni::errors::Error> {
            let parts = parts_json(&view.to_string(), &statement.to_string());
            JString::from_str(env, parts)
        })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn statement() -> String {
        json!({
            "purpose": "p", "operation": "answer",
            "request": { "op": "answer", "escalation": "e-1", "answer": "approve" },
            "subject": { "event": "e-1", "kind": "action", "action": {
                "tool": "t.publish", "arguments": { "title": "Hello" }, "class": 2, "pack": "notes" } },
            "device": "pixel", "key": "ab", "challenge": "c", "expires_ms": 1_796_125_776_515_i64,
            "log": { "seq": 9, "hash": "h" }
        })
        .to_string()
    }

    /// The parts as JSON, each as the library gives it, in its order.
    #[test]
    fn the_parts_are_the_librarys_as_json() {
        let view = json!({ "id": "e-1", "kind": "action", "role": "writer", "goal": "g-1",
                           "question": "q", "events": [] });
        let got: Vec<Value> =
            serde_json::from_str(&parts_json(&view.to_string(), &statement())).unwrap();
        let want = by_your_leave_approval::relayed(&view, &statement());
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(g["key"], w.key);
            assert_eq!(g["label"], w.label);
            assert_eq!(g["text"], w.text.as_str());
            assert_eq!(g["decides"], w.decides);
        }
        assert_eq!(got[1]["key"], "action");
    }

    /// A view that is not JSON is no view: what decides is still shown.
    #[test]
    fn a_view_that_is_not_json_still_shows_what_decides() {
        let got: Vec<Value> = serde_json::from_str(&parts_json("not json", &statement())).unwrap();
        let keys: Vec<&str> = got.iter().map(|p| p["key"].as_str().unwrap()).collect();
        assert_eq!(
            keys,
            [
                "operation",
                "action",
                "arguments",
                "request",
                "subject",
                "expiry"
            ]
        );
    }
}

//! The policy engine (FR-POL-1, FR-POL-2, D-8). Deterministic code: the same
//! input always gives the same decision. It calls no model, reads no file and
//! starts no process (invariant 8); a test scans this file to keep it so.
//!
//! Policy values live in the log as `policy.changed` events, which only the
//! human channel appends (FR-POL-5, invariant 9). Until the human sets a value,
//! the default below applies.

use serde_json::Value;

/// D-30: actions of class 2 and above wait for the human.
pub const DEFAULT_THRESHOLD: u8 = 2;

/// Policy keys a human may set, and the values each accepts.
pub fn check_value(key: &str, value: &Value) -> Result<(), String> {
    match key {
        "threshold" => match value.as_u64() {
            Some(v) if v <= 3 => Ok(()),
            _ => Err("`threshold` must be a class from 0 to 3: actions of that class and above wait for the human".into()),
        },
        other => Err(format!("unknown policy key `{other}`; the only key so far is `threshold`")),
    }
}

/// What the gateway knows about a classified action.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionFacts<'a> {
    pub tool: &'a str,
    pub role: &'a str,
    /// The tool is in the registry.
    pub tool_known: bool,
    /// The role's grants include the tool.
    pub granted: bool,
    /// Why the arguments do not match the tool's input schema, if they don't.
    pub argument_errors: Vec<String>,
    pub class: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Execute,
    Escalate(String),
    Reject(String),
}

/// Execute, escalate to the human, or reject (FR-ACT-6).
pub fn decide(facts: &ActionFacts, threshold: u8) -> Decision {
    if !facts.tool_known {
        return Decision::Reject(format!("there is no tool `{}`", facts.tool));
    }
    if !facts.granted {
        return Decision::Reject(format!(
            "tool `{}` is not granted to role `{}`",
            facts.tool, facts.role
        ));
    }
    if !facts.argument_errors.is_empty() {
        return Decision::Reject(format!(
            "the arguments do not match the tool's input schema: {}",
            facts.argument_errors.join("; ")
        ));
    }
    if facts.class >= threshold {
        return Decision::Escalate(format!(
            "class {} is at or above the escalation threshold, class {threshold}",
            facts.class
        ));
    }
    Decision::Execute
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn facts(class: u8) -> ActionFacts<'static> {
        ActionFacts {
            tool: "t",
            role: "r",
            tool_known: true,
            granted: true,
            argument_errors: vec![],
            class,
        }
    }

    /// FR-POL-2: the threshold routes each class.
    #[test]
    fn the_threshold_routes_each_class() {
        for threshold in 0..=3u8 {
            for class in 0..=3u8 {
                let d = decide(&facts(class), threshold);
                if class >= threshold {
                    assert!(matches!(d, Decision::Escalate(_)), "{class} at {threshold}");
                } else {
                    assert_eq!(d, Decision::Execute, "{class} at {threshold}");
                }
            }
        }
    }

    #[test]
    fn unknown_ungranted_or_malformed_actions_are_rejected_whatever_the_class() {
        let mut f = facts(0);
        f.granted = false;
        assert!(matches!(decide(&f, 3), Decision::Reject(r) if r.contains("not granted")));
        let mut f = facts(0);
        f.tool_known = false;
        assert!(matches!(decide(&f, 3), Decision::Reject(r) if r.contains("no tool")));
        let mut f = facts(0);
        f.argument_errors = vec!["missing path".into()];
        assert!(matches!(decide(&f, 3), Decision::Reject(r) if r.contains("missing path")));
    }

    /// FR-POL-1: the same input always gives the same decision.
    #[test]
    fn the_same_input_gives_the_same_decision() {
        for class in 0..=3u8 {
            let a = decide(&facts(class), DEFAULT_THRESHOLD);
            for _ in 0..100 {
                assert_eq!(decide(&facts(class), DEFAULT_THRESHOLD), a);
            }
        }
    }

    #[test]
    fn only_known_keys_and_values_can_be_set() {
        assert!(check_value("threshold", &json!(1)).is_ok());
        assert!(check_value("threshold", &json!(4)).is_err());
        assert!(check_value("threshold", &json!("2")).is_err());
        assert!(check_value("grants", &json!([])).is_err());
    }
}

//! The policy engine (FR-POL-1 to FR-POL-3, D-8). Deterministic code: the same
//! input always gives the same decision. It calls no model, reads no file and
//! starts no process (invariant 8); a test scans this file to keep it so.
//!
//! Policy values live in the log as `policy.changed` events, which only the
//! human channel appends (FR-POL-5, invariant 9). Until the human sets a value,
//! its default below applies.

use serde_json::{Value, json};

/// D-30: actions of class 2 and above wait for the human.
pub const DEFAULT_THRESHOLD: u8 = 2;

/// D-35, per root goal (and per task, while a goal is one task).
pub const DEFAULT_BUDGET_SPEND_MICROS: u64 = 1_000_000;
pub const DEFAULT_BUDGET_MODEL_CALLS: u64 = 40;
pub const DEFAULT_BUDGET_ACTIONS: u64 = 40;

pub const THRESHOLD: &str = "threshold";
pub const BUDGET_SPEND: &str = "budget.spend_micros";
pub const BUDGET_CALLS: &str = "budget.model_calls";
pub const BUDGET_ACTIONS: &str = "budget.actions";

/// The value a key has until a human sets it.
pub fn default_value(key: &str) -> Option<Value> {
    Some(match key {
        THRESHOLD => json!(DEFAULT_THRESHOLD),
        BUDGET_SPEND => json!(DEFAULT_BUDGET_SPEND_MICROS),
        BUDGET_CALLS => json!(DEFAULT_BUDGET_MODEL_CALLS),
        BUDGET_ACTIONS => json!(DEFAULT_BUDGET_ACTIONS),
        _ => return None,
    })
}

/// Policy keys a human may set, and the values each accepts.
pub fn check_value(key: &str, value: &Value) -> Result<(), String> {
    match key {
        THRESHOLD => match value.as_u64() {
            Some(v) if v <= 3 => Ok(()),
            _ => Err("`threshold` must be a class from 0 to 3: actions of that class and above wait for the human".into()),
        },
        BUDGET_SPEND | BUDGET_CALLS | BUDGET_ACTIONS => match value.as_u64() {
            Some(_) => Ok(()),
            None => Err(format!("`{key}` must be a whole number, 0 or more")),
        },
        other => Err(format!(
            "unknown policy key `{other}`; the keys are {THRESHOLD}, {BUDGET_SPEND}, {BUDGET_CALLS}, {BUDGET_ACTIONS}"
        )),
    }
}

/// What a root goal has used so far.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Used {
    pub spend_micros: u64,
    pub model_calls: u64,
    pub actions: u64,
}

/// The budgets in force for a root goal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Budgets {
    pub spend_micros: u64,
    pub model_calls: u64,
    pub actions: u64,
}

/// Why the next model call may not be made, if it may not (FR-MOD-5). Spend
/// is metered after each call, so a call is refused once the budget is
/// reached; a budget of zero refuses the first.
pub fn model_call_refused(used: Used, budgets: Budgets) -> Option<String> {
    if used.spend_micros >= budgets.spend_micros {
        Some(format!(
            "the spend budget of ${:.6} is reached (${:.6} spent)",
            budgets.spend_micros as f64 / 1e6,
            used.spend_micros as f64 / 1e6
        ))
    } else if used.model_calls >= budgets.model_calls {
        Some(format!(
            "the budget of {} model calls is reached",
            budgets.model_calls
        ))
    } else {
        None
    }
}

/// Why the next action may not run, if it may not.
pub fn action_refused(used: Used, budgets: Budgets) -> Option<String> {
    (used.actions >= budgets.actions)
        .then(|| format!("the budget of {} actions is reached", budgets.actions))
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
    /// Why a budget forbids it, if one does.
    pub over_budget: Option<String>,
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
    if let Some(reason) = &facts.over_budget {
        return Decision::Reject(reason.clone());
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

    fn facts(class: u8) -> ActionFacts<'static> {
        ActionFacts {
            tool: "t",
            role: "r",
            tool_known: true,
            granted: true,
            argument_errors: vec![],
            class,
            over_budget: None,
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
    fn unknown_ungranted_malformed_or_over_budget_actions_are_rejected() {
        let mut f = facts(0);
        f.granted = false;
        assert!(matches!(decide(&f, 3), Decision::Reject(r) if r.contains("not granted")));
        let mut f = facts(0);
        f.tool_known = false;
        assert!(matches!(decide(&f, 3), Decision::Reject(r) if r.contains("no tool")));
        let mut f = facts(0);
        f.argument_errors = vec!["missing path".into()];
        assert!(matches!(decide(&f, 3), Decision::Reject(r) if r.contains("missing path")));
        let mut f = facts(3);
        f.over_budget = Some("the budget of 0 actions is reached".into());
        assert!(matches!(decide(&f, 3), Decision::Reject(r) if r.contains("budget")));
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

    /// FR-POL-3, FR-MOD-5: each budget stops the next call or action.
    #[test]
    fn each_budget_stops_the_next_call_or_action() {
        let budgets = Budgets {
            spend_micros: 1000,
            model_calls: 2,
            actions: 1,
        };
        let used = Used::default();
        assert_eq!(model_call_refused(used, budgets), None);
        assert_eq!(action_refused(used, budgets), None);
        let spent = Used {
            spend_micros: 1000,
            ..used
        };
        assert!(
            model_call_refused(spent, budgets)
                .unwrap()
                .contains("spend")
        );
        let called = Used {
            model_calls: 2,
            ..used
        };
        assert!(
            model_call_refused(called, budgets)
                .unwrap()
                .contains("2 model calls")
        );
        let acted = Used { actions: 1, ..used };
        assert!(
            action_refused(acted, budgets)
                .unwrap()
                .contains("1 actions")
        );
        let zero = Budgets {
            spend_micros: 0,
            model_calls: 40,
            actions: 40,
        };
        assert!(model_call_refused(used, zero).is_some());
    }

    #[test]
    fn only_known_keys_and_values_can_be_set() {
        assert!(check_value(THRESHOLD, &json!(1)).is_ok());
        assert!(check_value(THRESHOLD, &json!(4)).is_err());
        assert!(check_value(THRESHOLD, &json!("2")).is_err());
        assert!(check_value(BUDGET_SPEND, &json!(0)).is_ok());
        assert!(check_value(BUDGET_CALLS, &json!(-1)).is_err());
        assert!(check_value("grants", &json!([])).is_err());
    }
}

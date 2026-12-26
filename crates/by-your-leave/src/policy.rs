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
/// `cumulative.<tool>`: the most a root goal may add up of the amounts its
/// actions with that tool declare (D-42) before the next one escalates.
pub const CUMULATIVE: &str = "cumulative.";
/// `rate.<tool>`: the most actions with that tool a root goal may have
/// approved in one minute before the next one escalates.
pub const RATE: &str = "rate.";

/// D-47: budgets per UTC day, per pack and globally (FR-POL-3).
pub const DAY_SPEND: &str = "budget.day.spend_micros";
pub const DAY_CALLS: &str = "budget.day.model_calls";
pub const DAY_ACTIONS: &str = "budget.day.actions";

/// D-80: an open root's own budgets, on everything filed under it over its
/// whole life, start from these, for the whole installation. The human may
/// set another for one root.
pub const OPEN_ROOT_SPEND: &str = "open_root.budget.spend_micros";
pub const OPEN_ROOT_CALLS: &str = "open_root.budget.model_calls";
pub const OPEN_ROOT_ACTIONS: &str = "open_root.budget.actions";
pub const DEFAULT_OPEN_ROOT_SPEND_MICROS: u64 = 10_000_000;
pub const DEFAULT_OPEN_ROOT_MODEL_CALLS: u64 = 400;
pub const DEFAULT_OPEN_ROOT_ACTIONS: u64 = 400;

/// The keys of one open root's own budgets (D-80): the root-goal budget
/// keys, set for that root.
pub fn root_budget_key(key: &str) -> bool {
    matches!(key, BUDGET_SPEND | BUDGET_CALLS | BUDGET_ACTIONS)
}

/// The installation's default for an open root's budget `key`.
pub fn open_root_default_key(key: &str) -> Option<&'static str> {
    Some(match key {
        BUDGET_SPEND => OPEN_ROOT_SPEND,
        BUDGET_CALLS => OPEN_ROOT_CALLS,
        BUDGET_ACTIONS => OPEN_ROOT_ACTIONS,
        _ => return None,
    })
}

/// The global daily budgets until the human sets them (D-47). A pack has
/// none until the human or the pack sets one.
pub fn global_default(key: &str) -> Option<Value> {
    Some(match key {
        DAY_SPEND => json!(10_000_000u64),
        DAY_CALLS => json!(400u64),
        DAY_ACTIONS => json!(400u64),
        OPEN_ROOT_SPEND => json!(DEFAULT_OPEN_ROOT_SPEND_MICROS),
        OPEN_ROOT_CALLS => json!(DEFAULT_OPEN_ROOT_MODEL_CALLS),
        OPEN_ROOT_ACTIONS => json!(DEFAULT_OPEN_ROOT_ACTIONS),
        _ => return None,
    })
}

/// D-61: the share of actions that ran without asking which the human is
/// shown afterwards (FR-POL-8), per pack and globally.
pub const SAMPLE_RATE: &str = "review.sample_rate";
pub const DEFAULT_SAMPLE_RATE: f64 = 0.05;

/// D-60: how many days a blob is kept after the last event that refers to
/// it. For the whole installation only; unset, nothing expires.
pub const RETENTION_DAYS: &str = "retention.days";

/// D-68: how long a signed approval of a class 3 action waits before the
/// action runs, per pack and globally. A pack's manifest may only lengthen
/// it; the human may shorten it.
pub const CLASS3_DELAY: &str = "class3.delay_seconds";
pub const DEFAULT_CLASS3_DELAY_S: u64 = 600;

/// D-66: how long a challenge prepared for signing stays valid. For the
/// whole installation only.
pub const SIGNING_CHALLENGE: &str = "signing.challenge_seconds";
pub const DEFAULT_SIGNING_CHALLENGE_S: u64 = 300;

/// D-104: how many days a paired phone may go unused before the dashboard
/// removes it. For the whole installation only.
/// How many steps in a row may repeat an earlier step of the same task
/// before the task is held for the human (D-122). A pack may lower it.
pub const REPEAT_LIMIT: &str = "repeat_limit";
pub const DEFAULT_REPEAT_LIMIT: u64 = 3;
pub const PHONE_IDLE_DAYS: &str = "phone_idle_days";
pub const DEFAULT_PHONE_IDLE_DAYS: u64 = 30;

/// P-26: how long a proof of the tool sandbox holds, measured between event
/// timestamps. Past it, the next sandboxed action proves it again. For the
/// whole installation only.
pub const TOOL_SANDBOX_MAX_AGE: &str = "tool_sandbox.max_age_seconds";
pub const DEFAULT_TOOL_SANDBOX_MAX_AGE_S: u64 = 3600;

/// Keys that may be set for the whole installation, not for one pack.
pub fn global_key(key: &str) -> bool {
    matches!(
        key,
        DAY_SPEND
            | DAY_CALLS
            | DAY_ACTIONS
            | SAMPLE_RATE
            | RETENTION_DAYS
            | CLASS3_DELAY
            | SIGNING_CHALLENGE
            | PHONE_IDLE_DAYS
            | TOOL_SANDBOX_MAX_AGE
            | OPEN_ROOT_SPEND
            | OPEN_ROOT_CALLS
            | OPEN_ROOT_ACTIONS
    )
}

/// The keys the orchestrator's budget is set with (D-116): those of a
/// pack's budget per root goal, and the daily ones.
pub const ORCHESTRATOR_KEYS: [&str; 6] = [
    BUDGET_CALLS,
    BUDGET_SPEND,
    BUDGET_ACTIONS,
    DAY_CALLS,
    DAY_SPEND,
    DAY_ACTIONS,
];

/// Keys that may be set for the orchestrator (D-116).
pub fn orchestrator_key(key: &str) -> bool {
    ORCHESTRATOR_KEYS.contains(&key)
}

/// Keys set for the whole installation only.
pub fn only_global(key: &str) -> bool {
    matches!(
        key,
        RETENTION_DAYS
            | SIGNING_CHALLENGE
            | PHONE_IDLE_DAYS
            | TOOL_SANDBOX_MAX_AGE
            | OPEN_ROOT_SPEND
            | OPEN_ROOT_CALLS
            | OPEN_ROOT_ACTIONS
    )
}

/// Whether the action `id` is in the sample at `rate` (FR-POL-8): decided
/// from the identifier alone, so the same action is always decided the same
/// way, and a replay of the log picks the same ones (D-61).
pub fn sampled(id: &uuid::Uuid, rate: f64) -> bool {
    use sha2::{Digest, Sha256};
    if rate <= 0.0 {
        return false;
    }
    if rate >= 1.0 {
        return true;
    }
    let digest = Sha256::digest(id.as_bytes());
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    // The top 53 bits, as a fraction in [0, 1).
    let x = (u64::from_be_bytes(first) >> 11) as f64 / (1u64 << 53) as f64;
    x < rate
}

/// The tool a `cumulative.` or `rate.` key is about.
pub fn tool_of_key<'a>(key: &'a str, prefix: &str) -> Option<&'a str> {
    key.strip_prefix(prefix).filter(|t| !t.is_empty())
}

/// The value a key has until a human sets it.
pub fn default_value(key: &str) -> Option<Value> {
    Some(match key {
        THRESHOLD => json!(DEFAULT_THRESHOLD),
        BUDGET_SPEND => json!(DEFAULT_BUDGET_SPEND_MICROS),
        BUDGET_CALLS => json!(DEFAULT_BUDGET_MODEL_CALLS),
        BUDGET_ACTIONS => json!(DEFAULT_BUDGET_ACTIONS),
        REPEAT_LIMIT => json!(DEFAULT_REPEAT_LIMIT),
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
        BUDGET_SPEND | BUDGET_CALLS | BUDGET_ACTIONS | DAY_SPEND | DAY_CALLS | DAY_ACTIONS
        | RETENTION_DAYS | CLASS3_DELAY | TOOL_SANDBOX_MAX_AGE | OPEN_ROOT_SPEND
        | OPEN_ROOT_CALLS | OPEN_ROOT_ACTIONS => match value.as_u64() {
            Some(_) => Ok(()),
            None => Err(format!("`{key}` must be a whole number, 0 or more")),
        },
        REPEAT_LIMIT => match value.as_u64() {
            Some(v) if v >= 1 => Ok(()),
            _ => Err(format!(
                "`{REPEAT_LIMIT}` must be a whole number, 1 or more: how many steps in a row \
                 may repeat an earlier one before the task waits for you"
            )),
        },
        SIGNING_CHALLENGE => match value.as_u64() {
            Some(v) if (1..=86_400).contains(&v) => Ok(()),
            _ => Err(format!(
                "`{SIGNING_CHALLENGE}` must be a whole number of seconds from 1 to 86400"
            )),
        },
        PHONE_IDLE_DAYS => match value.as_u64() {
            Some(v) if (1..=3650).contains(&v) => Ok(()),
            _ => Err(format!(
                "`{PHONE_IDLE_DAYS}` must be a whole number of days from 1 to 3650"
            )),
        },
        SAMPLE_RATE => match value.as_f64() {
            Some(v) if (0.0..=1.0).contains(&v) => Ok(()),
            _ => Err(format!(
                "`{SAMPLE_RATE}` must be a fraction from 0 to 1: 0.05 shows the human one action in twenty"
            )),
        },
        k if tool_of_key(k, CUMULATIVE).is_some() || tool_of_key(k, RATE).is_some() => {
            match value.as_u64() {
                Some(_) => Ok(()),
                None => Err(format!("`{key}` must be a whole number, 0 or more")),
            }
        }
        other => Err(format!(
            "unknown policy key `{other}`; the keys are {THRESHOLD}, {BUDGET_SPEND}, {BUDGET_CALLS}, {BUDGET_ACTIONS}, {DAY_SPEND}, {DAY_CALLS}, {DAY_ACTIONS}, {SAMPLE_RATE}, {REPEAT_LIMIT}, {RETENTION_DAYS}, {CLASS3_DELAY}, {SIGNING_CHALLENGE}, {PHONE_IDLE_DAYS}, {TOOL_SANDBOX_MAX_AGE}, {OPEN_ROOT_SPEND}, {OPEN_ROOT_CALLS}, {OPEN_ROOT_ACTIONS}, {CUMULATIVE}<tool> and {RATE}<tool>"
        )),
    }
}

/// A pack's default may only be stricter than the kernel's: a lower
/// threshold, smaller budgets, any cumulative or rate limit (the kernel has
/// none). Only the human loosens policy (invariant 9).
pub fn check_tightens(key: &str, value: &Value) -> Result<(), String> {
    // A longer wait is stricter.
    if key == CLASS3_DELAY {
        return match value.as_u64() {
            Some(v) if v < DEFAULT_CLASS3_DELAY_S => Err(format!(
                "a pack may only tighten `{key}`: {v} seconds is shorter than the default, \
                 {DEFAULT_CLASS3_DELAY_S}; the human may shorten it for the pack"
            )),
            _ => Ok(()),
        };
    }
    // More samples is stricter.
    if key == SAMPLE_RATE {
        return match value.as_f64() {
            Some(v) if v < DEFAULT_SAMPLE_RATE => Err(format!(
                "a pack may only tighten `{key}`: {v} samples fewer actions than the default, \
                 {DEFAULT_SAMPLE_RATE}"
            )),
            _ => Ok(()),
        };
    }
    let (Some(v), Some(default)) = (value.as_u64(), default_value(key).and_then(|d| d.as_u64()))
    else {
        return Ok(());
    };
    if v > default {
        return Err(format!(
            "a pack may only tighten `{key}`: {v} is looser than the default, {default}"
        ));
    }
    Ok(())
}

/// What a root goal has used so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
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

/// Why a daily budget refuses the next model call or action (D-47):
/// `whose` names the pack, or the installation.
pub fn day_refused(used: Used, budgets: Budgets, action: bool, whose: &str) -> Option<String> {
    let refused = if action {
        action_refused(used, budgets)
    } else {
        model_call_refused(used, budgets)
    };
    refused.map(|r| format!("{whose} daily budget: {r} today (UTC)"))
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
    /// Why the arguments fall outside the role's grant of the tool, if its
    /// pack limits the grant to some arguments (B-80).
    pub grant_errors: Vec<String>,
    /// Why the arguments do not match the tool's input schema, if they don't.
    pub argument_errors: Vec<String>,
    /// The goal runs against simulators and this tool has none (FR-ACT-9).
    pub no_simulator: bool,
    pub class: u8,
    /// Why a budget forbids it, if one does.
    pub over_budget: Option<String>,
    /// With this action, what the root goal's actions with this tool add up
    /// to, and the cumulative limit, if one is set (D-42).
    pub cumulative: Option<(u64, u64)>,
    /// With this action, how many actions with this tool were approved in the
    /// last minute, and the rate limit, if one is set.
    pub rate: Option<(u64, u64)>,
    /// An owner device is enrolled, so approvals are signed (D-65): a class
    /// 3 action may escalate (D-68).
    pub signed_approvals: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Execute,
    Escalate(String),
    Reject(String),
}

/// The irreversible class (`ARCHITECTURE.md` section 8).
pub const IRREVERSIBLE: u8 = 3;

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
    if !facts.grant_errors.is_empty() {
        return Decision::Reject(format!(
            "role `{}` is granted `{}` only for arguments its pack allows, and these are not: {}",
            facts.role,
            facts.tool,
            facts.grant_errors.join("; ")
        ));
    }
    if !facts.argument_errors.is_empty() {
        return Decision::Reject(format!(
            "the arguments do not match the tool's input schema: {}",
            facts.argument_errors.join("; ")
        ));
    }
    if facts.no_simulator {
        return Decision::Reject(format!(
            "the goal runs in simulator mode, and `{}` has no simulator",
            facts.tool
        ));
    }
    if let Some(reason) = &facts.over_budget {
        return Decision::Reject(reason.clone());
    }
    // D-58: until approvals are signed by an owner device (chat stage B),
    // an approval proves only that something running as the owner's
    // account answered, so no approval may let an irreversible action
    // through, from any front end. Once a device is enrolled, a class 3
    // action escalates at every threshold, to a signed approval (D-68).
    if facts.class >= IRREVERSIBLE && !facts.signed_approvals {
        return Decision::Reject(format!(
            "class {} actions are rejected, not escalated, until approvals are signed by an \
             owner device (D-58)",
            facts.class
        ));
    }
    if facts.class >= threshold {
        return Decision::Escalate(format!(
            "class {} is at or above the escalation threshold, class {threshold}",
            facts.class
        ));
    }
    // FR-POL-4: many small actions must not add up, unseen, to what would
    // have needed the human as one.
    if let Some((total, limit)) = facts.cumulative
        && total > limit
    {
        return Decision::Escalate(format!(
            "with earlier actions, `{}` adds up to {total}, over the cumulative limit of {limit}",
            facts.tool
        ));
    }
    if let Some((count, limit)) = facts.rate
        && count > limit
    {
        return Decision::Escalate(format!(
            "this would be action {count} with `{}` in one minute, over the rate limit of {limit}",
            facts.tool
        ));
    }
    Decision::Execute
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D-116: the orchestrator takes its budget's keys and the daily ones,
    /// and no other per-pack key.
    #[test]
    fn the_orchestrator_takes_only_the_budget_keys() {
        for key in ORCHESTRATOR_KEYS {
            assert!(orchestrator_key(key), "{key}");
        }
        for key in [
            THRESHOLD,
            "cumulative.t",
            "rate.t",
            CLASS3_DELAY,
            SAMPLE_RATE,
        ] {
            assert!(!orchestrator_key(key), "{key}");
        }
    }

    fn facts(class: u8) -> ActionFacts<'static> {
        ActionFacts {
            tool: "t",
            role: "r",
            tool_known: true,
            granted: true,
            grant_errors: vec![],
            argument_errors: vec![],
            no_simulator: false,
            class,
            over_budget: None,
            cumulative: None,
            rate: None,
            signed_approvals: false,
        }
    }

    /// FR-POL-4: past a cumulative or rate limit, even a class 0 action waits
    /// for the human; within it, nothing changes.
    #[test]
    fn cumulative_and_rate_limits_escalate_what_the_threshold_lets_through() {
        let mut f = facts(0);
        f.cumulative = Some((1000, 1000));
        assert_eq!(decide(&f, 2), Decision::Execute);
        f.cumulative = Some((1001, 1000));
        assert!(matches!(decide(&f, 2), Decision::Escalate(r) if r.contains("cumulative")));
        let mut f = facts(1);
        f.rate = Some((31, 30));
        assert!(matches!(decide(&f, 2), Decision::Escalate(r) if r.contains("rate")));
        assert!(check_value("cumulative.notes.write", &json!(5)).is_ok());
        assert!(check_value("cumulative.", &json!(5)).is_err());
        assert!(check_tightens(THRESHOLD, &json!(1)).is_ok());
        assert!(check_tightens(THRESHOLD, &json!(3)).is_err());
        assert!(check_tightens(BUDGET_ACTIONS, &json!(100)).is_err());
        assert!(check_tightens("rate.t", &json!(100)).is_ok());
    }

    /// D-122: `repeat_limit` is a whole number of at least 1, 3 until set,
    /// and a pack may only lower it.
    #[test]
    fn the_repeat_limit_is_at_least_1_and_a_pack_may_only_lower_it() {
        assert_eq!(default_value(REPEAT_LIMIT), Some(json!(3)));
        assert!(check_value(REPEAT_LIMIT, &json!(1)).is_ok());
        assert!(check_value(REPEAT_LIMIT, &json!(5)).is_ok());
        for bad in [json!(0), json!(-1), json!(2.5), json!("three")] {
            assert!(check_value(REPEAT_LIMIT, &bad).is_err(), "{bad} was taken");
        }
        assert!(check_tightens(REPEAT_LIMIT, &json!(2)).is_ok());
        let e = check_tightens(REPEAT_LIMIT, &json!(4)).unwrap_err();
        assert!(e.contains("tighten") && e.contains(REPEAT_LIMIT), "{e}");
    }

    /// FR-POL-2: the threshold routes each class. Class 3 is rejected at
    /// every threshold until approvals are signed (FR-AUTH-11, D-58).
    #[test]
    fn the_threshold_routes_each_class() {
        for threshold in 0..=3u8 {
            for class in 0..=3u8 {
                let d = decide(&facts(class), threshold);
                if class == IRREVERSIBLE {
                    assert!(
                        matches!(&d, Decision::Reject(r) if r == "class 3 actions are \
                            rejected, not escalated, until approvals are signed by an owner \
                            device (D-58)"),
                        "{class} at {threshold}: {d:?}"
                    );
                } else if class >= threshold {
                    assert!(matches!(d, Decision::Escalate(_)), "{class} at {threshold}");
                } else {
                    assert_eq!(d, Decision::Execute, "{class} at {threshold}");
                }
            }
        }
    }

    /// D-68: once approvals are signed, class 3 escalates at every
    /// threshold; a pack may only lengthen its delay.
    #[test]
    fn with_signed_approvals_class_3_escalates_and_a_pack_only_lengthens_its_delay() {
        let mut f = facts(IRREVERSIBLE);
        f.signed_approvals = true;
        for threshold in 0..=3u8 {
            assert!(matches!(decide(&f, threshold), Decision::Escalate(_)));
        }
        assert!(check_tightens(CLASS3_DELAY, &json!(900)).is_ok());
        assert!(check_tightens(CLASS3_DELAY, &json!(0)).is_err());
        assert!(check_value(CLASS3_DELAY, &json!(0)).is_ok());
        assert!(check_value(SIGNING_CHALLENGE, &json!(0)).is_err());
        assert!(only_global(SIGNING_CHALLENGE) && global_key(CLASS3_DELAY));
        assert!(!only_global(CLASS3_DELAY));
    }

    /// D-104: a phone's idle days are the installation's, 1 to 3650.
    #[test]
    fn phone_idle_days_is_global_only_and_a_number_of_days() {
        assert!(only_global(PHONE_IDLE_DAYS) && global_key(PHONE_IDLE_DAYS));
        assert!(check_value(PHONE_IDLE_DAYS, &json!(30)).is_ok());
        assert!(check_value(PHONE_IDLE_DAYS, &json!(3650)).is_ok());
        assert!(check_value(PHONE_IDLE_DAYS, &json!(0)).is_err());
        assert!(check_value(PHONE_IDLE_DAYS, &json!(3651)).is_err());
        assert!(check_value(PHONE_IDLE_DAYS, &json!("30")).is_err());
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

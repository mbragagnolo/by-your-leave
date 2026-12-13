//! What a hosted model is told of a sensitive pack's goals (D-108,
//! FR-SENS-3, FR-MCP-7).
//!
//! A model client on the client channel is always hosted: its model is not
//! the kernel's to know. The chatbot is hosted unless its binding's adapter
//! is local (FR-SENS-4). To a hosted caller, the reads `client_op` answers
//! keep a sensitive goal's id, pack, status, description and times, and
//! lose everything its roles wrote: its result, its failure reason, its
//! events, and what its escalations quote.

use super::*;
use crate::config::CHATBOT;

/// The text a hosted caller reads in place of a sensitive escalation's
/// question.
pub(crate) const WITHHELD_QUESTION: &str =
    "A sensitive pack's escalation: read it on the dashboard.";

/// Why a hosted caller's events read of a sensitive goal is refused.
pub(crate) const SENSITIVE_GOAL: &str = "sensitive goal";

impl Kernel {
    /// Whether `client` is hosted (D-108): a model client always; the
    /// chatbot unless its binding is local, or a handler answers for it.
    pub(super) fn hosted_caller(&self, client: &str) -> bool {
        if client != CHATBOT {
            return true;
        }
        self.config
            .packs
            .get(CHATBOT)
            .and_then(|p| p.roles.first())
            .is_none_or(|r| self.hosted_role(r))
    }

    /// Whether a role's work reaches a hosted model: it calls one, and no
    /// handler answers for it (FR-SENS-4).
    pub(super) fn hosted_role(&self, role: &RoleConfig) -> bool {
        role.handler.is_none() && !self.config.model_local(&role.model)
    }

    /// Whether the reserved pack `pack` (the orchestrator, the learner) runs
    /// on a hosted model.
    pub(super) fn hosted_pack(&self, pack: Option<&crate::config::Pack>) -> bool {
        pack.and_then(|p| p.roles.first())
            .is_some_and(|r| self.hosted_role(r))
    }

    /// Whether `pack` is marked sensitive.
    pub(super) fn sensitive_pack(&self, pack: &str) -> bool {
        self.config.sensitive_packs.contains(pack)
    }

    /// Whether a recorded invocation's input held sensitive content: it is a
    /// sensitive pack's, or it names a sensitive goal (the chatbot told of
    /// one, FR-SENS-4).
    pub(super) fn sensitive_input(&self, pack: &str, input: &Value) -> bool {
        self.sensitive_pack(pack)
            || names_any(
                &input.to_string(),
                self.state
                    .goals
                    .iter()
                    .filter(|(_, g)| self.sensitive_pack(&g.pack))
                    .map(|(id, _)| id.to_string()),
            )
    }

    /// Whether `goal` is a sensitive pack's, at the time of asking.
    pub(super) fn sensitive_goal(&self, goal: GoalId) -> bool {
        self.state
            .goals
            .get(&goal)
            .is_some_and(|g| self.config.sensitive_packs.contains(&g.pack))
    }

    /// Whether the goal a view names, by its id, is a sensitive pack's.
    fn sensitive_id(&self, id: &Value) -> bool {
        id.as_str()
            .and_then(|s| s.parse::<GoalId>().ok())
            .is_some_and(|g| self.sensitive_goal(g))
    }

    /// What a hosted caller reads of `answer` to `request` (D-108).
    pub(super) fn withheld_from_hosted(&self, request: &HumanRequest, mut answer: Value) -> Value {
        let sensitive = |id: &Value| self.sensitive_id(id);
        match request {
            HumanRequest::GoalResult { .. } => withhold_result(&mut answer, &sensitive),
            HumanRequest::Escalations => {
                for e in answer.as_array_mut().into_iter().flatten() {
                    withhold_escalation(e, &sensitive);
                }
            }
            HumanRequest::Status => {
                for g in answer["goals"].as_array_mut().into_iter().flatten() {
                    withhold_goal_view(g, &sensitive);
                }
                for e in answer["escalations"].as_array_mut().into_iter().flatten() {
                    withhold_escalation(e, &sensitive);
                }
            }
            _ => {}
        }
        answer
    }
}

/// A goal-result answer (`{goal, finished, output, goals?}`) with every
/// sensitive goal's content taken out, its children's too.
pub(crate) fn withhold_result(answer: &mut Value, sensitive: &dyn Fn(&Value) -> bool) {
    if sensitive(&answer["goal"]["id"]) {
        withhold_goal_view(&mut answer["goal"], sensitive);
        answer["output"] = Value::Null;
        answer["withheld"] = json!("sensitive");
    }
    for child in answer
        .get_mut("goals")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        withhold_result(child, sensitive);
    }
}

/// A goal view with its `detail` taken out when it is sensitive.
pub(crate) fn withhold_goal_view(view: &mut Value, sensitive: &dyn Fn(&Value) -> bool) {
    if sensitive(&view["id"]) {
        view["detail"] = Value::Null;
    }
}

/// An escalation view with what it quotes taken out when its goal is
/// sensitive.
pub(crate) fn withhold_escalation(view: &mut Value, sensitive: &dyn Fn(&Value) -> bool) {
    if !sensitive(&view["goal"]) {
        return;
    }
    view["question"] = json!(WITHHELD_QUESTION);
    view["arguments"] = Value::Null;
    view["basis"] = Value::Null;
    view["quoted"] = json!([]);
    view["events"] = json!([]);
}

/// Why a sensitive role's need is not routed by a hosted orchestrator
/// (D-108).
pub(crate) const LOCAL_ORCHESTRATOR_ONLY: &str =
    "a sensitive pack's need goes only through a local orchestrator";

/// What a routing of a sensitive pack's need may not do (D-108): send a goal
/// to a pack that is not sensitive.
pub(crate) fn sensitive_need_errors(
    goals: &[Value],
    sensitive: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    goals
        .iter()
        .filter_map(|g| g["pack"].as_str())
        .filter(|p| !sensitive(p))
        .map(|p| {
            format!(
                "pack `{p}` is not sensitive: a sensitive pack's need goes only to sensitive \
                 packs (D-108)"
            )
        })
        .collect()
}

/// Whether a recorded input names any of `goals` by its id.
pub(crate) fn names_any(input: &str, mut goals: impl Iterator<Item = String>) -> bool {
    goals.any(|g| input.contains(&g))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SECRET: &str = "SECRET-WORDS";

    /// Goals whose id begins `s` are sensitive.
    fn sensitive(id: &Value) -> bool {
        id.as_str().is_some_and(|s| s.starts_with('s'))
    }

    fn view(id: &str) -> Value {
        json!({ "id": id, "pack": "p", "description": "Do it", "status": "failed",
                "detail": SECRET, "parent": null, "root": null, "under": null })
    }

    #[test]
    fn a_sensitive_result_keeps_its_view_and_loses_its_content() {
        let mut r = json!({ "goal": view("s1"), "finished": true, "output": { "w": SECRET } });
        withhold_result(&mut r, &sensitive);
        assert_eq!(r["goal"]["id"], "s1");
        assert_eq!(r["goal"]["description"], "Do it");
        assert_eq!(r["goal"]["status"], "failed");
        assert_eq!(r["goal"]["detail"], Value::Null);
        assert_eq!(r["finished"], true);
        assert_eq!(r["output"], Value::Null);
        assert_eq!(r["withheld"], "sensitive");
        assert!(!r.to_string().contains(SECRET));
    }

    #[test]
    fn a_result_not_sensitive_is_untouched_and_its_sensitive_children_are_withheld() {
        let child = json!({ "goal": view("s2"), "finished": true, "output": SECRET });
        let mut r = json!({ "goal": view("n1"), "finished": true, "output": "kept",
                            "goals": [child, { "goal": view("n2"), "output": "kept too" }] });
        withhold_result(&mut r, &sensitive);
        assert_eq!(r["output"], "kept");
        assert_eq!(r["goal"]["detail"], SECRET, "not sensitive: as today");
        assert!(r.get("withheld").is_none());
        assert_eq!(r["goals"][0]["output"], Value::Null);
        assert_eq!(r["goals"][0]["withheld"], "sensitive");
        assert_eq!(r["goals"][0]["goal"]["detail"], Value::Null);
        assert_eq!(r["goals"][1]["output"], "kept too");
    }

    #[test]
    fn a_sensitive_goal_view_loses_its_detail_only() {
        let mut v = view("s1");
        withhold_goal_view(&mut v, &sensitive);
        assert_eq!(v["detail"], Value::Null);
        assert_eq!(v["description"], "Do it");
        let mut v = view("n1");
        withhold_goal_view(&mut v, &sensitive);
        assert_eq!(v["detail"], SECRET);
    }

    #[test]
    fn a_sensitive_escalation_keeps_who_and_when_and_loses_what_it_quotes() {
        let e = |goal: &str| {
            json!({ "id": "e1", "kind": "action", "goal": goal, "pack": "p", "role": "r",
                    "question": SECRET, "quoted": [SECRET], "options": ["approve", "reject"],
                    "tool": "t.publish", "arguments": { "to": SECRET }, "class": 2,
                    "basis": SECRET, "events": [{ "payload": SECRET }], "fails_at_ms": 7 })
        };
        let mut v = e("s1");
        withhold_escalation(&mut v, &sensitive);
        for (k, want) in [
            ("id", json!("e1")),
            ("kind", json!("action")),
            ("goal", json!("s1")),
            ("pack", json!("p")),
            ("role", json!("r")),
            ("tool", json!("t.publish")),
            ("options", json!(["approve", "reject"])),
            ("fails_at_ms", json!(7)),
        ] {
            assert_eq!(v[k], want, "{k}");
        }
        assert_eq!(v["question"], WITHHELD_QUESTION);
        assert_eq!(v["arguments"], Value::Null);
        assert_eq!(v["basis"], Value::Null);
        assert_eq!(v["quoted"], json!([]));
        assert_eq!(v["events"], json!([]));
        assert!(!v.to_string().contains(SECRET));

        let mut v = e("n1");
        withhold_escalation(&mut v, &sensitive);
        assert_eq!(v, e("n1"));
    }

    #[test]
    fn a_sensitive_need_may_be_routed_only_to_sensitive_packs() {
        let sensitive = |p: &str| p == "health" || p == "finance";
        let goals = |packs: &[&str]| -> Vec<Value> {
            packs
                .iter()
                .map(|p| json!({ "pack": p, "description": "d" }))
                .collect()
        };
        assert!(sensitive_need_errors(&goals(&["health", "finance"]), &sensitive).is_empty());
        let errors = sensitive_need_errors(&goals(&["health", "notes", "errands"]), &sensitive);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].contains("`notes`"), "{errors:?}");
        assert!(errors[1].contains("`errands`"), "{errors:?}");
    }

    #[test]
    fn an_input_names_a_goal_when_its_id_appears_in_it() {
        let input = r#"{"trigger":{"goal":"g-42","summary":"x"}}"#;
        assert!(names_any(
            input,
            ["g-7".to_owned(), "g-42".to_owned()].into_iter()
        ));
        assert!(!names_any(input, ["g-7".to_owned()].into_iter()));
        assert!(!names_any(input, std::iter::empty()));
    }
}

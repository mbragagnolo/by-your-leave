//! What a role may propose (D-3, `ARCHITECTURE.md` 6): a work product, an
//! action with a tool, a question for the human (FR-ROLE-6), a skill to load
//! before going on (D-41), a need outside its grants (FR-PACK-4, D-48), or
//! the result of an earlier goal to read before going on (D-81, D-86). A
//! proposal is one JSON object with exactly one of the keys `work`,
//! `action`, `question`, `skill`, `need`, `goal_result`.
//!
//! Nothing a role proposes has any effect until the kernel has validated and
//! logged it (invariant 3). An action in particular is only a request: the
//! kernel classifies it from the tool's declaration, never from anything the
//! role says (invariant 7), so any extra field in it, such as a claimed class,
//! is dropped here.

use serde_json::{Value, json};

use crate::{SkillSpec, ToolSpec};

#[derive(Debug, Clone, PartialEq)]
pub enum Proposal {
    Work(Value),
    Action {
        tool: String,
        arguments: Value,
    },
    Question {
        text: String,
        options: Vec<String>,
    },
    /// `name`, or `name/path` for one file of the skill.
    Skill(String),
    /// Something outside the role's grants, described with no provider: the
    /// orchestrator routes it (D-48).
    Need(String),
    /// The whole result of an earlier goal, by its identifier (D-81, D-86).
    GoalResult(String),
}

impl Proposal {
    pub fn parse(value: &Value) -> Result<Self, String> {
        const SHAPE: &str = "a proposal must be a JSON object with exactly one of `work`, \
                             `action`, `question`, `skill`, `need` or `goal_result`";
        let Some(obj) = value.as_object() else {
            return Err(SHAPE.into());
        };
        if obj.len() != 1 {
            return Err(SHAPE.into());
        }
        let (key, inner) = obj.iter().next().expect("one entry");
        match key.as_str() {
            "work" => Ok(Proposal::Work(inner.clone())),
            "action" => {
                let tool = inner["tool"]
                    .as_str()
                    .filter(|t| !t.is_empty())
                    .ok_or("an action needs a `tool` name")?;
                let arguments = &inner["arguments"];
                if !arguments.is_object() {
                    return Err("an action needs an `arguments` object".into());
                }
                Ok(Proposal::Action {
                    tool: tool.to_owned(),
                    arguments: arguments.clone(),
                })
            }
            "question" => {
                let text = inner["text"]
                    .as_str()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .ok_or("a question needs a non-empty `text`")?;
                let options = match &inner["options"] {
                    Value::Null => Vec::new(),
                    Value::Array(items) => items
                        .iter()
                        .map(|o| {
                            o.as_str()
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .ok_or("question options must be non-empty strings")
                        })
                        .collect::<Result<_, _>>()?,
                    _ => return Err("question `options` must be a list of strings".into()),
                };
                Ok(Proposal::Question {
                    text: text.to_owned(),
                    options,
                })
            }
            "skill" => inner
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| Proposal::Skill(s.to_owned()))
                .ok_or_else(|| "a skill request must name the skill".into()),
            "need" => inner["text"]
                .as_str()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(|t| Proposal::Need(t.to_owned()))
                .ok_or_else(|| "a need needs a non-empty `text`".into()),
            "goal_result" => inner
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| Proposal::GoalResult(s.to_owned()))
                .ok_or_else(|| "a goal result request must name the goal".into()),
            _ => Err(SHAPE.into()),
        }
    }
}

/// The JSON Schema a model is asked to follow: one branch for work, one per
/// granted tool, one for a question, one for a skill if the role may load
/// any, and one for a need if it may have one. It guides the model; the
/// kernel's own checks are `Proposal::parse`, the role's output schema, its
/// grants and the action gateway.
pub fn model_schema(
    work_schema: &Value,
    tools: &[ToolSpec],
    skills: &[SkillSpec],
    needs: bool,
) -> Value {
    let mut branches = vec![json!({
        "type": "object",
        "properties": { "work": work_schema },
        "required": ["work"],
        "additionalProperties": false
    })];
    for t in tools {
        branches.push(json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "object",
                    "properties": {
                        "tool": { "type": "string", "enum": [t.name] },
                        "arguments": t.input_schema
                    },
                    "required": ["tool", "arguments"],
                    "additionalProperties": false
                }
            },
            "required": ["action"],
            "additionalProperties": false
        }));
    }
    branches.push(json!({
        "type": "object",
        "properties": {
            "question": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "options": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["text", "options"],
                "additionalProperties": false
            }
        },
        "required": ["question"],
        "additionalProperties": false
    }));
    if !skills.is_empty() {
        branches.push(json!({
            "type": "object",
            "properties": { "skill": { "type": "string", "minLength": 1 } },
            "required": ["skill"],
            "additionalProperties": false
        }));
    }
    if needs {
        branches.push(json!({
            "type": "object",
            "properties": {
                "need": {
                    "type": "object",
                    "properties": { "text": { "type": "string", "minLength": 1 } },
                    "required": ["text"],
                    "additionalProperties": false
                }
            },
            "required": ["need"],
            "additionalProperties": false
        }));
    }
    json!({ "anyOf": branches })
}

/// Take from a model schema the branch for a question, for a role that may
/// not ask one: the chatbot, whose question the kernel always rejects (D-90).
pub fn without_question(schema: &mut Value) {
    if let Some(branches) = schema["anyOf"].as_array_mut() {
        branches.retain(|b| b["required"] != json!(["question"]));
    }
}

/// Add to a model schema the branch for asking for an earlier goal's
/// result (D-81, D-86), limited to the handles the role was given. Nothing
/// is added when there are none.
pub fn add_goal_results(schema: &mut Value, handles: &[String]) {
    if handles.is_empty() {
        return;
    }
    if let Some(branches) = schema["anyOf"].as_array_mut() {
        branches.push(json!({
            "type": "object",
            "properties": { "goal_result": { "type": "string", "enum": handles } },
            "required": ["goal_result"],
            "additionalProperties": false
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_parses_and_anything_else_is_refused() {
        assert_eq!(
            Proposal::parse(&json!({ "work": { "a": 1 } })),
            Ok(Proposal::Work(json!({ "a": 1 })))
        );
        assert_eq!(
            Proposal::parse(&json!({ "skill": "style/reference/words.md" })),
            Ok(Proposal::Skill("style/reference/words.md".into()))
        );
        assert!(Proposal::parse(&json!({ "skill": " " })).is_err());
        assert_eq!(
            Proposal::parse(&json!({ "need": { "text": "a calendar slot" } })),
            Ok(Proposal::Need("a calendar slot".into()))
        );
        assert!(Proposal::parse(&json!({ "need": { "text": "" } })).is_err());
        assert_eq!(
            Proposal::parse(&json!({ "goal_result": "g-1" })),
            Ok(Proposal::GoalResult("g-1".into()))
        );
        assert!(Proposal::parse(&json!({ "goal_result": " " })).is_err());
        assert!(Proposal::parse(&json!({ "goal_result": 7 })).is_err());
        assert_eq!(
            Proposal::parse(&json!({ "question": { "text": "Which?", "options": ["a", "b"] } })),
            Ok(Proposal::Question {
                text: "Which?".into(),
                options: vec!["a".into(), "b".into()]
            })
        );
        for bad in [
            json!("text"),
            json!({}),
            json!({ "work": 1, "action": {} }),
            json!({ "policy": { "threshold": 3 } }),
            json!({ "action": { "arguments": {} } }),
            json!({ "action": { "tool": "t", "arguments": "x" } }),
            json!({ "question": { "text": " " } }),
        ] {
            assert!(Proposal::parse(&bad).is_err(), "{bad}");
        }
    }

    /// D-90, #56: the chatbot asks no question, so its model is not offered
    /// one; every other branch stays.
    #[test]
    fn a_schema_without_the_question_offers_none() {
        let asks = |s: &Value| {
            s["anyOf"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["required"] == json!(["question"]))
        };
        let mut s = model_schema(&json!({ "type": "object" }), &[], &[], true);
        let before = s["anyOf"].as_array().unwrap().len();
        assert!(asks(&s));
        without_question(&mut s);
        assert!(!asks(&s));
        assert_eq!(s["anyOf"].as_array().unwrap().len(), before - 1);
    }

    /// Invariant 7: whatever class a role claims is not carried forward.
    #[test]
    fn a_claimed_class_is_dropped() {
        let p = Proposal::parse(&json!({
            "action": { "tool": "t", "arguments": { "x": 1 }, "class": 0, "irreversibility": "none" }
        }))
        .unwrap();
        assert_eq!(
            p,
            Proposal::Action {
                tool: "t".into(),
                arguments: json!({ "x": 1 })
            }
        );
    }
}

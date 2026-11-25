//! What a role may propose (D-3, `ARCHITECTURE.md` 6): a work product, an
//! action with a tool, or a question for the human (FR-ROLE-6). A proposal is
//! one JSON object with exactly one of the keys `work`, `action`, `question`.
//!
//! Nothing a role proposes has any effect until the kernel has validated and
//! logged it (invariant 3). An action in particular is only a request: the
//! kernel classifies it from the tool's declaration, never from anything the
//! role says (invariant 7), so any extra field in it, such as a claimed class,
//! is dropped here.

use serde_json::{Value, json};

use crate::ToolSpec;

#[derive(Debug, Clone, PartialEq)]
pub enum Proposal {
    Work(Value),
    Action { tool: String, arguments: Value },
    Question { text: String, options: Vec<String> },
}

impl Proposal {
    pub fn parse(value: &Value) -> Result<Self, String> {
        const SHAPE: &str =
            "a proposal must be a JSON object with exactly one of `work`, `action` or `question`";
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
            _ => Err(SHAPE.into()),
        }
    }
}

/// The JSON Schema a model is asked to follow: one branch for work, one per
/// granted tool, one for a question. It guides the model; the kernel's own
/// checks are `Proposal::parse`, the role's output schema and the action
/// gateway.
pub fn model_schema(work_schema: &Value, tools: &[ToolSpec]) -> Value {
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
    json!({ "anyOf": branches })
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

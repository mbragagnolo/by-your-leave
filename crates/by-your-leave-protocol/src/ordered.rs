//! JSON for a provider whose structured output follows the schema's key
//! order (B-74).
//!
//! By Your Leave's JSON objects keep their keys sorted, so a schema loses the
//! order its author wrote. A provider that constrains the reply to the
//! schema emits each object's properties in schema order, required ones
//! first. Sorted, the proposal branch `{"tool", "arguments"}` became
//! `arguments` before `tool`, and `workspace.write`'s `{"path", "content"}`
//! became `content` first: the model had to write the arguments before
//! naming the tool, and once it started with `path` only the tools whose
//! first argument is `path` were left.
//!
//! `to_string` writes JSON with each `properties` object in the order of its
//! schema's `required` list, then the optional properties, sorted. `required`
//! is a list, so it keeps the author's order through parsing. Everything else
//! is written as `Value::to_string` writes it.

use serde_json::{Map, Value};

pub fn to_string(value: &Value) -> String {
    let mut out = String::new();
    write(value, &mut out);
    out
}

fn write(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            out.push('{');
            for (i, (key, v)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                match (key.as_str(), v, map.get("required")) {
                    ("properties", Value::Object(props), Some(Value::Array(required))) => {
                        write_properties(props, required, out)
                    }
                    _ => write(v, out),
                }
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(v, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

fn write_properties(props: &Map<String, Value>, required: &[Value], out: &mut String) {
    let first: Vec<&str> = required
        .iter()
        .filter_map(Value::as_str)
        .filter(|k| props.contains_key(*k))
        .collect();
    let rest = props.keys().filter(|k| !first.contains(&k.as_str()));
    out.push('{');
    for (i, key) in first
        .iter()
        .copied()
        .chain(rest.map(String::as_str))
        .enumerate()
    {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&Value::String(key.to_owned()).to_string());
        out.push(':');
        write(&props[key], out);
    }
    out.push('}');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ToolSpec, proposal};
    use serde_json::json;

    /// The case a real pack hit: the tool is named before its arguments, and
    /// `workspace.write`'s path comes before its content.
    #[test]
    fn properties_follow_the_required_order() {
        let write = ToolSpec {
            name: "workspace.write".into(),
            description: "d".into(),
            input_schema: json!({
                "type": "object",
                "properties": { "path": { "type": "string" }, "content": { "type": "string" } },
                "required": ["path", "content"],
                "additionalProperties": false
            }),
        };
        let schema = proposal::model_schema(&json!({ "type": "object" }), &[write], &[], false);
        let sent = to_string(&schema);
        assert!(
            sent.contains(r#""properties":{"tool":{"#),
            "the tool comes first: {sent}"
        );
        let path = sent.find(r#""path":"#).unwrap();
        let content = sent.find(r#""content":"#).unwrap();
        assert!(path < content, "{sent}");
    }

    #[test]
    fn optional_properties_follow_and_the_rest_is_unchanged() {
        let v = json!({
            "type": "object",
            "properties": { "c": {}, "b": {}, "a": {} },
            "required": ["b"],
            "note": "x\"y",
            "items": [1, true, null]
        });
        let sent = to_string(&v);
        assert!(
            sent.contains(r#""properties":{"b":{},"a":{},"c":{}}"#),
            "{sent}"
        );
        assert_eq!(serde_json::from_str::<Value>(&sent).unwrap(), v);
        // Without `required`, as Value writes it.
        let plain = json!({ "properties": { "z": 1, "a": 2 }, "k": [{ "y": 1, "b": 2 }] });
        assert_eq!(to_string(&plain), plain.to_string());
    }
}

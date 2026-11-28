//! The copy of the output schema sent as `output_config.format` (B-71).
//!
//! The API constrains the reply with a grammar built from the schema, and
//! accepts only part of JSON Schema: every object closed with
//! `additionalProperties: false`, no length or number bounds, `minItems` of 0
//! or 1 only, `anyOf` instead of `oneOf`, a short list of string formats, and
//! at most 24 optional and 16 union parameters in a request. Role and tool
//! schemas are written for the kernel, which checks every proposal against
//! the real schema, so the sent copy only has to steer the model:
//!
//! - bounds the API refuses are moved into the `description`, as Anthropic's
//!   SDKs do, so the model still reads them. So is `pattern`: the API takes
//!   only simple expressions, and one it cannot compile fails the call;
//! - an object that lists its keys is closed, since the model can fill only
//!   listed keys anyway;
//! - a schema the API cannot express without changing what the model may
//!   reply (any value, an object whose keys are not listed, a map, a tuple,
//!   or one over the limits) is not sent at all. The model then follows the
//!   schema in its instructions, unconstrained; closing such an object would
//!   instead let it reply only `{}`.

use serde_json::{Map, Value, json};

const FORMATS: &[&str] = &[
    "date-time",
    "time",
    "date",
    "duration",
    "email",
    "hostname",
    "uri",
    "ipv4",
    "ipv6",
    "uuid",
];

/// Bounds the API refuses (or, for `pattern`, may refuse) but the model can
/// still read, moved into the description.
const HINTS: &[&str] = &[
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "maxItems",
    "uniqueItems",
    "minProperties",
    "maxProperties",
];

const MAX_OPTIONAL: usize = 24;
const MAX_UNIONS: usize = 16;

/// The schema to send, or why none can be sent.
pub fn for_api(schema: &Value) -> Result<Value, String> {
    let mut count = Count::default();
    let sent = node(schema, "$", &mut count)?;
    if count.optional > MAX_OPTIONAL {
        return Err(format!(
            "{} optional properties, over the API's {MAX_OPTIONAL}",
            count.optional
        ));
    }
    if count.unions > MAX_UNIONS {
        return Err(format!(
            "{} union properties, over the API's {MAX_UNIONS}",
            count.unions
        ));
    }
    Ok(sent)
}

#[derive(Default)]
struct Count {
    optional: usize,
    unions: usize,
}

fn node(schema: &Value, at: &str, count: &mut Count) -> Result<Value, String> {
    let Some(s) = schema.as_object() else {
        return Err(format!("{at} accepts any value"));
    };
    let mut out = Map::new();
    let mut hints = Vec::new();
    let union = s.contains_key("anyOf") || s.contains_key("oneOf");
    if union && (s.contains_key("type") || s.contains_key("properties")) {
        return Err(format!("{at} has anyOf beside type or properties"));
    }
    for (key, value) in s {
        match key.as_str() {
            "type" => {
                if value.is_array() {
                    count.unions += 1;
                }
                out.insert(key.clone(), value.clone());
            }
            "enum" | "const" | "required" | "description" | "title" | "default" => {
                out.insert(key.clone(), value.clone());
            }
            "$ref" => {
                if !value.as_str().is_some_and(|r| r.starts_with('#')) {
                    return Err(format!("{at} refers outside the schema"));
                }
                out.insert(key.clone(), value.clone());
            }
            "anyOf" | "oneOf" | "allOf" => {
                let items = value
                    .as_array()
                    .ok_or_else(|| format!("{at}.{key} is not a list"))?;
                let sent = items
                    .iter()
                    .enumerate()
                    .map(|(i, v)| node(v, &format!("{at}.{key}[{i}]"), count))
                    .collect::<Result<Vec<_>, _>>()?;
                let key = if key == "allOf" { "allOf" } else { "anyOf" };
                if key == "anyOf" {
                    count.unions += 1;
                }
                out.insert(key.into(), Value::Array(sent));
            }
            "$defs" | "definitions" | "properties" => {
                let entries = value
                    .as_object()
                    .ok_or_else(|| format!("{at}.{key} is not an object"))?;
                let mut sent = Map::new();
                for (name, v) in entries {
                    sent.insert(name.clone(), node(v, &format!("{at}.{name}"), count)?);
                }
                out.insert(key.clone(), Value::Object(sent));
            }
            "items" => {
                if value.is_array() {
                    return Err(format!("{at} is a tuple"));
                }
                out.insert(key.clone(), node(value, &format!("{at}[]"), count)?);
            }
            "format" => match value.as_str() {
                Some(f) if FORMATS.contains(&f) => {
                    out.insert(key.clone(), value.clone());
                }
                _ => hints.push(format!("format: {value}")),
            },
            "minItems" => match value.as_u64() {
                Some(0 | 1) => {
                    out.insert(key.clone(), value.clone());
                }
                _ => hints.push(format!("minItems: {value}")),
            },
            k if HINTS.contains(&k) => hints.push(format!("{k}: {value}")),
            // Anything else (examples, $schema, if/then, not, ...) is
            // dropped from the sent copy; the kernel still checks it.
            _ => {}
        }
    }
    let is_object = s.contains_key("properties")
        || match s.get("type").unwrap_or(&Value::Null) {
            Value::String(t) => t == "object",
            Value::Array(ts) => ts.iter().any(|t| t == "object"),
            _ => false,
        };
    if is_object {
        let listed = s
            .get("properties")
            .and_then(Value::as_object)
            .is_some_and(|p| !p.is_empty());
        if !listed && s.get("additionalProperties") != Some(&Value::Bool(false)) {
            return Err(format!("{at} is an object whose keys are not listed"));
        }
        if let Some(props) = s.get("properties").and_then(Value::as_object) {
            let required = s.get("required").and_then(Value::as_array);
            count.optional += props
                .keys()
                .filter(|k| !required.is_some_and(|r| r.iter().any(|x| x == *k)))
                .count();
        }
        out.insert("additionalProperties".into(), json!(false));
    }
    let typed = ["type", "enum", "const", "$ref", "anyOf", "allOf"]
        .iter()
        .any(|k| out.contains_key(*k));
    if !typed && !is_object {
        return Err(format!("{at} accepts any value"));
    }
    if !hints.is_empty() {
        let note = format!("{{{}}}", hints.join(", "));
        let description = match out.get("description").and_then(Value::as_str) {
            Some(d) => format!("{d}\n\n{note}"),
            None => note,
        };
        out.insert("description".into(), json!(description));
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use by_your_leave_protocol::{SkillSpec, ToolSpec, proposal};

    /// Keywords the API refuses anywhere in a sent schema.
    fn refused(v: &Value, found: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    if HINTS.contains(&k.as_str()) || k == "oneOf" {
                        found.push(k.clone());
                    }
                    if k == "additionalProperties" && x != &json!(false) {
                        found.push(k.clone());
                    }
                    refused(x, found);
                }
            }
            Value::Array(xs) => xs.iter().for_each(|x| refused(x, found)),
            _ => {}
        }
    }

    fn workspace_tools() -> Vec<ToolSpec> {
        let decl: Value =
            serde_json::from_str(include_str!("../../../tools/workspace/tool.json")).unwrap();
        decl["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| ToolSpec {
                name: t["name"].as_str().unwrap().into(),
                description: t["description"].as_str().unwrap().into(),
                input_schema: t["input_schema"].clone(),
            })
            .collect()
    }

    /// The case a real pack hit: a role granted the workspace tools and skills.
    #[test]
    fn a_role_with_the_workspace_tools_gets_a_schema_the_api_accepts() {
        let work = json!({
            "type": "object",
            "properties": { "path": { "type": "string", "pattern": "^notes/[a-z0-9-]+[.]md$" } },
            "required": ["path"]
        });
        let skills = [SkillSpec {
            name: "style".into(),
            description: "d".into(),
        }];
        let full = proposal::model_schema(&work, &workspace_tools(), &skills, true);
        let sent = for_api(&full).unwrap();
        let mut found = Vec::new();
        refused(&sent, &mut found);
        assert!(
            found.is_empty(),
            "refused keywords left: {found:?}\n{sent:#}"
        );

        let work_path = &sent["anyOf"][0]["properties"]["work"];
        assert_eq!(work_path["additionalProperties"], json!(false));
        assert!(
            work_path["properties"]["path"]["description"]
                .as_str()
                .unwrap()
                .contains("^notes/[a-z0-9-]+[.]md$"),
            "the bound is kept for the model to read"
        );
    }

    #[test]
    fn a_schema_that_would_change_the_reply_is_not_sent() {
        for (schema, why) in [
            (json!({}), "any value"),
            (json!({ "type": "object" }), "keys are not listed"),
            (
                json!({ "type": "object", "additionalProperties": { "type": "string" } }),
                "keys are not listed",
            ),
            (
                json!({ "type": "object", "properties": { "v": {} }, "required": ["v"] }),
                "any value",
            ),
            (
                json!({ "type": "array", "items": [{ "type": "string" }] }),
                "tuple",
            ),
            (json!(true), "any value"),
        ] {
            let err = for_api(&schema).unwrap_err();
            assert!(err.contains(why), "{schema}: {err}");
        }
    }

    #[test]
    fn a_closed_empty_object_and_simple_bounds_are_kept() {
        let sent = for_api(&json!({
            "type": "object",
            "properties": {
                "tags": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 3 },
                "when": { "type": "string", "format": "date-time" },
                "colour": { "type": "string", "format": "hex" },
                "pick": { "oneOf": [{ "type": "integer", "minimum": 0 }, { "type": "null" }] },
                "none": { "type": "object", "additionalProperties": false }
            },
            "additionalProperties": true
        }))
        .unwrap();
        let p = &sent["properties"];
        assert_eq!(sent["additionalProperties"], json!(false));
        assert_eq!(p["tags"]["minItems"], json!(1));
        assert_eq!(p["tags"]["description"], json!("{maxItems: 3}"));
        assert_eq!(p["when"]["format"], json!("date-time"));
        assert_eq!(p["colour"]["description"], json!("{format: \"hex\"}"));
        assert!(p["pick"]["anyOf"].is_array() && p["pick"].get("oneOf").is_none());
        assert_eq!(p["none"]["additionalProperties"], json!(false));
    }

    #[test]
    fn a_schema_over_the_api_limits_is_not_sent() {
        let props: Map<String, Value> = (0..25)
            .map(|i| (format!("p{i}"), json!({ "type": "string" })))
            .collect();
        let err = for_api(&json!({ "type": "object", "properties": props })).unwrap_err();
        assert!(err.contains("25 optional"), "{err}");
    }
}

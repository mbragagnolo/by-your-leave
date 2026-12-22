//! Functional tests for issue #124 (part 6 of #117): the `byleave-model-vibe`
//! binding in `examples/models.json` — Done when line 1. Written from the
//! brief alone, before the build.
//!
//! [default] settled on the issue 2026-12-22 (changelog comment): the fixed
//! `byleave/vibe` credential reference lives in the model binding's
//! `settings`. `settings` is the only configuration surface that reaches an
//! adapter without a kernel source change (`AdapterConfig` and `ModelBinding`
//! both deny unknown fields, and the brief's non-goals forbid kernel
//! changes); the repo's convention for a binding's credential reference is a
//! settings key naming the entry (#88: `byleave-model-chat`'s
//! `api_key_credential`). The vibe adapter keeps its one fixed entry and
//! ignores settings keys it does not read, so the reference is documentation
//! that travels with the binding. The test accepts any settings key whose
//! value names `byleave/vibe`.
//!
//! Every test fails today because `examples/models.json` has no vibe entry.
//!
//! Run alone: `cargo test -p by-your-leave --test issue124_vibe_binding`

use by_your_leave::config::Config;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn models_doc() -> Value {
    let text = std::fs::read_to_string(repo().join("examples/models.json"))
        .expect("read examples/models.json");
    serde_json::from_str(&text).expect("examples/models.json is JSON")
}

/// The file name of a command, without a directory or the `.exe` suffix.
fn command_name(command: &str) -> &str {
    let name = Path::new(command)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    name.strip_suffix(".exe").unwrap_or(name)
}

/// The adapter entry whose command names the `byleave-model-vibe` binary,
/// with its key in the `adapters` map.
fn vibe_adapter(doc: &Value) -> (String, Value) {
    doc["adapters"]
        .as_object()
        .expect("examples/models.json has an `adapters` object")
        .iter()
        .find(|(_, a)| {
            command_name(a["command"].as_str().unwrap_or_default()) == "byleave-model-vibe"
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .unwrap_or_else(|| {
            panic!(
                "examples/models.json adds no `byleave-model-vibe` adapter entry \
                 (Done when: \"`examples/models.json` adds the `byleave-model-vibe` adapter, \
                 `network: [\"api.mistral.ai:443\"]`, …\")"
            )
        })
}

/// The model binding that uses the adapter named `adapter`, with its key in
/// the `models` map.
fn vibe_binding(doc: &Value, adapter: &str) -> (String, Value) {
    doc["models"]
        .as_object()
        .expect("examples/models.json has a `models` object")
        .iter()
        .find(|(_, m)| m["adapter"].as_str() == Some(adapter))
        .map(|(k, v)| (k.clone(), v.clone()))
        .unwrap_or_else(|| {
            panic!(
                "examples/models.json has no model binding on the `byleave-model-vibe` \
                 adapter `{adapter}` (Done when: \"… model binding, price, …\")"
            )
        })
}

/// Done when: "`examples/models.json` adds the `byleave-model-vibe` adapter,
/// `network: ["api.mistral.ai:443"]`, model binding, price, fixed `byleave/vibe`
/// credential reference, absolute pinned-interpreter setting, required
/// `max_tokens`, and timeout. Network declaration is recorded, not enforced
/// (D-77)."
#[test]
fn the_examples_models_json_adds_the_vibe_adapter_binding_and_price() {
    let doc = models_doc();
    let (adapter_name, adapter) = vibe_adapter(&doc);

    // The network declaration, exactly as the brief names it, and each
    // destination in the host:port shape the kernel records (D-77, P-28).
    assert_eq!(
        adapter["network"],
        json!(["api.mistral.ai:443"]),
        "the vibe adapter declares exactly `network: [\"api.mistral.ai:443\")]`"
    );
    for d in adapter["network"].as_array().into_iter().flatten() {
        by_your_leave::tools::check_destination(d.as_str().unwrap_or_default())
            .unwrap_or_else(|e| panic!("the declared destination {d} is not host:port: {e}"));
    }

    // The model binding on this adapter.
    let (model_name, binding) = vibe_binding(&doc, &adapter_name);
    let settings = &binding["settings"];
    assert!(
        settings["model"]
            .as_str()
            .is_some_and(|m| !m.trim().is_empty()),
        "the binding's settings name a non-empty `model` (binding `{model_name}`)"
    );
    assert!(
        settings["max_tokens"]
            .as_u64()
            .is_some_and(|n| (1..=262_144).contains(&n)),
        "the binding's settings carry a required `max_tokens` integer in 1..=262144 \
         (binding `{model_name}`)"
    );
    let python = settings["python"].as_str().unwrap_or_default();
    assert!(
        !python.is_empty() && Path::new(python).is_absolute(),
        "the binding's settings name an absolute pinned-interpreter `python` \
         (binding `{model_name}`, got {python:?})"
    );
    assert!(
        settings["timeout_s"]
            .as_u64()
            .is_some_and(|n| (1..=3600).contains(&n)),
        "the binding's settings carry a `timeout_s` integer in 1..=3600 \
         (binding `{model_name}`)"
    );

    // The fixed credential reference [default: any settings key whose value
    // names the fixed entry `byleave/vibe`].
    assert!(
        settings
            .as_object()
            .into_iter()
            .flatten()
            .any(|(_, v)| v.as_str() == Some("byleave/vibe")),
        "the binding's settings reference the fixed `byleave/vibe` credential entry \
         (binding `{model_name}`) [default: a settings key naming the entry, the only \
         surface that reaches the adapter without a kernel source change]"
    );

    // The price, in the kernel's units (millionths of a dollar per million
    // tokens); the brief names no rates, so only their presence and shape are
    // asserted.
    for key in ["input_micros_per_mtok", "output_micros_per_mtok"] {
        assert!(
            binding["price"][key].as_u64().is_some(),
            "the binding's price carries `{key}` (binding `{model_name}`)"
        );
    }

    // Guard: the pre-existing example adapters are still there.
    for name in ["anthropic", "chat", "claude-code"] {
        assert!(
            doc["adapters"].get(name).is_some(),
            "examples/models.json kept its `{name}` adapter"
        );
    }
}

/// Done when: "`examples/models.json` adds the `byleave-model-vibe` adapter,
/// … Network declaration is recorded, not enforced (D-77)." — the
/// configuration-only half: the example's own vibe entries, dropped into a
/// kernel configuration verbatim, parse with the kernel's own parser and
/// classify as the hosted adapter their declaration makes them (D-108). No
/// kernel source change is needed to add the adapter; the test builds the
/// configuration the way `tests/model_contract.rs` builds one from
/// `examples/models.json`.
#[test]
fn the_vibe_entries_are_a_configuration_only_addition_the_kernel_parses() {
    let doc = models_doc();
    let (adapter_name, adapter) = vibe_adapter(&doc);
    let (model_name, binding) = vibe_binding(&doc, &adapter_name);

    // A whole configuration around the example's own entries, verbatim: an
    // inline pack whose one role uses the vibe binding. (Keys are dynamic, so
    // the maps are built by hand.)
    let mut adapters = serde_json::Map::new();
    adapters.insert(adapter_name.clone(), adapter);
    let mut models = serde_json::Map::new();
    models.insert(model_name.clone(), binding);
    let cfg = json!({
        "pack": "vibe-binding-check",
        "roles": [{
            "name": "writer",
            "subscribes": ["goal.submitted"],
            "model": model_name,
            "instructions": "Write the note.",
            "output_schema": { "type": "object", "required": ["summary"] }
        }],
        "adapters": Value::Object(adapters),
        "models": Value::Object(models)
    });
    let config = Config::parse(&cfg.to_string())
        .unwrap_or_else(|e| panic!("the kernel refuses the configuration-only vibe addition: {e}"));

    // The declaration is recorded (D-77) and classifies the adapter as
    // hosted: `api.mistral.ai:443` is neither loopback nor mesh (D-108).
    let declared = &config.adapters[&adapter_name];
    assert_eq!(
        declared.network,
        Some(vec!["api.mistral.ai:443".to_owned()]),
        "the kernel records the vibe adapter's network declaration"
    );
    assert!(
        !declared.local(),
        "the vibe adapter classifies as hosted by its declaration (D-108)"
    );

    // The binding reaches the kernel with its settings and price intact,
    // verbatim from the example file.
    let bound = &config.models[&model_name];
    assert_eq!(bound.adapter, adapter_name);
    assert_eq!(
        bound.settings,
        doc["models"][model_name.as_str()]["settings"],
        "the kernel carries the binding's settings through to the adapter verbatim"
    );
    assert_eq!(
        bound.price.input_micros_per_mtok,
        doc["models"][model_name.as_str()]["price"]["input_micros_per_mtok"]
            .as_u64()
            .unwrap_or_default(),
        "the kernel carries the binding's input price verbatim"
    );
    assert_eq!(
        bound.price.output_micros_per_mtok,
        doc["models"][model_name.as_str()]["price"]["output_micros_per_mtok"]
            .as_u64()
            .unwrap_or_default(),
        "the kernel carries the binding's output price verbatim"
    );
}

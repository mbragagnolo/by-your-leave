//! D-77 (P-28): tool and model adapters are fully trusted code, and each
//! declares the network destinations it reaches: a tool adapter in its
//! `tool.json`, a model adapter in the configuration's `adapters` entry. The
//! kernel records the declaration and shows it; it does not enforce it.
//!
//! A kernel opens on Windows only (D-26); the declaration's checks run
//! everywhere.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::Event;
use by_your_leave::protocol::human::{AdapterView, HumanRequest, HumanResponse, StatusView};
use by_your_leave::tools::Registry;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A one-tool declaration, with `network` set to `network` unless it is
/// `None`, in which case the field is left out.
fn decl(network: Option<Value>, sandbox: bool) -> Value {
    let mut d = json!({
        "format": 1, "adapter": "probe", "version": "1.0.0", "command": "probe",
        "tools": [{
            "name": "probe.read", "description": "Read.",
            "input_schema": { "type": "object" }, "class": 0,
            "class_from_arguments": false, "undo": null, "undo_window_s": null,
            "cost_estimate_micros": 0, "simulator": false
        }]
    });
    if let Some(n) = network {
        d["network"] = n;
    }
    if sandbox {
        d["sandbox"] = json!(true);
    }
    d
}

fn load(d: &Value) -> Result<Option<Vec<String>>, String> {
    let mut reg = Registry::default();
    reg.add(d, Path::new("."), Path::new("."))?;
    Ok(reg.adapters["probe"].network.clone())
}

#[test]
fn a_tool_adapter_declares_its_destinations_as_host_and_port() {
    let list = json!([
        "api.example.com:443",
        "localhost:11434",
        "10.0.0.1:80",
        "[::1]:8080"
    ]);
    assert_eq!(
        load(&decl(Some(list), false)).unwrap(),
        Some(vec![
            "api.example.com:443".to_owned(),
            "localhost:11434".to_owned(),
            "10.0.0.1:80".to_owned(),
            "[::1]:8080".to_owned(),
        ])
    );
    assert_eq!(
        load(&decl(Some(json!([])), false)).unwrap(),
        Some(vec![]),
        "`[]` declares no network"
    );
    assert_eq!(
        load(&decl(None, false)).unwrap(),
        None,
        "left out: not declared"
    );
    assert_eq!(load(&decl(Some(Value::Null), false)).unwrap(), None);
}

#[test]
fn a_destination_that_is_not_host_and_port_is_refused() {
    for bad in [
        json!(["https://api.example.com:443"]),
        json!(["api.example.com"]),
        json!(["api.example.com:0"]),
        json!(["api.example.com:65536"]),
        json!(["api.example.com:+443"]),
        json!([":443"]),
        json!(["two words:80"]),
        json!(["example.com/path:80"]),
        json!([".example.com:80"]),
        json!(["[::1:80"]),
        json!(["[not-an-address]:80"]),
        json!([443]),
        json!("api.example.com:443"),
        json!({ "host": "api.example.com" }),
    ] {
        let err = load(&decl(Some(bad.clone()), false)).expect_err(&format!("{bad} was accepted"));
        assert!(err.contains("network"), "{bad}: {err}");
    }
}

#[test]
fn a_sandboxed_adapter_may_declare_only_no_network() {
    let err = load(&decl(Some(json!(["api.example.com:443"])), true)).unwrap_err();
    assert!(err.contains("sandboxed adapter has no network"), "{err}");
    assert_eq!(load(&decl(Some(json!([])), true)).unwrap(), Some(vec![]));
    assert_eq!(load(&decl(None, true)).unwrap(), None);
}

fn config_with(network: Option<Value>) -> Value {
    let mut adapter = json!({ "command": "byleave-model-scripted" });
    if let Some(n) = network {
        adapter["network"] = n;
    }
    json!({
        "pack": "test-pack",
        "adapters": { "scripted": adapter },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": [] },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{ "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "Do it.", "output_schema": { "type": "object" } }]
    })
}

#[test]
fn a_model_adapter_declares_its_destinations_in_the_configuration() {
    let cfg = Config::parse(&config_with(Some(json!(["localhost:11434"]))).to_string()).unwrap();
    assert_eq!(
        cfg.adapters["scripted"].network,
        Some(vec!["localhost:11434".to_owned()])
    );
    let cfg = Config::parse(&config_with(None).to_string()).unwrap();
    assert_eq!(cfg.adapters["scripted"].network, None);
    let err = Config::parse(&config_with(Some(json!(["https://localhost:11434"]))).to_string())
        .unwrap_err();
    assert!(
        err.contains("adapter `scripted`") && err.contains("network"),
        "{err}"
    );
}

#[test]
fn the_repository_s_own_adapters_declare_their_network() {
    let read = |p: &str| -> Value {
        serde_json::from_str(&std::fs::read_to_string(repo().join(p)).unwrap()).unwrap()
    };
    assert_eq!(read("tools/workspace/tool.json")["network"], json!([]));
    assert_eq!(
        read("examples/skills/note-style/tool.json")["network"],
        json!([])
    );
    assert_eq!(
        read("examples/anthropic.json")["adapters"]["anthropic"]["network"],
        json!(["api.anthropic.com:443"])
    );
    assert_eq!(
        read("examples/local.json")["adapters"]["chat"]["network"],
        json!(["localhost:11434"])
    );
    assert_eq!(
        read("examples/scripted.json")["adapters"]["scripted"]["network"],
        json!([])
    );
    assert_eq!(
        read("examples/models.json")["adapters"]["vibe"]["network"],
        json!(["api.mistral.ai:443"])
    );
    // Every example configuration still parses with its declarations.
    for entry in std::fs::read_dir(repo().join("examples")).unwrap() {
        let p = entry.unwrap().path();
        let v: Value = match p.extension().and_then(|e| e.to_str()) {
            Some("json") => serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap(),
            _ => continue,
        };
        for (name, a) in v["adapters"].as_object().into_iter().flatten() {
            for d in a["network"].as_array().into_iter().flatten() {
                by_your_leave::tools::check_destination(d.as_str().unwrap())
                    .unwrap_or_else(|e| panic!("{}: adapter `{name}`: {e}", p.display()));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The kernel records each declaration, and records it again when it changes.
// ---------------------------------------------------------------------------

fn bin(name: &str) -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .unwrap()
        .join(if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        });
    BUILT.call_once(|| {
        let mut cmd = Command::new(env!("CARGO"));
        cmd.args(["build", "-q"]);
        for p in ["by-your-leave-agent", "by-your-leave-model-scripted"] {
            cmd.args(["-p", p]);
        }
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build helpers");
    });
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn options() -> KernelOptions {
    KernelOptions {
        agent_exe: bin("byleave-agent"),
        adapter_dir: bin("byleave-agent").parent().unwrap().to_owned(),
        crash: None,
        insecure_test_grants: vec![],
        insecure_tool_args: vec![],
        container_engine: None,
    }
}

/// A tool folder whose declaration names `tool_network`, and a
/// configuration whose model adapter names `model_network`.
fn installation(root: &Path, tool_network: Option<Value>, model_network: Option<Value>) -> Value {
    let tools = root.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    std::fs::write(
        tools.join("tool.json"),
        decl(tool_network, false).to_string(),
    )
    .unwrap();
    let mut cfg = config_with(model_network);
    cfg["adapters"]["scripted"]["command"] = json!(bin("byleave-model-scripted"));
    cfg["tool_dirs"] = json!([tools]);
    cfg
}

fn open(data: &Path, cfg: &Value) -> Kernel {
    Kernel::open(data, Config::parse(&cfg.to_string()).unwrap(), options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn events(k: &Kernel, ty: &str) -> Vec<Event> {
    k.log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == ty)
        .collect()
}

#[cfg(windows)]
#[test]
fn each_declaration_is_logged_and_logged_again_when_it_changes() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");

    let cfg = installation(
        root.path(),
        Some(json!(["api.example.com:443"])),
        Some(json!([])),
    );
    let k = open(&data, &cfg);
    let tools = events(&k, "tool.registered");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].schema_version, 2);
    assert_eq!(
        tools[0].payload,
        json!({ "name": "probe.read", "version": "1.0.0", "network": ["api.example.com:443"] })
    );
    let models = events(&k, "model_adapter.registered");
    assert_eq!(models.len(), 1);
    assert_eq!(
        models[0].payload,
        json!({ "name": "scripted", "network": [], "local": true })
    );
    drop(k);

    // Unchanged: nothing new.
    let k = open(&data, &cfg);
    assert_eq!(events(&k, "tool.registered").len(), 1);
    assert_eq!(events(&k, "model_adapter.registered").len(), 1);
    drop(k);

    // The declarations change, the adapter's version does not.
    let cfg = installation(
        root.path(),
        Some(json!(["api.example.com:443", "files.example.com:443"])),
        Some(json!(["localhost:11434"])),
    );
    let k = open(&data, &cfg);
    let tools = events(&k, "tool.registered");
    assert_eq!(tools.len(), 2, "a changed declaration is logged again");
    assert_eq!(
        tools[1].payload["network"],
        json!(["api.example.com:443", "files.example.com:443"])
    );
    let models = events(&k, "model_adapter.registered");
    assert_eq!(models.len(), 2);
    assert_eq!(models[1].payload["network"], json!(["localhost:11434"]));
    drop(k);

    // Taken out: logged as not declared.
    let cfg = installation(root.path(), None, None);
    let k = open(&data, &cfg);
    let tools = events(&k, "tool.registered");
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[2].payload["network"], Value::Null);
    let models = events(&k, "model_adapter.registered");
    assert_eq!(models.len(), 3);
    assert_eq!(models[2].payload["network"], Value::Null);
    drop(k);

    // And not declared stays quiet.
    let k = open(&data, &cfg);
    assert_eq!(events(&k, "tool.registered").len(), 3);
    assert_eq!(events(&k, "model_adapter.registered").len(), 3);
}

#[cfg(windows)]
#[test]
fn the_status_shows_every_adapter_and_its_network() {
    let root = tempfile::tempdir().unwrap();
    let cfg = installation(root.path(), None, Some(json!(["localhost:11434"])));
    let mut k = open(&root.path().join("data"), &cfg);
    let HumanResponse::Ok { result } = k.handle_human(HumanRequest::Status) else {
        panic!("status failed");
    };
    let status: StatusView = serde_json::from_value(result).unwrap();
    assert_eq!(
        status.adapters,
        vec![
            AdapterView {
                name: "probe".into(),
                kind: "tool".into(),
                sandbox: false,
                network: None,
                local: false,
            },
            AdapterView {
                name: "scripted".into(),
                kind: "model".into(),
                sandbox: false,
                network: Some(vec!["localhost:11434".into()]),
                local: true,
            },
        ]
    );
}

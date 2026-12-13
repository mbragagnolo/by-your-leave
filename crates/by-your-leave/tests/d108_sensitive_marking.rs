//! D-108, part 1 (#73, of #72): sensitive packs, local models and the
//! marking. The owner names sensitive packs in the installation's
//! configuration (`sensitive_packs`); the kernel judges each model adapter
//! local or hosted from the network it declares (D-77); a sensitive pack
//! whose role is bound to a hosted model is refused, at start and when
//! loaded while running; and both marks are logged and shown by the status
//! read and `byleave status`.
//!
//! Functional tests, written from the brief in #73 before the build. They
//! drive the configuration loader, the kernel as `byleave run` opens it,
//! its human channel, and the `byleave` binary. A kernel opens on Windows
//! only (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test d108_sensitive_marking`
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::Event;
use by_your_leave::protocol::human::{HumanRequest, HumanResponse, PackView, StatusView};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// The installation the tests write: packs in `<root>/packs`, a
// `<root>/byleave.json`, scripted models behind adapters that each declare
// a network. No model is ever called: only the declarations matter here.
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
        cmd.args(["build", "-q", "-p", "byleave"]);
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

/// The scripted model adapter's program: the built binary where a kernel
/// opens, its file name elsewhere (only the configuration is read there).
fn adapter_command() -> Value {
    if cfg!(windows) {
        json!(bin("byleave-model-scripted"))
    } else {
        json!("byleave-model-scripted")
    }
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A role woken by every goal of its pack, on the binding `model`.
fn doer(name: &str, model: &str) -> Value {
    json!({
        "name": name, "subscribes": ["goal.submitted"], "model": model,
        "instructions": "Do it.", "output_schema": { "type": "object" }
    })
}

/// A checker of `checks`'s work, on the binding `model`.
fn checker(name: &str, checks: &str, model: &str) -> Value {
    json!({ "name": name, "checks": checks, "model": model, "instructions": "Check it." })
}

/// Write the pack folder `<root>/packs/<name>`, with `extra` merged into its
/// `pack.json`.
fn write_pack(root: &Path, name: &str, version: &str, roles: Value, extra: Value) {
    let mut pack = json!({
        "format": 1, "name": name, "version": version,
        "description": format!("The {name} test pack."),
        "roles": roles
    });
    for (k, v) in extra.as_object().unwrap() {
        pack[k] = v.clone();
    }
    write_file(
        &root.join("packs").join(name).join("pack.json"),
        &pack.to_string(),
    );
}

/// A scripted binding on `adapter`.
fn binding(adapter: &str) -> Value {
    json!({
        "adapter": adapter,
        "settings": { "model": format!("scripted-{adapter}"), "rules": [] },
        "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
    })
}

/// Model adapters by name, each with the network it declares (`None`:
/// `network` left out), and a binding `<adapter>-m` on each.
fn adapters_and_models(adapters: &[(&str, Option<Value>)]) -> (Value, Value) {
    let mut a = json!({});
    let mut m = json!({});
    for (name, network) in adapters {
        let mut entry = json!({ "command": adapter_command() });
        if let Some(n) = network {
            entry["network"] = n.clone();
        }
        a[*name] = entry;
        m[format!("{name}-m")] = binding(name);
    }
    (a, m)
}

/// The adapters most tests use: `ollama`, local (`localhost:11434`), with
/// the binding `ollama-m`; `cloudy`, hosted (`api.anthropic.com:443`), with
/// the binding `cloudy-m`.
fn usual_adapters() -> Vec<(&'static str, Option<Value>)> {
    vec![
        ("ollama", Some(json!(["localhost:11434"]))),
        ("cloudy", Some(json!(["api.anthropic.com:443"]))),
    ]
}

/// Write `<root>/byleave.json` running `packs` from `<root>/packs`, with
/// `adapters`, and `extra` merged in at the top level.
fn write_config(
    root: &Path,
    packs: &[&str],
    adapters: &[(&str, Option<Value>)],
    extra: Value,
) -> PathBuf {
    let (a, m) = adapters_and_models(adapters);
    let mut cfg = json!({
        "packs": packs,
        "pack_dirs": ["packs"],
        "adapters": a,
        "models": m
    });
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

/// Two packs: `notes` (its `writer` on `notes_model`) and `errands` (its
/// `lister` on `ollama-m`).
fn two_packs(root: &Path, notes_model: &str) {
    write_pack(
        root,
        "notes",
        "1.0.0",
        json!([doer("writer", notes_model)]),
        json!({ "limits": { "threshold": 1 } }),
    );
    write_pack(
        root,
        "errands",
        "1.0.0",
        json!([doer("lister", "ollama-m")]),
        json!({}),
    );
}

/// Start the kernel on `<root>/data` as `byleave run` does: load the
/// configuration, then open the kernel. Either refusing is the start
/// refused.
fn start(root: &Path, cfg: &Path) -> Result<Kernel, String> {
    let config = Config::load(cfg)?;
    Kernel::open(&root.join("data"), config, options()).map_err(|e| e.to_string())
}

fn started(root: &Path, cfg: &Path) -> Kernel {
    start(root, cfg).unwrap_or_else(|e| panic!("the kernel did not start: {e}"))
}

fn refused_start(root: &Path, cfg: &Path) -> String {
    match start(root, cfg) {
        Ok(_) => panic!("the kernel started"),
        Err(e) => e,
    }
}

fn events(k: &Kernel, ty: &str) -> Vec<Event> {
    k.log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == ty)
        .collect()
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn refused(r: HumanResponse) -> String {
    match r {
        HumanResponse::Error { message } => message,
        other => panic!("request was not refused: {other:?}"),
    }
}

/// The last `pack.loaded` for `name`.
fn pack_loaded(k: &Kernel, name: &str) -> Event {
    events(k, "pack.loaded")
        .into_iter()
        .rfind(|e| e.payload["name"] == name)
        .unwrap_or_else(|| panic!("no pack.loaded for `{name}`"))
}

/// Whether `word` is one of `line`'s words, punctuation aside: `local` is
/// not a word of `localhost:11434`.
fn has_word(line: &str, word: &str) -> bool {
    line.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .any(|w| w == word)
}

/// Where `word` first stands as a word in `line`.
fn word_at(line: &str, word: &str) -> Option<usize> {
    let mut at = 0;
    for w in line.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_')) {
        if w == word {
            return Some(at);
        }
        at += w.len() + 1;
    }
    None
}

// ---------------------------------------------------------------------------
// The configuration's `sensitive_packs`, and `pack.loaded` version 3.
// ---------------------------------------------------------------------------

/// Done when: "A configuration with `"sensitive_packs": ["notes"]` loads,
/// and `pack.loaded` for `notes` carries `"sensitive": true` (version 3)."
#[cfg(windows)]
#[test]
fn a_pack_named_in_sensitive_packs_is_logged_sensitive_in_pack_loaded_version_3() {
    let root = tempfile::tempdir().unwrap();
    two_packs(root.path(), "ollama-m");
    let cfg = write_config(
        root.path(),
        &["notes", "errands"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    let k = started(root.path(), &cfg);
    let notes = pack_loaded(&k, "notes");
    assert_eq!(notes.schema_version, 3, "{:?}", notes.payload);
    assert_eq!(notes.payload["sensitive"], json!(true), "{}", notes.payload);
}

/// Behavior: "The marks of a pack not in `sensitive_packs` → `false`."
#[cfg(windows)]
#[test]
fn a_pack_left_out_of_sensitive_packs_is_logged_not_sensitive() {
    let root = tempfile::tempdir().unwrap();
    two_packs(root.path(), "ollama-m");
    let cfg = write_config(
        root.path(),
        &["notes", "errands"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    let k = started(root.path(), &cfg);
    let errands = pack_loaded(&k, "errands");
    assert_eq!(errands.schema_version, 3, "{:?}", errands.payload);
    assert_eq!(
        errands.payload["sensitive"],
        json!(false),
        "{}",
        errands.payload
    );
}

/// Done when: "With no `sensitive_packs`, every pack is logged
/// `"sensitive": false`."
#[cfg(windows)]
#[test]
fn with_no_sensitive_packs_every_pack_is_logged_not_sensitive() {
    let root = tempfile::tempdir().unwrap();
    two_packs(root.path(), "cloudy-m");
    let cfg = write_config(
        root.path(),
        &["notes", "errands"],
        &usual_adapters(),
        json!({}),
    );
    let k = started(root.path(), &cfg);
    let loaded = events(&k, "pack.loaded");
    let mut named: Vec<&str> = loaded
        .iter()
        .map(|e| e.payload["name"].as_str().unwrap())
        .collect();
    named.sort();
    assert_eq!(named, ["errands", "notes"]);
    for e in &loaded {
        assert_eq!(e.schema_version, 3, "{:?}", e.payload);
        assert_eq!(e.payload["sensitive"], json!(false), "{}", e.payload);
    }
}

/// Behavior: "Nothing else in a pack changes." `pack.loaded` keeps its name,
/// version and limits beside the new mark.
#[cfg(windows)]
#[test]
fn pack_loaded_keeps_its_name_version_and_limits_beside_the_mark() {
    let root = tempfile::tempdir().unwrap();
    two_packs(root.path(), "ollama-m");
    let cfg = write_config(
        root.path(),
        &["notes", "errands"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    let k = started(root.path(), &cfg);
    let notes = pack_loaded(&k, "notes");
    assert_eq!(notes.payload["name"], "notes");
    assert!(
        notes.payload["version"]
            .as_str()
            .is_some_and(|v| v.starts_with("1.0.0+")),
        "{}",
        notes.payload
    );
    assert_eq!(notes.payload["limits"], json!({ "threshold": 1 }));
    let mut keys: Vec<&str> = notes
        .payload
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(keys, ["limits", "name", "sensitive", "version"]);
}

/// #72, edge case: "`sensitive_packs` changes between starts → `pack.loaded`
/// logged again, with the new mark." And unchanged, it is not logged again.
#[cfg(windows)]
#[test]
fn a_changed_sensitive_mark_is_logged_again_at_the_next_start() {
    let root = tempfile::tempdir().unwrap();
    two_packs(root.path(), "ollama-m");
    let packs = ["notes", "errands"];
    let cfg = write_config(root.path(), &packs, &usual_adapters(), json!({}));
    drop(started(root.path(), &cfg));

    // Unchanged: nothing new.
    let k = started(root.path(), &cfg);
    let notes: Vec<Event> = events(&k, "pack.loaded")
        .into_iter()
        .filter(|e| e.payload["name"] == "notes")
        .collect();
    assert_eq!(notes.len(), 1, "an unchanged pack is not logged again");
    drop(k);

    // Marked sensitive: logged again, marked.
    let cfg = write_config(
        root.path(),
        &packs,
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    let k = started(root.path(), &cfg);
    let notes: Vec<Event> = events(&k, "pack.loaded")
        .into_iter()
        .filter(|e| e.payload["name"] == "notes")
        .collect();
    assert_eq!(notes.len(), 2, "the changed mark is logged again");
    assert_eq!(notes[1].payload["sensitive"], json!(true));
    assert_eq!(
        events(&k, "pack.loaded")
            .iter()
            .filter(|e| e.payload["name"] == "errands")
            .count(),
        1,
        "a pack whose mark did not change is not logged again"
    );
    drop(k);

    // Unmarked again: logged again, unmarked.
    let cfg = write_config(root.path(), &packs, &usual_adapters(), json!({}));
    let k = started(root.path(), &cfg);
    let notes: Vec<Event> = events(&k, "pack.loaded")
        .into_iter()
        .filter(|e| e.payload["name"] == "notes")
        .collect();
    assert_eq!(notes.len(), 3);
    assert_eq!(notes[2].payload["sensitive"], json!(false));
}

/// Done when: "`sensitive_packs` naming a pack that is not loaded → the
/// kernel refuses to start, and the error names that pack."
#[cfg(windows)]
#[test]
fn sensitive_packs_naming_a_pack_not_loaded_refuses_the_start_naming_it() {
    let root = tempfile::tempdir().unwrap();
    two_packs(root.path(), "ollama-m");
    let cfg = write_config(
        root.path(),
        &["notes", "errands"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes", "healthcare"] }),
    );
    let e = refused_start(root.path(), &cfg);
    assert!(e.contains("healthcare"), "{e}");
}

/// Done when: "A `pack.json` with a `sensitive` field is refused at load."
/// Non-goal: "Do not read a `sensitive` field from `pack.json`."
#[test]
fn a_pack_json_with_a_sensitive_field_is_refused_at_load() {
    let root = tempfile::tempdir().unwrap();
    write_pack(
        root.path(),
        "notes",
        "1.0.0",
        json!([doer("writer", "ollama-m")]),
        json!({ "sensitive": true }),
    );
    let cfg = write_config(root.path(), &["notes"], &usual_adapters(), json!({}));
    let e = Config::load(&cfg).expect_err("a pack marking itself sensitive was loaded");
    assert!(e.contains("sensitive"), "{e}");
}

// ---------------------------------------------------------------------------
// Local or hosted: the judgement of each model adapter, from its declared
// network, as `model_adapter.registered` (version 2) records it.
// ---------------------------------------------------------------------------

/// Open a kernel with one model adapter, `probe`, declaring `network`
/// (`None`: left out), and return its `model_adapter.registered` events.
#[cfg(windows)]
fn registered_with(network: Option<Value>) -> Vec<Event> {
    let root = tempfile::tempdir().unwrap();
    write_pack(
        root.path(),
        "notes",
        "1.0.0",
        json!([doer("writer", "probe-m")]),
        json!({}),
    );
    let cfg = write_config(root.path(), &["notes"], &[("probe", network)], json!({}));
    let k = started(root.path(), &cfg);
    events(&k, "model_adapter.registered")
        .into_iter()
        .filter(|e| e.payload["name"] == "probe")
        .collect()
}

/// The `local` the kernel logged for an adapter declaring `network`.
#[cfg(windows)]
fn judged(network: Option<Value>) -> Value {
    let registered = registered_with(network);
    assert_eq!(registered.len(), 1);
    assert_eq!(
        registered[0].schema_version, 2,
        "{:?}",
        registered[0].payload
    );
    registered[0].payload["local"].clone()
}

/// Done when: "These adapters are judged local: one declaring
/// `["localhost:11434"]`."
#[cfg(windows)]
#[test]
fn an_adapter_declaring_localhost_is_judged_local() {
    assert_eq!(judged(Some(json!(["localhost:11434"]))), json!(true));
}

/// Done when: "These adapters are judged local: one declaring
/// `["127.0.0.1:8080"]`."
#[cfg(windows)]
#[test]
fn an_adapter_declaring_127_0_0_1_is_judged_local() {
    assert_eq!(judged(Some(json!(["127.0.0.1:8080"]))), json!(true));
}

/// Behavior: "A host is loopback: `localhost`, any `127.x.y.z`, ... → local."
#[cfg(windows)]
#[test]
fn an_adapter_declaring_any_127_address_is_judged_local() {
    assert_eq!(judged(Some(json!(["127.5.6.7:9000"]))), json!(true));
}

/// Done when: "These adapters are judged local: one declaring
/// `["[::1]:8080"]`."
#[cfg(windows)]
#[test]
fn an_adapter_declaring_ipv6_loopback_is_judged_local() {
    assert_eq!(judged(Some(json!(["[::1]:8080"]))), json!(true));
}

/// Done when: "These adapters are judged local: one declaring
/// `["100.64.1.2:8080"]`."
#[cfg(windows)]
#[test]
fn an_adapter_declaring_a_mesh_address_is_judged_local() {
    assert_eq!(judged(Some(json!(["100.64.1.2:8080"]))), json!(true));
}

/// Behavior: "A host in `100.64.0.0/10` (100.64.0.0 to 100.127.255.255) →
/// local." Both ends of the range.
#[cfg(windows)]
#[test]
fn an_adapter_declaring_either_end_of_the_mesh_range_is_judged_local() {
    assert_eq!(judged(Some(json!(["100.64.0.0:8080"]))), json!(true));
    assert_eq!(judged(Some(json!(["100.127.255.255:8080"]))), json!(true));
}

/// Behavior: "`100.128.0.1` → hosted." Just past the mesh range, and just
/// before it.
#[cfg(windows)]
#[test]
fn an_adapter_declaring_an_address_just_outside_the_mesh_range_is_judged_hosted() {
    assert_eq!(judged(Some(json!(["100.128.0.1:8080"]))), json!(false));
    assert_eq!(judged(Some(json!(["100.63.255.255:8080"]))), json!(false));
}

/// Done when: "These adapters are judged local: one declaring `[]`."
/// Behavior: "`network: []` → local [default]."
#[cfg(windows)]
#[test]
fn an_adapter_declaring_no_network_is_judged_local() {
    assert_eq!(judged(Some(json!([]))), json!(true));
}

/// Done when: "These adapters are judged hosted: one declaring
/// `["api.anthropic.com:443"]`."
#[cfg(windows)]
#[test]
fn an_adapter_declaring_a_provider_is_judged_hosted() {
    assert_eq!(judged(Some(json!(["api.anthropic.com:443"]))), json!(false));
}

/// Done when: "These adapters are judged hosted: one declaring
/// `["192.168.1.5:8080"]`." Non-goal: "Do not treat a private LAN range as
/// local."
#[cfg(windows)]
#[test]
fn an_adapter_declaring_a_private_lan_address_is_judged_hosted() {
    assert_eq!(judged(Some(json!(["192.168.1.5:8080"]))), json!(false));
    assert_eq!(judged(Some(json!(["10.0.0.1:8080"]))), json!(false));
}

/// Done when: "These adapters are judged hosted: one declaring
/// `["localhost:8080", "api.example.com:443"]`." Behavior: "One hosted
/// destination among local ones → the adapter is hosted."
#[cfg(windows)]
#[test]
fn an_adapter_with_one_hosted_destination_among_local_ones_is_judged_hosted() {
    assert_eq!(
        judged(Some(json!(["localhost:8080", "api.example.com:443"]))),
        json!(false)
    );
}

/// Done when: "These adapters are judged hosted: one with no `network` at
/// all." Behavior: "`network` absent → hosted."
#[cfg(windows)]
#[test]
fn an_adapter_with_no_network_declared_is_judged_hosted() {
    assert_eq!(judged(None), json!(false));
}

/// Behavior: "Any other name or address → hosted. No DNS lookup is made."
/// `localtest.me` resolves to 127.0.0.1 in public DNS: judged by its name,
/// it is hosted.
#[cfg(windows)]
#[test]
fn a_name_is_judged_by_itself_not_by_what_it_resolves_to() {
    assert_eq!(judged(Some(json!(["localtest.me:8080"]))), json!(false));
}

/// Done when: "`model_adapter.registered` (version 2) carries
/// `"local": true|false`, and is logged again only when the declaration
/// changes."
#[cfg(windows)]
#[test]
fn model_adapter_registered_is_logged_again_only_when_the_declaration_changes() {
    let root = tempfile::tempdir().unwrap();
    write_pack(
        root.path(),
        "notes",
        "1.0.0",
        json!([doer("writer", "probe-m")]),
        json!({}),
    );
    let registered = |k: &Kernel| -> Vec<Event> {
        events(k, "model_adapter.registered")
            .into_iter()
            .filter(|e| e.payload["name"] == "probe")
            .collect()
    };

    let cfg = write_config(
        root.path(),
        &["notes"],
        &[("probe", Some(json!(["localhost:11434"])))],
        json!({}),
    );
    drop(started(root.path(), &cfg));
    let k = started(root.path(), &cfg);
    let r = registered(&k);
    assert_eq!(r.len(), 1, "an unchanged declaration is not logged again");
    assert_eq!(r[0].schema_version, 2);
    assert_eq!(
        r[0].payload,
        json!({ "name": "probe", "network": ["localhost:11434"], "local": true })
    );
    drop(k);

    let cfg = write_config(
        root.path(),
        &["notes"],
        &[("probe", Some(json!(["api.anthropic.com:443"])))],
        json!({}),
    );
    let k = started(root.path(), &cfg);
    let r = registered(&k);
    assert_eq!(r.len(), 2, "a changed declaration is logged again");
    assert_eq!(r[1].schema_version, 2);
    assert_eq!(
        r[1].payload,
        json!({ "name": "probe", "network": ["api.anthropic.com:443"], "local": false })
    );
}

// ---------------------------------------------------------------------------
// A sensitive pack's role bound to a hosted model: refused at start, and
// when the pack is loaded while running.
// ---------------------------------------------------------------------------

/// Done when: "A sensitive pack whose role ... is bound to a model on a
/// hosted adapter → the kernel refuses to start, and the error names the
/// role and the binding."
#[cfg(windows)]
#[test]
fn a_sensitive_pack_s_role_bound_to_a_hosted_model_refuses_the_start() {
    let root = tempfile::tempdir().unwrap();
    two_packs(root.path(), "cloudy-m");
    let cfg = write_config(
        root.path(),
        &["notes", "errands"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    let e = refused_start(root.path(), &cfg);
    assert!(e.contains("writer"), "the role is named: {e}");
    assert!(e.contains("cloudy-m"), "the binding is named: {e}");
}

/// Done when: "A sensitive pack whose role (a checker role included) is
/// bound to a model on a hosted adapter → the kernel refuses to start, and
/// the error names the role and the binding."
#[cfg(windows)]
#[test]
fn a_sensitive_pack_s_checker_bound_to_a_hosted_model_refuses_the_start() {
    let root = tempfile::tempdir().unwrap();
    write_pack(
        root.path(),
        "notes",
        "1.0.0",
        json!([
            doer("writer", "ollama-m"),
            checker("reviewer", "writer", "cloudy-m")
        ]),
        json!({}),
    );
    let cfg = write_config(
        root.path(),
        &["notes"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    let e = refused_start(root.path(), &cfg);
    assert!(e.contains("reviewer"), "the checker role is named: {e}");
    assert!(e.contains("cloudy-m"), "the binding is named: {e}");
}

/// The pair of the refusals above: a sensitive pack whose every role,
/// checker included, is on a local model starts.
#[cfg(windows)]
#[test]
fn a_sensitive_pack_whose_roles_are_all_on_local_models_starts() {
    let root = tempfile::tempdir().unwrap();
    write_pack(
        root.path(),
        "notes",
        "1.0.0",
        json!([
            doer("writer", "ollama-m"),
            checker("reviewer", "writer", "ollama-m")
        ]),
        json!({}),
    );
    let cfg = write_config(
        root.path(),
        &["notes"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    started(root.path(), &cfg);
}

/// Only a sensitive pack's roles are held to local models: a pack not in
/// `sensitive_packs` may use a hosted one, beside a sensitive pack.
#[cfg(windows)]
#[test]
fn a_pack_not_sensitive_may_use_a_hosted_model_beside_a_sensitive_one() {
    let root = tempfile::tempdir().unwrap();
    write_pack(
        root.path(),
        "notes",
        "1.0.0",
        json!([doer("writer", "ollama-m")]),
        json!({}),
    );
    write_pack(
        root.path(),
        "errands",
        "1.0.0",
        json!([doer("lister", "cloudy-m")]),
        json!({}),
    );
    let cfg = write_config(
        root.path(),
        &["notes", "errands"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    started(root.path(), &cfg);
}

/// "A start refused" through `byleave run` itself: it exits with a failure,
/// and what it prints names the role and the binding.
#[cfg(windows)]
#[test]
fn byleave_run_refuses_to_start_a_sensitive_pack_on_a_hosted_model() {
    let root = tempfile::tempdir().unwrap();
    two_packs(root.path(), "cloudy-m");
    let cfg = write_config(
        root.path(),
        &["notes", "errands"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    bin("byleave-agent");
    let out = Command::new(bin("byleave"))
        .args(["run", "--until-idle", "--data"])
        .arg(root.path().join("data"))
        .arg("--config")
        .arg(&cfg)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "it started: {stderr}");
    assert!(stderr.contains("writer"), "{stderr}");
    assert!(stderr.contains("cloudy-m"), "{stderr}");
}

/// Behavior: "A pack loaded while running (`LoadPack`) that is sensitive with
/// a hosted binding → refused, with the same error as at start."
#[cfg(windows)]
#[test]
fn a_sensitive_pack_loaded_while_running_with_a_hosted_binding_is_refused() {
    let root = tempfile::tempdir().unwrap();
    two_packs(root.path(), "ollama-m");
    let cfg = write_config(
        root.path(),
        &["notes", "errands"],
        &usual_adapters(),
        json!({ "sensitive_packs": ["notes"] }),
    );
    let mut k = started(root.path(), &cfg);

    // A new version of `notes` whose writer is bound to the hosted model.
    write_pack(
        root.path(),
        "notes",
        "2.0.0",
        json!([doer("writer", "cloudy-m")]),
        json!({}),
    );
    let e = refused(k.handle_human(HumanRequest::LoadPack {
        name: "notes".into(),
    }));
    assert!(e.contains("writer"), "the role is named: {e}");
    assert!(e.contains("cloudy-m"), "the binding is named: {e}");

    // Refused: the running version stays, and nothing new is logged for it.
    let packs: Vec<PackView> =
        serde_json::from_value(ok(k.handle_human(HumanRequest::Packs))).expect("the packs read");
    let notes = packs.iter().find(|p| p.name == "notes").unwrap();
    assert!(notes.version.starts_with("1.0.0+"), "{}", notes.version);
    assert_eq!(
        events(&k, "pack.loaded")
            .iter()
            .filter(|e| e.payload["name"] == "notes")
            .count(),
        1
    );
    drop(k);

    // The same refusal as at start: the start with that version names the
    // same role and binding.
    let at_start = refused_start(root.path(), &cfg);
    assert!(
        at_start.contains("writer") && at_start.contains("cloudy-m"),
        "{at_start}"
    );
}

// ---------------------------------------------------------------------------
// The marks in the status read, the packs read and `byleave status`.
// ---------------------------------------------------------------------------

/// An installation with `notes` on `ollama` (local) and `errands` on
/// `cloudy` (hosted), and `extra` in its configuration.
fn installation(root: &Path, extra: Value) -> PathBuf {
    two_packs(root, "ollama-m");
    write_pack(
        root,
        "errands",
        "1.0.0",
        json!([doer("lister", "cloudy-m")]),
        json!({}),
    );
    write_config(root, &["notes", "errands"], &usual_adapters(), extra)
}

/// That installation with `notes` sensitive and `errands` not.
fn marked_installation(root: &Path) -> PathBuf {
    installation(root, json!({ "sensitive_packs": ["notes"] }))
}

/// That installation with no pack sensitive: the adapters' marks alone.
fn unmarked_installation(root: &Path) -> PathBuf {
    installation(root, json!({}))
}

/// Done when: "The status read (`StatusView`) carries `AdapterView.local`."
#[cfg(windows)]
#[test]
fn the_status_read_carries_each_model_adapter_s_local_mark() {
    let root = tempfile::tempdir().unwrap();
    let cfg = unmarked_installation(root.path());
    let mut k = started(root.path(), &cfg);
    let result = ok(k.handle_human(HumanRequest::Status));
    let adapter = |v: &Value, name: &str| -> Value {
        v["adapters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name && a["kind"] == "model")
            .unwrap_or_else(|| panic!("no model adapter `{name}` in {v}"))
            .clone()
    };
    assert_eq!(adapter(&result, "ollama")["local"], json!(true));
    assert_eq!(adapter(&result, "cloudy")["local"], json!(false));

    // `StatusView` itself carries it: read and written back, it is kept.
    let typed: StatusView = serde_json::from_value(result).unwrap();
    let back = serde_json::to_value(&typed).unwrap();
    assert_eq!(adapter(&back, "ollama")["local"], json!(true));
    assert_eq!(adapter(&back, "cloudy")["local"], json!(false));
}

/// Done when: "... and `PackView.sensitive`." `PackView` is what the packs
/// read gives (`byleave pack`); each pack carries its mark.
#[cfg(windows)]
#[test]
fn the_packs_read_carries_each_pack_s_sensitive_mark() {
    let root = tempfile::tempdir().unwrap();
    let cfg = marked_installation(root.path());
    let mut k = started(root.path(), &cfg);
    let result = ok(k.handle_human(HumanRequest::Packs));
    let pack = |v: &Value, name: &str| -> Value {
        v.as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap_or_else(|| panic!("no pack `{name}` in {v}"))
            .clone()
    };
    assert_eq!(pack(&result, "notes")["sensitive"], json!(true));
    assert_eq!(pack(&result, "errands")["sensitive"], json!(false));

    // `PackView` itself carries it: read and written back, it is kept.
    let typed: Vec<PackView> = serde_json::from_value(result).unwrap();
    let back = serde_json::to_value(&typed).unwrap();
    assert_eq!(pack(&back, "notes")["sensitive"], json!(true));
    assert_eq!(pack(&back, "errands")["sensitive"], json!(false));
}

/// A kernel the test started, stopped when the test ends, passed or failed:
/// one left running would outlive the test run.
#[cfg(windows)]
struct Stopped(std::process::Child);

#[cfg(windows)]
impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Start `byleave run` on `<root>/data` and run `byleave status` against
/// it; the status's output.
#[cfg(windows)]
fn byleave_status(root: &Path, cfg: &Path) -> String {
    let data = root.join("data");
    bin("byleave-agent");
    let mut kernel = Stopped(
        Command::new(bin("byleave"))
            .args(["run", "--data"])
            .arg(&data)
            .arg("--config")
            .arg(cfg)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(&data).is_err() {
        if let Ok(Some(status)) = kernel.0.try_wait() {
            let mut err = String::new();
            use std::io::Read;
            kernel
                .0
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut err)
                .ok();
            panic!("the kernel stopped ({status}): {err}");
        }
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    let out = Command::new(bin("byleave"))
        .args(["status", "--data"])
        .arg(&data)
        .output()
        .unwrap();
    drop(kernel);
    assert!(
        out.status.success(),
        "byleave status failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The lines of `out` that begin with `start`.
fn lines_of<'a>(out: &'a str, start: &str) -> Vec<&'a str> {
    out.lines().filter(|l| l.starts_with(start)).collect()
}

/// Done when: "`byleave status` lists each model adapter as `local` or
/// `hosted`." What the user sees: "its adapters' lines gain `local` or
/// `hosted` after the network."
#[cfg(windows)]
#[test]
fn byleave_status_shows_each_model_adapter_local_or_hosted_after_its_network() {
    let root = tempfile::tempdir().unwrap();
    let cfg = unmarked_installation(root.path());
    let out = byleave_status(root.path(), &cfg);

    let ollama = lines_of(&out, "model adapter `ollama`");
    assert_eq!(ollama.len(), 1, "{out}");
    let line = ollama[0];
    assert!(has_word(line, "local"), "{line}");
    assert!(!has_word(line, "hosted"), "{line}");
    assert!(
        word_at(line, "local") > line.find("localhost:11434"),
        "the mark comes after the network: {line}"
    );

    let cloudy = lines_of(&out, "model adapter `cloudy`");
    assert_eq!(cloudy.len(), 1, "{out}");
    let line = cloudy[0];
    assert!(has_word(line, "hosted"), "{line}");
    assert!(!has_word(line, "local"), "{line}");
    assert!(
        word_at(line, "hosted") > line.find("api.anthropic.com:443"),
        "the mark comes after the network: {line}"
    );
}

/// Done when: "`byleave status` lists ... each pack marked `sensitive` where
/// it is." What the user sees: "its packs' lines gain `sensitive`."
#[cfg(windows)]
#[test]
fn byleave_status_marks_a_sensitive_pack_s_line_and_no_other() {
    let root = tempfile::tempdir().unwrap();
    let cfg = marked_installation(root.path());
    let out = byleave_status(root.path(), &cfg);

    let notes = lines_of(&out, "pack `notes`");
    assert!(!notes.is_empty(), "{out}");
    assert!(
        notes.iter().any(|l| has_word(l, "sensitive")),
        "the sensitive pack is marked: {out}"
    );
    let errands = lines_of(&out, "pack `errands`");
    assert!(!errands.is_empty(), "{out}");
    assert!(
        !errands.iter().any(|l| has_word(l, "sensitive")),
        "a pack not sensitive is not marked: {out}"
    );
}

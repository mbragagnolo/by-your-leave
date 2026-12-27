//! Functional tests for issue #136: `workspace.read` takes an optional range
//! of lines (`first_line`, 1-based, and `lines`, how many), and every reply
//! says how many lines the file has (`total_lines`). Written from the brief
//! alone, before the build.
//!
//! These drive the tool as the action gateway does: the real
//! `byleave-tool-workspace` binary, one call on stdin, one reply on stdout,
//! against a throwaway git working tree. The schema tests read the real
//! declaration, `tools/workspace/tool.json`, and judge arguments with the
//! JSON Schema draft the kernel judges them with (2020-12).
//!
//! Run alone: `cargo test -p by-your-leave-tool-workspace --test issue136_read_range`

use by_your_leave_protocol::PROTOCOL_VERSION;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A throwaway git working tree, the workspace's `root`.
fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let ok = Command::new("git")
        .args(["init", "-q"])
        .arg(dir.path())
        .status()
        .unwrap()
        .success();
    assert!(ok, "git init failed");
    dir
}

/// One request to the real tool binary; its reply.
fn call(op: &str, root: &Path, args: Value) -> Value {
    let request = json!({
        "protocol": PROTOCOL_VERSION,
        "op": op,
        "tool": "workspace.read",
        "arguments": args,
        "settings": { "root": root },
        "approved_class": 0,
        "action": null,
        "result": null,
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_byleave-tool-workspace"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let out = child.wait_with_output().unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "not a reply ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

/// `execute` a read that must succeed; its result.
fn read(root: &Path, args: Value) -> Value {
    let reply = call("execute", root, args.clone());
    assert_eq!(
        reply["status"], "executed",
        "the read {args} did not succeed: {reply}"
    );
    reply["result"].clone()
}

/// `line 1\n` to `line 10\n`: a file of 10 lines.
const TEN_LINES: &str = "line 1\nline 2\nline 3\nline 4\nline 5\n\
                         line 6\nline 7\nline 8\nline 9\nline 10\n";

fn with_file(name: &str, content: &[u8]) -> tempfile::TempDir {
    let ws = workspace();
    std::fs::write(ws.path().join(name), content).unwrap();
    ws
}

// --- Done when -------------------------------------------------------------

/// Done when: "`workspace.read {path, first_line: 3, lines: 2}` on a file of
/// 10 lines returns lines 3 and 4 only, and `total_lines: 10`."
#[test]
fn done_when_a_range_returns_only_those_lines_and_the_total() {
    let ws = with_file("ten.txt", TEN_LINES.as_bytes());
    let r = read(
        ws.path(),
        json!({ "path": "ten.txt", "first_line": 3, "lines": 2 }),
    );
    assert_eq!(r["content"], "line 3\nline 4\n");
    assert_eq!(r["total_lines"], 10);
}

/// What the user sees: "with a range, `first_line` and `lines` as returned".
#[test]
fn a_ranged_reply_gives_first_line_and_lines_as_returned() {
    let ws = with_file("ten.txt", TEN_LINES.as_bytes());
    let r = read(
        ws.path(),
        json!({ "path": "ten.txt", "first_line": 3, "lines": 2 }),
    );
    assert_eq!(r["path"], "ten.txt");
    assert_eq!(r["first_line"], 3);
    assert_eq!(r["lines"], 2);
}

/// What the user sees: "`bytes` (of the content returned)".
#[test]
fn bytes_counts_the_content_returned_not_the_file() {
    let ws = with_file("ten.txt", TEN_LINES.as_bytes());
    let r = read(
        ws.path(),
        json!({ "path": "ten.txt", "first_line": 3, "lines": 2 }),
    );
    assert_eq!(r["bytes"], "line 3\nline 4\n".len());
}

/// Done when: "`workspace.read {path}` returns the whole file as today, and
/// now also `total_lines`."
#[test]
fn done_when_a_read_without_a_range_returns_the_whole_file_and_the_total() {
    let ws = with_file("ten.txt", TEN_LINES.as_bytes());
    let r = read(ws.path(), json!({ "path": "ten.txt" }));
    assert_eq!(r["path"], "ten.txt");
    assert_eq!(r["content"], TEN_LINES);
    assert_eq!(r["bytes"], TEN_LINES.len());
    assert_eq!(r["total_lines"], 10);
}

/// The repository's declaration, `tools/workspace/tool.json`.
fn declaration() -> Value {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "..",
        "tools",
        "workspace",
        "tool.json",
    ]
    .iter()
    .collect();
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn read_declaration() -> Value {
    declaration()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "workspace.read")
        .expect("tool.json declares workspace.read")
        .clone()
}

/// Done when: "The tool's declaration (`tools/workspace/tool.json`) lists the
/// two optional arguments in `workspace.read`'s `input_schema`, so a role is
/// told about them; the class stays 0."
#[test]
fn done_when_the_declaration_lists_both_optional_integer_arguments() {
    let decl = read_declaration();
    let schema = &decl["input_schema"];
    for name in ["first_line", "lines"] {
        let p = &schema["properties"][name];
        assert_eq!(p["type"], "integer", "`{name}`: {p}");
        assert_eq!(p["minimum"], 1, "`{name}`: {p}");
    }
    let required: Vec<&str> = schema["required"]
        .as_array()
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert_eq!(required, ["path"], "only `path` is required");
}

/// Done when: "... the class stays 0."
#[test]
fn done_when_the_read_stays_class_0() {
    let decl = read_declaration();
    assert_eq!(decl["class"], 0);
    assert_eq!(decl["class_from_arguments"], false);
}

// --- Behavior: which lines come back --------------------------------------

/// Behavior: "Only `first_line` → from that line to the end [default]."
#[test]
fn only_first_line_reads_from_that_line_to_the_end() {
    let ws = with_file("ten.txt", TEN_LINES.as_bytes());
    let r = read(ws.path(), json!({ "path": "ten.txt", "first_line": 8 }));
    assert_eq!(r["content"], "line 8\nline 9\nline 10\n");
    assert_eq!(r["lines"], 3);
    assert_eq!(r["total_lines"], 10);
}

/// Behavior: "Only `lines` → from line 1 [default]."
#[test]
fn only_lines_reads_from_line_1() {
    let ws = with_file("ten.txt", TEN_LINES.as_bytes());
    let r = read(ws.path(), json!({ "path": "ten.txt", "lines": 2 }));
    assert_eq!(r["content"], "line 1\nline 2\n");
    assert_eq!(r["first_line"], 1);
    assert_eq!(r["lines"], 2);
    assert_eq!(r["total_lines"], 10);
}

/// Behavior: "A range past the end (`first_line` greater than `total_lines`)
/// → empty `content`, `lines: 0`, `total_lines` given; not an error
/// [default]."
#[test]
fn a_range_past_the_end_is_empty_and_not_an_error() {
    let ws = with_file("ten.txt", TEN_LINES.as_bytes());
    let r = read(
        ws.path(),
        json!({ "path": "ten.txt", "first_line": 11, "lines": 5 }),
    );
    assert_eq!(r["content"], "");
    assert_eq!(r["lines"], 0);
    assert_eq!(r["total_lines"], 10);
    assert_eq!(r["bytes"], 0);
}

/// Behavior: "A range that runs past the end → the lines up to the end;
/// `lines` says how many came back."
#[test]
fn a_range_that_runs_past_the_end_stops_at_the_end() {
    let ws = with_file("ten.txt", TEN_LINES.as_bytes());
    let r = read(
        ws.path(),
        json!({ "path": "ten.txt", "first_line": 9, "lines": 5 }),
    );
    assert_eq!(r["content"], "line 9\nline 10\n");
    assert_eq!(r["lines"], 2);
    assert_eq!(r["total_lines"], 10);
}

// --- Behavior: how lines are counted --------------------------------------

/// Behavior: "Lines are split at `\n`. A last line with no `\n` counts as a
/// line ..."
#[test]
fn a_last_line_without_a_newline_counts_as_a_line() {
    let ws = with_file("open.txt", b"one\ntwo\nthree");
    let whole = read(ws.path(), json!({ "path": "open.txt" }));
    assert_eq!(whole["total_lines"], 3);
    let last = read(
        ws.path(),
        json!({ "path": "open.txt", "first_line": 3, "lines": 1 }),
    );
    assert_eq!(last["content"], "three");
    assert_eq!(last["lines"], 1);
}

/// Behavior: "... and an empty file has 0 lines."
#[test]
fn an_empty_file_has_0_lines() {
    let ws = with_file("empty.txt", b"");
    let r = read(ws.path(), json!({ "path": "empty.txt" }));
    assert_eq!(r["content"], "");
    assert_eq!(r["total_lines"], 0);
}

/// Behavior: "Each returned line keeps its own ending (`\r\n` included)".
#[test]
fn each_returned_line_keeps_its_own_ending() {
    let ws = with_file("crlf.txt", b"alpha\r\nbeta\r\ngamma\r\n");
    let r = read(
        ws.path(),
        json!({ "path": "crlf.txt", "first_line": 2, "lines": 1 }),
    );
    assert_eq!(r["content"], "beta\r\n");
    assert_eq!(r["total_lines"], 3);
}

/// Behavior: "... so joining the content of every range gives the file back."
#[test]
fn joining_every_range_gives_the_file_back() {
    let file = "a\r\nb\n\nc\r\nd\ne";
    let ws = with_file("mixed.txt", file.as_bytes());
    let total = read(ws.path(), json!({ "path": "mixed.txt" }))["total_lines"]
        .as_u64()
        .expect("total_lines");
    assert_eq!(total, 6);
    for size in [1u64, 2, 4] {
        let mut joined = String::new();
        let mut first = 1;
        while first <= total {
            let r = read(
                ws.path(),
                json!({ "path": "mixed.txt", "first_line": first, "lines": size }),
            );
            joined.push_str(r["content"].as_str().unwrap());
            first += size;
        }
        assert_eq!(joined, file, "ranges of {size} line(s)");
    }
}

// --- Behavior: what is refused --------------------------------------------

/// The errors the kernel's check would find in these arguments, each as
/// `<where in the arguments>: <what>`, judged by the declared schema with the
/// draft the kernel uses.
fn schema_errors(args: &Value) -> Vec<(String, String)> {
    let schema = read_declaration()["input_schema"].clone();
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema)
        .expect("workspace.read's input_schema is a valid JSON Schema");
    validator
        .iter_errors(args)
        .map(|e| (e.instance_path().to_string(), e.to_string()))
        .collect()
}

/// `value` as the argument `name` is refused by the schema, and for that
/// value: the error is at `/<name>`, and the same call with `name: 2` is
/// accepted. (An undeclared argument is refused too, but at the top of the
/// arguments, so that does not count.)
fn assert_refused_for_its_value(name: &str, value: Value) {
    let mut ok = json!({ "path": "a.txt" });
    ok[name] = json!(2);
    let errors = schema_errors(&ok);
    assert!(
        errors.is_empty(),
        "`{name}: 2` is refused, so the schema does not take `{name}`: {errors:?}"
    );
    let mut bad = json!({ "path": "a.txt" });
    bad[name] = value.clone();
    let errors = schema_errors(&bad);
    let at = format!("/{name}");
    assert!(
        errors.iter().any(|(path, _)| *path == at),
        "`{name}: {value}` is not refused at {at}: {errors:?}"
    );
}

/// The schema takes a range it should take: the refusals below are not a
/// schema that refuses everything.
#[test]
fn the_schema_takes_a_valid_range() {
    for args in [
        json!({ "path": "a.txt", "first_line": 3, "lines": 2 }),
        json!({ "path": "a.txt", "first_line": 1 }),
        json!({ "path": "a.txt", "lines": 1 }),
        json!({ "path": "a.txt" }),
    ] {
        let errors = schema_errors(&args);
        assert!(errors.is_empty(), "{args} refused: {errors:?}");
    }
}

/// Behavior: "`first_line` or `lines` below 1 ... → refused by the schema, as
/// any invalid argument is."
#[test]
fn first_line_below_1_is_refused_by_the_schema() {
    for v in [0, -1] {
        assert_refused_for_its_value("first_line", json!(v));
    }
}

/// Behavior: "`first_line` or `lines` below 1 ... → refused by the schema, as
/// any invalid argument is."
#[test]
fn lines_below_1_is_refused_by_the_schema() {
    for v in [0, -3] {
        assert_refused_for_its_value("lines", json!(v));
    }
}

/// Behavior: "`first_line` or `lines` ... not an integer → refused by the
/// schema, as any invalid argument is."
#[test]
fn first_line_not_an_integer_is_refused_by_the_schema() {
    for v in [json!(1.5), json!("3"), json!(null), json!(true)] {
        assert_refused_for_its_value("first_line", v);
    }
}

/// Behavior: "`first_line` or `lines` ... not an integer → refused by the
/// schema, as any invalid argument is."
#[test]
fn lines_not_an_integer_is_refused_by_the_schema() {
    for v in [json!(2.5), json!("2"), json!(null), json!([2])] {
        assert_refused_for_its_value("lines", v);
    }
}

// --- Behavior: the limit and simulate --------------------------------------

/// Behavior: "The size limit (`MAX_READ_BYTES`, 1 MiB) still applies to the
/// whole file, ranged or not [default]." A ranged read of one short line of a
/// file over 1 MiB is refused, as a whole read of it is.
#[test]
fn the_1_mib_limit_applies_to_the_whole_file_even_when_ranged() {
    let mut big = b"first\n".to_vec();
    big.extend(std::iter::repeat_n(b'x', 1024 * 1024));
    big.push(b'\n');
    let ws = with_file("big.txt", &big);

    let whole = call("execute", ws.path(), json!({ "path": "big.txt" }));
    assert_eq!(whole["status"], "error", "whole read: {whole}");

    let ranged = call(
        "execute",
        ws.path(),
        json!({ "path": "big.txt", "first_line": 1, "lines": 1 }),
    );
    assert_eq!(ranged["status"], "error", "ranged read: {ranged}");
}

/// Under the limit, a ranged read of the same shape succeeds: the refusal
/// above is the limit, not the range.
#[test]
fn a_ranged_read_of_a_file_under_the_limit_succeeds() {
    let mut file = b"first\n".to_vec();
    file.extend(std::iter::repeat_n(b'x', 1024 * 1024 - 100));
    file.push(b'\n');
    let ws = with_file("under.txt", &file);
    let r = read(
        ws.path(),
        json!({ "path": "under.txt", "first_line": 1, "lines": 1 }),
    );
    let content = r["content"].as_str().unwrap_or_default();
    // Not `assert_eq!`: a wrong answer here is a megabyte long.
    assert!(
        content == "first\n",
        "the range gave {} bytes, not the 6 of `first\\n`",
        content.len()
    );
    assert_eq!(r["total_lines"], 2);
}

/// Behavior: "`simulate` of a read returns the same as `execute`, as today."
#[test]
fn simulate_of_a_ranged_read_returns_the_same_as_execute() {
    let ws = with_file("ten.txt", TEN_LINES.as_bytes());
    for args in [
        json!({ "path": "ten.txt", "first_line": 3, "lines": 2 }),
        json!({ "path": "ten.txt" }),
    ] {
        let executed = call("execute", ws.path(), args.clone());
        let simulated = call("simulate", ws.path(), args.clone());
        assert_eq!(executed["status"], "executed", "{executed}");
        assert_eq!(simulated, executed, "{args}");
        // And it is the new reply, not today's.
        assert_eq!(simulated["result"]["total_lines"], 10, "{args}");
    }
}

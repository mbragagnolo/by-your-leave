//! Regression test for issue #99: kernels started at once queue behind each
//! other's sandbox self-test, and under load one of them runs past the
//! tests' 60 s wait: "the kernel did not start".
//!
//! Diagnosed: at every start, before the human channel opens, the sandbox
//! self-test (NFR-SEC-4) has a probe agent try to read the credential store
//! from inside the AppContainer. Windows refuses that read ("Access is
//! denied", as it should), but each refusal takes about 2.7 s, and
//! concurrent refusals queue system-wide. So when several kernels start at
//! once, the last one's channel opens only after every other kernel's
//! refusal: N kernels take at least N × 2.7 s. The owner's decision: the
//! route is still proved closed at every start, by a probe Windows refuses
//! at once.
//!
//! Expected: kernels started together each answer on the human channel
//! without waiting for the others' credential probes. Actual today: the last
//! one answers only after about N × 2.7 s (on 2026-12-17: 1 kernel 3.1 s,
//! 2 kernels 5.7 s, 4 kernels 11.3 s, 8 kernels 27.2 s).
//!
//! Runs the real `byleave run`, with one pack and a scripted model, and no
//! goal: a kernel's start is only what every start does. Windows only until
//! the Linux sandbox exists (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test issue99_kernels_start_at_once`
#![cfg(windows)]

use by_your_leave::human;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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

/// Stops a kernel this test started when the test ends, however it ends.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// How many kernels start at once. The m3 tests start about twelve.
const KERNELS: u32 = 8;

/// What one refused credential read costs inside the sandbox, measured in
/// the diagnosis (2693–2718 ms on a quiet machine).
const REFUSAL: Duration = Duration::from_millis(2700);

/// #99: `KERNELS` kernels started at once on a machine that runs one probe
/// refusal at a time. Today their credential probes alone take `KERNELS` ×
/// `REFUSAL`, so the last channel opens no sooner than that. Once the probe
/// is refused at once, the last channel opens after the start's other work,
/// a few seconds. Every kernel must answer within half the queued
/// refusals' time, a line neither side comes near.
#[test]
fn kernels_started_at_once_do_not_wait_for_each_others_credential_probe() {
    let byleave = bin("byleave");
    let root = tempfile::tempdir().unwrap();
    let cfg = root.path().join("byleave.json");
    let pack = root.path().join("packs").join("notes").join("pack.json");
    std::fs::create_dir_all(pack.parent().unwrap()).unwrap();
    let pack_json = json!({
        "format": 1, "name": "notes", "version": "1.0.0",
        "description": "Writes short notes.",
        "roles": [{
            "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
            "instructions": "Write the note.",
            "output_schema": { "type": "object", "required": ["summary"] }
        }]
    });
    std::fs::write(&pack, pack_json.to_string()).unwrap();
    let config = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": [] },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } }
    });
    std::fs::write(&cfg, config.to_string()).unwrap();

    let datas: Vec<PathBuf> = (0..KERNELS)
        .map(|i| root.path().join(format!("data-{i}")))
        .collect();
    let started = Instant::now();
    let mut kernels: Vec<Killed> = datas
        .iter()
        .map(|data| {
            std::fs::create_dir_all(data).unwrap();
            let stderr = std::fs::File::create(data.with_extension("stderr.txt")).unwrap();
            Killed(
                Command::new(&byleave)
                    .args(["run", "--data"])
                    .arg(data)
                    .arg("--config")
                    .arg(&cfg)
                    .stdout(Stdio::null())
                    .stderr(stderr)
                    .spawn()
                    .unwrap(),
            )
        })
        .collect();

    // When each kernel's human channel first answered. Watched until the
    // queued refusals' time has passed twice over, so the failure shows how
    // far past the budget the starts ran.
    let queued = REFUSAL * KERNELS;
    let budget = queued / 2;
    let mut answered: Vec<Option<Duration>> = vec![None; datas.len()];
    while answered.iter().any(Option::is_none) && started.elapsed() < queued * 2 {
        for (i, data) in datas.iter().enumerate() {
            if answered[i].is_some() {
                continue;
            }
            if human::connect(data).is_ok() {
                answered[i] = Some(started.elapsed());
            } else if let Some(status) = kernels[i].0.try_wait().unwrap() {
                let stderr =
                    std::fs::read_to_string(data.with_extension("stderr.txt")).unwrap_or_default();
                // A `CreateProcessW in AppContainer` failure here is issue
                // #6, not this one.
                panic!("kernel {i} stopped before its channel opened ({status}): {stderr}");
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let mut times: Vec<f64> = answered
        .iter()
        .map(|t| t.map_or(f64::INFINITY, |t| t.as_secs_f64()))
        .collect();
    times.sort_by(f64::total_cmp);
    let shown: Vec<String> = times.iter().map(|t| format!("{t:.1} s")).collect();
    let slowest = times.last().copied().unwrap();
    assert!(
        slowest < budget.as_secs_f64(),
        "{KERNELS} kernels started at once: the last channel opened after {slowest:.1} s, \
         not within {:.1} s (half of {KERNELS} × {:.1} s refused credential reads, \
         queued); channels opened at [{}]",
        budget.as_secs_f64(),
        REFUSAL.as_secs_f64(),
        shown.join(", ")
    );
}

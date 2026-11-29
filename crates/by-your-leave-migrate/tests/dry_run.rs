//! The dry run of `byleave-migrate` on installations as they are found.
#![cfg(windows)]

use std::process::Command;

/// An installation whose log no kernel has opened since an older store format
/// (2, before v0.10): the device step cannot read it, says so, and the other
/// steps still run.
#[test]
fn a_log_in_an_older_format_does_not_stop_the_other_steps() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let log = data.join("log.db");
    rusqlite::Connection::open(&log)
        .unwrap()
        .pragma_update(None, "user_version", 2)
        .unwrap();
    let before = std::fs::read(&log).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_byleave-migrate"))
        .arg("--data")
        .arg(&data)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("older format (2)"), "{stdout}");
    for step in [
        "2. Stored credentials",
        "6. The configuration",
        "7. Left to you",
    ] {
        assert!(stdout.contains(step), "missing `{step}`:\n{stdout}");
    }
    assert_eq!(
        std::fs::read(&log).unwrap(),
        before,
        "the log is not touched"
    );
}

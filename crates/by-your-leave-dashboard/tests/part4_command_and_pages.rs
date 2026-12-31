//! Stage C part 4, part 2 (#64): the network dashboard as the program
//! `byleave-dashboard` runs it, and the pages a phone reads. The program
//! runs with no kernel behind it (the pages are told, as today), on every
//! platform; `127.0.0.2` stands in for the mesh's address.
//! `part4_exit_criteria.rs` drives the server against a stand-in kernel.

use serde_json::{Value, json};
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A port free on the mesh's stand-in address a moment ago.
fn free_port() -> u16 {
    TcpListener::bind((MESH, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn dashboard(args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_byleave-dashboard"));
    c.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    c
}

/// Start the program in its network mode on `port`, and wait until it
/// listens there. It fails the test with the program's error if it exits.
fn network(data: &Path, port: u16) -> Killed {
    let listen = format!("{MESH}:{port}");
    let mut child = Killed(
        dashboard(&[
            "--data",
            data.to_str().unwrap(),
            "--listen",
            &listen,
            "--host",
            "desk.mesh",
            "--host",
            "desk",
        ])
        .spawn()
        .unwrap(),
    );
    let addr = SocketAddr::from((MESH, port));
    let deadline = Instant::now() + Duration::from_secs(30);
    while TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err() {
        if let Some(status) = child.0.try_wait().unwrap() {
            let mut err = String::new();
            child
                .0
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut err)
                .unwrap();
            panic!("the dashboard exited ({status}): {err}");
        }
        assert!(
            Instant::now() < deadline,
            "the dashboard did not listen on {addr}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    child
}

/// Done when: "`byleave-dashboard --data DIR --listen ADDR:PORT --host NAME
/// [--host NAME...]` listens on `ADDR:PORT` and on no other address
/// (FR-ENC-4)."
#[test]
fn the_program_listens_on_listen_and_on_no_other_address() {
    let data = tempfile::tempdir().unwrap();
    let port = free_port();
    let _d = network(data.path(), port);
    let other = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    assert!(
        TcpStream::connect_timeout(&other, Duration::from_secs(2)).is_err(),
        "something answered on {other}"
    );
}

/// Done when: "At start in network mode, the server writes
/// `dashboard-network.json` (`{ "link": "http://NAME:PORT" }`, the first
/// `--host`) into the data folder; part 3 reads it."
#[test]
fn the_network_mode_writes_its_link_into_the_data_folder() {
    let data = tempfile::tempdir().unwrap();
    let port = free_port();
    let _d = network(data.path(), port);
    let file = data.path().join("dashboard-network.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    let text = loop {
        if let Ok(text) = std::fs::read_to_string(&file)
            && !text.is_empty()
        {
            break text;
        }
        assert!(Instant::now() < deadline, "no {}", file.display());
        std::thread::sleep(Duration::from_millis(50));
    };
    let link: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    assert_eq!(link, json!({ "link": format!("http://desk.mesh:{port}") }));
}

/// Behavior: "If `ADDR` is not an address of this machine yet (the mesh not
/// up), the server exits with an error naming it ... It does not retry on a
/// timer (invariant 11)." `192.0.2.1` is reserved for documentation: no
/// machine has it.
#[test]
fn an_address_not_on_this_machine_stops_the_program_with_an_error_naming_it() {
    let data = tempfile::tempdir().unwrap();
    let mut child = Killed(
        dashboard(&[
            "--data",
            data.path().to_str().unwrap(),
            "--listen",
            "192.0.2.1:8765",
            "--host",
            "desk.mesh",
        ])
        .spawn()
        .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "the dashboard kept running without its address"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut err = String::new();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    assert!(!status.success(), "it exited successfully: {err}");
    assert!(
        err.contains("192.0.2.1"),
        "the error does not name the address: {err}"
    );
    assert!(
        !data.path().join("dashboard-network.json").exists(),
        "a server that does not listen wrote its link"
    );
}

/// Regression, #142: "the network dashboard binary never writes the phones'
/// offered keys to `phone-keys.json`". Run as the real program, it wrote
/// `dashboard-network.json` but no `phone-keys.json`, so the desktop's
/// Phones view never showed an offer and "Enrol…" always answered "that
/// phone offers no key". Behavior, "One offer per phone": the network
/// dashboard "writes its offers to `phone-keys.json` in the data folder
/// [...]. It alone writes the file: it empties it at its start".
#[test]
fn the_network_program_empties_phone_keys_json_in_the_data_folder_at_its_start() {
    let data = tempfile::tempdir().unwrap();
    let port = free_port();
    let _d = network(data.path(), port);
    // Started: its link is written.
    let link = data.path().join("dashboard-network.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&link).is_ok_and(|t| !t.is_empty()) {
        assert!(Instant::now() < deadline, "no {}", link.display());
        std::thread::sleep(Duration::from_millis(50));
    }
    let file = data.path().join("phone-keys.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    let text = loop {
        if let Ok(text) = std::fs::read_to_string(&file)
            && !text.is_empty()
        {
            break text;
        }
        assert!(
            Instant::now() < deadline,
            "the started network dashboard wrote no {}",
            file.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let offers: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    assert_eq!(offers, json!({}), "no offer at its start");
}

// -- the pages ---------------------------------------------------------------------

fn pages(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("pages")
            .join(name),
    )
    .unwrap()
    .replace("\r\n", "\n")
}

/// Done when: "The pages read `/api/me`; with `decisions: false` an
/// escalation's card shows its options as text with "Decide on the
/// desktop", no buttons, and the kill switch shows engage but not release."
/// What the pages draw is `verify-feature`'s to see on a phone; this checks
/// the pages ask and carry the words.
#[test]
fn the_pages_read_api_me_and_say_where_to_decide() {
    let js = pages("app.js");
    assert!(js.contains("'/api/me'"), "the pages do not read /api/me");
    assert!(
        js.contains("decisions"),
        "the pages do not read `decisions`"
    );
    assert!(js.contains("Decide on the desktop"));
}

/// What the user sees: ""This phone is no longer paired" when a request
/// comes back `401` after the phone once had a session."
#[test]
fn the_pages_tell_a_removed_phone_it_is_no_longer_paired() {
    let js = pages("app.js");
    assert!(js.contains("This phone is no longer paired"));
}

/// Done when: "The pages fit a 360-px-wide screen without horizontal
/// scrolling `[default]` (a test can check the CSS has a narrow-screen
/// rule ...)": a media query for a width of at most N, N at least 360 px.
#[test]
fn the_css_has_a_narrow_screen_rule() {
    let css = pages("app.css");
    let widths: Vec<f64> = css
        .match_indices("@media")
        .filter_map(|(at, _)| {
            let query = &css[at..at + css[at..].find('{')?];
            let (_, rest) = query
                .split_once("max-width:")
                .or_else(|| query.split_once("width <="))
                .or_else(|| query.split_once("width<="))?;
            let rest = rest.trim_start();
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                .unwrap_or(rest.len());
            let n: f64 = rest[..end].parse().ok()?;
            let unit = &rest[end..];
            Some(if unit.starts_with("px") {
                n
            } else if unit.starts_with("rem") || unit.starts_with("em") {
                n * 16.0
            } else {
                return None;
            })
        })
        .collect();
    assert!(
        widths.iter().any(|w| *w >= 360.0),
        "no rule for a screen 360 px wide: {widths:?}"
    );
}

//! Functional tests for issue #140, part 1 of #139: the design file the
//! dashboard serves at `GET /design.json`, which names and colours the phone
//! app. Written from the brief alone, before the build. They drive the route
//! on a running dashboard (a stand-in kernel behind it), as the other route
//! tests do; `127.0.0.2` stands in for the mesh's address.
//!
//! What the app does with the file (its theme, its default when the file is
//! bad) is the app's, in `android/`, and `verify-feature`'s to see.
//!
//! Run alone: `cargo test -p by-your-leave-dashboard --test issue140_design_file`

mod common;

use by_your_leave_dashboard::{Clock, Dashboard, Network, Options, SystemClock};
use common::{Stand, get};
use serde_json::Value;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The mesh's address, as `127.0.0.2` stands in for it.
const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// The seven colours of a version 1 design file (Behavior: "Design file
/// shape").
const COLOURS: [&str; 7] = [
    "background",
    "surface",
    "text",
    "muted",
    "accent",
    "on_accent",
    "danger",
];

/// A loopback dashboard serving the pages in `pages`, or the built-in ones.
fn desktop(pages: Option<&Path>) -> Dashboard {
    Dashboard::start(
        Stand::new(),
        Options {
            pages: pages.map(Path::to_path_buf),
            ..Options::default()
        },
    )
    .unwrap()
}

/// A network dashboard (D-103) on the mesh's stand-in address, with the
/// built-in pages, started and listening.
fn network() -> Dashboard {
    let kernel = Stand::new();
    let d = Dashboard::start(
        kernel.clone(),
        Options {
            network: Some(Network {
                listen: SocketAddr::new(IpAddr::V4(MESH), 0),
                hosts: vec!["desk.mesh".into()],
                clock: Arc::new(SystemClock) as Arc<dyn Clock>,
            }),
            ..Options::default()
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while kernel.subscriptions() == 0 {
        assert!(
            Instant::now() < deadline,
            "the network server did not subscribe"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    d
}

/// A folder of pages with `index.html` and, when given, `design.json`
/// holding `design` as it is.
fn pages_folder(design: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("index.html"),
        "<!doctype html><p>a distribution</p>",
    )
    .unwrap();
    if let Some(design) = design {
        std::fs::write(dir.path().join("design.json"), design).unwrap();
    }
    dir
}

/// `GET /design.json` with no session, parsed: it must be a 200 with JSON.
fn design(addr: SocketAddr) -> Value {
    let r = get(addr, "/design.json", &[]);
    assert_eq!(r.status, 200, "GET /design.json: {}", r.body);
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body))
}

/// Whether `s` is a colour as the design file writes one: `#rrggbb`.
fn rrggbb(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

// -- the built-in default ---------------------------------------------------

/// Done when: "`GET /design.json` on the dashboard answers ... otherwise a
/// built-in default (`version` 1, name "By Your Leave")." Here the
/// dashboard has no `--pages` folder.
#[test]
fn without_a_pages_folder_design_json_is_the_built_in_default() {
    let d = desktop(None);
    let v = design(d.addr);
    assert_eq!(v["version"], 1, "{v}");
    assert_eq!(v["name"], "By Your Leave", "{v}");
}

/// Done when: "... answers the `--pages` folder's `design.json` when there
/// is one, and otherwise a built-in default". A folder of pages with no
/// `design.json` gets the default, not a 404.
#[test]
fn a_pages_folder_without_design_json_gets_the_built_in_default() {
    let pages = pages_folder(None);
    let d = desktop(Some(pages.path()));
    let v = design(d.addr);
    assert_eq!(v["version"], 1, "{v}");
    assert_eq!(v["name"], "By Your Leave", "{v}");
}

/// Behavior: "Design file shape (`version` 1): ... `colors`: {
/// background, surface, text, muted, accent, on_accent, danger }, each
/// colour `#rrggbb`." The built-in default is a design file of that shape:
/// whatever colours it gives are among the seven and written `#rrggbb`.
#[test]
fn the_built_in_default_writes_its_colours_as_rrggbb() {
    let d = desktop(None);
    let v = design(d.addr);
    if let Some(colors) = v.get("colors") {
        let colors = colors
            .as_object()
            .unwrap_or_else(|| panic!("`colors` is not an object: {v}"));
        for (name, colour) in colors {
            assert!(
                COLOURS.contains(&name.as_str()),
                "unknown colour {name}: {v}"
            );
            assert!(
                colour.as_str().is_some_and(rrggbb),
                "{name} is not #rrggbb: {colour}"
            );
        }
    }
}

/// Behavior: "`icon`: path in the pages folder". When the built-in default
/// names an icon, the dashboard serves it at that path, as it serves the
/// pages' own files.
#[test]
fn the_built_in_defaults_icon_if_any_is_served() {
    let d = desktop(None);
    let v = design(d.addr);
    if let Some(icon) = v.get("icon") {
        let icon = icon
            .as_str()
            .unwrap_or_else(|| panic!("`icon` is not a path: {v}"));
        let r = get(d.addr, &format!("/{}", icon.trim_start_matches('/')), &[]);
        assert_eq!(r.status, 200, "the icon {icon} is not served");
    }
}

// -- a distribution's design file -------------------------------------------

/// Done when: "`GET /design.json` on the dashboard answers the `--pages`
/// folder's `design.json` when there is one". The folder's file comes back
/// byte for byte.
#[test]
fn a_pages_folders_design_json_is_served() {
    let file = r##"{ "version": 1, "name": "Acme Helper", "icon": "acme.png",
  "colors": { "background": "#101820", "accent": "#f2aa4c" } }"##;
    let pages = pages_folder(Some(file));
    let d = desktop(Some(pages.path()));
    let r = get(d.addr, "/design.json", &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body, file);
}

/// Behavior: "a `design.json` that isn't valid JSON ... is still served as
/// it is."
#[test]
fn a_design_json_that_is_not_json_is_served_as_it_is() {
    let file = "{ \"version\": 1, \"name\": \"Acme";
    let pages = pages_folder(Some(file));
    let d = desktop(Some(pages.path()));
    let r = get(d.addr, "/design.json", &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body, file);
}

/// Behavior: "a `design.json` that ... has the wrong `version`, is still
/// served as it is."
#[test]
fn a_design_json_of_another_version_is_served_as_it_is() {
    let file = r##"{ "version": 2, "name": "Acme Helper", "palette": ["#000000"] }"##;
    let pages = pages_folder(Some(file));
    let d = desktop(Some(pages.path()));
    let r = get(d.addr, "/design.json", &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body, file);
}

// -- who may read it -------------------------------------------------------

/// Behavior: "`/design.json` is served to any caller, like the pages' own
/// files. It holds no secret [default]." A phone on the mesh with no
/// session reads it from the network dashboard.
#[test]
fn the_network_dashboard_serves_design_json_to_a_caller_with_no_session() {
    let d = network();
    let v = design(d.addr);
    assert_eq!(v["version"], 1, "{v}");
    assert_eq!(v["name"], "By Your Leave", "{v}");
}

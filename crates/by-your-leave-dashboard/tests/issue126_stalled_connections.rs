//! Issue #126: the dashboard server waits forever on a connection that never
//! finishes a request line. A TLS handshake (a browser trying HTTPS first,
//! as Vanadium does on `http://100.64.0.1:8123`), a connection that sends
//! nothing, or a kept-alive connection left idle after a request: the server
//! answers nothing and keeps the connection until the client gives up
//! (`curl -sk -m 10 https://127.0.0.2:8123/` → `000`, exit 28), so the
//! browser never falls back to HTTP.
//!
//! Expected: a connection that does not deliver a request line within a
//! short limit is answered with an error, or closed, and released. The
//! limit these tests hold the server to is the repro's own: curl's ten
//! seconds. Both servers are checked, the desktop one on the loopback
//! address and the network one on `127.0.0.2`, standing in for the mesh's.

mod common;

use by_your_leave_dashboard::{Clock, Dashboard, Network, Options, SystemClock};
use common::Stand;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the client waits for an answer or a close: the repro's
/// `curl -m 10`.
const LIMIT: Duration = Duration::from_secs(10);

/// The mesh's address, as `127.0.0.2` stands in for it.
const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// The first bytes of a TLS 1.2/1.3 ClientHello: a handshake record, as a
/// browser trying HTTPS sends it. No CRLF anywhere.
const CLIENT_HELLO: &[u8] = &[
    0x16, 0x03, 0x01, 0x00, 0xc8, // record: handshake, TLS 1.0, length 200
    0x01, 0x00, 0x00, 0xc4, // handshake: ClientHello, length 196
    0x03, 0x03, // client version TLS 1.2
    0x5a, 0x1f, 0x3c, 0x77, 0x90, 0x02, 0xbe, 0x41, 0x66, 0x0d, 0xe8, 0x13, 0x57, 0xa4, 0x2c, 0x99,
    0x01, 0x6e, 0xf0, 0x38, 0x24, 0xc7, 0x5b, 0x81, 0x12, 0xd6, 0x4f, 0x30, 0xa9, 0x7e, 0x05,
    0xbb, // 32 bytes of client random
    0x00, // no session id
    0x00, 0x04, 0x13, 0x01, 0x13, 0x02, // two cipher suites
    0x01, 0x00, // compression: null
];

fn desktop() -> Dashboard {
    Dashboard::start(Stand::new(), Options::default()).unwrap()
}

fn network() -> Dashboard {
    Dashboard::start(
        Stand::new(),
        Options {
            network: Some(Network {
                listen: SocketAddr::new(IpAddr::V4(MESH), 0),
                hosts: vec!["desk.mesh".to_owned()],
                clock: Arc::new(SystemClock) as Arc<dyn Clock>,
            }),
            ..Options::default()
        },
    )
    .unwrap()
}

/// Wait up to [`LIMIT`] for the server to answer or close `c`, and fail if
/// it does neither: the bug. An answer (an error status) or a close (end of
/// stream, or a reset) both release the client.
fn answered_or_closed(mut c: TcpStream, what: &str, server: &str) {
    c.set_read_timeout(Some(LIMIT)).unwrap();
    let start = Instant::now();
    let mut buf = [0u8; 1024];
    match c.read(&mut buf) {
        Ok(_) => {}
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
            ) => {}
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => panic!(
            "#126: the {server} server neither answered nor closed {what} within {LIMIT:?}: \
             it holds the connection until the client gives up ({e})"
        ),
        Err(e) => panic!("#126: reading from the {server} server after {what}: {e}"),
    }
    assert!(
        start.elapsed() <= LIMIT,
        "#126: the {server} server took {:?} to release {what}",
        start.elapsed()
    );
}

fn tls_handshake(d: &Dashboard, server: &str) {
    let mut c = TcpStream::connect(d.addr).unwrap();
    c.write_all(CLIENT_HELLO).unwrap();
    answered_or_closed(c, "a TLS handshake", server);
}

fn silent(d: &Dashboard, server: &str) {
    let c = TcpStream::connect(d.addr).unwrap();
    answered_or_closed(c, "a connection that sends nothing", server);
}

/// One whole request on a kept-alive connection, its answer read to the
/// end, then nothing more from the client.
fn idle_after_a_request(d: &Dashboard, server: &str) {
    let mut c = TcpStream::connect(d.addr).unwrap();
    c.set_read_timeout(Some(LIMIT)).unwrap();
    write!(c, "GET /api/status HTTP/1.1\r\nHost: {}\r\n\r\n", d.addr).unwrap();
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = c.read(&mut buf).expect("the first answer");
        assert!(n > 0, "the connection closed before the first answer");
        raw.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let length: usize = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("Content-Length")
                .then(|| v.trim().parse().ok())?
        })
        .unwrap_or_else(|| panic!("no Content-Length in {head:?}"));
    if head.to_ascii_lowercase().contains("connection: close") {
        // The server closes after this answer: nothing is left idle.
        return;
    }
    while raw.len() < head_end + length {
        let n = c.read(&mut buf).expect("the first answer's body");
        assert!(n > 0, "the connection closed inside the first answer");
        raw.extend_from_slice(&buf[..n]);
    }
    answered_or_closed(
        c,
        "a kept-alive connection left idle after a request",
        server,
    );
}

#[test]
fn issue126_desktop_server_releases_a_tls_handshake_within_the_limit() {
    tls_handshake(&desktop(), "desktop");
}

#[test]
fn issue126_network_server_releases_a_tls_handshake_within_the_limit() {
    tls_handshake(&network(), "network");
}

#[test]
fn issue126_desktop_server_releases_a_silent_connection_within_the_limit() {
    silent(&desktop(), "desktop");
}

#[test]
fn issue126_network_server_releases_a_silent_connection_within_the_limit() {
    silent(&network(), "network");
}

#[test]
fn issue126_desktop_server_releases_an_idle_kept_alive_connection_within_the_limit() {
    idle_after_a_request(&desktop(), "desktop");
}

#[test]
fn issue126_network_server_releases_an_idle_kept_alive_connection_within_the_limit() {
    idle_after_a_request(&network(), "network");
}

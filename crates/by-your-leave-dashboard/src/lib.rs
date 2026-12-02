//! The dashboard's server (stage C part 1, D-93, D-95).
//!
//! A program of its own and a client of the human channel, like `byleave`:
//! the kernel opens no listener and knows nothing of HTTP (D-25). The server
//! listens on this computer's loopback address only, answers only the
//! browser that opened the link `byleave` gave it, offers the kernel's reads
//! over HTTP and serves the pages as files.
//!
//! - **Who may ask.** The link holds a secret that works once. Using it
//!   gives the page a session token in the address's fragment, which the
//!   page keeps and sends in an `Authorization` header. The browser holds no
//!   cookie for the server, so a page of another site cannot make the owner's
//!   browser send anything that counts. A request whose `Host` is not the
//!   server's own address, whose `Origin` is another, or that the browser
//!   marks as coming from another site, is refused all the same.
//! - **What it offers.** Only reads: the status, the escalations, a goal's
//!   tree, a search of the log and the trace of an event (FR-OWN-4). In part
//!   1 nothing it sends the kernel changes anything there.
//! - **Changes.** The server holds one subscription to the kernel's events
//!   and passes a summary of each to every open page, on a connection the
//!   page keeps open. Neither asks again on a timer (invariant 11). When the
//!   kernel stops, the pages are told; the server tries the kernel again
//!   only when a page is loaded or the owner chooses to reconnect.
//! - **Pages.** The plain pages in `pages/` are built in. A setting names
//!   another folder to serve instead (D-93); the routes and the refusals do
//!   not change.

use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

/// What the server needs of the kernel: one request at a time, and a
/// subscription. The real one is the human channel ([`PipeKernel`]); tests
/// use a stand-in.
pub trait Kernel: Send + Sync + 'static {
    /// Send one request and wait for its answer. `Err` when the kernel
    /// cannot be reached.
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String>;
    /// Every event after `after_seq`, then each new one, until `on_event`
    /// returns false or the kernel stops.
    fn subscribe(
        &self,
        after_seq: u64,
        on_event: &mut dyn FnMut(Value) -> bool,
    ) -> Result<(), String>;
}

/// The kernel on its human channel, for the data folder given.
pub struct PipeKernel {
    pub data: PathBuf,
}

impl Kernel for PipeKernel {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        by_your_leave::human::request(&self.data, request)
    }

    fn subscribe(
        &self,
        after_seq: u64,
        on_event: &mut dyn FnMut(Value) -> bool,
    ) -> Result<(), String> {
        by_your_leave::human::subscribe(&self.data, after_seq, on_event)
    }
}

/// The server's settings.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// A folder of pages to serve instead of the built-in ones (D-93).
    pub pages: Option<PathBuf>,
    /// The port on the loopback address; 0 for any free one.
    pub port: u16,
}

/// A running dashboard server.
pub struct Dashboard {
    /// Where it listens: always the loopback address.
    pub addr: SocketAddr,
    /// The link to open, with the secret that works once.
    pub link: String,
    server: Arc<tiny_http::Server>,
    accept: Option<thread::JoinHandle<()>>,
}

impl Dashboard {
    /// Listen on the loopback address and serve `kernel`'s reads.
    pub fn start(kernel: Arc<dyn Kernel>, options: Options) -> Result<Self, String> {
        let bind = SocketAddr::from((Ipv4Addr::LOCALHOST, options.port));
        let server = tiny_http::Server::http(bind).map_err(|e| format!("listen on {bind}: {e}"))?;
        let addr = server
            .server_addr()
            .to_ip()
            .ok_or("the server has no IP address")?;
        let once = secret();
        let link = format!("http://{addr}/?once={once}");
        let hub = Hub::start(kernel.clone());
        let shared = Arc::new(Shared {
            kernel,
            hub,
            own: format!("{addr}"),
            once: Mutex::new(Some(once)),
            session: Mutex::new(None),
            pages: options.pages,
        });
        let server = Arc::new(server);
        let accept = {
            let server = server.clone();
            thread::spawn(move || {
                for request in server.incoming_requests() {
                    let shared = shared.clone();
                    thread::spawn(move || handle(&shared, request));
                }
            })
        };
        Ok(Self {
            addr,
            link,
            server,
            accept: Some(accept),
        })
    }

    /// Serve until the server is stopped.
    pub fn wait(mut self) {
        if let Some(a) = self.accept.take() {
            let _ = a.join();
        }
    }
}

impl Drop for Dashboard {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

/// A secret no one can guess: 122 random bits from the operating system.
fn secret() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Compare two secrets in time that does not depend on where they differ.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

struct Shared {
    kernel: Arc<dyn Kernel>,
    hub: Arc<Hub>,
    /// `127.0.0.1:<port>`: the only `Host` the server answers.
    own: String,
    /// The link's secret, until it is used.
    once: Mutex<Option<String>>,
    /// The session token the link gave, once it has been used.
    session: Mutex<Option<String>>,
    pages: Option<PathBuf>,
}

// -- the one subscription --------------------------------------------------

/// The server's one subscription to the kernel, and the open pages it
/// passes changes to.
struct Hub {
    inner: Mutex<HubInner>,
    wake: Mutex<Sender<()>>,
}

#[derive(Default)]
struct HubInner {
    connected: bool,
    /// A try is under way or asked for.
    trying: bool,
    /// Why the last try failed, or why the kernel went away.
    reason: Option<String>,
    pages: Vec<Sender<String>>,
}

impl Hub {
    /// Start the thread that holds the subscription, and try the kernel once.
    fn start(kernel: Arc<dyn Kernel>) -> Arc<Self> {
        let (wake, woken) = channel();
        let hub = Arc::new(Self {
            inner: Mutex::new(HubInner::default()),
            wake: Mutex::new(wake),
        });
        let h = hub.clone();
        thread::spawn(move || h.run(kernel.as_ref(), woken));
        hub.ask();
        hub
    }

    /// Try the kernel again, if it is not connected and no try is under way.
    fn ask(&self) {
        let mut inner = self.inner.lock().unwrap();
        if !inner.connected && !inner.trying {
            inner.trying = true;
            let _ = self.wake.lock().unwrap().send(());
        }
    }

    fn connected(&self) -> bool {
        self.inner.lock().unwrap().connected
    }

    /// Open a page's stream: the state now, then every change.
    fn add_page(&self) -> Receiver<String> {
        let (tx, rx) = channel();
        let mut inner = self.inner.lock().unwrap();
        let _ = tx.send(state_frame(inner.connected, inner.reason.as_deref()));
        inner.pages.push(tx);
        rx
    }

    fn broadcast(&self, frame: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.pages.retain(|p| p.send(frame.to_owned()).is_ok());
    }

    fn set(&self, connected: bool, reason: Option<String>) {
        let frame = state_frame(connected, reason.as_deref());
        let mut inner = self.inner.lock().unwrap();
        inner.connected = connected;
        inner.trying = false;
        inner.reason = reason;
        inner.pages.retain(|p| p.send(frame.clone()).is_ok());
    }

    /// Wait to be asked, then subscribe after the last event the status
    /// names, until the kernel stops. Nothing here runs on a timer.
    fn run(&self, kernel: &dyn Kernel, woken: Receiver<()>) {
        while woken.recv().is_ok() {
            let last_seq = match kernel.request(HumanRequest::Status) {
                Ok(HumanResponse::Ok { result }) => result["last_seq"].as_u64().unwrap_or(0),
                Ok(HumanResponse::Error { message }) => {
                    self.set(false, Some(message));
                    continue;
                }
                Ok(HumanResponse::Event { .. }) => {
                    self.set(false, Some("the kernel sent an event for a status".into()));
                    continue;
                }
                Err(e) => {
                    self.set(false, Some(e));
                    continue;
                }
            };
            self.set(true, None);
            let ended = kernel.subscribe(last_seq, &mut |event| {
                self.broadcast(&log_frame(&event));
                true
            });
            let reason = match ended {
                Ok(()) => "the kernel stopped".to_owned(),
                Err(e) => e,
            };
            self.set(false, Some(reason));
            // Asks made while connected are spent.
            while woken.try_recv().is_ok() {}
        }
    }
}

/// A server-sent event: `connected` or `disconnected`.
fn state_frame(connected: bool, reason: Option<&str>) -> String {
    if connected {
        "event: connected\ndata: {}\n\n".to_owned()
    } else {
        format!(
            "event: disconnected\ndata: {}\n\n",
            json!({ "reason": reason })
        )
    }
}

/// A server-sent event for one event of the log: what it is and where it
/// is, not what it says. A page reads what it needs.
fn log_frame(event: &Value) -> String {
    let summary = json!({
        "seq": event["seq"],
        "id": event["id"],
        "type": event["event_type"],
        "goal": event["goal"]["goal_id"],
    });
    format!("event: log\ndata: {summary}\n\n")
}

// -- requests --------------------------------------------------------------

type Header = tiny_http::Header;

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("a valid header")
}

/// What every answer carries: no sniffing, no caching, no referrer, and a
/// policy that lets a page run only the server's own scripts and reach only
/// the server.
fn common_headers() -> Vec<Header> {
    vec![
        header("X-Content-Type-Options", "nosniff"),
        header("Cache-Control", "no-store"),
        header("Referrer-Policy", "no-referrer"),
        header("X-Frame-Options", "DENY"),
        header(
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; \
             connect-src 'self'; img-src 'self'; base-uri 'none'; \
             form-action 'none'; frame-ancestors 'none'",
        ),
    ]
}

type Answer = tiny_http::Response<std::io::Cursor<Vec<u8>>>;

fn answer(status: u16, content_type: &str, body: Vec<u8>) -> Answer {
    let mut r = tiny_http::Response::from_data(body).with_status_code(status);
    for h in common_headers() {
        r.add_header(h);
    }
    r.add_header(header("Content-Type", content_type));
    r
}

fn json_answer(status: u16, body: &Value) -> Answer {
    answer(
        status,
        "application/json; charset=utf-8",
        body.to_string().into_bytes(),
    )
}

fn refuse(status: u16, why: &str) -> Answer {
    json_answer(status, &json!({ "error": why }))
}

fn header_value<'a>(request: &'a tiny_http::Request, name: &str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

/// Refuse what does not come from the dashboard's own pages: another
/// `Host` (a name that only resolves here, D-95), another `Origin`, or a
/// request the browser marks as made by another site.
fn foreign(shared: &Shared, request: &tiny_http::Request) -> Option<&'static str> {
    if header_value(request, "Host") != Some(shared.own.as_str()) {
        return Some("this is not the dashboard's address");
    }
    if let Some(origin) = header_value(request, "Origin")
        && origin != format!("http://{}", shared.own)
    {
        return Some("a page of another site cannot ask the dashboard");
    }
    if let Some(site) = header_value(request, "Sec-Fetch-Site")
        && site != "same-origin"
        && site != "none"
    {
        return Some("a page of another site cannot ask the dashboard");
    }
    None
}

fn bearer(request: &tiny_http::Request) -> Option<&str> {
    header_value(request, "Authorization")?.strip_prefix("Bearer ")
}

fn signed_in(shared: &Shared, request: &tiny_http::Request) -> bool {
    match (&*shared.session.lock().unwrap(), bearer(request)) {
        (Some(session), Some(given)) => same_secret(session, given),
        _ => false,
    }
}

/// The query's value for `name`, percent-decoded.
fn query(url: &str, name: &str) -> Option<String> {
    let q = url.split_once('?')?.1;
    q.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == name).then(|| decode(v))
    })
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = |b: u8| (b as char).to_digit(16);
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn handle(shared: &Shared, request: tiny_http::Request) {
    if let Some(why) = foreign(shared, &request) {
        let _ = request.respond(refuse(403, why));
        return;
    }
    let url = request.url().to_owned();
    let path = url.split(['?', '#']).next().unwrap_or("/").to_owned();
    let method = request.method().clone();
    if !path.starts_with("/api/") {
        let reply = if method != tiny_http::Method::Get {
            refuse(405, "pages are only read")
        } else if path == "/" && url.contains("once=") {
            open_link(shared, &url)
        } else {
            page(shared, &path)
        };
        let _ = request.respond(reply);
        return;
    }
    if !signed_in(shared, &request) {
        let _ = request.respond(refuse(
            401,
            "no session: open the dashboard from `byleave dashboard`",
        ));
        return;
    }
    use tiny_http::Method::{Get, Post};
    let reply = match (&method, path.as_str()) {
        (Get, "/api/events") => return stream(shared, request),
        (Post, "/api/reconnect") => {
            shared.hub.ask();
            json_answer(202, &json!({ "connected": shared.hub.connected() }))
        }
        (Get, "/api/status") => read(shared, HumanRequest::Status),
        (Get, "/api/tree") => match query(&url, "goal") {
            Some(goal) => read(shared, HumanRequest::GoalTree { goal }),
            None => refuse(400, "which goal: `goal=`"),
        },
        (Get, "/api/trace") => match query(&url, "event") {
            Some(event) => read(shared, HumanRequest::Trace { event }),
            None => refuse(400, "which event: `event=`"),
        },
        (Get, "/api/search") => {
            let number = |name| query(&url, name).and_then(|v| v.parse::<u64>().ok());
            let text = |name| query(&url, name).filter(|v| !v.is_empty());
            read(
                shared,
                HumanRequest::SearchLog {
                    event_type: text("type"),
                    goal: text("goal"),
                    text: text("text"),
                    after_seq: number("after"),
                    limit: number("limit"),
                },
            )
        }
        (
            _,
            "/api/events" | "/api/reconnect" | "/api/status" | "/api/tree" | "/api/trace"
            | "/api/search",
        ) => refuse(405, "in part 1 the dashboard only reads"),
        _ => refuse(404, "no such route"),
    };
    let _ = request.respond(reply);
}

/// The link `byleave` opened: its secret works once. The page is sent to
/// `/` with a session token in the fragment, which the browser does not
/// send back to any server.
fn open_link(shared: &Shared, url: &str) -> Answer {
    let given = query(url, "once").unwrap_or_default();
    let mut once = shared.once.lock().unwrap();
    match once.as_deref() {
        Some(s) if same_secret(s, &given) => {
            *once = None;
            let session = secret();
            *shared.session.lock().unwrap() = Some(session.clone());
            let mut r = answer(303, "text/plain; charset=utf-8", Vec::new());
            r.add_header(header("Location", &format!("/#session={session}")));
            r
        }
        _ => refuse(
            403,
            "this link has been used, or is not this dashboard's: run `byleave dashboard` again",
        ),
    }
}

/// Send the kernel a read and pass its answer on.
fn read(shared: &Shared, request: HumanRequest) -> Answer {
    debug_assert!(is_read(&request));
    match shared.kernel.request(request) {
        Ok(HumanResponse::Ok { result }) => json_answer(200, &result),
        Ok(HumanResponse::Error { message }) => refuse(400, &message),
        Ok(HumanResponse::Event { .. }) => refuse(502, "the kernel sent an event for a read"),
        Err(e) => {
            // The page asked: it may try the kernel again.
            shared.hub.ask();
            json_answer(503, &json!({ "error": e, "connected": false }))
        }
    }
}

/// The requests the server sends the kernel: reads only, in part 1.
pub fn is_read(request: &HumanRequest) -> bool {
    matches!(
        request,
        HumanRequest::Status
            | HumanRequest::GoalTree { .. }
            | HumanRequest::Trace { .. }
            | HumanRequest::SearchLog { .. }
            | HumanRequest::Subscribe { .. }
    )
}

/// A page's stream of changes: kept open, one flush per change. The page
/// being loaded asks the server to try the kernel, if it is not connected.
fn stream(shared: &Shared, request: tiny_http::Request) {
    let changes = shared.hub.add_page();
    shared.hub.ask();
    let mut w = request.into_writer();
    let mut head = String::from("HTTP/1.1 200 OK\r\n");
    for h in common_headers() {
        head.push_str(&format!("{}: {}\r\n", h.field, h.value));
    }
    head.push_str("Content-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n");
    let _ = (|| -> std::io::Result<()> {
        w.write_all(head.as_bytes())?;
        w.flush()?;
        for frame in changes {
            w.write_all(frame.as_bytes())?;
            w.flush()?;
        }
        Ok(())
    })();
}

// -- pages ------------------------------------------------------------------

/// The built-in pages (D-93): plain files, proving each function.
const BUILT_IN: &[(&str, &str)] = &[
    ("index.html", include_str!("../pages/index.html")),
    ("app.js", include_str!("../pages/app.js")),
    ("app.css", include_str!("../pages/app.css")),
];

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// A page's file, by its path under the folder: no `..`, no root, no drive.
fn page_file(path: &str) -> Option<PathBuf> {
    let name = path.trim_start_matches('/');
    let name = if name.is_empty() { "index.html" } else { name };
    let decoded = decode(name);
    let p = Path::new(&decoded);
    if decoded.contains(['\\', ':']) || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(p.to_path_buf())
}

fn page(shared: &Shared, path: &str) -> Answer {
    let Some(file) = page_file(path) else {
        return refuse(404, "no such page");
    };
    let name = file.to_string_lossy().replace('\\', "/");
    let body = match &shared.pages {
        Some(dir) => std::fs::read(dir.join(&file)).ok(),
        None => BUILT_IN
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, text)| text.as_bytes().to_vec()),
    };
    match body {
        Some(body) => answer(200, content_type(&name), body),
        None => refuse(404, "no such page"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_query_is_decoded() {
        assert_eq!(
            query("/api/search?text=a%20b+c&type=x", "text").as_deref(),
            Some("a b c")
        );
        assert_eq!(
            query("/api/search?text=100%", "text").as_deref(),
            Some("100%")
        );
        assert_eq!(query("/api/search?type=x", "text"), None);
    }

    #[test]
    fn a_page_outside_the_folder_is_not_served() {
        assert_eq!(page_file("/"), Some(PathBuf::from("index.html")));
        assert_eq!(page_file("/app.js"), Some(PathBuf::from("app.js")));
        for bad in [
            "/../x",
            "/a/../../x",
            "/%2e%2e/x",
            "/..%5cx",
            "/C:/x",
            "/x:y",
        ] {
            assert_eq!(page_file(bad), None, "{bad}");
        }
    }

    #[test]
    fn secrets_are_compared_whole() {
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "ab"));
    }
}

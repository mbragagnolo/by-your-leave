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
//! - **What it offers.** The kernel's reads: the status, the escalations, a
//!   goal's tree, a search of the log and the trace of an event (FR-OWN-4).
//!   Of what changes something, only what decides nothing (D-65, part 2):
//!   entering a goal, filing one under an open root, cancelling a goal and
//!   engaging the kill switch.
//! - **Decisions.** An escalation's answer and the release of the kill
//!   switch are handed over to `byleave` (D-94): the server checks that the
//!   page asked for an option of a pending escalation, or for the release of
//!   an engaged switch, and starts `byleave` in a window of its own, with
//!   the server's own data folder. `byleave` asks the kernel, shows the
//!   kernel's view and signs. The server sends no decision itself.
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
use std::ffi::OsString;
use std::io::{Read, Write};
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
#[derive(Clone, Default)]
pub struct Options {
    /// A folder of pages to serve instead of the built-in ones (D-93).
    pub pages: Option<PathBuf>,
    /// The port on the loopback address; 0 for any free one.
    pub port: u16,
    /// What starts `byleave` for a decision (D-94). Without one, a decision
    /// is refused and starts nothing.
    pub launcher: Option<Arc<dyn Launcher>>,
    /// The one settings file the pages may read and replace (D-111).
    /// Without one, `/api/settings` is not found.
    pub settings: Option<PathBuf>,
}

/// What a page may hand over to `byleave` (D-94): what is decided, and
/// nothing else. No note, no command, no path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handover {
    /// Answer a pending escalation with one of its options.
    Answer { escalation: String, answer: String },
    /// Release the kill switch.
    Release,
}

/// Starts `byleave` for a hand-over. The real one is [`ByleaveLauncher`];
/// tests use a stand-in.
pub trait Launcher: Send + Sync + 'static {
    fn launch(&self, handover: &Handover) -> Result<(), String>;
}

/// The reason `byleave` gives the kernel for a release from the dashboard.
/// Fixed: nothing the page sends becomes text in the log through it.
pub const RELEASE_REASON: &str = "released from the dashboard";

/// `byleave` on this computer, for the server's own data folder.
pub struct ByleaveLauncher {
    /// The `byleave` program.
    pub exe: PathBuf,
    /// The data folder the server was started with.
    pub data: PathBuf,
}

impl ByleaveLauncher {
    /// The arguments `byleave` is started with: each one its own, with no
    /// command interpreter between. `--window` has it take the new window's
    /// console and wait for the owner before it closes.
    pub fn args(&self, handover: &Handover) -> Vec<OsString> {
        let mut args: Vec<OsString> = match handover {
            Handover::Answer { escalation, answer } => vec![
                "answer".into(),
                "--data".into(),
                self.data.clone().into(),
                escalation.into(),
                answer.into(),
            ],
            Handover::Release => vec![
                "release".into(),
                "--data".into(),
                self.data.clone().into(),
                "--reason".into(),
                RELEASE_REASON.into(),
            ],
        };
        args.push("--window".into());
        args
    }
}

impl Launcher for ByleaveLauncher {
    fn launch(&self, handover: &Handover) -> Result<(), String> {
        use std::process::{Command, Stdio};
        let mut command = Command::new(&self.exe);
        command
            .args(self.args(handover))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // A console window of its own on the owner's desktop.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
            command.creation_flags(CREATE_NEW_CONSOLE);
        }
        command
            .spawn()
            .map(drop)
            .map_err(|e| format!("start {}: {e}", self.exe.display()))
    }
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
        if let Some(settings) = &options.settings {
            let folder = settings_folder(settings);
            if !folder.is_dir() {
                return Err(format!(
                    "no folder for the settings file at {}",
                    folder.display()
                ));
            }
            if let Some(pages) = &options.pages
                && inside_pages(settings, pages)?
            {
                return Err(format!(
                    "the settings file {} is inside the folder of pages {}, \
                     which would serve it as a page",
                    settings.display(),
                    pages.display()
                ));
            }
        }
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
            launcher: options.launcher,
            settings: options.settings,
            settings_lock: Mutex::new(()),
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
    launcher: Option<Arc<dyn Launcher>>,
    /// The settings file (D-111), and the lock that keeps its reads and
    /// writes one at a time.
    settings: Option<PathBuf>,
    settings_lock: Mutex<()>,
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
    // The length is known, so it is sent as `Content-Length`, never in
    // chunks, however long the body (a settings file is up to 64 KiB).
    let mut r = tiny_http::Response::from_data(body)
        .with_status_code(status)
        .with_chunked_threshold(usize::MAX);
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
/// Whether `s` has the form of a goal id: a UUID's text, `8-4-4-4-12` hex
/// digits.
fn goal_id(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_hexdigit()))
}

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

fn handle(shared: &Shared, mut request: tiny_http::Request) {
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
    use tiny_http::Method::{Get, Post, Put};
    let reply = match (&method, path.as_str()) {
        (_, "/api/settings") if shared.settings.is_none() => refuse(404, "no such route"),
        (Get, "/api/settings") => read_settings(shared, shared.settings.as_deref().unwrap()),
        (Put, "/api/settings") => {
            write_settings(shared, shared.settings.as_deref().unwrap(), &mut request)
        }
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
        (Get, "/api/result") => match query(&url, "goal").filter(|g| goal_id(g)) {
            // The id has a goal's form, so the kernel's refusal can only be
            // that no goal has it.
            Some(goal) => match read(shared, HumanRequest::GoalResult { goal }) {
                a if a.status_code().0 == 400 => refuse(404, "no such goal"),
                a => a,
            },
            None => refuse(400, "which goal: `goal=` and a goal's id"),
        },
        // Chat replay runs (FR-BOT-4), read only: a run starts on the
        // command line.
        (Get, "/api/replay-runs") => read(shared, HumanRequest::ReplayRuns { run: None }),
        (Get, "/api/replay-run") => match query(&url, "run").filter(|r| !r.is_empty()) {
            // The kernel refuses a run only when no run has that id.
            Some(run) => match read(shared, HumanRequest::ReplayRuns { run: Some(run) }) {
                a if a.status_code().0 == 400 => refuse(404, "no such run"),
                a => a,
            },
            None => refuse(400, "which run: `run=`"),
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
                    before_seq: number("before"),
                    limit: number("limit"),
                },
            )
        }
        (Post, "/api/goals") => match body(&mut request) {
            Ok(b) => act(shared, goal_request(&b)),
            Err(a) => a,
        },
        (Post, "/api/cancel") => match body(&mut request) {
            Ok(b) => act(
                shared,
                fields(&b, &["goal", "reason"], &["goal", "reason"]).map(|f| {
                    HumanRequest::CancelGoal {
                        goal: f.get("goal"),
                        reason: f.get("reason"),
                    }
                }),
            ),
            Err(a) => a,
        },
        (Post, "/api/kill") => match body(&mut request) {
            Ok(b) => act(
                shared,
                fields(&b, &["reason"], &["reason"]).map(|f| HumanRequest::EngageKillSwitch {
                    reason: f.get("reason"),
                }),
            ),
            Err(a) => a,
        },
        (Post, "/api/handover") => match body(&mut request) {
            Ok(b) => handover(shared, &b),
            Err(a) => a,
        },
        (Post, "/api/say") => match body(&mut request) {
            Ok(b) => act(
                shared,
                fields(&b, &["text"], &["text"]).map(|f| HumanRequest::Say {
                    text: f.get("text"),
                }),
            ),
            Err(a) => a,
        },
        (
            _,
            "/api/events" | "/api/reconnect" | "/api/status" | "/api/tree" | "/api/result"
            | "/api/trace" | "/api/search" | "/api/goals" | "/api/cancel" | "/api/kill"
            | "/api/handover" | "/api/say" | "/api/replay-runs" | "/api/replay-run"
            | "/api/settings",
        ) => refuse(405, "not with that method"),
        _ => refuse(404, "no such route"),
    };
    let _ = request.respond(reply);
}

/// The most a page sends in one request.
const BODY_LIMIT: u64 = 16 * 1024;

/// A request's body: one JSON object, of a bounded size.
fn body(request: &mut tiny_http::Request) -> Result<Value, Answer> {
    let mut raw = Vec::new();
    request
        .as_reader()
        .take(BODY_LIMIT + 1)
        .read_to_end(&mut raw)
        .map_err(|e| refuse(400, &format!("read the request: {e}")))?;
    if raw.len() as u64 > BODY_LIMIT {
        return Err(refuse(413, "the request is too large"));
    }
    match serde_json::from_slice::<Value>(&raw) {
        Ok(v) if v.is_object() => Ok(v),
        _ => Err(refuse(400, "the request is one JSON object")),
    }
}

/// The fields of a body: strings, among those `allowed`, with the
/// `required` ones present and not empty.
struct Fields(serde_json::Map<String, Value>);

impl Fields {
    fn get(&self, name: &str) -> String {
        self.0[name].as_str().unwrap_or_default().to_owned()
    }

    fn maybe(&self, name: &str) -> Option<String> {
        self.0
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }
}

fn fields(body: &Value, allowed: &[&str], required: &[&str]) -> Result<Fields, String> {
    let map = body.as_object().cloned().unwrap_or_default();
    if let Some(k) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("`{k}` is not a field of this request"));
    }
    if let Some((k, _)) = map.iter().find(|(_, v)| !v.is_string() && !v.is_null()) {
        return Err(format!("`{k}` is text"));
    }
    if let Some(k) = required.iter().find(|k| {
        map.get(**k)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
    }) {
        return Err(format!("`{k}` is needed"));
    }
    Ok(Fields(map))
}

/// A goal entered on a page: submitted, or filed under an open root. The
/// human channel records the human as its actor (FR-OWN-5).
fn goal_request(body: &Value) -> Result<HumanRequest, String> {
    let f = fields(
        body,
        &["description", "pack", "project", "under"],
        &["description"],
    )?;
    Ok(match f.maybe("under") {
        Some(under) => HumanRequest::FileGoal {
            under,
            description: f.get("description"),
            project: f.maybe("project"),
            simulate: false,
            pack: f.maybe("pack"),
        },
        None => HumanRequest::SubmitGoal {
            description: f.get("description"),
            project: f.maybe("project"),
            simulate: false,
            pack: f.maybe("pack"),
        },
    })
}

/// Send the kernel a change the page asked for, one that decides nothing.
fn act(shared: &Shared, request: Result<HumanRequest, String>) -> Answer {
    match request {
        Ok(r) => ask_kernel(shared, r),
        Err(why) => refuse(400, &why),
    }
}

/// A decision, handed over to `byleave` (D-94). Only the identifier of a
/// pending escalation with one of its options, or the release of an engaged
/// kill switch: anything else is refused and starts nothing.
fn handover(shared: &Shared, body: &Value) -> Answer {
    const WHAT: &str = "a decision is an escalation's identifier and one of its options, or \
                        `{\"release\": true}`, and nothing else";
    let map = body.as_object().cloned().unwrap_or_default();
    let wanted = if map.len() == 1 && map.get("release") == Some(&Value::Bool(true)) {
        Handover::Release
    } else {
        match fields(body, &["escalation", "answer"], &["escalation", "answer"]) {
            Ok(f) => Handover::Answer {
                escalation: f.get("escalation"),
                answer: f.get("answer"),
            },
            Err(why) => return refuse(400, &format!("{why}: {WHAT}")),
        }
    };
    let Some(launcher) = &shared.launcher else {
        return refuse(501, "this server has no `byleave` to hand a decision to");
    };
    // What is pending now, from the kernel.
    let status = match shared.kernel.request(HumanRequest::Status) {
        Ok(HumanResponse::Ok { result }) => result,
        Ok(HumanResponse::Error { message }) => return refuse(502, &message),
        Ok(HumanResponse::Event { .. }) => {
            return refuse(502, "the kernel sent an event for a status");
        }
        Err(e) => {
            shared.hub.ask();
            return json_answer(503, &json!({ "error": e, "connected": false }));
        }
    };
    match &wanted {
        Handover::Answer { escalation, answer } => {
            let pending = status["escalations"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|e| e["id"].as_str() == Some(escalation.as_str()));
            let Some(pending) = pending else {
                return refuse(409, "no escalation of that identifier is waiting");
            };
            let options: Vec<&str> = pending["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !options.contains(&answer.as_str()) {
                return refuse(400, "that is not one of the escalation's options");
            }
            // It goes to `byleave` as an argument of its own; one that reads
            // as a flag would not be taken as the answer.
            if answer.starts_with('-') {
                return refuse(
                    400,
                    "an option that starts with `-` is answered with `byleave answer`",
                );
            }
        }
        Handover::Release => {
            if status["kill_switch"].is_null() {
                return refuse(409, "the kill switch is not engaged");
            }
        }
    }
    match launcher.launch(&wanted) {
        Ok(()) => json_answer(202, &json!({ "handed_over": true })),
        Err(e) => refuse(500, &e),
    }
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

fn read(shared: &Shared, request: HumanRequest) -> Answer {
    ask_kernel(shared, request)
}

/// Send the kernel a request and pass its answer on.
fn ask_kernel(shared: &Shared, request: HumanRequest) -> Answer {
    debug_assert!(may_send(&request));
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

/// The requests the server sends the kernel: its reads, and the changes
/// that decide nothing (D-65). None of the operations D-65 has signed is
/// among them; those are `byleave`'s (D-94).
pub fn may_send(request: &HumanRequest) -> bool {
    matches!(
        request,
        HumanRequest::Status
            | HumanRequest::GoalTree { .. }
            | HumanRequest::GoalResult { .. }
            | HumanRequest::Trace { .. }
            | HumanRequest::SearchLog { .. }
            | HumanRequest::ReplayRuns { .. }
            | HumanRequest::Subscribe { .. }
            | HumanRequest::SubmitGoal { .. }
            | HumanRequest::FileGoal { .. }
            | HumanRequest::CancelGoal { .. }
            | HumanRequest::EngageKillSwitch { .. }
            | HumanRequest::Say { .. }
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

/// Whether the settings file `settings` would lie inside the folder of
/// pages, where it would be served as a page (D-111). Both are resolved on
/// disk, so `sub/..` and links count. The file need not exist; its folder
/// must.
fn inside_pages(settings: &Path, pages: &Path) -> Result<bool, String> {
    let resolve =
        |p: &Path| std::fs::canonicalize(p).map_err(|e| format!("resolve {}: {e}", p.display()));
    let name = settings
        .file_name()
        .ok_or_else(|| format!("the settings file {} has no name", settings.display()))?;
    let file = resolve(settings_folder(settings))?.join(name);
    Ok(file.starts_with(resolve(pages)?))
}

/// The folder the settings file is in: its parent, or the current folder.
fn settings_folder(settings: &Path) -> &Path {
    match settings.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// The most a settings file may hold (D-111).
const SETTINGS_LIMIT: u64 = 64 * 1024;

/// The settings file's JSON, or `null` when there is none (D-111).
fn read_settings(shared: &Shared, path: &Path) -> Answer {
    let _one_at_a_time = shared.settings_lock.lock().unwrap();
    match std::fs::read(path) {
        Ok(raw) => match serde_json::from_slice::<Value>(&raw) {
            Ok(v) => json_answer(200, &v),
            Err(e) => refuse(500, &format!("the settings file is not JSON: {e}")),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json_answer(200, &Value::Null),
        Err(e) => refuse(500, &format!("read the settings file: {e}")),
    }
}

/// Replace the settings file with the request's JSON object, whole: it is
/// written beside the file, then renamed over it (D-111).
fn write_settings(shared: &Shared, path: &Path, request: &mut tiny_http::Request) -> Answer {
    let mut raw = Vec::new();
    if let Err(e) = request
        .as_reader()
        .take(SETTINGS_LIMIT + 1)
        .read_to_end(&mut raw)
    {
        return refuse(400, &format!("read the request: {e}"));
    }
    if raw.len() as u64 > SETTINGS_LIMIT {
        return refuse(413, "the settings are at most 64 KiB");
    }
    let value = match serde_json::from_slice::<Value>(&raw) {
        Ok(v) if v.is_object() => v,
        _ => return refuse(400, "the settings are one JSON object"),
    };
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.tmp", secret()));
    let temp = path.with_file_name(name);
    let _one_at_a_time = shared.settings_lock.lock().unwrap();
    let written = std::fs::File::create(&temp)
        .and_then(|mut f| {
            f.write_all(value.to_string().as_bytes())?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&temp, path));
    match written {
        Ok(()) => answer(204, "text/plain; charset=utf-8", Vec::new()),
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            refuse(500, &format!("write the settings file: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D-111: the settings file is never served as a page.
    #[test]
    fn a_settings_file_inside_the_pages_folder_is_found_however_it_is_named() {
        let root = std::env::temp_dir().join(format!("byleave-inside-{}", secret()));
        let pages = root.join("pages");
        std::fs::create_dir_all(pages.join("sub")).unwrap();
        for inside in [
            pages.join("s.json"),
            pages.join("sub").join("s.json"),
            pages.join("sub").join("..").join("s.json"),
        ] {
            assert_eq!(
                inside_pages(&inside, &pages),
                Ok(true),
                "{}",
                inside.display()
            );
        }
        for outside in [root.join("s.json"), pages.join("..").join("s.json")] {
            assert_eq!(
                inside_pages(&outside, &pages),
                Ok(false),
                "{}",
                outside.display()
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A goal id is a UUID's text form, and nothing else (#70).
    #[test]
    fn a_goal_id_has_the_form_of_one() {
        assert!(goal_id("a1111111-1111-7111-8111-111111111111"));
        assert!(goal_id("A1111111-1111-7111-8111-11111111111F"));
        for wrong in [
            "",
            "g1",
            "not-a-goal-id",
            "<script>",
            "a1111111-1111-7111-8111-11111111111",
            "a1111111-1111-7111-8111-1111111111111",
            "a1111111x1111-7111-8111-111111111111",
            "g1111111-1111-7111-8111-111111111111",
        ] {
            assert!(!goal_id(wrong), "{wrong}");
        }
    }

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

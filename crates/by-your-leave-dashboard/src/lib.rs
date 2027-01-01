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
//! - **The network mode** (stage C part 4, D-104, D-105). With a
//!   [`Network`], the server listens on the private network's address
//!   instead, and answers only that address and the names it is given. It
//!   admits a phone the kernel has paired, by the code the phone brings
//!   (`/?pair=CODE`), and keeps the phones' sessions from the kernel's log:
//!   only the SHA-256 of each session token is known to either. It has no
//!   launcher, so nothing from the network starts a decision, and it removes
//!   a phone left unused for longer than the global `phone_idle_days`.

use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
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
    /// is refused and starts nothing. The network mode never uses one.
    pub launcher: Option<Arc<dyn Launcher>>,
    /// The one settings file the pages may read and replace (D-111).
    /// Without one, `/api/settings` is not found.
    pub settings: Option<PathBuf>,
    /// The network mode (D-104, D-105): listen on the private network's
    /// address for paired phones, instead of on the loopback address.
    pub network: Option<Network>,
    /// The data folder, where the network mode's link is read from to pair
    /// a phone (`dashboard-network.json`). Without one, no phone is added.
    pub data: Option<PathBuf>,
    /// What tells the loopback server a pairing code's ten minutes are
    /// over; the system's clock when `None`.
    pub clock: Option<Arc<dyn Clock>>,
}

/// Where the network mode listens, the names it answers to, and its clock.
#[derive(Clone)]
pub struct Network {
    /// The private network's address and a port (0 for any free one).
    pub listen: SocketAddr,
    /// The names the address is reached by on the private network: a request
    /// for `NAME:PORT` is answered, as one for the address itself.
    pub hosts: Vec<String>,
    /// What tells how long a phone has gone unused.
    pub clock: Arc<dyn Clock>,
}

/// The time, in milliseconds since the Unix epoch. Read only when a request
/// or an event arrives: nothing waits on it (invariant 11).
pub trait Clock: Send + Sync + 'static {
    fn now_ms(&self) -> i64;
}

/// The system's clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
}

/// What a page may hand over to `byleave` (D-94): what is decided, and
/// nothing else. No note, no command, no path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handover {
    /// Answer a pending escalation with one of its options.
    Answer { escalation: String, answer: String },
    /// Release the kill switch.
    Release,
    /// Pair a phone (D-104): its name and the SHA-256 of the code the
    /// server made. `byleave` signs it; the code itself never leaves the
    /// server but in the answer to the page that asked.
    PairPhone { name: String, code_hash: String },
    /// Enrol a phone's offered key as a device (#142). `byleave` reads the
    /// key from the offer the network server keeps, shows its fingerprint,
    /// and signs the enrolment with this computer's device.
    EnrolPhone { name: String },
    /// Revoke the device of a phone just removed (#142).
    RevokeDevice { name: String },
}

/// Starts `byleave` for a hand-over. The real one is [`ByleaveLauncher`];
/// tests use a stand-in.
pub trait Launcher: Send + Sync + 'static {
    fn launch(&self, handover: &Handover) -> Result<(), String>;
}

/// The reason `byleave` gives the kernel for a release from the dashboard.
/// Fixed: nothing the page sends becomes text in the log through it.
pub const RELEASE_REASON: &str = "released from the dashboard";

/// The reason `byleave` gives the kernel for revoking the device of a phone
/// removed from the dashboard. Fixed, as [`RELEASE_REASON`] is.
pub const REVOKE_REASON: &str = "the phone was removed from the dashboard";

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
            Handover::PairPhone { name, code_hash } => vec![
                "pair-phone".into(),
                "--data".into(),
                self.data.clone().into(),
                name.into(),
                "--code-hash".into(),
                code_hash.into(),
            ],
            Handover::EnrolPhone { name } => vec![
                "device".into(),
                "enrol-phone".into(),
                "--data".into(),
                self.data.clone().into(),
                name.into(),
                "--from-dashboard".into(),
            ],
            Handover::RevokeDevice { name } => vec![
                "device".into(),
                "revoke".into(),
                "--data".into(),
                self.data.clone().into(),
                name.into(),
                "--reason".into(),
                REVOKE_REASON.into(),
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
    /// Where it listens: the loopback address, or the private network's in
    /// the network mode.
    pub addr: SocketAddr,
    /// The link to open, with the secret that works once; in the network
    /// mode, the address a phone's link starts with, by its first name.
    pub link: String,
    server: Arc<tiny_http::Server>,
    accept: Option<thread::JoinHandle<()>>,
}

impl Dashboard {
    /// Listen on the loopback address, or on the private network's in the
    /// network mode, and serve `kernel`'s reads.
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
        let bind = match &options.network {
            Some(n) => n.listen,
            None => SocketAddr::from((Ipv4Addr::LOCALHOST, options.port)),
        };
        let listener = listen(bind).map_err(|e| format!("listen on {bind}: {e}"))?;
        let server = tiny_http::Server::from_listener(listener, None)
            .map_err(|e| format!("listen on {bind}: {e}"))?;
        let addr = server
            .server_addr()
            .to_ip()
            .ok_or("the server has no IP address")?;
        let (link, once, hosts, phones, launcher) = match options.network {
            Some(n) => {
                let port = addr.port();
                let mut hosts = vec![format!("{addr}")];
                hosts.extend(n.hosts.iter().map(|h| format!("{h}:{port}")));
                let first = n
                    .hosts
                    .first()
                    .map_or(format!("{addr}"), |h| format!("{h}:{port}"));
                let offers = Offers::start(options.data.as_deref())?;
                let phones = Arc::new(PhoneSessions::new(n.clock, offers));
                // No launcher: nothing from the network starts a decision.
                (format!("http://{first}"), None, hosts, Some(phones), None)
            }
            None => {
                let once = secret();
                let link = format!("http://{addr}/?once={once}");
                (
                    link,
                    Some(once),
                    vec![format!("{addr}")],
                    None,
                    options.launcher,
                )
            }
        };
        let hub = Hub::start(kernel.clone(), phones.clone());
        let shared = Arc::new(Shared {
            kernel,
            hub,
            hosts,
            once: Mutex::new(once),
            session: Mutex::new(None),
            phones,
            pages: options.pages,
            launcher,
            data: options.data,
            clock: options.clock.unwrap_or_else(|| Arc::new(SystemClock)),
            codes: Mutex::new(Vec::new()),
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
    /// The `Host`s the server answers: `127.0.0.1:<port>`; in the network
    /// mode, the address and each of its names, with the port.
    hosts: Vec<String>,
    /// The link's secret, until it is used. Never in the network mode.
    once: Mutex<Option<String>>,
    /// The session token the link gave, once it has been used.
    session: Mutex<Option<String>>,
    /// The phones' sessions, in the network mode.
    phones: Option<Arc<PhoneSessions>>,
    pages: Option<PathBuf>,
    launcher: Option<Arc<dyn Launcher>>,
    /// The settings file (D-111), and the lock that keeps its reads and
    /// writes one at a time.
    settings: Option<PathBuf>,
    settings_lock: Mutex<()>,
    /// The data folder, for the network mode's link.
    data: Option<PathBuf>,
    clock: Arc<dyn Clock>,
    /// The pairing codes this server made, each with the phone's link and
    /// when it was made: kept ten minutes, for the QR code only.
    codes: Mutex<Vec<Code>>,
}

/// A pairing code this server made (D-104).
struct Code {
    code: String,
    link: String,
    made_at: i64,
}

/// How long a pairing code works: the kernel's own limit (D-104).
const CODE_MS: i64 = 10 * 60 * 1000;

/// The file the network mode writes its link into, in the data folder.
pub const NETWORK_LINK: &str = "dashboard-network.json";

/// The file the network mode keeps the phones' offered keys in, in the data
/// folder (#142): `{ name: { public_key, fingerprint } }`. The network
/// server alone writes it, and empties it at its start; the desktop's
/// server and `byleave device enrol-phone` read it. Its name is written
/// in `byleave` too.
pub const PHONE_KEYS: &str = "phone-keys.json";

/// The phones' offered keys, as the desktop's server or `byleave` reads
/// them: by phone name. No file, or one that does not parse, holds none.
fn read_offers(data: Option<&Path>) -> serde_json::Map<String, Value> {
    data.and_then(|d| std::fs::read_to_string(d.join(PHONE_KEYS)).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// The offers a network server keeps (#142), and the file it keeps them in.
struct Offers {
    file: Option<PathBuf>,
    keys: Mutex<serde_json::Map<String, Value>>,
}

impl Offers {
    /// No offer: the file, if any, is emptied.
    fn start(data: Option<&Path>) -> Result<Self, String> {
        let offers = Self {
            file: data.map(|d| d.join(PHONE_KEYS)),
            keys: Mutex::new(serde_json::Map::new()),
        };
        offers.save(&offers.keys.lock().unwrap())?;
        Ok(offers)
    }

    /// Write the file whole, through a file beside it, so a reader sees the
    /// old offers or the new, never part of them.
    fn save(&self, keys: &serde_json::Map<String, Value>) -> Result<(), String> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let next = file.with_extension("json.next");
        std::fs::write(&next, Value::Object(keys.clone()).to_string())
            .and_then(|()| std::fs::rename(&next, file))
            .map_err(|e| format!("write {}: {e}", file.display()))
    }

    /// `name` offers `public_key`, already checked: it replaces any offer
    /// before it.
    fn offer(&self, name: &str, public_key: String, fingerprint: String) -> Result<(), String> {
        let mut keys = self.keys.lock().unwrap();
        keys.insert(
            name.to_owned(),
            json!({ "public_key": public_key, "fingerprint": fingerprint }),
        );
        self.save(&keys)
    }

    /// `name`'s offer is dropped: the phone is removed, or its key enrolled.
    fn drop_offer(&self, name: &str) {
        let mut keys = self.keys.lock().unwrap();
        if keys.remove(name).is_some() {
            let _ = self.save(&keys);
        }
    }
}

/// SHA-256, in lowercase hex: how a session token is known (D-104).
fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The phones' sessions (network mode, D-104): by the SHA-256 of each
/// session token, the phone's name and when it was last used. Rebuilt from
/// the kernel's `phones` at each connection, and kept current from the
/// subscription; when it was last used is known only to this server, and
/// starts again with it.
struct PhoneSessions {
    clock: Arc<dyn Clock>,
    offers: Offers,
    idle_days: std::sync::atomic::AtomicU64,
    sessions: Mutex<HashMap<String, (String, i64)>>,
}

/// What a phone's token is.
enum Phone {
    /// A paired phone's: its name.
    Paired(String),
    /// A phone left unused too long: its name. It is removed.
    Idle(String),
    Unknown,
}

impl PhoneSessions {
    fn new(clock: Arc<dyn Clock>, offers: Offers) -> Self {
        Self {
            clock,
            offers,
            idle_days: std::sync::atomic::AtomicU64::new(30),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn now(&self) -> i64 {
        self.clock.now_ms()
    }

    fn idle_days(&self) -> u64 {
        self.idle_days.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn set_idle_days(&self, status: &Value) {
        if let Some(days) = status["phone_idle_days"].as_u64() {
            self.idle_days
                .store(days, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn too_long(&self, last: i64, now: i64) -> bool {
        now.saturating_sub(last) > (self.idle_days() as i64).saturating_mul(DAY_MS)
    }

    /// The kernel's `phones`: every claimed phone not removed is served. A
    /// session already known keeps when it was last used.
    fn load(&self, phones: &Value) {
        let now = self.now();
        let mut sessions = self.sessions.lock().unwrap();
        let old = std::mem::take(&mut *sessions);
        for p in phones.as_array().into_iter().flatten() {
            if let (Some(name), Some(hash)) = (p["name"].as_str(), p["session_hash"].as_str()) {
                let last = old.get(hash).map_or(now, |(_, last)| *last);
                sessions.insert(hash.to_owned(), (name.to_owned(), last));
            }
        }
    }

    fn claimed(&self, hash: &str, name: &str) {
        let now = self.now();
        self.sessions
            .lock()
            .unwrap()
            .entry(hash.to_owned())
            .or_insert_with(|| (name.to_owned(), now));
    }

    fn unpaired(&self, name: &str) {
        self.sessions.lock().unwrap().retain(|_, (n, _)| n != name);
    }

    /// The phone a token is, and its use now.
    fn use_token(&self, token: &str) -> Phone {
        let now = self.now();
        let hash = sha256_hex(token);
        let mut sessions = self.sessions.lock().unwrap();
        let Some((name, last)) = sessions.get(&hash).cloned() else {
            return Phone::Unknown;
        };
        if self.too_long(last, now) {
            sessions.remove(&hash);
            return Phone::Idle(name);
        }
        sessions.insert(hash, (name.clone(), now));
        Phone::Paired(name)
    }

    /// The phones left unused too long: taken out, to be removed.
    fn take_idle(&self) -> Vec<String> {
        let now = self.now();
        let mut sessions = self.sessions.lock().unwrap();
        let idle: Vec<String> = sessions
            .iter()
            .filter(|(_, (_, last))| self.too_long(*last, now))
            .map(|(h, _)| h.clone())
            .collect();
        idle.into_iter()
            .filter_map(|h| sessions.remove(&h).map(|(name, _)| name))
            .collect()
    }
}

/// Ask the kernel to remove phones left unused, each on a thread of its own:
/// the kernel logs `phone.unpaired`, which the subscription brings back.
fn remove_idle(kernel: &Arc<dyn Kernel>, hub: &Hub, phones: &PhoneSessions, names: Vec<String>) {
    let days = phones.idle_days();
    for name in names {
        hub.close_phone(&name);
        let kernel = kernel.clone();
        thread::spawn(move || {
            let _ = kernel.request(HumanRequest::UnpairPhone {
                name,
                reason: format!("unused for {days} days"),
            });
        });
    }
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
    /// Each open page's stream, and the phone it is, in the network mode.
    pages: Vec<(Option<String>, Sender<String>)>,
}

impl Hub {
    /// Start the thread that holds the subscription, and try the kernel once.
    fn start(kernel: Arc<dyn Kernel>, phones: Option<Arc<PhoneSessions>>) -> Arc<Self> {
        let (wake, woken) = channel();
        let hub = Arc::new(Self {
            inner: Mutex::new(HubInner::default()),
            wake: Mutex::new(wake),
        });
        let h = hub.clone();
        thread::spawn(move || h.run(&kernel, phones.as_deref(), woken));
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

    /// Open a page's stream: the state now, then every change. `phone` is
    /// the phone it is, in the network mode.
    fn add_page(&self, phone: Option<String>) -> Receiver<String> {
        let (tx, rx) = channel();
        let mut inner = self.inner.lock().unwrap();
        let _ = tx.send(state_frame(inner.connected, inner.reason.as_deref()));
        inner.pages.push((phone, tx));
        rx
    }

    fn broadcast(&self, frame: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner
            .pages
            .retain(|(_, p)| p.send(frame.to_owned()).is_ok());
    }

    /// End the streams of a phone that is removed.
    fn close_phone(&self, name: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner
            .pages
            .retain(|(phone, _)| phone.as_deref() != Some(name));
    }

    fn set(&self, connected: bool, reason: Option<String>) {
        let frame = state_frame(connected, reason.as_deref());
        let mut inner = self.inner.lock().unwrap();
        inner.connected = connected;
        inner.trying = false;
        inner.reason = reason;
        inner.pages.retain(|(_, p)| p.send(frame.clone()).is_ok());
    }

    /// In the network mode, an event of the log: a phone claimed or
    /// removed, the policy changed; then, the phones left unused.
    fn phone_event(&self, kernel: &Arc<dyn Kernel>, phones: &PhoneSessions, event: &Value) {
        let p = &event["payload"];
        match event["event_type"].as_str() {
            Some("phone.claimed") => {
                if let (Some(name), Some(hash)) = (p["name"].as_str(), p["session_hash"].as_str()) {
                    phones.claimed(hash, name);
                }
            }
            Some("phone.unpaired") => {
                if let Some(name) = p["name"].as_str() {
                    phones.unpaired(name);
                    phones.offers.drop_offer(name);
                    self.close_phone(name);
                }
            }
            // A phone's key enrolled: its offer is done with (#142).
            Some("device.enrolled") => {
                if let Some(name) = p["name"].as_str() {
                    phones.offers.drop_offer(name);
                }
            }
            Some("policy.changed") => {
                if let Ok(HumanResponse::Ok { result }) = kernel.request(HumanRequest::Status) {
                    phones.set_idle_days(&result);
                }
            }
            _ => {}
        }
        remove_idle(kernel, self, phones, phones.take_idle());
    }

    /// Wait to be asked, then subscribe after the last event the status
    /// names, until the kernel stops. Nothing here runs on a timer.
    fn run(&self, kernel: &Arc<dyn Kernel>, phones: Option<&PhoneSessions>, woken: Receiver<()>) {
        while woken.recv().is_ok() {
            let last_seq = match kernel.request(HumanRequest::Status) {
                Ok(HumanResponse::Ok { result }) => {
                    if let Some(phones) = phones {
                        phones.set_idle_days(&result);
                        match kernel.request(HumanRequest::Phones) {
                            Ok(HumanResponse::Ok { result }) => phones.load(&result),
                            Ok(HumanResponse::Error { message }) => {
                                self.set(false, Some(message));
                                continue;
                            }
                            Ok(HumanResponse::Event { .. }) => {
                                self.set(
                                    false,
                                    Some("the kernel sent an event for `phones`".into()),
                                );
                                continue;
                            }
                            Err(e) => {
                                self.set(false, Some(e));
                                continue;
                            }
                        }
                    }
                    result["last_seq"].as_u64().unwrap_or(0)
                }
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
                if let Some(phones) = phones {
                    self.phone_event(kernel, phones, &event);
                }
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

/// How long the server waits for a connection's next bytes while it reads a
/// request (#126). A connection that sends nothing, an idle one kept alive
/// after a request, or one that opens with something other than HTTP (a
/// browser trying HTTPS first sends a TLS handshake, with no line end for the
/// server to wait for) is answered `408` or closed after this, so the browser
/// fails at once instead of waiting, and no worker thread is held. A read
/// that waits less than this each time is not cut off: the limit is per read,
/// not on the whole request.
const READ_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The listening socket, with [`READ_LIMIT`] as its receive timeout, which
/// every socket it accepts inherits (on Windows and on Linux). tiny_http reads
/// a request until its line ends, with no limit of its own, and turns a read
/// that times out into its `408`.
fn listen(bind: SocketAddr) -> std::io::Result<std::net::TcpListener> {
    let listener = std::net::TcpListener::bind(bind)?;
    receive_timeout(&listener, READ_LIMIT)?;
    Ok(listener)
}

#[cfg(windows)]
fn receive_timeout(
    listener: &std::net::TcpListener,
    limit: std::time::Duration,
) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{SO_RCVTIMEO, SOCKET, SOL_SOCKET, setsockopt};
    let ms = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX);
    let socket = SOCKET(listener.as_raw_socket() as usize);
    // SAFETY: the socket is the listener's own and open for this call; the
    // value is a DWORD of milliseconds, as SO_RCVTIMEO takes on Windows.
    let r = unsafe { setsockopt(socket, SOL_SOCKET, SO_RCVTIMEO, Some(&ms.to_ne_bytes())) };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn receive_timeout(
    listener: &std::net::TcpListener,
    limit: std::time::Duration,
) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let tv = libc::timeval {
        tv_sec: libc::time_t::try_from(limit.as_secs()).unwrap_or(libc::time_t::MAX),
        tv_usec: libc::suseconds_t::from(limit.subsec_micros()),
    };
    // SAFETY: the descriptor is the listener's own and open for this call;
    // the value is a timeval of the size given, as SO_RCVTIMEO takes.
    let r = unsafe {
        libc::setsockopt(
            listener.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&raw const tv).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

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
    let ours = |host: &str| shared.hosts.iter().any(|h| h == host);
    if !header_value(request, "Host").is_some_and(ours) {
        return Some("this is not the dashboard's address");
    }
    if let Some(origin) = header_value(request, "Origin")
        && !origin.strip_prefix("http://").is_some_and(ours)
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

/// Who asks, once the request is let in.
enum Caller {
    /// The browser that opened `byleave`'s link, on this computer.
    Desktop,
    /// A paired phone, in the network mode: its name.
    Phone(String),
}

/// The caller a request comes from, or the answer that refuses it. In the
/// network mode a phone's use of its session is noted, and a phone left
/// unused too long is refused and removed.
fn caller(shared: &Shared, request: &tiny_http::Request) -> Result<Caller, Answer> {
    let Some(phones) = &shared.phones else {
        return if signed_in(shared, request) {
            Ok(Caller::Desktop)
        } else {
            Err(refuse(
                401,
                "no session: open the dashboard from `byleave dashboard`",
            ))
        };
    };
    let found = match bearer(request) {
        Some(token) => phones.use_token(token),
        None => Phone::Unknown,
    };
    let mut idle = phones.take_idle();
    let answer = match found {
        Phone::Paired(name) => Ok(Caller::Phone(name)),
        Phone::Idle(name) => {
            idle.push(name);
            Err(refuse(401, "this phone is no longer paired"))
        }
        Phone::Unknown => Err(refuse(401, "this phone is not paired")),
    };
    remove_idle(&shared.kernel, &shared.hub, phones, idle);
    answer
}

/// A phone's link (network mode, D-104): the kernel takes its code once,
/// with the SHA-256 of a new session token, and the page is sent to `/`
/// with the token in the fragment, as the desktop's is.
fn claim_link(shared: &Shared, phones: &PhoneSessions, url: &str) -> Answer {
    let code = query(url, "pair").unwrap_or_default();
    let session = secret();
    let hash = sha256_hex(&session);
    let claimed = shared.kernel.request(HumanRequest::ClaimPhone {
        code,
        session_hash: hash.clone(),
    });
    match claimed {
        Ok(HumanResponse::Ok { result }) => {
            let name = result["claimed"].as_str().unwrap_or_default();
            phones.claimed(&hash, name);
            let mut r = answer(303, "text/plain; charset=utf-8", Vec::new());
            r.add_header(header("Location", &format!("/#session={session}")));
            r
        }
        Ok(HumanResponse::Error { message }) => refuse(403, &message),
        Ok(HumanResponse::Event { .. }) => refuse(502, "the kernel sent an event for a claim"),
        Err(e) => {
            shared.hub.ask();
            json_answer(503, &json!({ "error": e, "connected": false }))
        }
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
        } else if let (Some(phones), true) = (&shared.phones, path == "/" && url.contains("pair="))
        {
            claim_link(shared, phones, &url)
        } else if path == "/" && url.contains("once=") {
            open_link(shared, &url)
        } else {
            page(shared, &path)
        };
        let _ = request.respond(reply);
        return;
    }
    // A pairing's QR code (desktop only): the code is its own key. It is a
    // secret only the page that asked was given, and the picture shows
    // nothing but the link that holds it; an `<img>` sends no session.
    if shared.phones.is_none() && path == "/api/phones/qr" {
        let reply = if method == tiny_http::Method::Get {
            phone_qr(shared, &url)
        } else {
            refuse(405, "not with that method")
        };
        let _ = request.respond(reply);
        return;
    }
    let caller = match caller(shared, &request) {
        Ok(c) => c,
        Err(refused) => {
            let _ = request.respond(refused);
            return;
        }
    };
    use tiny_http::Method::{Get, Post, Put};
    let desktop = matches!(caller, Caller::Desktop);
    let reply = match (&method, path.as_str()) {
        (_, "/api/settings") if shared.settings.is_none() => refuse(404, "no such route"),
        (Get, "/api/settings") => read_settings(shared, shared.settings.as_deref().unwrap()),
        (Put, "/api/settings") => {
            write_settings(shared, shared.settings.as_deref().unwrap(), &mut request)
        }
        (Get, "/api/events") => return stream(shared, request, &caller),
        (Get, "/api/me") => json_answer(
            200,
            &match &caller {
                Caller::Desktop => json!({ "decisions": true }),
                Caller::Phone(name) => json!({
                    "decisions": false,
                    "phone": name,
                    "enrolled": enrolled_devices(shared).contains(name),
                }),
            },
        ),
        // A phone offers its signing key (#142); offering is the phone's.
        (Post, "/api/phone/key") => match (&caller, &shared.phones) {
            (Caller::Phone(name), Some(phones)) => match body(&mut request) {
                Ok(b) => offer_key(&phones.offers, name, &b),
                Err(a) => a,
            },
            _ => refuse(403, "offering a signing key is the phone's"),
        },
        // The phones, on the desktop only (D-104).
        (Get, "/api/phones") if desktop => phones_list(shared),
        // The devices, read only: for the Phones view's "Enrol this
        // computer first" (#142), and the phone's "Revoke a device" (#143).
        (Get, "/api/devices") => read(shared, HumanRequest::Devices),
        // The two relays of signed operations (D-124): the server carries
        // a phone's prepare and its signature, and decides nothing.
        (Post, "/api/sign/prepare") => relay(shared, &caller, &mut request, true),
        (Post, "/api/sign/send") => relay(shared, &caller, &mut request, false),
        (Post, "/api/phones/add") if desktop => match body(&mut request) {
            Ok(b) => add_phone(shared, &b),
            Err(a) => a,
        },
        (Post, "/api/phones/remove") if desktop => match body(&mut request) {
            Ok(b) => remove_phone(shared, &b),
            Err(a) => a,
        },
        (Post, "/api/phones/enrol") if desktop => match body(&mut request) {
            Ok(b) => enrol_phone(shared, &b),
            Err(a) => a,
        },
        (
            _,
            "/api/phones" | "/api/phones/add" | "/api/phones/remove" | "/api/phones/enrol"
            | "/api/devices",
        ) if desktop => refuse(405, "not with that method"),
        // Nothing from the network starts a decision (D-105): refused
        // before the body is read, whatever it holds.
        (Post, "/api/handover") if matches!(caller, Caller::Phone(_)) => refuse(
            403,
            "a decision is made on the desktop: a phone shows it, and does not make it (D-92)",
        ),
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
            "/api/events" | "/api/me" | "/api/reconnect" | "/api/status" | "/api/tree"
            | "/api/result" | "/api/trace" | "/api/search" | "/api/goals" | "/api/cancel"
            | "/api/kill" | "/api/handover" | "/api/say" | "/api/replay-runs" | "/api/replay-run"
            | "/api/settings" | "/api/phone/key" | "/api/devices" | "/api/sign/prepare"
            | "/api/sign/send",
        ) => refuse(405, "not with that method"),
        _ => refuse(404, "no such route"),
    };
    let _ = request.respond(reply);
}

/// The reason the kernel logs for a phone removed from the desktop. Fixed:
/// nothing the page sends becomes text in the log through it.
pub const REMOVE_REASON: &str = "removed from the dashboard";

/// The kernel's phones, for the desktop's list: no session's hash.
fn phones_list(shared: &Shared) -> Answer {
    match phones_now(shared) {
        Ok(mut phones) => {
            // Each phone's offered key, which the network server keeps, and
            // whether a device of its name is enrolled (#142).
            let offers = read_offers(shared.data.as_deref());
            let enrolled = enrolled_devices(shared);
            for p in phones.as_array_mut().into_iter().flatten() {
                if let Some(p) = p.as_object_mut() {
                    p.remove("session_hash");
                    let name = p.get("name").and_then(Value::as_str).unwrap_or_default();
                    let removed = p.get("removed") == Some(&Value::Bool(true));
                    let offer = match offers.get(name) {
                        Some(o) if !removed => o.clone(),
                        _ => Value::Null,
                    };
                    let on = !removed && enrolled.iter().any(|d| d == name);
                    p.insert("offer".into(), offer);
                    p.insert("enrolled".into(), Value::Bool(on));
                }
            }
            json_answer(200, &phones)
        }
        Err(a) => a,
    }
}

/// The names of the devices enrolled and not revoked, from the kernel's
/// `devices`. A read that fails, or gives no list, gives none.
fn enrolled_devices(shared: &Shared) -> Vec<String> {
    match shared.kernel.request(HumanRequest::Devices) {
        Ok(HumanResponse::Ok { result }) => result
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| d["revoked"].is_null())
            .filter_map(|d| d["name"].as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// A phone's offer of its signing key (#142): a DER RSA
/// `SubjectPublicKeyInfo` of at least 2048 bits, in hex, as the kernel
/// takes a device's. It replaces the phone's offer before it.
fn offer_key(offers: &Offers, name: &str, body: &Value) -> Answer {
    let key = match fields(body, &["public_key"], &["public_key"]) {
        Ok(f) => f.get("public_key").trim().to_ascii_lowercase(),
        Err(why) => return refuse(400, &why),
    };
    if let Err(why) = by_your_leave::signing::public_key(&key) {
        return refuse(400, &why);
    }
    let fingerprint = match by_your_leave::signing::short_fingerprint(&key) {
        Ok(f) => f,
        Err(why) => return refuse(400, &why),
    };
    match offers.offer(name, key, fingerprint.clone()) {
        Ok(()) => json_answer(200, &json!({ "fingerprint": fingerprint })),
        Err(e) => refuse(500, &e),
    }
}

/// "Enrol…" for a phone (#142): handed over to `byleave device
/// enrol-phone`, which reads the offered key itself and signs with this
/// computer's device. The server enrols nothing (D-94).
fn enrol_phone(shared: &Shared, body: &Value) -> Answer {
    let name = match fields(body, &["name"], &["name"]) {
        Ok(f) => f.get("name"),
        Err(why) => return refuse(400, &why),
    };
    if enrolled_devices(shared).is_empty() {
        return refuse(
            409,
            "enrol this computer first (`byleave device enrol`): a phone is enrolled with the \
             signature of a device already enrolled",
        );
    }
    if !read_offers(shared.data.as_deref()).contains_key(&name) {
        return refuse(400, "that phone offers no key");
    }
    let Some(launcher) = &shared.launcher else {
        return refuse(501, "this server has no `byleave` to hand an enrolment to");
    };
    match launcher.launch(&Handover::EnrolPhone { name: name.clone() }) {
        Ok(()) => json_answer(202, &json!({ "enrolling": name })),
        Err(e) => refuse(500, &e),
    }
}

/// Remove a phone: unpaired at once, as before; then, if a device of its
/// name is enrolled, its revocation handed over to `byleave` (#142), which
/// signs it.
fn remove_phone(shared: &Shared, body: &Value) -> Answer {
    let name = match fields(body, &["name"], &["name"]) {
        Ok(f) => f.get("name"),
        Err(why) => return refuse(400, &why),
    };
    let answer = ask_kernel(
        shared,
        HumanRequest::UnpairPhone {
            name: name.clone(),
            reason: REMOVE_REASON.into(),
        },
    );
    if answer.status_code().0 >= 300 || !enrolled_devices(shared).contains(&name) {
        return answer;
    }
    let Some(launcher) = &shared.launcher else {
        return answer;
    };
    match launcher.launch(&Handover::RevokeDevice { name }) {
        Ok(()) => answer,
        Err(e) => refuse(
            500,
            &format!("the phone is removed, but its device's revocation was not handed over: {e}"),
        ),
    }
}

/// The kernel's `phones`, or the answer that says why not.
fn phones_now(shared: &Shared) -> Result<Value, Answer> {
    match shared.kernel.request(HumanRequest::Phones) {
        Ok(HumanResponse::Ok { result }) => Ok(result),
        Ok(HumanResponse::Error { message }) => Err(refuse(400, &message)),
        Ok(HumanResponse::Event { .. }) => Err(refuse(502, "the kernel sent an event for a read")),
        Err(e) => {
            shared.hub.ask();
            Err(json_answer(503, &json!({ "error": e, "connected": false })))
        }
    }
}

/// A phone's name, checked as the kernel checks it (D-104): 1 to 40
/// characters, not blank. One that starts with `-` would reach `byleave`
/// as a flag, and is refused too.
fn phone_name(body: &Value) -> Result<String, String> {
    let name = fields(body, &["name"], &["name"])?.get("name");
    if name.trim().is_empty() {
        return Err("a phone's name is not blank".into());
    }
    if name.chars().count() > 40 {
        return Err("a phone's name is at most 40 characters".into());
    }
    if name.starts_with('-') {
        return Err("a phone's name does not start with `-`".into());
    }
    Ok(name)
}

/// The network dashboard's link, as it wrote it at its start.
fn network_link(shared: &Shared) -> Option<String> {
    let text = std::fs::read_to_string(shared.data.as_ref()?.join(NETWORK_LINK)).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let link = v["link"].as_str()?.trim_end_matches('/');
    (link.starts_with("http://") && !link.contains(['?', '#'])).then(|| link.to_owned())
}

/// "Add a phone" (D-104): the server makes a code and hands its hash to
/// `byleave pair-phone`, which signs the pairing. The page gets the code,
/// and the link a phone opens, only in this answer.
fn add_phone(shared: &Shared, body: &Value) -> Answer {
    let name = match phone_name(body) {
        Ok(n) => n,
        Err(why) => return refuse(400, &why),
    };
    let Some(link) = network_link(shared) else {
        return refuse(
            409,
            "the network dashboard is not running: start it, then add the phone",
        );
    };
    let Some(launcher) = &shared.launcher else {
        return refuse(501, "this server has no `byleave` to hand a pairing to");
    };
    let phones = match phones_now(shared) {
        Ok(p) => p,
        Err(a) => return a,
    };
    let taken =
        phones.as_array().into_iter().flatten().any(|p| {
            p["name"].as_str() == Some(name.as_str()) && p["removed"].as_bool() != Some(true)
        });
    if taken {
        return refuse(409, "a phone of that name is paired; remove it first");
    }
    let code = secret();
    let wanted = Handover::PairPhone {
        name,
        code_hash: sha256_hex(&code),
    };
    if let Err(e) = launcher.launch(&wanted) {
        return refuse(500, &e);
    }
    let link = format!("{link}/?pair={code}");
    let now = shared.clock.now_ms();
    let mut codes = shared.codes.lock().unwrap();
    codes.retain(|c| now - c.made_at <= CODE_MS);
    codes.push(Code {
        code: code.clone(),
        link: link.clone(),
        made_at: now,
    });
    json_answer(202, &json!({ "code": code, "link": link }))
}

/// The QR code of a phone's link, for a code this server made in the last
/// ten minutes.
fn phone_qr(shared: &Shared, url: &str) -> Answer {
    let given = query(url, "code").unwrap_or_default();
    let now = shared.clock.now_ms();
    let link = {
        let mut codes = shared.codes.lock().unwrap();
        codes.retain(|c| now - c.made_at <= CODE_MS);
        codes
            .iter()
            .find(|c| !given.is_empty() && same_secret(&c.code, &given))
            .map(|c| c.link.clone())
    };
    let Some(link) = link else {
        return refuse(404, "no code of this server's waits for a phone");
    };
    match qrcode::QrCode::new(link.as_bytes()) {
        Ok(qr) => {
            let svg = qr
                .render::<qrcode::render::svg::Color>()
                .min_dimensions(240, 240)
                .build();
            answer(200, "image/svg+xml", svg.into_bytes())
        }
        Err(e) => refuse(500, &format!("draw the QR code: {e}")),
    }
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
        // A pairing is handed over by "Add a phone", an enrolment by
        // "Enrol…" and a revocation by a removal, never from this body.
        Handover::PairPhone { .. }
        | Handover::EnrolPhone { .. }
        | Handover::RevokeDevice { .. } => {
            return refuse(400, WHAT);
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
    pass_on(shared, request)
}

/// Pass the kernel's answer to a request on: its result, or its refusal.
fn pass_on(shared: &Shared, request: HumanRequest) -> Answer {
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
            | HumanRequest::Phones
            | HumanRequest::UnpairPhone { .. }
            | HumanRequest::Devices
    )
}

/// What the server carries for a phone whose device is enrolled (D-124):
/// the preparing of an answer, a release of the kill switch or a
/// revocation, and a signature. The server builds no statement and chooses
/// no answer: the phone's request is passed on, and the kernel checks the
/// signature.
pub fn may_relay(request: &HumanRequest) -> bool {
    match request {
        HumanRequest::Prepare { request, .. } => matches!(
            **request,
            HumanRequest::Answer { .. }
                | HumanRequest::ReleaseKillSwitch { .. }
                | HumanRequest::RevokeDevice { .. }
        ),
        HumanRequest::Signed { .. } => true,
        _ => false,
    }
}

/// The `op`s a phone may prepare (D-124), as the human channel names them.
const SIGNED_FROM_A_PHONE: &[&str] = &["answer", "release_kill_switch", "revoke_device"];

/// The request in a prepare's body, `{ "request": … }` and nothing more:
/// 403 for an `op` a phone may not prepare, whatever else it holds; 400
/// for a body or a request that is not whole.
fn sign_request(body: &Value) -> Result<HumanRequest, (u16, String)> {
    const WHAT: &str = "a prepare is `{\"request\": …}`, the request as the human channel \
                        carries it, and nothing else";
    let map = body.as_object().cloned().unwrap_or_default();
    let request = match map.get("request") {
        Some(r) if map.len() == 1 && r.is_object() => r,
        _ => return Err((400, WHAT.into())),
    };
    let Some(op) = request["op"].as_str() else {
        return Err((400, format!("the request names its `op`: {WHAT}")));
    };
    if !SIGNED_FROM_A_PHONE.contains(&op) {
        return Err((
            403,
            format!(
                "a phone prepares an answer, a release of the kill switch or a revocation, \
                 not `{op}` (D-124)"
            ),
        ));
    }
    serde_json::from_value(request.clone()).map_err(|e| (400, format!("the request: {e}")))
}

/// One of the two relays (D-124): for a phone whose device is enrolled and
/// not revoked, the kernel's devices as they are now.
fn relay(
    shared: &Shared,
    caller: &Caller,
    request: &mut tiny_http::Request,
    prepare: bool,
) -> Answer {
    let Caller::Phone(name) = caller else {
        return refuse(
            403,
            "the desktop signs through `byleave`, which prepares and signs itself (D-94)",
        );
    };
    if !enrolled_devices(shared).contains(name) {
        return refuse(
            403,
            "this phone is not an enrolled device: enrol its key on the desktop first",
        );
    }
    let b = match body(request) {
        Ok(b) => b,
        Err(a) => return a,
    };
    let wanted = if prepare {
        sign_request(&b).map(|r| HumanRequest::Prepare {
            request: Box::new(r),
            device: name.clone(),
        })
    } else {
        match fields(&b, &["challenge", "signature"], &["challenge", "signature"]) {
            Ok(f) => Ok(HumanRequest::Signed {
                challenge: f.get("challenge"),
                signature: f.get("signature"),
            }),
            Err(why) => Err((400, why)),
        }
    };
    match wanted {
        Ok(r) => {
            debug_assert!(may_relay(&r));
            pass_on(shared, r)
        }
        Err((status, why)) => refuse(status, &why),
    }
}

/// Every this long with nothing else to send, a stream gets a comment
/// frame, so the phone app can tell a dead connection (#141).
const KEEPALIVE: std::time::Duration = std::time::Duration::from_secs(25);

/// A stream's next frame: the next change, a keepalive when none comes
/// within `every`, or none once the page is dropped.
fn next_frame(changes: &Receiver<String>, every: std::time::Duration) -> Option<String> {
    match changes.recv_timeout(every) {
        Ok(frame) => Some(frame),
        Err(RecvTimeoutError::Timeout) => Some(": keepalive\n\n".to_owned()),
        Err(RecvTimeoutError::Disconnected) => None,
    }
}

/// A page's stream of changes: kept open, one flush per change. The page
/// being loaded asks the server to try the kernel, if it is not connected.
/// A phone's stream is sent in chunks, so that it can be ended when the
/// phone is removed: the server cannot close the connection it came on.
fn stream(shared: &Shared, request: tiny_http::Request, caller: &Caller) {
    let phone = match caller {
        Caller::Phone(name) => Some(name.clone()),
        Caller::Desktop => None,
    };
    let chunked = phone.is_some();
    let changes = shared.hub.add_page(phone);
    shared.hub.ask();
    let mut w = request.into_writer();
    let mut head = String::from("HTTP/1.1 200 OK\r\n");
    for h in common_headers() {
        head.push_str(&format!("{}: {}\r\n", h.field, h.value));
    }
    head.push_str("Content-Type: text/event-stream; charset=utf-8\r\n");
    head.push_str(if chunked {
        "Transfer-Encoding: chunked\r\n\r\n"
    } else {
        "Connection: close\r\n\r\n"
    });
    let _ = (|| -> std::io::Result<()> {
        w.write_all(head.as_bytes())?;
        w.flush()?;
        while let Some(frame) = next_frame(&changes, KEEPALIVE) {
            if chunked {
                write!(w, "{:x}\r\n{frame}\r\n", frame.len())?;
            } else {
                w.write_all(frame.as_bytes())?;
            }
            w.flush()?;
        }
        if chunked {
            // The phone was removed: the stream ends here.
            w.write_all(b"0\r\n\r\n")?;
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
    // The design file the phone app is named and coloured by (D-123, #140).
    ("design.json", include_str!("../pages/design.json")),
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

/// A built-in page's file, by its name.
fn built_in(name: &str) -> Option<Vec<u8>> {
    BUILT_IN
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, text)| text.as_bytes().to_vec())
}

/// Files a folder of pages may leave out, the built-in one standing in:
/// the design file (#140), so a distribution that has none still names and
/// colours the phone app.
const DEFAULTED: &[&str] = &["design.json"];

fn page(shared: &Shared, path: &str) -> Answer {
    let Some(file) = page_file(path) else {
        return refuse(404, "no such page");
    };
    let name = file.to_string_lossy().replace('\\', "/");
    let body = match &shared.pages {
        Some(dir) => std::fs::read(dir.join(&file)).ok().or_else(|| {
            DEFAULTED
                .contains(&name.as_str())
                .then(|| built_in(&name))
                .flatten()
        }),
        None => built_in(&name),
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

    /// #143: a phone may have prepared an answer, a release of the kill
    /// switch or a revocation, and send a signature; nothing else.
    #[test]
    fn only_the_three_signed_kinds_and_a_signature_are_relayed() {
        let answer = HumanRequest::Answer {
            escalation: "e".into(),
            answer: "approve".into(),
            note: None,
        };
        let prepare = |r: HumanRequest| HumanRequest::Prepare {
            request: Box::new(r),
            device: "pixel".into(),
        };
        assert!(may_relay(&prepare(answer.clone())));
        assert!(may_relay(&prepare(HumanRequest::ReleaseKillSwitch {
            reason: "r".into()
        })));
        assert!(may_relay(&prepare(HumanRequest::RevokeDevice {
            name: "d".into(),
            reason: "r".into()
        })));
        assert!(may_relay(&HumanRequest::Signed {
            challenge: "c".into(),
            signature: "00".into()
        }));
        assert!(!may_relay(&answer), "an answer is only prepared");
        assert!(!may_relay(&prepare(HumanRequest::Undo {
            action: "a".into()
        })));
        assert!(!may_relay(&prepare(HumanRequest::Status)));
        assert!(!may_relay(&HumanRequest::Status));
    }

    /// #143: the body of a prepare is `{ request }` and nothing more; an
    /// `op` the phone may not prepare is 403 whatever else it holds, and a
    /// request that is not whole is 400.
    #[test]
    fn a_prepare_body_is_a_request_the_phone_may_prepare() {
        let ok = sign_request(&json!({ "request": {
            "op": "answer", "escalation": "e", "answer": "approve" } }));
        assert_eq!(
            ok,
            Ok(HumanRequest::Answer {
                escalation: "e".into(),
                answer: "approve".into(),
                note: None
            })
        );
        let status = |b: Value| sign_request(&b).map_err(|(s, _)| s);
        assert_eq!(status(json!({ "request": { "op": "undo" } })), Err(403));
        assert_eq!(status(json!({ "request": { "op": "prepare" } })), Err(403));
        assert_eq!(status(json!({ "request": { "op": "answer" } })), Err(400));
        assert_eq!(
            status(json!({ "request": { "answer": "approve" } })),
            Err(400)
        );
        assert_eq!(status(json!({ "request": "answer" })), Err(400));
        assert_eq!(status(json!({})), Err(400));
        assert_eq!(
            status(
                json!({ "request": { "op": "release_kill_switch", "reason": "r" },
                           "device": "desktop" })
            ),
            Err(400),
            "the phone does not choose its device"
        );
    }

    /// #140: the built-in design file is version 1, named "By Your
    /// Leave", with all seven colours as `#rrggbb`, so the generic app has
    /// a whole theme even with no distribution's file.
    #[test]
    fn the_built_in_design_file_names_every_colour() {
        let text = built_in("design.json").expect("a built-in design.json");
        let v: Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["name"], "By Your Leave");
        for c in [
            "background",
            "surface",
            "text",
            "muted",
            "accent",
            "on_accent",
            "danger",
        ] {
            let colour = v["colors"][c].as_str().unwrap_or_default();
            assert!(
                colour.len() == 7
                    && colour.starts_with('#')
                    && colour[1..].bytes().all(|b| b.is_ascii_hexdigit()),
                "{c}: {colour:?}"
            );
        }
    }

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

    struct At(std::sync::atomic::AtomicI64);

    impl Clock for At {
        fn now_ms(&self) -> i64 {
            self.0.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// The network server's offers file: emptied at its start, written
    /// whole at each change, and read back as the desktop's server reads it.
    #[test]
    fn offers_are_kept_in_their_file_and_emptied_at_a_start() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(PHONE_KEYS),
            r#"{"old":{"public_key":"00"}}"#,
        )
        .unwrap();
        let offers = Offers::start(Some(dir.path())).unwrap();
        assert!(
            read_offers(Some(dir.path())).is_empty(),
            "emptied at the start"
        );
        offers.offer("pixel", "aa".into(), "f1".into()).unwrap();
        offers.offer("tablet", "bb".into(), "f2".into()).unwrap();
        offers.offer("pixel", "cc".into(), "f3".into()).unwrap();
        let read = read_offers(Some(dir.path()));
        assert_eq!(
            read["pixel"],
            json!({ "public_key": "cc", "fingerprint": "f3" })
        );
        assert_eq!(read["tablet"]["public_key"], json!("bb"));
        offers.drop_offer("pixel");
        offers.drop_offer("nobody");
        let read = read_offers(Some(dir.path()));
        assert!(!read.contains_key("pixel"));
        assert!(read.contains_key("tablet"));
        assert!(!dir.path().join("phone-keys.json.next").exists());
    }

    fn sessions(days: u64) -> (Arc<At>, PhoneSessions) {
        let clock = Arc::new(At(std::sync::atomic::AtomicI64::new(1_000)));
        let s = PhoneSessions::new(clock.clone(), Offers::start(None).unwrap());
        s.set_idle_days(&json!({ "phone_idle_days": days }));
        (clock, s)
    }

    fn at(clock: &At, ms: i64) {
        clock.0.store(ms, std::sync::atomic::Ordering::SeqCst);
    }

    #[test]
    fn a_session_is_known_by_its_hash_only() {
        let (_, s) = sessions(30);
        s.claimed(&sha256_hex("token"), "pixel");
        assert!(matches!(s.use_token("token"), Phone::Paired(n) if n == "pixel"));
        assert!(matches!(s.use_token(&sha256_hex("token")), Phone::Unknown));
        s.unpaired("pixel");
        assert!(matches!(s.use_token("token"), Phone::Unknown));
    }

    #[test]
    fn a_phone_is_idle_only_past_the_whole_limit() {
        let (clock, s) = sessions(2);
        s.claimed(&sha256_hex("a"), "pixel");
        at(&clock, 1_000 + 2 * DAY_MS);
        assert!(s.take_idle().is_empty());
        at(&clock, 1_000 + 2 * DAY_MS + 1);
        assert_eq!(s.take_idle(), vec!["pixel".to_owned()]);
        assert!(matches!(s.use_token("a"), Phone::Unknown));
    }

    #[test]
    fn a_use_starts_the_idle_time_again() {
        let (clock, s) = sessions(2);
        s.claimed(&sha256_hex("a"), "pixel");
        at(&clock, 1_000 + DAY_MS);
        assert!(matches!(s.use_token("a"), Phone::Paired(_)));
        at(&clock, 1_000 + 3 * DAY_MS);
        assert!(matches!(s.use_token("a"), Phone::Paired(_)));
        at(&clock, 1_000 + 5 * DAY_MS + 1);
        assert!(matches!(s.use_token("a"), Phone::Idle(n) if n == "pixel"));
    }

    #[test]
    fn loading_the_kernel_s_phones_keeps_a_known_session_s_last_use() {
        let (clock, s) = sessions(2);
        s.claimed(&sha256_hex("a"), "pixel");
        at(&clock, 1_000 + DAY_MS);
        s.load(&json!([
            { "name": "pixel", "session_hash": sha256_hex("a") },
            { "name": "tablet", "session_hash": sha256_hex("b") },
            { "name": "waiting", "session_hash": null },
        ]));
        at(&clock, 1_000 + 2 * DAY_MS + 1);
        assert_eq!(s.take_idle(), vec!["pixel".to_owned()]);
        assert!(matches!(s.use_token("b"), Phone::Paired(n) if n == "tablet"));
    }

    #[test]
    fn a_phone_s_name_is_checked_as_the_kernel_checks_it() {
        let name = |n: &str| phone_name(&json!({ "name": n }));
        assert_eq!(name("pixel 9").unwrap(), "pixel 9");
        assert!(name(&"é".repeat(40)).is_ok());
        for bad in ["", "  ", "-x", "--window"] {
            assert!(name(bad).is_err(), "{bad:?}");
        }
        assert!(name(&"x".repeat(41)).is_err());
        assert!(phone_name(&json!({ "name": "a", "code": "c" })).is_err());
    }

    fn shared_with_data(data: &Path) -> Shared {
        let kernel: Arc<dyn Kernel> = Arc::new(PipeKernel {
            data: data.to_owned(),
        });
        let (wake, _) = channel();
        Shared {
            hub: Arc::new(Hub {
                inner: Mutex::new(HubInner::default()),
                wake: Mutex::new(wake),
            }),
            kernel,
            hosts: Vec::new(),
            once: Mutex::new(None),
            session: Mutex::new(None),
            phones: None,
            pages: None,
            launcher: None,
            data: Some(data.to_owned()),
            clock: Arc::new(SystemClock),
            codes: Mutex::new(Vec::new()),
            settings: None,
            settings_lock: Mutex::new(()),
        }
    }

    #[test]
    fn the_network_link_is_a_plain_http_address() {
        let dir = std::env::temp_dir().join(format!("byl-link-{}", secret()));
        std::fs::create_dir_all(&dir).unwrap();
        let shared = shared_with_data(&dir);
        assert_eq!(network_link(&shared), None, "no file");
        let write = |v: Value| std::fs::write(dir.join(NETWORK_LINK), v.to_string()).unwrap();
        write(json!({ "link": "http://desk.mesh:8123/" }));
        assert_eq!(
            network_link(&shared).as_deref(),
            Some("http://desk.mesh:8123")
        );
        for bad in [
            json!({ "link": "javascript:alert(1)" }),
            json!({ "link": "http://desk/?pair=x" }),
            json!({ "other": 1 }),
        ] {
            write(bad.clone());
            assert_eq!(network_link(&shared), None, "{bad}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn secrets_are_compared_whole() {
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "ab"));
    }

    /// #141: a stream with nothing to send gets a keepalive comment frame
    /// once the interval passes, so either side can tell a dead connection.
    #[test]
    fn a_quiet_stream_gets_a_keepalive() {
        let (tx, rx) = channel::<String>();
        let frame = next_frame(&rx, std::time::Duration::from_millis(20));
        assert_eq!(frame.as_deref(), Some(": keepalive\n\n"));
        drop(tx);
    }

    /// #141: a change waiting is sent as it is, not a keepalive.
    #[test]
    fn a_change_is_sent_before_a_keepalive() {
        let (tx, rx) = channel::<String>();
        tx.send("event: log\ndata: {}\n\n".into()).unwrap();
        let frame = next_frame(&rx, std::time::Duration::from_secs(5));
        assert_eq!(frame.as_deref(), Some("event: log\ndata: {}\n\n"));
    }

    /// #141: the stream ends when its page is dropped (a phone removed),
    /// not with a keepalive forever.
    #[test]
    fn a_dropped_page_ends_its_stream() {
        let (tx, rx) = channel::<String>();
        drop(tx);
        assert_eq!(next_frame(&rx, std::time::Duration::from_millis(20)), None);
    }
}

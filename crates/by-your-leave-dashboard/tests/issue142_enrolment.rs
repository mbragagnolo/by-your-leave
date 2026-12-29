//! Functional tests for issue #142, part 3 of #139: the dashboard's side of
//! enrolling the phone's key from the desktop. A paired phone offers its
//! public key to the network dashboard (`POST /api/phone/key`); the
//! desktop's Phones view lists the offer with its fingerprint; "Enrol…"
//! hands `EnrolPhone { name }` over to `byleave`; removing a phone whose key
//! is enrolled also hands over the revocation of its device. Written from
//! the brief alone, before the build.
//!
//! They run the two servers in this process on one stand-in kernel and one
//! data folder, as the owner's machine runs them: the network dashboard on
//! `127.0.0.2` (standing in for the mesh's address) and the desktop's on
//! the loopback address, with a stand-in for `byleave`. The phone's offer is
//! made to the network server and read back from the desktop's: the two
//! share only the kernel and the data folder, where the network server's
//! link is written as it writes it at its start (`dashboard-network.json`).
//! The network server keeps the offers in `phone-keys.json` in that folder,
//! which it alone writes; the desktop's server and `byleave` read it.
//!
//! The library's surface for this part, settled as `[default]` on the
//! issue:
//! - `POST /api/phones/enrol { name }` (desktop only) is the Phones view's
//!   "Enrol…": it hands over `Handover::EnrolPhone { name }` and answers 202.
//! - `GET /api/phones`: each phone gains `offer` (`{ public_key,
//!   fingerprint }`, or `null`) and `enrolled` (a device of the phone's name
//!   is enrolled and not revoked).
//! - `GET /api/me` for a phone gains `enrolled`, which the app polls.
//! - `Handover::RevokeDevice { name }`, the removal's hand-over.
//! - The hand-overs start `byleave device enrol-phone` and `byleave device
//!   revoke`: the repository's command is `byleave device`, where the
//!   brief writes `devices`.
//!
//! The pages are checked as `part4_pairing_exit_criteria.rs` checks them:
//! they ask the routes and carry the words; what they draw is
//! `verify-feature`'s.
//!
//! The app's side (the keystore key, its fingerprint, the offer, "Approvals
//! on") is in `android/` (`FingerprintTest`, and `Issue142EnrolmentTest` on
//! an emulator); the kernel's, a software key enrolled as a second device,
//! in `crates/by-your-leave/tests/issue142_phone_enrolment.rs`.

mod common;

use by_your_leave_dashboard::{
    ByleaveLauncher, Dashboard, Handover, Kernel, Launcher, Network, Options, SystemClock,
};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use common::{Reply, bearer, get, send_body};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// -- the keys -------------------------------------------------------------------

/// The phone's public key: DER `SubjectPublicKeyInfo`, RSA-2048, in hex, as
/// `EnrolDevice` takes it. It is `device_b.der`'s, from
/// `crates/by-your-leave/tests/keys`; the app's `FingerprintTest` holds the
/// same key and the same fingerprint.
const PHONE_KEY: &str = "30820122300d06092a864886f70d01010105000382010f003082010a0282010100c7a73b3fe11294ef172c333badd3819df9ebb94c0324c9775b8a82de1645b5e9e83046eff09e4ba2ac14840fdb4b779ffa353fe148e316f518a9e883368f5e4c3c20b6eaf14a581a3384d5781efa9abc16802db3889ec0bfdb79f645798b49115db6cb8452b7807945d0090db477c898fe50d9901e2dd06ca310fc7a94cdac483ffc350a5dc86031b6f000154bcd6bf19f0bc72c4539d2083bfc429d1d20ffea1ce8be1cb9a26a4e3a5d7290ff4b9a8e189b850d9a96b8500c9550ab7171a0b5b13a4f066e478c042fe0828772e1ac00df3842ae218e52996f9a0a1c323b7bec819f2415d0045c5e30f22282f61a26b94b3f21a8fd7368af4bc70b70df9dd9c10203010001";

/// [`PHONE_KEY`]'s fingerprint, by the brief's rule: the first 8 bytes of
/// SHA-256 over the DER public key, as 4 groups of 4 hex digits. Worked out
/// apart from the code under test (Python's `hashlib`).
const PHONE_FINGERPRINT: &str = "8bc6 1489 471d 176f";

/// A second RSA-2048 key the phone offers instead: a new offer.
const NEW_KEY: &str = "30820122300d06092a864886f70d01010105000382010f003082010a0282010100a0bb3a2c6335f939b73f87d5788d50be615055bfbc7c0ab142aca2d8932b6b8b4c2ddd6dc721b855007d097efb358862f2b6461f3cf4dea46fe4c48b665bb62fe367a0a4e11fc624b8f8e9b14c69cea3db472e3b3b70bcc446c52ce74818992ffb542380f1787d4c4fea71df13eb84eae2d880a206916a9f94d076b4dee9724b3115a96b98aba7897056105be1cca5d61c732a9d9581b359015f53ce0a3347ab19a7737dfd9df7df35bdea6c3f22ffc6f3230c18e9d55e1e0976ffed6fc4f8ea00ee6f5238ab282236ad25e69a8521189e6fcde93da5dae304044738cc6561e92869eb34d5787e7f9c5425f4a74b111d414283df4d4156cf01a88abb5317b56d0203010001";

/// [`NEW_KEY`]'s fingerprint, worked out as [`PHONE_FINGERPRINT`] was.
const NEW_FINGERPRINT: &str = "5f74 a67f f96d 3035";

/// The desktop's enrolled key (`device_a.der`'s public key).
const DESKTOP_KEY: &str = "30820122300d06092a864886f70d01010105000382010f003082010a0282010100bd9be7944387ab880fd0b574ac590bb8e507f6ab868fa0e09279c7099b1c6342de70895a7d3e35911858f453b542dd0549f7b0b5904d102a0f7e91c8e2495a91f3fb7b7b264a0bbb29e389a94e30c1696682dba1939b048391241761ed8d8982b68154cc2a8c6d0c27ee759414e07973dc1f8240919683520df3bb7aec93ad1aec701c14bb34988238e7f740844bdfdbdaef7218ab34150acabccc50d5d15d5af0676cba943886aeae6476c796c1e5d6df724f8abb1d152d170460233140ef1d4a617443d73777eed1808e14168b6dcfe68cf218995c503e1a25b5759fa817f4c36df6a20e8d6ba409d1d514f32a0aa0ccd50428985eeb21419d232962f19f3f0203010001";

/// An RSA key of 1024 bits, as DER `SubjectPublicKeyInfo`: too small.
const RSA_1024: &str = "30819f300d06092a864886f70d010101050003818d0030818902818100ed7bd6b239a1183b885696ffc6d86ab9cad8a768e224c14928c71df3de032c443abe423016727833775e8cb2ad0ffd1ea4023953aab30752d854e3454d50da5eb923cb744fce28bc1f06d7193d5d613a1b05852fb1e3b40c04e245b45287ad5f3afa8e90896373eee4d6e065e0831a793d7ccd1127cc623fa35b42d400fd0b5f0203010001";

/// An EC P-256 key, as DER `SubjectPublicKeyInfo`: not RSA.
const EC_P256: &str = "3059301306072a8648ce3d020106082a8648ce3d0301070342000476f7322a7b0ae9a623266cd0d83dcc1984444c9b23171e9dafd6773d914fc07676ea2de08b46d8b93274f5eb29959e15868a326cfc930cb486bb5baa42bc55c3";

/// The `SubjectPublicKeyInfo` wrapping of an RSA-2048 key: its sequence,
/// the algorithm (`rsaEncryption`, no parameters) and the bit string's head,
/// 24 bytes. What follows it in [`PHONE_KEY`] is the bare PKCS#1
/// `RSAPublicKey`, a DER RSA key that is not a `SubjectPublicKeyInfo`.
const SPKI_HEAD_HEX: usize = 48;

// -- the phones -----------------------------------------------------------------

/// The session token of `pixel`, the phone claimed.
const PIXEL_TOKEN: &str = "pixel-session-token";
/// The session token of `tablet`, a second phone claimed.
const TABLET_TOKEN: &str = "tablet-session-token";

/// The mesh's address, as `127.0.0.2` stands in for it.
const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// The kernel's `key` for a device: SHA-256 of its DER public key, in
/// lowercase hex, as the `devices` read gives it.
fn kernel_key(public_key_hex: &str) -> String {
    sha256_hex(&unhex(public_key_hex))
}

// -- a stand-in kernel with phones and devices -----------------------------------

/// A kernel with two phones claimed, `pixel` and `tablet`, as `phones`
/// gives them (D-104), and the devices a test enrols, as `devices` gives
/// them (D-64): `{ name, key, enrolled, revoked }`. It removes a phone as
/// `unpair_phone` does, and streams `phone.unpaired`, `device.enrolled` and
/// `device.revoked` to every server subscribed, so the desktop's server and
/// the network server share it.
struct Desk {
    requests: Mutex<Vec<HumanRequest>>,
    phones: Mutex<Vec<Value>>,
    devices: Mutex<Vec<Value>>,
    subscribers: Mutex<Vec<Sender<Value>>>,
    subscriptions: AtomicUsize,
    seq: AtomicU64,
}

impl Desk {
    /// The two phones, and no device enrolled.
    fn new() -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            phones: Mutex::new(vec![
                json!({ "name": "pixel", "paired_at": 0, "claimed": true, "removed": false,
                        "session_hash": sha256_hex(PIXEL_TOKEN.as_bytes()) }),
                json!({ "name": "tablet", "paired_at": 0, "claimed": true, "removed": false,
                        "session_hash": sha256_hex(TABLET_TOKEN.as_bytes()) }),
            ]),
            devices: Mutex::new(Vec::new()),
            subscribers: Mutex::new(Vec::new()),
            subscriptions: AtomicUsize::new(0),
            seq: AtomicU64::new(7),
        })
    }

    /// The two phones, with the desktop enrolled as a device.
    fn with_desktop() -> Arc<Self> {
        let k = Self::new();
        k.enrol("desktop", DESKTOP_KEY);
        k
    }

    fn sent(&self) -> Vec<HumanRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn subscriptions(&self) -> usize {
        self.subscriptions.load(Ordering::SeqCst)
    }

    fn removed(&self, name: &str) -> bool {
        self.phones
            .lock()
            .unwrap()
            .iter()
            .any(|p| p["name"] == json!(name) && p["removed"] == json!(true))
    }

    /// Stream an event to every server subscribed.
    fn push(&self, event_type: &str, payload: Value) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let event = json!({
            "seq": seq, "id": format!("e{seq}"), "event_type": event_type,
            "goal": null, "payload": payload,
        });
        self.subscribers
            .lock()
            .unwrap()
            .retain(|s| s.send(event.clone()).is_ok());
    }

    /// Enrol `name` with `public_key`, as `EnrolDevice` signed does.
    fn enrol(&self, name: &str, public_key: &str) {
        let seq = self.seq.load(Ordering::SeqCst) + 1;
        self.devices.lock().unwrap().push(json!({
            "name": name, "key": kernel_key(public_key),
            "enrolled": format!("e{seq}"), "revoked": null,
        }));
        self.push(
            "device.enrolled",
            json!({ "name": name, "public_key": public_key, "key": kernel_key(public_key),
                    "how": "device", "signed": true }),
        );
    }

    /// Revoke `name`, as `RevokeDevice` signed does.
    fn revoke(&self, name: &str) {
        let seq = self.seq.load(Ordering::SeqCst) + 1;
        for d in self.devices.lock().unwrap().iter_mut() {
            if d["name"] == json!(name) && d["revoked"].is_null() {
                d["revoked"] = json!(format!("e{seq}"));
            }
        }
        self.push(
            "device.revoked",
            json!({ "name": name, "reason": "lost", "signed": true }),
        );
    }

    fn status(&self) -> Value {
        json!({
            "goals": [],
            "escalations": [],
            "policy": { "pack": "notes", "threshold": 2, "budget_spend_micros": 1,
                        "budget_model_calls": 1, "budget_actions": 1 },
            "kill_switch": null,
            "last_seq": 7,
            "phone_idle_days": 30,
        })
    }
}

impl Kernel for Desk {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        self.requests.lock().unwrap().push(request.clone());
        let ok = |result| Ok(HumanResponse::Ok { result });
        match request {
            HumanRequest::Status => ok(self.status()),
            HumanRequest::Phones => ok(Value::Array(self.phones.lock().unwrap().clone())),
            HumanRequest::Devices => ok(Value::Array(self.devices.lock().unwrap().clone())),
            HumanRequest::UnpairPhone { name, reason } => {
                {
                    let mut phones = self.phones.lock().unwrap();
                    let Some(p) = phones
                        .iter_mut()
                        .find(|p| p["name"] == json!(name) && p["removed"] == json!(false))
                    else {
                        return Ok(HumanResponse::Error {
                            message: format!("no phone named `{name}` is paired"),
                        });
                    };
                    p["removed"] = json!(true);
                    p.as_object_mut().unwrap().remove("session_hash");
                }
                self.push("phone.unpaired", json!({ "name": name, "reason": reason }));
                ok(json!({ "removed": name }))
            }
            other => ok(json!({ "asked": format!("{other:?}") })),
        }
    }

    fn subscribe(
        &self,
        after_seq: u64,
        on_event: &mut dyn FnMut(Value) -> bool,
    ) -> Result<(), String> {
        self.requests
            .lock()
            .unwrap()
            .push(HumanRequest::Subscribe { after_seq });
        let (tx, rx) = channel();
        self.subscribers.lock().unwrap().push(tx);
        self.subscriptions.fetch_add(1, Ordering::SeqCst);
        for e in rx {
            if !on_event(e) {
                break;
            }
        }
        Ok(())
    }
}

// -- a stand-in for `byleave` ---------------------------------------------------

/// Records each hand-over instead of starting `byleave`, with whether the
/// kernel had already removed `pixel` when it was started.
struct Recorder {
    kernel: Arc<Desk>,
    started: Mutex<Vec<(Handover, bool)>>,
}

impl Launcher for Recorder {
    fn launch(&self, handover: &Handover) -> Result<(), String> {
        let removed = self.kernel.removed("pixel");
        self.started
            .lock()
            .unwrap()
            .push((handover.clone(), removed));
        Ok(())
    }
}

impl Recorder {
    fn started(&self) -> Vec<Handover> {
        self.started
            .lock()
            .unwrap()
            .iter()
            .map(|(h, _)| h.clone())
            .collect()
    }
}

// -- the two servers --------------------------------------------------------------

/// The network dashboard and the desktop's, on one kernel and one data
/// folder, with the desktop page's session.
struct Servers {
    kernel: Arc<Desk>,
    byleave: Arc<Recorder>,
    data: tempfile::TempDir,
    net: Dashboard,
    desk: Dashboard,
    token: String,
}

impl Servers {
    fn start(kernel: Arc<Desk>) -> Self {
        let data = tempfile::tempdir().unwrap();
        Self::on(kernel, data)
    }

    fn on(kernel: Arc<Desk>, data: tempfile::TempDir) -> Self {
        let before = kernel.subscriptions();
        let net = network_server(&kernel, data.path());
        let byleave = Arc::new(Recorder {
            kernel: kernel.clone(),
            started: Mutex::new(Vec::new()),
        });
        let desk = desktop_server(&kernel, data.path(), byleave.clone());
        wait_for("both servers to subscribe", || {
            kernel.subscriptions() >= before + 2
        });
        let token = desktop_session(&desk);
        Self {
            kernel,
            byleave,
            data,
            net,
            desk,
            token,
        }
    }

    /// Both servers stopped and started again, on the same kernel and data
    /// folder.
    fn restarted(self) -> Self {
        let Self {
            kernel,
            data,
            net,
            desk,
            ..
        } = self;
        drop(desk);
        drop(net);
        Self::on(kernel, data)
    }

    /// The network server stopped and started again, on the same kernel and
    /// data folder; the desktop's server runs on.
    fn network_restarted(self) -> Self {
        let Self {
            kernel,
            byleave,
            data,
            net,
            desk,
            token,
        } = self;
        drop(net);
        let before = kernel.subscriptions();
        let net = network_server(&kernel, data.path());
        wait_for("the network server to subscribe", || {
            kernel.subscriptions() > before
        });
        Self {
            kernel,
            byleave,
            data,
            net,
            desk,
            token,
        }
    }

    /// The network server's `phone-keys.json` in the data folder, as text;
    /// empty when there is none.
    fn phone_keys(&self) -> String {
        std::fs::read_to_string(self.data.path().join("phone-keys.json")).unwrap_or_default()
    }

    /// A phone's request to the network server, with its session.
    fn phone(&self, token: &str, method: &str, path: &str, body: &str) -> Reply {
        send_body(
            self.net.addr,
            method,
            path,
            &[bearer(token), ("Content-Type", "application/json".into())],
            body,
        )
    }

    /// `pixel` offers `public_key`, as the app does.
    fn offer(&self, public_key: &str) -> Reply {
        self.phone(
            PIXEL_TOKEN,
            "POST",
            "/api/phone/key",
            &json!({ "public_key": public_key }).to_string(),
        )
    }

    /// `pixel` offers `public_key`, and the dashboard takes it.
    fn offered(&self, public_key: &str) {
        let r = self.offer(public_key);
        assert!(
            (200..300).contains(&r.status),
            "the offer was not taken: {} {}",
            r.status,
            r.body
        );
    }

    fn desk_get(&self, path: &str) -> Reply {
        get(self.desk.addr, path, &[bearer(&self.token)])
    }

    fn desk_post(&self, path: &str, body: &str) -> Reply {
        send_body(
            self.desk.addr,
            "POST",
            path,
            &[
                bearer(&self.token),
                ("Content-Type", "application/json".into()),
            ],
            body,
        )
    }

    /// The desktop's `GET /api/phones`.
    fn listing(&self) -> Vec<Value> {
        let r = self.desk_get("/api/phones");
        assert_eq!(r.status, 200, "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        v.as_array()
            .unwrap_or_else(|| panic!("/api/phones gives a list: {v}"))
            .clone()
    }

    /// The listing's entry for `name`, not removed.
    fn entry(&self, name: &str) -> Value {
        let listing = self.listing();
        listing
            .iter()
            .find(|p| p["name"] == json!(name) && p["removed"] != json!(true))
            .cloned()
            .unwrap_or_else(|| panic!("no phone `{name}` in {listing:?}"))
    }

    /// The desktop's "Enrol…" for `name`.
    fn enrol(&self, name: &str) -> Reply {
        self.desk_post("/api/phones/enrol", &json!({ "name": name }).to_string())
    }

    /// A phone's `GET /api/me`.
    fn me(&self, token: &str) -> Value {
        let r = self.phone(token, "GET", "/api/me", "");
        assert_eq!(r.status, 200, "{}", r.body);
        serde_json::from_str(&r.body).unwrap()
    }
}

/// The network dashboard on the mesh's stand-in address, on `data`.
fn network_server(kernel: &Arc<Desk>, data: &Path) -> Dashboard {
    let net = Dashboard::start(
        kernel.clone(),
        Options {
            network: Some(Network {
                listen: SocketAddr::new(IpAddr::V4(MESH), 0),
                hosts: vec!["desk.mesh".into()],
                clock: Arc::new(SystemClock),
            }),
            data: Some(data.to_owned()),
            ..Options::default()
        },
    )
    .unwrap();
    // What the network dashboard writes at its start (`main.rs`), with its
    // address for the mesh's name, which nothing here resolves.
    std::fs::write(
        data.join("dashboard-network.json"),
        json!({ "link": format!("http://{}", net.addr) }).to_string(),
    )
    .unwrap();
    net
}

/// The desktop's dashboard on `data`, with `byleave` stood in for.
fn desktop_server(kernel: &Arc<Desk>, data: &Path, byleave: Arc<Recorder>) -> Dashboard {
    Dashboard::start(
        kernel.clone(),
        Options {
            launcher: Some(byleave as Arc<dyn Launcher>),
            data: Some(data.to_owned()),
            ..Options::default()
        },
    )
    .unwrap()
}

/// The desktop page's session, from the desktop server's link.
fn desktop_session(desk: &Dashboard) -> String {
    let path = desk
        .link
        .split_once(&desk.addr.to_string())
        .unwrap()
        .1
        .to_owned();
    let r = get(desk.addr, &path, &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    r.header("Location")
        .unwrap()
        .strip_prefix("/#session=")
        .unwrap()
        .to_owned()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "waited for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What a request is refused with.
fn error_of(r: &Reply) -> String {
    serde_json::from_str::<Value>(&r.body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// An entry's `offer`, which the listing gives for every phone: `null`
/// when it offers none.
fn offer_of(entry: &Value) -> Value {
    let o = entry.as_object().expect("a phone is an object");
    assert!(
        o.contains_key("offer"),
        "a phone in /api/phones has an `offer`, null when there is none: {entry}"
    );
    entry["offer"].clone()
}

/// An entry's `enrolled`, which the listing gives for every phone.
fn enrolled_of(entry: &Value) -> bool {
    entry["enrolled"]
        .as_bool()
        .unwrap_or_else(|| panic!("a phone in /api/phones has `enrolled`, true or false: {entry}"))
}

/// The offer's key, in lowercase: hex is the same key in either case.
fn offered_key(entry: &Value) -> Option<String> {
    offer_of(entry)["public_key"]
        .as_str()
        .map(str::to_ascii_lowercase)
}

// ---------------------------------------------------------------------------
// Done when, "The offer": "`POST /api/phone/key { public_key }` from a paired
// phone is kept by the dashboard. `GET /api/phones` (desktop) then shows that
// phone's offered key and its fingerprint."
// ---------------------------------------------------------------------------

#[test]
fn an_offer_from_a_paired_phone_is_listed_on_the_desktop_with_its_key_and_fingerprint() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    let pixel = s.entry("pixel");
    assert_eq!(offered_key(&pixel).as_deref(), Some(PHONE_KEY), "{pixel}");
    assert_eq!(
        offer_of(&pixel)["fingerprint"],
        json!(PHONE_FINGERPRINT),
        "the fingerprint is the first 8 bytes of SHA-256 over the DER key, \
         as 4 groups of 4 hex digits: {pixel}"
    );
}

#[test]
fn a_phone_that_offered_nothing_is_listed_with_no_offer() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    let tablet = s.entry("tablet");
    assert!(offer_of(&tablet).is_null(), "{tablet}");
}

// ---------------------------------------------------------------------------
// Behavior, "One offer per phone": "a new offer replaces the old. An offer is
// dropped when the phone is removed or the key is enrolled. The phone offers
// to the network dashboard, and the desktop dashboard and `byleave` read the
// offer elsewhere: they are separate processes, sharing only the kernel and
// the data folder. So the network dashboard writes its offers to
// `phone-keys.json` in the data folder [...]. It alone writes the file: it
// empties it at its start, and drops a phone's entry on that phone's
// `phone.unpaired` or on a `device.enrolled` of the phone's name. The desktop
// dashboard and `byleave` only read it. A restart of the network dashboard
// loses the offers [...] [default]."
// ---------------------------------------------------------------------------

#[test]
fn a_new_offer_replaces_the_old() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    s.offered(NEW_KEY);
    let pixel = s.entry("pixel");
    assert_eq!(offered_key(&pixel).as_deref(), Some(NEW_KEY), "{pixel}");
    assert_eq!(offer_of(&pixel)["fingerprint"], json!(NEW_FINGERPRINT));
}

#[test]
fn removing_the_phone_drops_its_offer() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    assert!(offered_key(&s.entry("pixel")).is_some(), "setup: no offer");
    let r = s.desk_post(
        "/api/phones/remove",
        &json!({ "name": "pixel" }).to_string(),
    );
    assert!((200..300).contains(&r.status), "{} {}", r.status, r.body);
    wait_for("the removal to reach the network server", || {
        s.phone(PIXEL_TOKEN, "GET", "/api/me", "").status != 200
    });
    let listing = s.listing();
    let offered: Vec<&Value> = listing
        .iter()
        .filter(|p| p["name"] == json!("pixel") && !offer_of(p).is_null())
        .collect();
    assert!(
        offered.is_empty(),
        "a removed phone's offer is dropped: {listing:?}"
    );
}

#[test]
fn enrolling_the_key_drops_its_offer_and_lists_the_phone_enrolled() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    let before = s.entry("pixel");
    assert!(offered_key(&before).is_some(), "setup: no offer");
    assert!(!enrolled_of(&before), "not enrolled yet: {before}");
    // `byleave` enrolled it: the kernel lists the device.
    s.kernel.enrol("pixel", PHONE_KEY);
    wait_for("the enrolled key's offer to be dropped", || {
        let pixel = s.entry("pixel");
        offer_of(&pixel).is_null() && enrolled_of(&pixel)
    });
}

#[test]
fn a_restarted_dashboard_has_lost_the_offers() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    assert!(offered_key(&s.entry("pixel")).is_some(), "setup: no offer");
    let s = s.restarted();
    let pixel = s.entry("pixel");
    assert!(
        offer_of(&pixel).is_null(),
        "a restart loses the offers: {pixel}"
    );
}

#[test]
fn a_restarted_network_dashboard_has_lost_the_offers_on_the_desktop_too() {
    // Only the network dashboard restarts: the desktop's runs on, and lists
    // what the file holds, which the network dashboard empties at its start.
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    assert!(offered_key(&s.entry("pixel")).is_some(), "setup: no offer");
    let s = s.network_restarted();
    let pixel = s.entry("pixel");
    assert!(
        offer_of(&pixel).is_null(),
        "a restart of the network dashboard loses the offers: {pixel}"
    );
    assert!(
        !s.phone_keys().to_ascii_lowercase().contains(PHONE_KEY),
        "the network dashboard empties phone-keys.json at its start: {}",
        s.phone_keys()
    );
}

#[test]
fn the_network_dashboard_writes_an_offer_to_phone_keys_json_in_the_data_folder() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    let text = s.phone_keys();
    assert!(
        text.to_ascii_lowercase().contains(PHONE_KEY),
        "phone-keys.json holds the offered key: {text:?}"
    );
    assert!(text.contains("pixel"), "under the phone's name: {text:?}");
}

#[test]
fn a_desktop_dashboard_started_after_the_offer_lists_it() {
    // Separate processes share only the kernel and the data folder: a
    // desktop dashboard that was not running when the phone offered still
    // lists the offer.
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    let before = s.kernel.subscriptions();
    let late = desktop_server(&s.kernel, s.data.path(), s.byleave.clone());
    wait_for("the late desktop server to subscribe", || {
        s.kernel.subscriptions() > before
    });
    let r = get(late.addr, "/api/phones", &[bearer(&desktop_session(&late))]);
    assert_eq!(r.status, 200, "{}", r.body);
    let listing: Value = serde_json::from_str(&r.body).unwrap();
    let pixel = listing
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["name"] == json!("pixel") && p["removed"] != json!(true))
        .cloned()
        .unwrap_or_else(|| panic!("no pixel in {listing}"));
    assert_eq!(offered_key(&pixel).as_deref(), Some(PHONE_KEY), "{pixel}");
    assert_eq!(offer_of(&pixel)["fingerprint"], json!(PHONE_FINGERPRINT));
}

#[test]
fn a_removed_phones_entry_is_dropped_from_phone_keys_json() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    assert!(
        s.phone_keys().to_ascii_lowercase().contains(PHONE_KEY),
        "setup: phone-keys.json does not hold the offer: {}",
        s.phone_keys()
    );
    let r = s.desk_post(
        "/api/phones/remove",
        &json!({ "name": "pixel" }).to_string(),
    );
    assert!((200..300).contains(&r.status), "{} {}", r.status, r.body);
    wait_for("the removed phone's entry to leave phone-keys.json", || {
        !s.phone_keys().to_ascii_lowercase().contains(PHONE_KEY)
    });
}

#[test]
fn an_enrolled_keys_entry_is_dropped_from_phone_keys_json() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    assert!(
        s.phone_keys().to_ascii_lowercase().contains(PHONE_KEY),
        "setup: phone-keys.json does not hold the offer: {}",
        s.phone_keys()
    );
    // `byleave` enrolled it: the kernel streams `device.enrolled` of the
    // phone's name.
    s.kernel.enrol("pixel", PHONE_KEY);
    wait_for("the enrolled key's entry to leave phone-keys.json", || {
        !s.phone_keys().to_ascii_lowercase().contains(PHONE_KEY)
    });
}

// ---------------------------------------------------------------------------
// Behavior, "Bad offers": "an offer that isn't a DER RSA SubjectPublicKeyInfo
// of at least 2048 bits → 400, with the reason."
// ---------------------------------------------------------------------------

/// `body` offered by `pixel` is refused 400 with a reason, and leaves the
/// phone with no offer.
fn refused_offer(body: Value) {
    let s = Servers::start(Desk::with_desktop());
    let r = s.phone(PIXEL_TOKEN, "POST", "/api/phone/key", &body.to_string());
    assert_eq!(r.status, 400, "{body} was not refused: {}", r.body);
    assert!(!error_of(&r).trim().is_empty(), "no reason: {}", r.body);
    let pixel = s.entry("pixel");
    assert!(
        offer_of(&pixel).is_null(),
        "a refused offer is not kept: {pixel}"
    );
}

#[test]
fn an_offer_of_text_not_hex_is_refused_with_400() {
    refused_offer(json!({ "public_key": "not a key at all" }));
}

#[test]
fn an_offer_of_hex_that_is_not_der_is_refused_with_400() {
    refused_offer(json!({ "public_key": "deadbeef00112233" }));
}

#[test]
fn an_offer_of_a_bare_pkcs1_rsa_key_not_a_subject_public_key_info_is_refused_with_400() {
    refused_offer(json!({ "public_key": &PHONE_KEY[SPKI_HEAD_HEX..] }));
}

#[test]
fn an_offer_of_an_ec_key_is_refused_with_400() {
    refused_offer(json!({ "public_key": EC_P256 }));
}

#[test]
fn an_offer_of_an_rsa_key_of_1024_bits_is_refused_with_400() {
    refused_offer(json!({ "public_key": RSA_1024 }));
}

#[test]
fn an_offer_with_no_public_key_is_refused_with_400() {
    refused_offer(json!({}));
}

#[test]
fn a_good_offer_followed_by_a_bad_one_is_refused_with_400() {
    // The bad one is refused even when an offer is already kept.
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    let r = s.offer(RSA_1024);
    assert_eq!(r.status, 400, "{}", r.body);
}

// ---------------------------------------------------------------------------
// Behavior, "Who may offer": "a desktop caller gets 403 on `/api/phone/key`;
// offering is the phone's."
// ---------------------------------------------------------------------------

#[test]
fn a_desktop_caller_gets_403_on_phone_key() {
    let s = Servers::start(Desk::with_desktop());
    let r = s.desk_post(
        "/api/phone/key",
        &json!({ "public_key": PHONE_KEY }).to_string(),
    );
    assert_eq!(r.status, 403, "{}", r.body);
}

// ---------------------------------------------------------------------------
// Done when, "Enrolling": "the desktop's "Enrol…" for that phone hands over
// `EnrolPhone { name }` to `byleave`." Behavior: "The device name is the
// phone's pairing name."
// ---------------------------------------------------------------------------

#[test]
fn enrol_hands_over_enrol_phone_with_the_phones_pairing_name() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    let r = s.enrol("pixel");
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(
        s.byleave.started(),
        vec![Handover::EnrolPhone {
            name: "pixel".into()
        }]
    );
}

/// Whether `args` hold `want` one after another.
fn has_run(args: &[OsString], want: &[&str]) -> bool {
    args.windows(want.len())
        .any(|w| w.iter().zip(want).all(|(a, b)| a == b))
}

fn launcher() -> (ByleaveLauncher, PathBuf) {
    let data = PathBuf::from(r"C:\owner\data");
    (
        ByleaveLauncher {
            exe: PathBuf::from(r"C:\owner\byleave.exe"),
            data: data.clone(),
        },
        data,
    )
}

// Build notes: "`crates/byleave`: the hand-over's command (e.g. `byleave
// devices enrol-phone NAME --from-dashboard`) [default]", under the
// repository's `byleave device`; "opens `byleave`'s window, as other
// hand-overs do (D-94)".
#[test]
fn enrol_phone_starts_byleave_device_enrol_phone_for_the_name_in_its_window() {
    let (l, data) = launcher();
    let args = l.args(&Handover::EnrolPhone {
        name: "pixel".into(),
    });
    let data = data.into_os_string();
    let text = format!("{args:?}");
    assert!(
        has_run(&args, &["device", "enrol-phone"]),
        "not `device enrol-phone`: {text}"
    );
    let at = |s: &str| args.iter().position(|a| a == s);
    assert!(
        at("pixel") > at("enrol-phone"),
        "the name after the command: {text}"
    );
    assert!(
        args.windows(2).any(|w| w[0] == "--data" && w[1] == data),
        "the server's data folder: {text}"
    );
    assert!(
        args.iter().any(|a| a == "--from-dashboard"),
        "--from-dashboard: {text}"
    );
    assert_eq!(args.last(), Some(&OsString::from("--window")), "{text}");
}

// Behavior, "No offer": "`EnrolPhone` for a phone with no offer → 400 "that
// phone offers no key"."
#[test]
fn enrol_for_a_phone_with_no_offer_is_refused_400_that_phone_offers_no_key() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    let r = s.enrol("tablet");
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(
        error_of(&r).contains("that phone offers no key"),
        "{}",
        r.body
    );
    assert_eq!(s.byleave.started(), vec![], "nothing is handed over");
}

// What the user sees, "No device enrolled yet": ""Enrol…" is replaced by
// "Enrol this computer first"". #139's edge cases: "Enrolling the phone is
// refused with "enrol this computer first"."
#[test]
fn enrol_with_no_device_enrolled_is_refused_enrol_this_computer_first() {
    let s = Servers::start(Desk::new());
    s.offered(PHONE_KEY);
    let r = s.enrol("pixel");
    assert!(
        (400..500).contains(&r.status),
        "refused: {} {}",
        r.status,
        r.body
    );
    assert!(
        error_of(&r)
            .to_lowercase()
            .contains("enrol this computer first"),
        "{}",
        r.body
    );
    assert_eq!(s.byleave.started(), vec![], "nothing is handed over");
}

#[test]
fn a_phone_cannot_ask_for_enrol() {
    // The hand-over is the desktop's: from the network it starts nothing.
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    let r = s.phone(
        PIXEL_TOKEN,
        "POST",
        "/api/phones/enrol",
        &json!({ "name": "pixel" }).to_string(),
    );
    assert!((400..500).contains(&r.status), "{} {}", r.status, r.body);
    // And the desktop's own route exists: the refusal above is the phone's.
    assert_eq!(s.enrol("pixel").status, 202);
    assert_eq!(s.byleave.started().len(), 1);
}

// Behavior, "The device name": "A device of that name already enrolled and
// unrevoked → the desktop shows "already enrolled"". What the user sees: "An
// enrolled phone shows "Approvals on"."
#[test]
fn a_phone_whose_name_is_an_enrolled_device_is_listed_enrolled_with_its_new_offer() {
    let kernel = Desk::with_desktop();
    kernel.enrol("pixel", NEW_KEY);
    let s = Servers::start(kernel);
    s.offered(PHONE_KEY);
    let pixel = s.entry("pixel");
    assert!(enrolled_of(&pixel), "{pixel}");
    assert_eq!(offered_key(&pixel).as_deref(), Some(PHONE_KEY), "{pixel}");
    let tablet = s.entry("tablet");
    assert!(!enrolled_of(&tablet), "{tablet}");
}

#[test]
fn a_phone_whose_device_is_revoked_is_listed_not_enrolled() {
    let kernel = Desk::with_desktop();
    kernel.enrol("pixel", PHONE_KEY);
    kernel.revoke("pixel");
    let s = Servers::start(kernel);
    let pixel = s.entry("pixel");
    assert!(!enrolled_of(&pixel), "{pixel}");
}

// Behavior, "The key's settings": "**A fingerprint added later** to a phone
// whose key uses the screen lock: Settings says so and offers to make a new
// key, so the fingerprint takes over. The new key is enrolled again on the
// computer, after the old device is revoked."
#[test]
fn after_its_device_is_revoked_a_phones_new_key_is_listed_and_handed_over_to_enrol() {
    let kernel = Desk::with_desktop();
    kernel.enrol("pixel", PHONE_KEY);
    kernel.revoke("pixel");
    let s = Servers::start(kernel);
    s.offered(NEW_KEY);
    let pixel = s.entry("pixel");
    assert!(!enrolled_of(&pixel), "{pixel}");
    assert_eq!(offered_key(&pixel).as_deref(), Some(NEW_KEY), "{pixel}");
    assert_eq!(offer_of(&pixel)["fingerprint"], json!(NEW_FINGERPRINT));
    let r = s.enrol("pixel");
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(
        s.byleave.started(),
        vec![Handover::EnrolPhone {
            name: "pixel".into()
        }]
    );
}

// ---------------------------------------------------------------------------
// What the user sees, Phone: "The state shows "Waiting to be enrolled", then
// "Approvals on" once the dashboard reports the device enrolled." The
// dashboard reports it to the phone in `GET /api/me` [default].
// ---------------------------------------------------------------------------

#[test]
fn a_phones_me_reports_enrolled_once_its_device_is_enrolled() {
    let s = Servers::start(Desk::with_desktop());
    s.offered(PHONE_KEY);
    assert_eq!(s.me(PIXEL_TOKEN)["enrolled"], json!(false));
    s.kernel.enrol("pixel", PHONE_KEY);
    wait_for("the phone's `me` to report it enrolled", || {
        s.me(PIXEL_TOKEN)["enrolled"] == json!(true)
    });
    assert_eq!(s.me(TABLET_TOKEN)["enrolled"], json!(false));
}

// Behavior, "Revocation and pairing": "a revoked phone stays paired and
// read-only."
#[test]
fn a_revoked_phone_stays_paired_reads_and_is_not_enrolled() {
    let kernel = Desk::with_desktop();
    kernel.enrol("pixel", PHONE_KEY);
    let s = Servers::start(kernel);
    wait_for("the phone's `me` to report it enrolled", || {
        s.me(PIXEL_TOKEN)["enrolled"] == json!(true)
    });
    s.kernel.revoke("pixel");
    wait_for("the phone's `me` to report it not enrolled", || {
        s.me(PIXEL_TOKEN)["enrolled"] == json!(false)
    });
    let r = s.phone(PIXEL_TOKEN, "GET", "/api/status", "");
    assert_eq!(r.status, 200, "still paired, and reads: {}", r.body);
    let me = s.me(PIXEL_TOKEN);
    assert_eq!(me["decisions"], json!(false), "read-only: {me}");
}

// ---------------------------------------------------------------------------
// Done when, "Revoking": "removing a phone whose key is enrolled unpairs it at
// once (as today), then hands over `RevokeDevice` for its device to
// `byleave`."
// ---------------------------------------------------------------------------

#[test]
fn removing_a_phone_whose_key_is_enrolled_unpairs_it_then_hands_over_revoke_device() {
    let kernel = Desk::with_desktop();
    kernel.enrol("pixel", PHONE_KEY);
    let s = Servers::start(kernel);
    let r = s.desk_post(
        "/api/phones/remove",
        &json!({ "name": "pixel" }).to_string(),
    );
    assert!((200..300).contains(&r.status), "{} {}", r.status, r.body);
    assert!(
        s.kernel
            .sent()
            .iter()
            .any(|q| matches!(q, HumanRequest::UnpairPhone { name, .. } if name == "pixel")),
        "unpaired as today"
    );
    let started = s.byleave.started.lock().unwrap().clone();
    assert_eq!(started.len(), 1, "one hand-over: {started:?}");
    let (handover, removed_first) = &started[0];
    assert!(
        matches!(handover, Handover::RevokeDevice { name } if name == "pixel"),
        "{handover:?}"
    );
    assert!(
        removed_first,
        "the phone is unpaired at once, before the revocation is handed over"
    );
}

#[test]
fn removing_a_phone_with_no_enrolled_key_hands_over_nothing() {
    // `tablet` has no device; `pixel`'s is revoked.
    let kernel = Desk::with_desktop();
    kernel.enrol("pixel", PHONE_KEY);
    kernel.revoke("pixel");
    let s = Servers::start(kernel);
    for name in ["tablet", "pixel"] {
        let r = s.desk_post("/api/phones/remove", &json!({ "name": name }).to_string());
        assert!((200..300).contains(&r.status), "{} {}", r.status, r.body);
    }
    assert_eq!(s.byleave.started(), vec![]);
}

// Behavior, "Revoking from the desktop": "the device is revoked with `byleave
// devices revoke`, or through removal's hand-over. Both are signed."
// `byleave device revoke NAME --reason TEXT` signs once a device is enrolled.
#[test]
fn revoke_device_starts_byleave_device_revoke_for_the_name_in_its_window() {
    let (l, data) = launcher();
    let args = l.args(&Handover::RevokeDevice {
        name: "pixel".into(),
    });
    let data = data.into_os_string();
    let text = format!("{args:?}");
    assert!(
        has_run(&args, &["device", "revoke"]),
        "not `device revoke`: {text}"
    );
    let at = |s: &str| args.iter().position(|a| a == s);
    assert!(
        at("pixel") > at("revoke"),
        "the name after the command: {text}"
    );
    assert!(
        args.windows(2).any(|w| w[0] == "--data" && w[1] == data),
        "the server's data folder: {text}"
    );
    let reason = args
        .windows(2)
        .find(|w| w[0] == "--reason")
        .map(|w| w[1].clone());
    assert!(
        reason.is_some_and(|r| !r.is_empty()),
        "`byleave device revoke` takes a reason: {text}"
    );
    assert_eq!(args.last(), Some(&OsString::from("--window")), "{text}");
}

// ---------------------------------------------------------------------------
// What the user sees, Desktop, Phones view. The pages ask the routes and carry
// the words; what they draw is verify-feature's.
// ---------------------------------------------------------------------------

fn pages(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("pages")
            .join(name),
    )
    .unwrap()
    .replace("\r\n", "\n")
}

/// Whether `js` names `route` as a string of its own, in any of the
/// script's quotes.
fn names_route(js: &str, route: &str) -> bool {
    ['\'', '"', '`']
        .iter()
        .any(|q| js.contains(&format!("{q}{route}{q}")))
}

// "A phone with an offer shows "Offers a signing key ab12 cd34 ef56 7890" and
// "Enrol…"." "Enrol…" opens `byleave`'s window.
#[test]
fn the_phones_view_shows_an_offer_and_enrol() {
    let js = pages("app.js");
    assert!(js.contains("Offers a signing key"));
    assert!(js.contains("Enrol…"));
    assert!(
        names_route(&js, "/api/phones/enrol"),
        "the pages do not post /api/phones/enrol"
    );
}

// "An enrolled phone shows "Approvals on"." "A device of that name already
// enrolled and unrevoked → the desktop shows "already enrolled"."
#[test]
fn the_phones_view_shows_approvals_on_and_already_enrolled() {
    let js = pages("app.js");
    assert!(js.contains("Approvals on"));
    assert!(js.contains("already enrolled"));
}

// "No device enrolled yet: "Enrol…" is replaced by "Enrol this computer first
// (`byleave devices enrol`)"", under the repository's `byleave device enrol`.
#[test]
fn the_phones_view_says_enrol_this_computer_first() {
    let js = pages("app.js");
    assert!(js.contains("Enrol this computer first"));
    assert!(js.contains("byleave device enrol"));
}

// ---------------------------------------------------------------------------
// Regression, #142: the desktop's Phones view fails with "Internal Server
// Error": `GET /api/devices` panics ("assertion failed: may_send(&request)")
// and answers 500 on every call, so the view draws no phones and no "Add a
// phone" form. Expected: 200 with the kernel's `devices` read, a list, empty
// when none is enrolled (B-155).
// ---------------------------------------------------------------------------

/// The desktop's `GET /api/devices`, which must answer 200 with a list.
fn devices_read(s: &Servers) -> Vec<Value> {
    let r = s.desk_get("/api/devices");
    assert_eq!(
        r.status, 200,
        "GET /api/devices from the desktop answered {}, not 200: {}",
        r.status, r.body
    );
    let v: Value = serde_json::from_str(&r.body)
        .unwrap_or_else(|e| panic!("/api/devices is not JSON ({e}): {}", r.body));
    v.as_array()
        .unwrap_or_else(|| panic!("/api/devices gives a list: {v}"))
        .clone()
}

#[test]
fn regression_142_get_api_devices_with_none_enrolled_answers_200_with_an_empty_list() {
    let s = Servers::start(Desk::new());
    assert_eq!(devices_read(&s), Vec::<Value>::new());
}

#[test]
fn regression_142_get_api_devices_lists_the_enrolled_desktop() {
    let s = Servers::start(Desk::with_desktop());
    let devices = devices_read(&s);
    assert!(
        devices.iter().any(|d| d["name"] == json!("desktop")),
        "the enrolled desktop is not in /api/devices: {devices:?}"
    );
}

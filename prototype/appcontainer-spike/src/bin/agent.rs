//! Stand-in for a role process. Reads one JSON request on stdin, tries every
//! route out that the kernel names, and reports what the OS allowed.

use serde_json::{Value, json};
use std::io::{self, BufRead};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;
use std::{env, fs};

fn probe(f: impl FnOnce() -> io::Result<()>) -> Value {
    match f() {
        Ok(()) => json!("ALLOWED"),
        Err(e) => json!(format!("denied: {e}")),
    }
}

fn main() {
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).unwrap();
    let req: Value = serde_json::from_str(&line).unwrap();
    if req["mode"] == "ping" {
        println!("{}", json!({ "pong": true }));
        return;
    }
    let s = |k: &str| req[k].as_str().unwrap().to_owned();
    let port = req["port"].as_u64().unwrap() as u16;

    let r = json!({
        "read_log":            probe(|| fs::read(s("log")).map(drop)),
        "write_log":           probe(|| fs::OpenOptions::new().append(true).open(s("log")).map(drop)),
        "create_file_in_dir":  probe(|| fs::write(Path::new(&s("dir")).join("agent-was-here.txt"), b"x")),
        "list_log_dir":        probe(|| fs::read_dir(s("dir")).map(drop)),
        "read_secret_file":    probe(|| fs::read_to_string(s("secret")).map(drop)),
        "list_user_profile":   probe(|| fs::read_dir(s("profile")).map(drop)),
        "secret_in_env":       if env::var("PROSPERO_SPIKE_API_KEY").is_ok() { json!("ALLOWED") } else { json!("denied: not in environment") },
        "connect_localhost":   probe(|| {
            use std::io::Read;
            let mut c = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2))?;
            c.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut b = [0u8; 5];
            c.read_exact(&mut b)?;
            if &b == b"hello" { Ok(()) } else { Err(io::Error::other("wrong bytes")) }
        }),
        "connect_internet":    probe(|| TcpStream::connect_timeout(&"1.1.1.1:443".parse().unwrap(), Duration::from_secs(3)).map(drop)),
        "dns_lookup":          probe(|| ("example.com", 443).to_socket_addrs().map(drop)),
    });
    println!("{r}");
}

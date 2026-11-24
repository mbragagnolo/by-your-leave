//! Stand-in for the kernel. Sets up a fake log, a fake secret and a localhost
//! listener, then runs the agent twice: as a plain child (control) and inside
//! an AppContainer with no capabilities. Throwaway spike code.

use serde_json::{Value, json};
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::null_mut;
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::Isolation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

const PROFILE: PCWSTR = w!("prospero.spike.agent");

fn main() {
    let work = std::env::temp_dir().join(format!("prospero-spike-{}", std::process::id()));
    let data = work.join("data");
    let bin = work.join("bin");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let log = data.join("log.db");
    let secret = data.join("secret.txt");
    fs::write(&log, b"SQLite format 3\0 (pretend log)").unwrap();
    fs::write(&secret, b"sk-live-SPIKE-SECRET").unwrap();
    let agent = bin.join("agent.exe");
    let built = std::env::current_exe().unwrap().with_file_name("agent.exe");
    fs::copy(&built, &agent).unwrap();
    // A credential in the kernel's own environment, as an API key would be.
    unsafe { std::env::set_var("PROSPERO_SPIKE_API_KEY", "sk-env-SPIKE") };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in listener.incoming().flatten() {
            let _ = (&c).write_all(b"hello");
        }
    });

    let probe = json!({
        "mode": "probe",
        "log": log, "secret": secret, "dir": data, "port": port,
        "profile": std::env::var("USERPROFILE").unwrap(),
    })
    .to_string();
    let ping = json!({ "mode": "ping" }).to_string();

    let sid = appcontainer_sid();
    grant_read_execute(&bin, sid);

    let control = parse(&run_plain(&agent, &probe));
    let t = Instant::now();
    let boxed_raw = run_in_appcontainer(&agent, &bin, sid, &probe);
    let first_ms = t.elapsed().as_secs_f64() * 1000.0;
    let boxed = parse(&boxed_raw);

    println!("{:<20} {:<12} {}", "probe", "control", "AppContainer");
    let mut leaks = 0;
    for (k, v) in boxed.as_object().unwrap() {
        let c = control[k].as_str().unwrap();
        let b = v.as_str().unwrap();
        if b == "ALLOWED" {
            leaks += 1;
        }
        println!("{k:<20} {:<12} {b}", if c == "ALLOWED" { "ALLOWED" } else { "denied" });
    }

    let n = 20;
    let time = |f: &dyn Fn() -> String| {
        let t = Instant::now();
        for _ in 0..n {
            assert!(f().contains("pong"));
        }
        t.elapsed().as_secs_f64() * 1000.0 / n as f64
    };
    let plain_ms = time(&|| run_plain(&agent, &ping));
    let boxed_ms = time(&|| run_in_appcontainer(&agent, &bin, sid, &ping));
    println!("\nfirst AppContainer probe run (incl. network timeouts): {first_ms:.0} ms");
    println!("spawn + pipe round trip, mean of {n}: plain {plain_ms:.1} ms, AppContainer {boxed_ms:.1} ms");

    unsafe {
        FreeSid(sid);
        let _ = DeleteAppContainerProfile(PROFILE);
    }
    let _ = fs::remove_dir_all(&work);
    println!("\nverdict: {}", if leaks == 0 { "every route denied inside the AppContainer" } else { "LEAKS FOUND" });
    std::process::exit(if leaks == 0 { 0 } else { 1 });
}

fn parse(out: &str) -> Value {
    serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("agent output {out:?}: {e}"))
}

fn run_plain(agent: &Path, request: &str) -> String {
    let mut child = Command::new(agent)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    child.wait().unwrap();
    out
}

fn appcontainer_sid() -> PSID {
    unsafe {
        match CreateAppContainerProfile(PROFILE, w!("Prospero spike agent"), w!("P-3 spike"), None) {
            Ok(sid) => sid,
            Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {
                DeriveAppContainerSidFromAppContainerName(PROFILE).unwrap()
            }
            Err(e) => panic!("CreateAppContainerProfile: {e}"),
        }
    }
}

/// Let the AppContainer read and run what is in `dir`, and nothing else.
fn grant_read_execute(dir: &Path, sid: PSID) {
    unsafe {
        let path = HSTRING::from(dir.as_os_str());
        let mut dacl: *mut ACL = null_mut();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        GetNamedSecurityInfoW(&path, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(&mut dacl), None, &mut sd)
            .ok()
            .unwrap();
        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: GENERIC_READ.0 | GENERIC_EXECUTE.0,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W {
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                ptstrName: PWSTR(sid.0.cast()),
                ..Default::default()
            },
        };
        let mut new_acl: *mut ACL = null_mut();
        SetEntriesInAclW(Some(&[ea]), Some(dacl), &mut new_acl).ok().unwrap();
        SetNamedSecurityInfoW(&path, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(new_acl), None)
            .ok()
            .unwrap();
        LocalFree(Some(HLOCAL(new_acl.cast())));
        LocalFree(Some(HLOCAL(sd.0)));
    }
}

fn run_in_appcontainer(agent: &Path, cwd: &PathBuf, sid: PSID, request: &str) -> String {
    unsafe {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: true.into(),
        };
        let (mut in_r, mut in_w, mut out_r, mut out_w) =
            (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
        CreatePipe(&mut in_r, &mut in_w, Some(&sa), 0).unwrap();
        CreatePipe(&mut out_r, &mut out_w, Some(&sa), 0).unwrap();
        SetHandleInformation(in_w, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)).unwrap();
        SetHandleInformation(out_r, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)).unwrap();

        let caps = SECURITY_CAPABILITIES {
            AppContainerSid: sid,
            Capabilities: null_mut(),
            CapabilityCount: 0,
            Reserved: 0,
        };
        // Only these two handles are inherited, whatever else the kernel has open.
        let inherit = [in_r, out_w];
        let mut size = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 2, None, &mut size);
        let mut buf = vec![0u8; size];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list), 2, None, &mut size).unwrap();
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            Some(&caps as *const _ as *const c_void),
            size_of::<SECURITY_CAPABILITIES>(),
            None,
            None,
        )
        .unwrap();
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            Some(inherit.as_ptr().cast()),
            size_of_val(&inherit),
            None,
            None,
        )
        .unwrap();

        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = in_r;
        si.StartupInfo.hStdOutput = out_w;
        si.StartupInfo.hStdError = out_w;
        si.lpAttributeList = list;

        // An explicit, minimal environment: nothing of the kernel's is passed on.
        // Windows rewrites LOCALAPPDATA, TEMP and TMP to the container's own
        // folders and refuses to start the process (0xCB) if they are absent.
        let mut block = String::new();
        for k in ["SystemRoot", "LOCALAPPDATA", "TEMP", "TMP"] {
            block += &format!("{k}={}\0", std::env::var(k).unwrap());
        }
        block.push('\0');
        let env: Vec<u16> = block.encode_utf16().collect();
        let mut cmd: Vec<u16> = format!("\"{}\"\0", agent.display()).encode_utf16().collect();
        let cwd = HSTRING::from(cwd.as_os_str());
        let mut pi = PROCESS_INFORMATION::default();
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            Some(env.as_ptr().cast()),
            &cwd,
            &si.StartupInfo,
            &mut pi,
        )
        .unwrap_or_else(|e| panic!("CreateProcessW in AppContainer: {e}"));
        DeleteProcThreadAttributeList(list);
        CloseHandle(in_r).unwrap();
        CloseHandle(out_w).unwrap();
        CloseHandle(pi.hThread).unwrap();

        let mut stdin = File::from_raw_handle(in_w.0);
        writeln!(stdin, "{request}").unwrap();
        drop(stdin);
        let mut out = String::new();
        File::from_raw_handle(out_r.0).read_to_string(&mut out).unwrap();
        WaitForSingleObject(pi.hProcess, 10_000);
        let mut code = 0u32;
        GetExitCodeProcess(pi.hProcess, &mut code).unwrap();
        CloseHandle(pi.hProcess).unwrap();
        assert_eq!(code, 0, "agent exited with {code:#x}, output: {out}");
        out
    }
}

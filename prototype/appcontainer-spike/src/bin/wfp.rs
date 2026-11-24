//! Spike: a Prospero-owned Windows Filtering Platform block for the agent's
//! AppContainer. `wfp install` / `wfp remove`, both need an elevated shell.
//! Filters are persistent, so `kernel.exe` can then be run without admin.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows::Win32::Security::Isolation::DeriveAppContainerSidFromAppContainerName;
use windows::Win32::Security::{FreeSid, SID};
use windows::core::{GUID, PWSTR, w};

const SUBLAYER: GUID = GUID::from_u128(0x7a1e5c00_9f3b_4d6e_8a21_70726f737065);
const FILTER_BASE: u128 = 0x7a1e5c01_9f3b_4d6e_8a21_707273700000;
const RPC_C_AUTHN_WINNT: u32 = 10;

const LAYERS: [(&str, GUID); 6] = [
    ("connect v4", FWPM_LAYER_ALE_AUTH_CONNECT_V4),
    ("connect v6", FWPM_LAYER_ALE_AUTH_CONNECT_V6),
    ("accept v4", FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4),
    ("accept v6", FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6),
    ("bind v4", FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V4),
    ("bind v6", FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V6),
];

fn check(what: &str, code: u32) {
    if code != 0 {
        panic!("{what} failed: 0x{code:08X}");
    }
}

fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_default();
    unsafe {
        let mut engine = HANDLE::default();
        let code = FwpmEngineOpen0(None, RPC_C_AUTHN_WINNT, None, None, &mut engine);
        if code == 5 {
            eprintln!("access denied: run this from an elevated (admin) shell");
            std::process::exit(2);
        }
        check("FwpmEngineOpen0", code);
        if FwpmTransactionBegin0(engine, 0) == 5 {
            eprintln!("access denied: run this from an elevated (admin) shell");
            std::process::exit(2);
        }
        match cmd.as_str() {
            "install" => install(engine),
            "remove" => remove(engine),
            _ => {
                eprintln!("usage: wfp install | wfp remove");
                std::process::exit(2);
            }
        }
        check("FwpmTransactionCommit0", FwpmTransactionCommit0(engine));
        FwpmEngineClose0(engine);
    }
}

unsafe fn install(engine: HANDLE) {
    unsafe {
        let sid = DeriveAppContainerSidFromAppContainerName(w!("prospero.spike.agent")).unwrap();
        let sublayer = FWPM_SUBLAYER0 {
            subLayerKey: SUBLAYER,
            displayData: FWPM_DISPLAY_DATA0 {
                name: PWSTR(w!("Prospero agent sandbox (spike)").as_ptr() as _),
                description: PWSTR(w!("Blocks all network for the Prospero agent AppContainer").as_ptr() as _),
            },
            flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
            weight: 0xFFFF,
            ..Default::default()
        };
        check("FwpmSubLayerAdd0", FwpmSubLayerAdd0(engine, &sublayer, None));

        for (i, (name, layer)) in LAYERS.iter().enumerate() {
            let mut cond = FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_ALE_PACKAGE_ID,
                matchType: FWP_MATCH_EQUAL,
                conditionValue: FWP_CONDITION_VALUE0 {
                    r#type: FWP_SID,
                    Anonymous: FWP_CONDITION_VALUE0_0 { sid: sid.0 as *mut SID },
                },
            };
            let mut weight = FWP_VALUE0::default();
            weight.r#type = FWP_UINT8;
            weight.Anonymous.uint8 = 15;
            let mut filter = FWPM_FILTER0 {
                filterKey: GUID::from_u128(FILTER_BASE + i as u128),
                displayData: FWPM_DISPLAY_DATA0 {
                    name: PWSTR(w!("Prospero agent sandbox: block").as_ptr() as _),
                    description: PWSTR(w!("spike").as_ptr() as _),
                },
                flags: FWPM_FILTER_FLAG_PERSISTENT | FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT,
                layerKey: *layer,
                subLayerKey: SUBLAYER,
                weight,
                numFilterConditions: 1,
                filterCondition: &mut cond,
                ..Default::default()
            };
            filter.action.r#type = FWP_ACTION_BLOCK;
            check(&format!("FwpmFilterAdd0 ({name})"), FwpmFilterAdd0(engine, &filter, None, None));
            println!("added block filter: {name}");
        }
        FreeSid(sid);
    }
}

unsafe fn remove(engine: HANDLE) {
    unsafe {
        for (i, (name, _)) in LAYERS.iter().enumerate() {
            let key = GUID::from_u128(FILTER_BASE + i as u128);
            let code = FwpmFilterDeleteByKey0(engine, &key);
            println!("remove filter {name}: 0x{code:08X}");
        }
        let code = FwpmSubLayerDeleteByKey0(engine, &SUBLAYER);
        println!("remove sublayer: 0x{code:08X}");
    }
}

//! By Your Leave's network block for the agent sandbox (D-25): a persistent Windows
//! Filtering Platform sublayer with block filters for the profile's SID on
//! connect, accept and bind, IPv4 and IPv6, localhost included. AppContainer
//! alone does not block localhost when a third-party firewall owns the machine.
//!
//! Installing and removing need administrator rights, once (NFR-PORT-2).
//! Running the kernel does not.

use windows::Win32::Foundation::{FWP_E_FILTER_NOT_FOUND, FWP_E_SUBLAYER_NOT_FOUND, HANDLE};
use windows::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows::Win32::Security::Isolation::DeriveAppContainerSidFromAppContainerName;
use windows::Win32::Security::{FreeSid, SID};
use windows::core::{GUID, HSTRING, PWSTR, w};

use super::PROFILE;

const SUBLAYER: GUID = GUID::from_u128(0x5e1f0a10_3c2b_4e7d_9a41_62796c656176);
const FILTER_BASE: u128 = 0x5e1f0a11_3c2b_4e7d_9a41_62796c000000;
/// The block Prospero installed, for its own profile, before the rename
/// (D-72). By Your Leave's has keys of its own, so the two can stand side by
/// side while an installation moves; `byleave sandbox remove-old` removes
/// this one.
const OLD_SUBLAYER: GUID = GUID::from_u128(0x5e1f0a10_3c2b_4e7d_9a41_70726f737065);
const OLD_FILTER_BASE: u128 = 0x5e1f0a11_3c2b_4e7d_9a41_707270000000;
const RPC_C_AUTHN_WINNT: u32 = 10;
const ACCESS_DENIED: u32 = 5;
const NOT_FOUND: [u32; 2] = [
    FWP_E_FILTER_NOT_FOUND.0 as u32,
    FWP_E_SUBLAYER_NOT_FOUND.0 as u32,
];

const LAYERS: [(&str, GUID); 6] = [
    ("connect v4", FWPM_LAYER_ALE_AUTH_CONNECT_V4),
    ("connect v6", FWPM_LAYER_ALE_AUTH_CONNECT_V6),
    ("accept v4", FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4),
    ("accept v6", FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6),
    ("bind v4", FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V4),
    ("bind v6", FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V6),
];

fn check(what: &str, code: u32) -> Result<(), String> {
    match code {
        0 => Ok(()),
        ACCESS_DENIED => Err(format!(
            "{what}: access denied. Run this from an administrator shell."
        )),
        c => Err(format!("{what} failed: 0x{c:08X}")),
    }
}

struct Engine(HANDLE);
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { FwpmEngineClose0(self.0) };
    }
}

fn transaction(
    f: impl FnOnce(HANDLE) -> Result<Vec<String>, String>,
) -> Result<Vec<String>, String> {
    unsafe {
        let mut handle = HANDLE::default();
        check(
            "open the filtering engine",
            FwpmEngineOpen0(None, RPC_C_AUTHN_WINNT, None, None, &mut handle),
        )?;
        let engine = Engine(handle);
        check("begin transaction", FwpmTransactionBegin0(engine.0, 0))?;
        match f(engine.0) {
            Ok(lines) => {
                check("commit", FwpmTransactionCommit0(engine.0))?;
                Ok(lines)
            }
            Err(e) => {
                FwpmTransactionAbort0(engine.0);
                Err(e)
            }
        }
    }
}

/// Install the block. Replaces an earlier installation.
pub fn install() -> Result<Vec<String>, String> {
    transaction(|engine| unsafe {
        remove_in(engine)?;
        let sid = DeriveAppContainerSidFromAppContainerName(&HSTRING::from(PROFILE))
            .map_err(|e| format!("derive the profile's SID: {}", e.message()))?;
        let result = (|| {
            let sublayer = FWPM_SUBLAYER0 {
                subLayerKey: SUBLAYER,
                displayData: FWPM_DISPLAY_DATA0 {
                    name: PWSTR(w!("By Your Leave agent sandbox").as_ptr() as _),
                    description: PWSTR(
                        w!("Blocks all network for By Your Leave agent processes").as_ptr() as _,
                    ),
                },
                flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
                weight: 0xFFFF,
                ..Default::default()
            };
            check("add sublayer", FwpmSubLayerAdd0(engine, &sublayer, None))?;
            let mut lines = Vec::new();
            for (i, (name, layer)) in LAYERS.iter().enumerate() {
                let mut cond = FWPM_FILTER_CONDITION0 {
                    fieldKey: FWPM_CONDITION_ALE_PACKAGE_ID,
                    matchType: FWP_MATCH_EQUAL,
                    conditionValue: FWP_CONDITION_VALUE0 {
                        r#type: FWP_SID,
                        Anonymous: FWP_CONDITION_VALUE0_0 {
                            sid: sid.0 as *mut SID,
                        },
                    },
                };
                let weight = FWP_VALUE0 {
                    r#type: FWP_UINT8,
                    Anonymous: FWP_VALUE0_0 { uint8: 15 },
                };
                let mut filter = FWPM_FILTER0 {
                    filterKey: GUID::from_u128(FILTER_BASE + i as u128),
                    displayData: FWPM_DISPLAY_DATA0 {
                        name: PWSTR(w!("By Your Leave agent sandbox: block").as_ptr() as _),
                        description: PWSTR(
                            w!("Blocks network for the By Your Leave agent AppContainer").as_ptr()
                                as _,
                        ),
                    },
                    // A permit from another firewall cannot override this block.
                    flags: FWPM_FILTER_FLAG_PERSISTENT | FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT,
                    layerKey: *layer,
                    subLayerKey: SUBLAYER,
                    weight,
                    numFilterConditions: 1,
                    filterCondition: &mut cond,
                    ..Default::default()
                };
                filter.action.r#type = FWP_ACTION_BLOCK;
                check(
                    &format!("add filter ({name})"),
                    FwpmFilterAdd0(engine, &filter, None, None),
                )?;
                lines.push(format!("blocked: {name}"));
            }
            Ok(lines)
        })();
        FreeSid(sid);
        result
    })
}

/// Remove the block, if installed.
pub fn remove() -> Result<Vec<String>, String> {
    transaction(|engine| unsafe { remove_in(engine) })
}

/// Remove the block Prospero installed before the rename, if it is there
/// (D-72). Do it once no Prospero kernel runs on this machine.
pub fn remove_old() -> Result<Vec<String>, String> {
    transaction(|engine| unsafe { remove_keys(engine, OLD_SUBLAYER, OLD_FILTER_BASE) })
}

unsafe fn remove_in(engine: HANDLE) -> Result<Vec<String>, String> {
    unsafe { remove_keys(engine, SUBLAYER, FILTER_BASE) }
}

unsafe fn remove_keys(engine: HANDLE, sublayer: GUID, base: u128) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    unsafe {
        for (i, (name, _)) in LAYERS.iter().enumerate() {
            let code = FwpmFilterDeleteByKey0(engine, &GUID::from_u128(base + i as u128));
            if !NOT_FOUND.contains(&code) {
                check(&format!("remove filter ({name})"), code)?;
                lines.push(format!("removed: {name}"));
            }
        }
        let code = FwpmSubLayerDeleteByKey0(engine, &sublayer);
        if !NOT_FOUND.contains(&code) {
            check("remove sublayer", code)?;
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// By Your Leave's block has keys of its own (D-72): installing it leaves
    /// Prospero's in place, so neither kernel is left open while one moves.
    #[test]
    fn the_new_block_does_not_share_a_key_with_the_old_one() {
        assert_ne!(SUBLAYER, OLD_SUBLAYER);
        for i in 0..LAYERS.len() as u128 {
            for j in 0..LAYERS.len() as u128 {
                assert_ne!(FILTER_BASE + i, OLD_FILTER_BASE + j);
            }
        }
    }
}

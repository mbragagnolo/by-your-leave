//! Moving an installation made under the project's first name, Prospero, to
//! By Your Leave (D-72). `byleave-migrate` shows what it finds and what it
//! would do; with `--apply` it does what the owner's own account can do, and lists
//! the rest. The log is never written: no event is rewritten, and the data
//! folder stays where it is, so its pipe and key names keep their hash.
//!
//! What it moves, as the owner, with the kernel stopped:
//! - each stored credential `prospero/<name>` to `byleave/<name>`: copied,
//!   read back and compared, and only then deleted (the secret is never
//!   printed);
//! - the Claude Code adapter's home, `%LOCALAPPDATA%\prospero`, to
//!   `%LOCALAPPDATA%\byleave`;
//! - the old AppContainer profile, `prospero.agent`, is deleted;
//! - with `--remove-old-volumes`, this kernel's old Docker volumes (working
//!   clones only: each project's repository stays the authority).
//!
//! What it leaves to the owner: the network block for the new profile (an
//! administrator's `byleave sandbox install`, beside Prospero's until
//! `byleave sandbox remove-old`), the client account's Claude Code
//! registration, and the configuration file's old names.

use std::path::{Path, PathBuf};

/// The prefix of the credentials adapters stored before the rename.
pub const OLD_CREDENTIALS: &str = "prospero/";
pub const NEW_CREDENTIALS: &str = "byleave/";
/// The agent sandbox's profile before the rename.
pub const OLD_PROFILE: &str = "prospero.agent";

/// The Claude Code adapter's home before and after the rename, when its
/// settings name none (K-3).
pub fn claude_code_homes() -> Option<(PathBuf, PathBuf)> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some((base.join("prospero"), base.join("byleave")))
}

/// Move a folder, unless the new one exists.
pub fn move_folder(old: &Path, new: &Path) -> Result<bool, String> {
    if !old.exists() {
        return Ok(false);
    }
    if new.exists() {
        return Err(format!(
            "{} exists already; move what you need from {} by hand",
            new.display(),
            old.display()
        ));
    }
    std::fs::rename(old, new)
        .map_err(|e| format!("move {} to {}: {e}", old.display(), new.display()))?;
    Ok(true)
}

/// The names the rename changed that a configuration can hold: a stored
/// credential, a program, and the Claude Code adapter's default home, which
/// step 3 moves. A folder of the owner's that only contains the word, such as
/// a clone named after the project, did not change and is not listed.
const OLD_NAMES: &[&str] = &[
    "prospero/",
    "prospero.exe",
    "prospero-agent",
    "prospero-mcp",
    "prospero-model-",
    "prospero-tool-",
    "prospero-handler-",
    r"\prospero\claude-code",
];

/// The lines of a configuration file that still name the old project: a
/// credential, an adapter's program, the adapter's moved home. They are
/// shown, not changed.
pub fn old_names_in(config: &Path) -> Result<Vec<(usize, String)>, String> {
    let text =
        std::fs::read_to_string(config).map_err(|e| format!("read {}: {e}", config.display()))?;
    Ok(text
        .lines()
        .enumerate()
        .filter(|(_, l)| {
            // JSON escapes a backslash, so `\\` in the file is one in the path.
            let l = l.to_lowercase().replace(r"\\", r"\");
            OLD_NAMES.iter().any(|n| l.contains(n))
        })
        .map(|(i, l)| (i + 1, l.trim().to_owned()))
        .collect())
}

#[cfg(windows)]
pub use windows_only::*;

#[cfg(windows)]
mod windows_only {
    use windows::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
    use windows::Win32::Security::Credentials::*;
    use windows::Win32::Security::Isolation::DeleteAppContainerProfile;
    use windows::core::{HSTRING, PWSTR};

    fn win(what: &str, e: windows::core::Error) -> String {
        format!("{what}: {}", e.message())
    }

    /// The generic credentials whose target starts with `prefix`.
    pub fn credentials_with(prefix: &str) -> Result<Vec<String>, String> {
        let filter = HSTRING::from(format!("{prefix}*"));
        let mut count = 0u32;
        let mut list: *mut *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            if let Err(e) = CredEnumerateW(
                &filter,
                Some(CRED_ENUMERATE_FLAGS(0)),
                &mut count,
                &mut list,
            ) {
                if e.code() == ERROR_NOT_FOUND.to_hresult() {
                    return Ok(vec![]);
                }
                return Err(win("CredEnumerateW", e));
            }
            let mut out = Vec::new();
            for i in 0..count as usize {
                let c = &**list.add(i);
                if c.Type == CRED_TYPE_GENERIC {
                    out.push(c.TargetName.to_string().unwrap_or_default());
                }
            }
            CredFree(list as *const _);
            out.sort();
            Ok(out)
        }
    }

    /// Copy the generic credential `old` to `new`, read the copy back, and
    /// delete `old` only if the copy holds the same secret. Refuses when
    /// `new` exists already. The secret never leaves this process.
    pub fn move_credential(old: &str, new: &str) -> Result<(), String> {
        if read(new)?.is_some() {
            return Err(format!("`{new}` exists already; `{old}` is left as it is"));
        }
        let Some(cred) = read(old)? else {
            return Err(format!("`{old}` is not stored"));
        };
        write(new, &cred)?;
        let copy = read(new)?;
        if copy.as_ref().map(|c| &c.blob) != Some(&cred.blob) {
            let _ = delete(new);
            return Err(format!(
                "the copy of `{old}` did not read back the same; `{old}` is left as it is"
            ));
        }
        delete(old)
    }

    /// What a credential holds, besides its name.
    #[derive(PartialEq)]
    pub struct Stored {
        blob: Vec<u8>,
        user: Option<String>,
        comment: Option<String>,
        persist: CRED_PERSIST,
    }

    fn read(target: &str) -> Result<Option<Stored>, String> {
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            if let Err(e) = CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut p) {
                if e.code() == ERROR_NOT_FOUND.to_hresult() {
                    return Ok(None);
                }
                return Err(win("CredReadW", e));
            }
            let c = &*p;
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
                .to_vec();
            let text = |s: PWSTR| (!s.is_null()).then(|| s.to_string().unwrap_or_default());
            let stored = Stored {
                blob,
                user: text(c.UserName),
                comment: text(c.Comment),
                persist: c.Persist,
            };
            CredFree(p as *const _);
            Ok(Some(stored))
        }
    }

    fn write(target: &str, s: &Stored) -> Result<(), String> {
        let mut name: Vec<u16> = target.encode_utf16().chain([0]).collect();
        let mut user: Option<Vec<u16>> = s
            .user
            .as_ref()
            .map(|u| u.encode_utf16().chain([0]).collect());
        let mut comment: Option<Vec<u16>> = s
            .comment
            .as_ref()
            .map(|c| c.encode_utf16().chain([0]).collect());
        let mut blob = s.blob.clone();
        let ptr =
            |v: &mut Option<Vec<u16>>| v.as_mut().map_or(PWSTR::null(), |v| PWSTR(v.as_mut_ptr()));
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_mut_ptr()),
            UserName: ptr(&mut user),
            Comment: ptr(&mut comment),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: s.persist,
            LastWritten: FILETIME::default(),
            ..Default::default()
        };
        let written = unsafe { CredWriteW(&cred, 0).map_err(|e| win("CredWriteW", e)) };
        blob.iter_mut().for_each(|b| *b = 0);
        written
    }

    fn delete(target: &str) -> Result<(), String> {
        unsafe {
            CredDeleteW(&HSTRING::from(target), CRED_TYPE_GENERIC, None)
                .map_err(|e| win("CredDeleteW", e))
        }
    }

    /// Delete an AppContainer profile of this account. Windows answers the
    /// same whether the profile was there or not.
    pub fn delete_profile(name: &str) -> Result<(), String> {
        unsafe { DeleteAppContainerProfile(&HSTRING::from(name)) }
            .map_err(|e| win("DeleteAppContainerProfile", e))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Under prefixes of its own, with credentials that end with the
        /// session: the owner's stored credentials are never touched.
        #[test]
        fn a_credential_is_moved_only_once_its_copy_reads_back() {
            let id = uuid::Uuid::now_v7().simple().to_string();
            let old = format!("byleave-migrate-test-old-{id}/key");
            let new = format!("byleave-migrate-test-new-{id}/key");
            let stored = Stored {
                blob: b"secret".to_vec(),
                user: Some("someone".into()),
                comment: None,
                persist: CRED_PERSIST_SESSION,
            };
            write(&old, &stored).unwrap();
            let found = credentials_with(&format!("byleave-migrate-test-old-{id}/")).unwrap();
            assert_eq!(found, std::slice::from_ref(&old));
            move_credential(&old, &new).unwrap();
            assert!(read(&old).unwrap().is_none());
            assert!(read(&new).unwrap() == Some(stored));
            // A second move finds nothing to move and leaves the copy.
            assert!(move_credential(&old, &new).is_err());
            assert!(read(&new).unwrap().is_some());
            delete(&new).unwrap();
        }

        #[test]
        fn a_credential_is_not_moved_over_one_that_exists() {
            let id = uuid::Uuid::now_v7().simple().to_string();
            let old = format!("byleave-migrate-test-old-{id}/key");
            let new = format!("byleave-migrate-test-new-{id}/key");
            let s = |b: &[u8]| Stored {
                blob: b.to_vec(),
                user: None,
                comment: None,
                persist: CRED_PERSIST_SESSION,
            };
            write(&old, &s(b"one")).unwrap();
            write(&new, &s(b"two")).unwrap();
            let e = move_credential(&old, &new).unwrap_err();
            assert!(e.contains("exists already"), "{e}");
            assert!(read(&old).unwrap() == Some(s(b"one")));
            assert!(read(&new).unwrap() == Some(s(b"two")));
            delete(&old).unwrap();
            delete(&new).unwrap();
        }

        #[test]
        fn no_credential_with_a_prefix_is_an_empty_list() {
            let id = uuid::Uuid::now_v7().simple().to_string();
            assert!(
                credentials_with(&format!("byleave-none-{id}/"))
                    .unwrap()
                    .is_empty()
            );
        }

        #[test]
        fn deleting_a_profile_that_is_not_there_is_not_an_error() {
            let id = uuid::Uuid::now_v7().simple().to_string();
            delete_profile(&format!("byleave.none.{id}")).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_moves_only_when_the_new_one_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        assert!(!move_folder(&old, &new).unwrap(), "nothing to move");
        std::fs::create_dir_all(old.join("config")).unwrap();
        assert!(move_folder(&old, &new).unwrap());
        assert!(new.join("config").is_dir() && !old.exists());
        std::fs::create_dir_all(&old).unwrap();
        assert!(move_folder(&old, &new).is_err());
        assert!(old.exists(), "nothing was moved over the new folder");
    }

    #[test]
    fn old_names_in_a_configuration_are_listed_with_their_lines() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("c.json");
        std::fs::write(
            &cfg,
            "{\n  \"api_key_credential\": \"prospero/x\",\n  \"command\": \"byleave-mcp\"\n}\n",
        )
        .unwrap();
        let found = old_names_in(&cfg).unwrap();
        assert_eq!(
            found,
            [(2, "\"api_key_credential\": \"prospero/x\",".to_owned())]
        );
    }

    #[test]
    fn a_folder_that_only_contains_the_old_name_is_not_listed() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("c.json");
        std::fs::write(
            &cfg,
            concat!(
                "{\n",
                r#"  "tools": "F:\\Projects\\prospero-pinned\\tools","#,
                "\n",
                r#"  "data": "D:\\prospero\\data","#,
                "\n",
                r#"  "command": "Prospero-Model-Anthropic","#,
                "\n",
                r#"  "home": "C:\\Users\\o\\AppData\\Local\\prospero\\claude-code""#,
                "\n}\n"
            ),
        )
        .unwrap();
        let lines: Vec<usize> = old_names_in(&cfg)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(
            lines,
            [4, 5],
            "the program and the moved home, not the folders"
        );
    }
}

//! Windows Hello signing, for the command line (D-64). The kernel itself
//! never signs, and never calls this: only a front end does, on the owner's
//! behalf, with the owner at the machine.
//!
//! A device's key is a Windows Hello key credential, named for the data
//! folder and the device. Windows keeps it in the TPM, never lets it out,
//! and uses it only after its own prompt (a PIN, a fingerprint or a face).
//! Its signatures are RSASSA-PKCS1-v1_5 over SHA-256, which is what the
//! kernel checks (`signing.rs`).

use std::path::Path;

use windows::Security::Credentials::{
    KeyCredential, KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus,
};
use windows::Security::Cryptography::Core::CryptographicPublicKeyBlobType;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Storage::Streams::IBuffer;
use windows::core::HSTRING;

use crate::signing::hex;

fn win(context: &str, e: windows::core::Error) -> String {
    format!("Windows Hello: {context}: {}", e.message())
}

fn status(s: KeyCredentialStatus) -> Result<(), String> {
    Err(match s {
        KeyCredentialStatus::Success => return Ok(()),
        KeyCredentialStatus::NotFound => "there is no such key on this machine".into(),
        KeyCredentialStatus::UserCanceled => "cancelled at the prompt".into(),
        KeyCredentialStatus::UserPrefersPassword => {
            "the prompt was answered with a password, which does not sign".into()
        }
        KeyCredentialStatus::CredentialAlreadyExists => "the key already exists".into(),
        KeyCredentialStatus::SecurityDeviceLocked => {
            "the TPM is locked after too many wrong PINs; wait, then try again".into()
        }
        other => format!("it failed (status {})", other.0),
    })
}

/// Whether Windows Hello is set up for this account, so a key can be made.
pub fn supported() -> Result<bool, String> {
    KeyCredentialManager::IsSupportedAsync()
        .and_then(|op| op.join())
        .map_err(|e| win("IsSupportedAsync", e))
}

/// The key credential's name for a device of the kernel on `data_dir`.
pub fn key_name(data_dir: &Path, device: &str) -> Result<String, String> {
    let pipe = crate::human::pipe_name(data_dir)?;
    let installation = pipe.rsplit('\\').next().unwrap_or("prospero");
    Ok(format!("{installation}-{device}"))
}

fn bytes(buffer: &IBuffer) -> Result<Vec<u8>, String> {
    let mut out = windows::core::Array::<u8>::new();
    CryptographicBuffer::CopyToByteArray(buffer, &mut out)
        .map_err(|e| win("CopyToByteArray", e))?;
    Ok(out.to_vec())
}

fn public_key_of(credential: &KeyCredential) -> Result<String, String> {
    let buffer = credential
        .RetrievePublicKeyWithBlobType(CryptographicPublicKeyBlobType::X509SubjectPublicKeyInfo)
        .map_err(|e| win("RetrievePublicKey", e))?;
    Ok(hex(&bytes(&buffer)?))
}

fn open(name: &str) -> Result<KeyCredential, String> {
    let result = KeyCredentialManager::OpenAsync(&HSTRING::from(name))
        .and_then(|op| op.join())
        .map_err(|e| win("OpenAsync", e))?;
    status(result.Status().map_err(|e| win("Status", e))?)?;
    result.Credential().map_err(|e| win("Credential", e))
}

/// Whether this machine holds the key `name`. Asks nothing of the owner.
pub fn exists(name: &str) -> bool {
    open(name).is_ok()
}

/// Make the key `name`, or open it if it exists, and give its public part
/// (DER `SubjectPublicKeyInfo`, hex). Making one shows the Windows Hello
/// prompt.
pub fn create(name: &str) -> Result<String, String> {
    if let Ok(existing) = open(name) {
        return public_key_of(&existing);
    }
    let result = KeyCredentialManager::RequestCreateAsync(
        &HSTRING::from(name),
        KeyCredentialCreationOption::FailIfExists,
    )
    .and_then(|op| op.join())
    .map_err(|e| win("RequestCreateAsync", e))?;
    status(result.Status().map_err(|e| win("Status", e))?)?;
    let credential = result.Credential().map_err(|e| win("Credential", e))?;
    public_key_of(&credential)
}

/// Sign `data` with the key `name`, in hex. Windows shows its prompt and
/// signs only once the owner answers it.
pub fn sign(name: &str, data: &[u8]) -> Result<String, String> {
    let credential = open(name)?;
    let buffer = CryptographicBuffer::CreateFromByteArray(data)
        .map_err(|e| win("CreateFromByteArray", e))?;
    let result = credential
        .RequestSignAsync(&buffer)
        .and_then(|op| op.join())
        .map_err(|e| win("RequestSignAsync", e))?;
    status(result.Status().map_err(|e| win("Status", e))?)?;
    let signature = result.Result().map_err(|e| win("Result", e))?;
    Ok(hex(&bytes(&signature)?))
}

/// Delete the key `name` from this machine.
pub fn delete(name: &str) -> Result<(), String> {
    KeyCredentialManager::DeleteAsync(&HSTRING::from(name))
        .and_then(|op| op.join())
        .map_err(|e| win("DeleteAsync", e))
}

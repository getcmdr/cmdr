//! The SMB sign-ins Windows itself keeps in Credential Manager: one `CRED_TYPE_DOMAIN_PASSWORD`
//! credential per server, its target the server's UNC host (`wnet_rules::credential_target`),
//! the same entry `cmdkey /add:<host>` and Explorer's "Remember my credentials" write. Windows'
//! SMB client signs in with it whenever a connection names no account, so Explorer and Cmdr
//! share one saved sign-in per server.
//!
//! ❗ The password of a domain credential is readable only by Windows' authentication packages
//! (learn.microsoft.com `CREDENTIALW`, `CredentialBlob`, read 2026-12-07): `CredReadW` answers
//! the account and an empty blob. So Cmdr WRITES the password here, READS only the account, and
//! lets Windows use the password itself; smb2's direct session keeps reading Cmdr's own copy
//! (`crate::secrets`).
//!
//! Every call is a local, short LSA round trip: no network.

use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_DOMAIN_PASSWORD, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Saves `username` and `password` as Windows' sign-in for `target`, replacing what was there.
/// `CRED_PERSIST_LOCAL_MACHINE`: it stays on this PC and never roams with a domain profile,
/// like the rest of Cmdr's secrets (`secrets/DETAILS.md` § Windows). Answers the Win32 code
/// on a refusal.
pub(crate) fn save(target: &str, username: &str, password: &str) -> Result<(), u32> {
    let mut target_w = wide(target);
    let mut username_w = wide(username);
    // The blob is the password in UTF-16, no terminator (what `cmdkey` writes).
    let mut blob: Vec<u8> = password.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let blob_len = u32::try_from(blob.len()).map_err(|_| windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER)?;
    let credential = CREDENTIALW {
        Type: CRED_TYPE_DOMAIN_PASSWORD,
        TargetName: target_w.as_mut_ptr(),
        CredentialBlobSize: blob_len,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: username_w.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: `credential` points at NUL-terminated `target_w` and `username_w` and at `blob`
    // of `blob_len` bytes, all alive until this call returns; `CredWriteW` copies them.
    let written = unsafe { CredWriteW(&credential, 0) };
    blob.fill(0);
    if written == 0 {
        // SAFETY: called right after the failing `CredWriteW` on this thread.
        return Err(unsafe { GetLastError() });
    }
    Ok(())
}

/// The account Windows saved a sign-in under for `target`, `None` when it saved none (or the
/// vault is out of reach, as over SSH). Never the password: see the module header.
pub(crate) fn saved_account(target: &str) -> Option<String> {
    let target_w = wide(target);
    let mut found: *mut CREDENTIALW = ptr::null_mut();
    // SAFETY: `target_w` is NUL-terminated and alive for the call; `found` is a valid out slot
    // `CredReadW` fills with a buffer it allocated.
    if unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_DOMAIN_PASSWORD, 0, &mut found) } == 0 || found.is_null() {
        return None;
    }
    // SAFETY: `CredReadW` succeeded, so `found` points at a whole `CREDENTIALW` whose
    // `UserName` is NULL or NUL-terminated, valid until the `CredFree` below.
    let account = unsafe { wide_to_string((*found).UserName) };
    // SAFETY: `found` came from `CredReadW` and is freed once, here.
    unsafe { CredFree(found.cast()) };
    account.filter(|a| !a.is_empty())
}

/// Deletes Windows' sign-in for `target`: `Ok(true)` when one went, `Ok(false)` when none was
/// there, else the Win32 code.
pub(crate) fn forget(target: &str) -> Result<bool, u32> {
    let target_w = wide(target);
    // SAFETY: `target_w` is NUL-terminated and alive for the call.
    if unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_DOMAIN_PASSWORD, 0) } != 0 {
        return Ok(true);
    }
    // SAFETY: called right after the failing `CredDeleteW` on this thread.
    match unsafe { GetLastError() } {
        ERROR_NOT_FOUND => Ok(false),
        code => Err(code),
    }
}

/// # Safety
/// `p` is NULL or points at a NUL-terminated UTF-16 string.
unsafe fn wide_to_string(p: *const u16) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let mut len = 0;
    // SAFETY: the caller promises a NUL-terminated string, so every read up to the NUL is in it.
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: the `len` units before the NUL were just read above.
    let units = unsafe { std::slice::from_raw_parts(p, len) };
    Some(String::from_utf16_lossy(units))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A target nobody dials, deleted on drop, so a run leaves nothing in the vault.
    struct TestTarget(String);

    impl TestTarget {
        fn new(tag: &str) -> Self {
            Self(format!("cmdr-test-{tag}-{}.invalid", std::process::id()))
        }
    }

    impl Drop for TestTarget {
        fn drop(&mut self) {
            let _ = forget(&self.0);
        }
    }

    /// Against the real Credential Manager (a CI runner and an interactive session have a vault).
    #[test]
    fn a_saved_sign_in_answers_its_account_and_never_its_password() {
        let target = TestTarget::new("roundtrip");
        save(&target.0, "test_user_1", "12345678").expect("Credential Manager took the sign-in");
        assert_eq!(saved_account(&target.0).as_deref(), Some("test_user_1"));
        save(&target.0, "test_user_2", "87654321").expect("a second save replaces the first");
        assert_eq!(saved_account(&target.0).as_deref(), Some("test_user_2"));
        assert_eq!(forget(&target.0), Ok(true));
        assert_eq!(saved_account(&target.0), None);
        assert_eq!(forget(&target.0), Ok(false));
    }
}

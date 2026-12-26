// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! Generic key-value secret storage with pluggable backends.
//!
//! Backend selection happens in [`open`], which the host calls once and keeps:
//! - `CMDR_SECRET_STORE=file` or `CMDR_E2E_MODE=1` forces plain file, in dev and E2E builds only
//! - otherwise this OS's system store, behind the `platform/` seam: the Keychain on macOS, the
//!   Secret Service on Linux (else an encrypted file), Credential Manager on Windows
//!
//! ❌ No OS falls back to the plaintext file: it's only ever chosen on purpose, above.

use log::info;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

mod platform;

#[cfg(target_os = "macos")]
pub mod system_keychain_smb;

// Also compiled for tests on any Unix, so its recovery cells run on a Mac too.
#[cfg(any(target_os = "linux", all(test, unix)))]
mod encrypted_file;

mod plain_file;

/// Error types for secret store operations.
#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case", tag = "type", content = "message")]
pub enum SecretStoreError {
    /// Key not found in the store
    #[error("Secret not found: {0}")]
    NotFound(String),
    /// Access denied (user cancelled or insufficient permissions)
    #[error("Access denied: {0}")]
    AccessDenied(String),
    /// Any other error
    #[error("Secret store error: {0}")]
    Other(String),
}

/// Generic key-value secret storage.
pub trait SecretStore: Send + Sync {
    /// Stores `value` under `key`, over what was there.
    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretStoreError>;
    /// The secret under `key`, or `NotFound`.
    fn get(&self, key: &str) -> Result<Vec<u8>, SecretStoreError>;
    /// Removes `key`, or `NotFound`.
    fn delete(&self, key: &str) -> Result<(), SecretStoreError>;
    /// Every key this store holds for Cmdr (this instance's, on the Keychain), so "Delete all Cmdr
    /// data" can remove each one. ❌ No default impl: a backend that forgot it would leave every
    /// password behind while the wipe reported success.
    fn keys(&self) -> Result<Vec<String>, SecretStoreError>;
}

/// What the person sees the store's items under, for pointing at leftovers in plain words
/// (`platform::item_name`).
pub fn item_name() -> String {
    platform::item_name()
}

/// What the host tells [`open`], once.
pub struct StoreSetup {
    /// The folder a file store keeps its file in, made when it's missing. Asked only when a file store is
    /// what opens: a system store has no folder.
    pub dir: fn() -> PathBuf,
    /// Whether an E2E run started this process.
    pub e2e_mode: bool,
    /// Whether this build may keep secrets in a plaintext file when `CMDR_SECRET_STORE=file` or an E2E
    /// run asks for it. ❌ Never true in a release build: an environment variable would move a user's
    /// saved passwords and API keys out of the Keychain.
    pub plaintext_override_honored: bool,
}

/// The store that opened, and whether it had to fall back to a file for lack of a system
/// keyring (which the person is told once).
pub struct OpenedStore {
    /// The store.
    pub store: Box<dyn SecretStore>,
    /// Whether it's a file because there's no system keyring. ❌ False for one chosen on purpose.
    pub fell_back_to_file: bool,
}

/// Picks the store. The host calls it once and keeps the answer. ❌ Never from a test: this is the
/// real Keychain.
pub fn open(setup: StoreSetup) -> OpenedStore {
    // E2E runs must never hit the OS keychain. A locked macOS Keychain pops a
    // GUI password prompt that blocks every secret read until the user types
    // their password — fatal for an unattended test run (the dialog steals
    // focus, the tests time out, half the suite goes red for non-code reasons).
    // Force the file backend so an E2E session's credentials live alongside its
    // ephemeral data dir and disappear with it.
    let secret_store_env = std::env::var("CMDR_SECRET_STORE").ok();
    let e2e_mode = setup.e2e_mode;
    match plaintext_override(secret_store_env.as_deref(), e2e_mode, setup.plaintext_override_honored) {
        Some(reason) => {
            let dir = (setup.dir)();
            info!(target: "cmdr_lib::secrets", "Secret store: PlainFileStore ({reason})");
            // ❗ Chosen on purpose, so NOT a fallback: nothing to tell the person about.
            return OpenedStore {
                store: Box::new(plain_file::PlainFileStore::new(dir)),
                fell_back_to_file: false,
            };
        }
        None if secret_store_env.as_deref() == Some("file") || e2e_mode => {
            log::warn!(target: "cmdr_lib::secrets", "Secret store: ignoring the plaintext override, since this is a release build");
        }
        None => {}
    }

    platform::system_store(setup.dir)
}

/// Which override, if any, puts this process on the plaintext `PlainFileStore`.
/// `honored` is [`StoreSetup::plaintext_override_honored`], an argument so tests can cover the release arm.
fn plaintext_override(secret_store_env: Option<&str>, e2e_mode: bool, honored: bool) -> Option<&'static str> {
    if !honored {
        None
    } else if secret_store_env == Some("file") {
        Some("CMDR_SECRET_STORE=file")
    } else if e2e_mode {
        Some("CMDR_E2E_MODE=1")
    } else {
        None
    }
}

/// For the host's tests, which keep their secrets in a folder of their own.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use std::path::PathBuf;

    use super::SecretStore;

    /// The plaintext file store in `dir`.
    pub fn file_store(dir: PathBuf) -> impl SecretStore {
        super::plain_file::PlainFileStore::new(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_secret_store_error_display() {
        let err = SecretStoreError::NotFound("test-key".to_string());
        assert_eq!(format!("{}", err), "Secret not found: test-key");

        let err = SecretStoreError::AccessDenied("user cancelled".to_string());
        assert_eq!(format!("{}", err), "Access denied: user cancelled");

        let err = SecretStoreError::Other("disk full".to_string());
        assert_eq!(format!("{}", err), "Secret store error: disk full");
    }

    #[test]
    fn test_secret_store_error_serde_roundtrip() {
        let err = SecretStoreError::NotFound("my-key".to_string());
        let json = serde_json::to_string(&err).unwrap();
        assert!(json.contains("\"type\":\"not_found\""));
        assert!(json.contains("\"message\":\"my-key\""));

        let parsed: SecretStoreError = serde_json::from_str(&json).unwrap();
        assert!(matches!(parsed, SecretStoreError::NotFound(msg) if msg == "my-key"));
    }

    /// A release build must keep secrets in the Keychain whatever the environment says: an env
    /// var that moves them into a plaintext file is a downgrade anyone who can set one gets free.
    #[test]
    fn a_release_build_ignores_the_plaintext_overrides() {
        assert_eq!(plaintext_override(Some("file"), false, false), None);
        assert_eq!(plaintext_override(None, true, false), None);
        assert_eq!(plaintext_override(Some("file"), true, false), None);
    }

    #[test]
    fn dev_and_e2e_builds_honor_the_plaintext_overrides() {
        assert_eq!(
            plaintext_override(Some("file"), false, true),
            Some("CMDR_SECRET_STORE=file")
        );
        assert_eq!(plaintext_override(None, true, true), Some("CMDR_E2E_MODE=1"));
        assert_eq!(plaintext_override(Some("keychain"), false, true), None);
        assert_eq!(plaintext_override(None, false, true), None);
    }
}

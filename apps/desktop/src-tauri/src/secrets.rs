//! The app's one secret store, [`store`]: which one it is comes from `cmdr-secrets`, by OS. Here is what the
//! app decides: the folder a file store goes in, whether this build honors the plaintext override, and
//! that a test never opens the real one. `crates/cmdr-secrets/CLAUDE.md`.

use std::path::PathBuf;
use std::sync::LazyLock;

// ❌ Not `open`: the rest of the app asks `store()` (`clippy.toml` holds that too).
pub(crate) use cmdr_secrets::{SecretStore, SecretStoreError, item_name};
use cmdr_secrets::{StoreSetup, open};

/// Set during `init_store()` when the store FELL BACK to a file for lack of a system
/// keyring, read by `is_file_backed()`. ❌ Not for a file store chosen on purpose.
static FILE_BACKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static STORE: LazyLock<Box<dyn SecretStore>> = LazyLock::new(init_store);

/// Returns the global secret store, initialized on first access.
pub fn store() -> &'static dyn SecretStore {
    &**STORE
}

/// Whether the store fell back to a file because there's no system keyring (a Linux
/// without a secret service, an unsupported platform), which the frontend tells the
/// person once. ❌ False for a file store chosen on purpose (tests, and dev and E2E
/// through `CMDR_SECRET_STORE=file`). Implicitly initializes the store.
pub fn is_file_backed() -> bool {
    let _ = store();
    FILE_BACKED.load(std::sync::atomic::Ordering::Relaxed)
}

// Under `cfg(test)` the production backend code below is compiled but unreachable at runtime past
// the early test return; allow the resulting warning rather than gating the body out.
#[cfg_attr(
    test,
    allow(
        unreachable_code,
        reason = "production backend selection stays compiled under test but is unreachable past the early `TestStore` return"
    )
)]
fn init_store() -> Box<dyn SecretStore> {
    // Tests must NEVER reach the real OS keychain. `STORE` is a process-global
    // `LazyLock`, so on macOS it would otherwise pin `KeychainStore` on whichever
    // secret-touching test accessed it first, and a later test would read the
    // developer's real Keychain entries (the flaky
    // `ai::api_keys::tests::has_reflects_save_and_delete` `!has("openai")` failure,
    // where the dev's real `openai` key made `has` true). `TestStore` resolves its
    // backing dir fresh per operation from `CMDR_DATA_DIR`, so a test's
    // `crate::test_support::isolate_secrets()` takes effect regardless of the global's
    // init order, and it panics when that var is unset rather than falling back to the
    // developer's real data dir.
    #[cfg(test)]
    {
        return Box::new(TestStore);
    }

    #[expect(clippy::disallowed_methods, reason = "the one place that opens the app's store")]
    let opened = open(StoreSetup {
        dir: secret_store_dir,
        e2e_mode: crate::test_mode::is_e2e_mode(),
        plaintext_override_honored: PLAINTEXT_OVERRIDE_HONORED,
    });
    FILE_BACKED.store(opened.fell_back_to_file, std::sync::atomic::Ordering::Relaxed);
    opened.store
}

/// Whether this build honors the plaintext-store overrides (`CMDR_SECRET_STORE=file`, `CMDR_E2E_MODE=1`).
/// Dev builds and E2E builds do. A release build ignores them, so an environment variable can't
/// move a user's saved passwords and API keys out of the Keychain into a plaintext file.
const PLAINTEXT_OVERRIDE_HONORED: bool = cfg!(any(debug_assertions, feature = "playwright-e2e"));

/// Test-only secret store: never touches the OS keychain, and resolves its backing
/// dir fresh on every operation from `CMDR_DATA_DIR` (via `isolated_store_dir()`), so a
/// test's `crate::test_support::isolate_secrets()` takes effect no matter when the global
/// `STORE` was first initialized or which test ran first. Delegates to the plaintext file store,
/// whose own static `Mutex` serializes file access across the per-op instances.
#[cfg(test)]
struct TestStore;

#[cfg(test)]
impl SecretStore for TestStore {
    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretStoreError> {
        cmdr_secrets::testing::file_store(isolated_store_dir()).set(key, value)
    }

    fn get(&self, key: &str) -> Result<Vec<u8>, SecretStoreError> {
        cmdr_secrets::testing::file_store(isolated_store_dir()).get(key)
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        cmdr_secrets::testing::file_store(isolated_store_dir()).delete(key)
    }

    fn keys(&self) -> Result<Vec<String>, SecretStoreError> {
        cmdr_secrets::testing::file_store(isolated_store_dir()).keys()
    }
}

/// `TestStore`'s backing dir, which only ever exists when `CMDR_DATA_DIR` names one.
///
/// The fallback `secret_store_dir()` takes when the var is unset is the developer's REAL data dir,
/// and a test that lands there writes fixture credentials into their actual `secrets.json`. That
/// also self-poisons the suite: `commands::sftp` and `commands::webdav` both open with "nothing is
/// stored before anything is saved", true on a clean machine and false on every run after the
/// first. Panicking makes the missing isolation loud at the first store access instead.
#[cfg(test)]
fn isolated_store_dir() -> PathBuf {
    assert!(
        std::env::var_os("CMDR_DATA_DIR").is_some_and(|dir| !dir.is_empty()),
        "this test reaches the secret store without isolating it. Open it with \
         `let _secrets = crate::test_support::isolate_secrets();` and keep that binding alive for \
         the whole test."
    );
    secret_store_dir()
}

/// Returns the directory for file-based stores.
/// Respects `CMDR_DATA_DIR` env var, otherwise uses the platform data directory.
fn secret_store_dir() -> PathBuf {
    let dir = crate::config::standalone_app_data_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp").join(crate::config::BUNDLE_ID));

    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!(
            "Could not create secret store directory {}: {}",
            cmdr_fs::log_private::LogPrivate::dir_path(&dir),
            e
        );
    }

    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ❗ A file store chosen ON PURPOSE (tests, and dev and E2E through
    /// `CMDR_SECRET_STORE=file`) is not a fallback, so it announces none: the "stored
    /// locally, no system keyring" toast showed in dev, where the keyring was never
    /// missing (final QA). Only a store that fell back for lack of a keyring says so.
    #[test]
    fn a_file_store_chosen_on_purpose_is_not_a_fallback() {
        assert!(!is_file_backed());
    }

    /// `CMDR_DATA_DIR` is the whole isolation mechanism: if `secret_store_dir()` ever stopped
    /// honouring it, every test's `isolate_secrets()` would silently point back at the
    /// developer's real store.
    #[test]
    fn secret_store_dir_respects_the_data_dir_env_var() {
        let secrets = crate::test_support::isolate_secrets();
        assert_eq!(secret_store_dir(), secrets.as_ref());
    }

    /// Forgetting `isolate_secrets()` has to fail loudly, because the alternative is writing
    /// fixture credentials into the developer's real `secrets.json`.
    #[test]
    fn the_test_store_refuses_to_run_without_isolation() {
        // SAFETY: `std::env::set_var` is unsound only under concurrent env access. Each nextest
        // test runs in its own process, and this one is single-threaded, so nothing else can be
        // reading the environment while it clears the var.
        unsafe {
            std::env::remove_var("CMDR_DATA_DIR");
        }
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store().get("anything"))).is_err();
        assert!(panicked, "an unisolated store access has to panic, not fall back");
    }
}

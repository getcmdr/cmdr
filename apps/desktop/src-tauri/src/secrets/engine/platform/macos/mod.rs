//! macOS: the login Keychain, always.

mod keychain;

use crate::secrets::engine::{OpenedStore, SecretStoreError};
use log::info;
use std::path::PathBuf;

pub(crate) fn system_store(_dir: fn() -> PathBuf) -> OpenedStore {
    info!(target: "cmdr_lib::secrets::platform::imp", "Secret store: KeychainStore (macOS)");
    OpenedStore {
        store: Box::new(keychain::KeychainStore),
        fell_back_to_file: false,
    }
}

/// What the Keychain status `status` (an `OSStatus`) says about reading `key`.
pub(crate) fn classify_status(key: &str, status: i32) -> SecretStoreError {
    keychain::classify_security_error(key, security_framework::base::Error::from_code(status))
}

pub(crate) fn item_name() -> String {
    keychain::item_name().to_string()
}

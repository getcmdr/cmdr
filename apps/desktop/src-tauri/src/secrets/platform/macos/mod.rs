//! macOS: the login Keychain, always.

mod keychain;

use crate::secrets::{SecretStoreError, SystemStore};
use log::info;

pub(crate) fn system_store() -> SystemStore {
    info!("Secret store: KeychainStore (macOS)");
    SystemStore {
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

//! Linux: the Secret Service when one answers a write-read-delete probe, else the encrypted file
//! keyed by this machine's id.

mod keyring;

use crate::secrets::engine::{OpenedStore, encrypted_file};
use log::info;
use std::path::PathBuf;

pub(crate) fn system_store(dir: fn() -> PathBuf) -> OpenedStore {
    if keyring::KeyringStore::is_available() {
        info!(target: "cmdr_lib::secrets::platform::imp", "Secret store: KeyringStore (Linux Secret Service)");
        return OpenedStore {
            store: Box::new(keyring::KeyringStore),
            fell_back_to_file: false,
        };
    }
    let dir = dir();
    info!(target: "cmdr_lib::secrets::platform::imp", "Secret store: EncryptedFileStore (Linux fallback, no secret service)");
    OpenedStore {
        store: Box::new(encrypted_file::EncryptedFileStore::new(dir)),
        fell_back_to_file: true,
    }
}

/// Secret Service items carry the plain product name.
pub(crate) fn item_name() -> String {
    "Cmdr".to_string()
}

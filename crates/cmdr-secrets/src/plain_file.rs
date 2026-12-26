//! Plain JSON file backend for dev mode.
//!
//! Stores secrets as an unencrypted JSON file for convenience during development.
//! The file is private to the current user from its first byte (`cmdr_fs::private_file`: 0600 on
//! Unix, an owner-only DACL on Windows).

use super::{SecretStore, SecretStoreError};
use log::warn;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// Mutex for serializing file access across threads.
static FILE_STORE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

/// Internal serialization format: keys map to byte arrays (JSON number arrays).
#[derive(Serialize, Deserialize, Default, Debug)]
struct StoreContents(HashMap<String, Vec<u8>>);

/// Stores secrets as plain JSON on disk.
pub(crate) struct PlainFileStore {
    path: PathBuf,
}

impl PlainFileStore {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self {
            path: dir.join("secrets.json"),
        }
    }
}

fn read_store(path: &PathBuf) -> Result<StoreContents, SecretStoreError> {
    if !path.exists() {
        return Ok(StoreContents::default());
    }
    let data =
        std::fs::read(path).map_err(|e| SecretStoreError::Other(format!("Could not read secret file: {}", e)))?;
    // Pre-fix this swallowed the parse error and returned `default()`, which
    // then got persisted back on the next `set` — silent data loss on every
    // restart after a half-written file. Surface the error so callers see it;
    // leave the file in place for forensic inspection.
    serde_json::from_slice(&data).map_err(|e| {
        warn!(
            target: "cmdr_lib::secrets::plain_file",
            "Secret file at {} couldn't be parsed: {}; leaving in place",
            cmdr_fs::log_private::LogPrivate::file_path(path),
            e
        );
        SecretStoreError::Other(format!("Couldn't parse secret file: {}", e))
    })
}

fn write_store(path: &Path, contents: &StoreContents) -> Result<(), SecretStoreError> {
    let parent = path
        .parent()
        .ok_or_else(|| SecretStoreError::Other("Secret path has no parent directory".into()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| SecretStoreError::Other(format!("Could not create secret directory: {}", e)))?;

    let json = serde_json::to_string_pretty(contents)
        .map_err(|e| SecretStoreError::Other(format!("Could not serialize secrets: {}", e)))?;

    // Atomic and owner-only from the first byte (0o600 on unix, an owner-only DACL on Windows): a
    // fresh temp, fsynced, renamed into place. A crash before the rename leaves the original file
    // intact; pre-fix `std::fs::write` truncated first and the next launch silently dropped every
    // stored secret.
    cmdr_fs::private_file::write_atomically(path, json.as_bytes())
        .map_err(|e| SecretStoreError::Other(format!("Could not write secret file: {}", e)))
}

impl SecretStore for PlainFileStore {
    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretStoreError> {
        let _lock = FILE_STORE_LOCK
            .lock()
            .map_err(|e| SecretStoreError::Other(format!("Lock error: {}", e)))?;
        let mut contents = read_store(&self.path)?;
        contents.0.insert(key.to_string(), value.to_vec());
        write_store(&self.path, &contents)
    }

    fn get(&self, key: &str) -> Result<Vec<u8>, SecretStoreError> {
        let _lock = FILE_STORE_LOCK
            .lock()
            .map_err(|e| SecretStoreError::Other(format!("Lock error: {}", e)))?;
        let contents = read_store(&self.path)?;
        contents
            .0
            .get(key)
            .cloned()
            .ok_or_else(|| SecretStoreError::NotFound(format!("No secret found for key: {}", key)))
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        let _lock = FILE_STORE_LOCK
            .lock()
            .map_err(|e| SecretStoreError::Other(format!("Lock error: {}", e)))?;
        let mut contents = read_store(&self.path)?;
        if contents.0.remove(key).is_none() {
            return Err(SecretStoreError::NotFound(format!("No secret found for key: {}", key)));
        }
        write_store(&self.path, &contents)
    }

    fn keys(&self) -> Result<Vec<String>, SecretStoreError> {
        let _lock = FILE_STORE_LOCK
            .lock()
            .map_err(|e| SecretStoreError::Other(format!("Lock error: {}", e)))?;
        Ok(read_store(&self.path)?.0.into_keys().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::TestDir;

    #[test]
    fn test_store_contents_serde_roundtrip() {
        let mut contents = StoreContents::default();
        contents.0.insert("key1".to_string(), b"hello".to_vec());

        let json = serde_json::to_string_pretty(&contents).unwrap();
        let parsed: StoreContents = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.0.get("key1").unwrap(), b"hello");
    }

    #[test]
    fn test_read_store_missing_file() {
        let contents = read_store(&PathBuf::from("/tmp/nonexistent-cmdr-test-secrets.json")).unwrap();
        assert!(contents.0.is_empty());
    }

    #[test]
    fn test_read_store_corrupt_file_returns_error_not_default() {
        // Regression for the low-severity audit finding: pre-fix, a corrupt
        // (half-written) secrets.json would parse-fail and silently get
        // replaced with `StoreContents::default()` on the next `set`, losing
        // every SMB credential and AI API key on disk.
        let dir = TestDir::new("test-plain-file-corrupt");
        let path = dir.join("secrets.json");
        std::fs::write(&path, b"{\"bad\":json,").unwrap();

        let result = read_store(&path);
        assert!(
            matches!(result, Err(SecretStoreError::Other(_))),
            "corrupt file must surface an error, got {:?}",
            result
        );

        // The file must NOT be replaced by the read.
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"{\"bad\":json,",
            "corrupt file must stay on disk for forensic inspection"
        );
    }

    #[test]
    fn test_write_store_uses_atomic_rename() {
        // Regression for the low-severity audit finding: the write must go
        // through a temp file + rename so a crash mid-write can't truncate
        // the on-disk secrets and lose everything.
        let dir = TestDir::new("test-plain-file-atomic");

        let store = PlainFileStore::new(dir.to_path_buf());
        store.set("k", b"v").unwrap();

        // The final secrets file is in place.
        assert!(dir.join("secrets.json").exists());

        // No temp files remain after a successful write.
        let leftover_temps: Vec<_> = cmdr_fs::dir_read::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains("cmdr-tmp-"))
            .collect();
        assert!(leftover_temps.is_empty(), "atomic write must clean up its temp file");

        assert!(
            cmdr_fs::private_file::is_private_to_current_user(&dir.join("secrets.json")).unwrap(),
            "secrets file must be owner-only from creation"
        );
        #[cfg(unix)] // POSIX modes.
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("secrets.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "secrets file must be 0o600 from creation");
        }
    }

    #[test]
    fn test_plain_file_store_roundtrip() {
        let dir = TestDir::new("test-plain-file-store");

        let store = PlainFileStore::new(dir.to_path_buf());

        // Set and get
        store.set("test-key", b"test-value").unwrap();
        let value = store.get("test-key").unwrap();
        assert_eq!(value, b"test-value");

        // Overwrite
        store.set("test-key", b"new-value").unwrap();
        let value = store.get("test-key").unwrap();
        assert_eq!(value, b"new-value");

        // Delete
        store.delete("test-key").unwrap();
        assert!(matches!(store.get("test-key"), Err(SecretStoreError::NotFound(_))));

        // Delete non-existent
        assert!(matches!(
            store.delete("no-such-key"),
            Err(SecretStoreError::NotFound(_))
        ));
    }

    /// "Delete all Cmdr data" finds what to delete through `keys`, so a key it misses is a
    /// password that survives the wipe.
    #[test]
    fn keys_lists_every_stored_key_and_nothing_else() {
        let dir = TestDir::new("plain-file-keys");
        let store = PlainFileStore::new(dir.to_path_buf());
        assert!(store.keys().unwrap().is_empty(), "no file yet means no keys");

        store.set("smb://nas/share", b"a").unwrap();
        store.set("license.key", b"b").unwrap();
        store.set("gone", b"c").unwrap();
        store.delete("gone").unwrap();

        let mut keys = store.keys().unwrap();
        keys.sort();
        assert_eq!(keys, vec!["license.key".to_string(), "smb://nas/share".to_string()]);
    }
}

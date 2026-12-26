//! The flip record on disk: `fkey-mode-flip.json` in the data dir, present exactly while a flip
//! may be in force. The guard process reads the same file, so its path travels in the guard's argv.

use std::io;
use std::path::PathBuf;

use super::controller::{FlipLedger, FlipRecord};

/// The record's file name in the data dir.
pub(crate) const FLIP_RECORD_FILE: &str = "fkey-mode-flip.json";

/// The record at one path.
pub(crate) struct FileLedger {
    path: PathBuf,
}

impl FileLedger {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn temp_path(&self) -> PathBuf {
        let mut name = self.path.as_os_str().to_owned();
        name.push(".tmp");
        PathBuf::from(name) // allowed-native-text: the native data-dir path plus a suffix, never app text
    }
}

impl FlipLedger for FileLedger {
    /// An unreadable or unparseable file reads as no record: a garbled record can't say what to
    /// restore, and the guard and the next launch must never write a guess.
    fn load(&self) -> Option<FlipRecord> {
        let contents = std::fs::read_to_string(&self.path).ok()?;
        serde_json::from_str(&contents).ok()
    }

    /// Durable before it returns (temp, fsync, rename), because the flip follows it.
    fn save(&self, record: &FlipRecord) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string(record).map_err(io::Error::other)?;
        cmdr_fs::durable::durable_write_json(&self.path, &self.temp_path(), &json)
    }

    fn clear(&self) -> io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fkey_mode::controller::FunctionKeyMode;
    use crate::test_support::TestDir;

    fn record() -> FlipRecord {
        FlipRecord {
            restore_to: FunctionKeyMode::Media,
            boot_session: Some("boot-a".to_string()),
        }
    }

    #[test]
    fn a_saved_record_loads_back_and_clearing_removes_it() {
        let dir = TestDir::new("fkey-ledger-roundtrip");
        let ledger = FileLedger::new(dir.join(FLIP_RECORD_FILE));

        assert_eq!(ledger.load(), None);
        ledger.save(&record()).unwrap();
        assert_eq!(ledger.load(), Some(record()));
        ledger.clear().unwrap();
        assert_eq!(ledger.load(), None);
        assert!(!ledger.temp_path().exists(), "no temp left behind");
    }

    #[test]
    fn clearing_a_missing_record_is_fine() {
        let dir = TestDir::new("fkey-ledger-missing");
        let ledger = FileLedger::new(dir.join(FLIP_RECORD_FILE));
        ledger.clear().unwrap();
    }

    #[test]
    fn a_garbled_record_reads_as_none() {
        let dir = TestDir::new("fkey-ledger-garbled");
        let ledger = FileLedger::new(dir.join(FLIP_RECORD_FILE));
        std::fs::write(&ledger.path, "{not json").unwrap();
        assert_eq!(ledger.load(), None);
    }

    #[test]
    fn the_file_format_is_stable_for_the_guard_of_an_older_build() {
        // A guard spawned by the build before an update reads the record the new build wrote.
        let json = serde_json::to_string(&record()).unwrap();
        assert_eq!(json, r#"{"restoreTo":"media","bootSession":"boot-a"}"#);
    }
}

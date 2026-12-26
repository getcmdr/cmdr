//! How the open rules' and "Send to"'s lists read and write their files: through `state_recovery`,
//! which sets a file that won't read aside, tells the person once, and never lets it be saved over.
//! The one place the file tools meet it.

use std::path::Path;

use crate::file_system::state_files::{Found, StateFiles, WriteRefusal};
use crate::state_recovery::{StateFile, StateRead, StateWriteError, read_state_file, write_state_file};

/// `open-with-rules.json`.
pub(crate) const OPEN_RULES: StateFiles = StateFiles {
    read: |path, parse| read(path, StateFile::OpenWithRules, parse),
    write,
};

/// `send-to-apps.json`.
pub(crate) const SEND_TO: StateFiles = StateFiles {
    read: |path, parse| read(path, StateFile::SendToApps, parse),
    write,
};

fn read(path: &Path, file: StateFile, parse: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Found {
    match read_state_file(path, file, parse) {
        StateRead::Read(()) => Found::Read,
        StateRead::Missing | StateRead::SetAside | StateRead::Held => Found::Nothing,
    }
}

fn write(path: &Path, json: &str) -> Result<(), WriteRefusal> {
    write_state_file(path, json).map_err(|e| match e {
        StateWriteError::NotLoaded => WriteRefusal::NotLoaded,
        StateWriteError::Io(e) => WriteRefusal::Io(e),
    })
}

#[cfg(test)]
#[path = "state_files_test.rs"]
mod tests;

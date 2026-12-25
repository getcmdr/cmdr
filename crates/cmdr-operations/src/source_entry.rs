//! One top-level source as a local start's pre-flight read it (`preflight.rs`): its
//! `lstat`, once, which every pre-flight question answers from. A leaf: the
//! validators and the Locked scan read it, so it names no operation state.

use cmdr_fs::disk as fs;
use std::path::{Path, PathBuf};

use super::types::WriteOperationError;

/// One top-level source as the pass read it.
#[derive(Debug)]
pub(crate) struct SourceEntry {
    pub(crate) path: PathBuf,
    /// Its own `lstat`, ❌ never through a link, or why it couldn't be read.
    read: Result<fs::Metadata, std::io::ErrorKind>,
}

impl SourceEntry {
    pub(crate) fn read(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            read: fs::symlink_metadata(path).map_err(|error| error.kind()),
        }
    }

    /// Its own `lstat`; `None` when nothing stands there or it can't be read.
    pub(crate) fn lstat(&self) -> Option<&fs::Metadata> {
        self.read.as_ref().ok()
    }

    /// Nothing stands at its path (`NotFound`), as against one that can't be read:
    /// a delete counts a gone item done (`delete/already_gone.rs`), ❌ never an
    /// unreadable one.
    pub(crate) fn is_gone(&self) -> bool {
        matches!(self.read, Err(std::io::ErrorKind::NotFound))
    }

    /// A folder in its own right, ❌ never a link to one (`validation::is_real_directory`).
    pub(crate) fn is_real_directory(&self) -> bool {
        self.lstat().is_some_and(fs::Metadata::is_dir)
    }

    /// Its metadata with a link followed, what `fs::metadata` answers: the `lstat`
    /// itself unless it's a link, which alone pays a second read.
    pub(crate) fn followed(&self) -> Option<fs::Metadata> {
        match self.lstat() {
            Some(lstat) if lstat.file_type().is_symlink() => fs::metadata(&self.path).ok(),
            other => other.cloned(),
        }
    }
}

/// Refuses the first source that isn't there (`SourceNotFound`), off the pass, or that no lookup
/// finds though its folder lists it (`ItemOutOfReach`).
pub(crate) fn refuse_missing<'e>(
    entries: impl IntoIterator<Item = &'e SourceEntry>,
) -> Result<(), WriteOperationError> {
    match entries.into_iter().find(|entry| entry.lstat().is_none()) {
        Some(missing) => {
            let path = crate::wire_paths::engine_text(&missing.path);
            Err(
                match missing.is_gone() && matches!(cmdr_fs::listed_once::out_of_reach(&missing.path), Ok(true)) {
                    true => WriteOperationError::ItemOutOfReach { path },
                    false => WriteOperationError::SourceNotFound { path },
                },
            )
        }
        None => Ok(()),
    }
}

//! The boundary confirm as the host asks it: one snapshot of the name table, the
//! memory of what added names' bytes were, and where their decoding runs.
//!
//! A host holds one [`AddedFormatMemo`] for its life and builds an [`ArchiveConfirmer`]
//! per route from it and the table in force; an added name's bytes decode on the
//! runtime a remote confirm is handed. Every question a route asks
//! then reads the SAME table (a push mid-route can't split one route across two
//! tables), and a test hands in a table of its own, ❌ never the process-wide one
//! (`docs/testing.md` § "Calling a walk-everything global mutator from a test").
//!
//! The memo is what keeps detection by bytes cheap: an added name is sniffed once
//! per file IDENTITY (size and modification time), so resolving a path inside it
//! again reads nothing, and a file replaced under the same name (a zip that became a
//! 7z) is sniffed again. `DETAILS.md` § "Archive extensions the person added".

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic, RelativeAppPathBuf};
use cmdr_fs::archive_format::{AddedKind, ArchiveExtensions, NameVerdict, archive_boundary_candidates_at_in};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{TransportFault, Volume};

use super::boundary::{ARCHIVE_MAGIC_PREFIX_LEN, bytes_match_archive_magic, file_matches_archive_magic, native_of};
use super::read::ArchiveFormat;

/// What a file's identity is, for the memo: its size and its modification time, as
/// precisely as its volume reports one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Identity {
    size: Option<u64>,
    modified: Option<u128>,
}

/// How many files the memo remembers before it drops the oldest.
const MEMO_CAPACITY: usize = 256;

#[derive(Default)]
struct MemoMap {
    by_key: HashMap<String, (Identity, Option<ArchiveFormat>)>,
    order: VecDeque<String>,
}

/// What the bytes of files with an added name were found to be, per file identity:
/// the format DETECTED (`None` for "no archive"), before the row's kind maps it
/// ([`AddedKind::registered_format`]), so moving an extension between rows needs no
/// new read. A failed read or a cloud-only file is never remembered. One per host;
/// the archive crate keeps no state of its own.
// DEFAULT-OK: an empty memo remembers nothing, which is true: nothing was read yet.
#[derive(Default)]
pub struct AddedFormatMemo {
    map: Mutex<MemoMap>,
}

impl AddedFormatMemo {
    fn get(&self, key: &str, identity: Identity) -> Option<Option<ArchiveFormat>> {
        let map = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        let (seen, format) = map.by_key.get(key)?;
        (*seen == identity).then_some(*format)
    }

    fn put(&self, key: &str, identity: Identity, format: Option<ArchiveFormat>) {
        let mut map = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        if map.by_key.insert(key.to_owned(), (identity, format)).is_none() {
            map.order.push_back(key.to_owned());
            if map.order.len() > MEMO_CAPACITY
                && let Some(oldest) = map.order.pop_front()
            {
                map.by_key.remove(&oldest);
            }
        }
    }
}

/// The boundary confirm a host routes with: the parent-aware "is this component a
/// real archive, and which format?", under one table snapshot. Cheap to clone, so a
/// blocking task can own one.
#[derive(Clone)]
pub struct ArchiveConfirmer {
    table: Arc<ArchiveExtensions>,
    memo: Arc<AddedFormatMemo>,
}

impl ArchiveConfirmer {
    /// A confirm that reads names by `table` and remembers added names' formats in
    /// `memo`.
    pub fn new(table: Arc<ArchiveExtensions>, memo: Arc<AddedFormatMemo>) -> Self {
        Self { table, memo }
    }

    /// The name table this confirm reads.
    pub fn table(&self) -> &ArchiveExtensions {
        &self.table
    }

    /// The split when `path` crosses into a confirmed archive on this machine's disk,
    /// with the format it was confirmed as (the name's for a built-in suffix, the
    /// bytes' for an added one). The archive file crosses to the OS at
    /// [`AppPath::to_native`]; a path the OS can't open (a scheme path) is no archive
    /// here. A FOLDER named like an archive (`mods.ktmod/`) is skipped for the next
    /// archive-named name to its right; anything else that isn't a confirmed file ends
    /// the scan. Blocking (a stat and a read), so a host asks it off the executor.
    pub fn confirm_on_disk(&self, path: &AppPath) -> Option<(AppPathBuf, RelativeAppPathBuf, ArchiveFormat)> {
        for (archive, inner) in archive_boundary_candidates_at_in(&self.table, path) {
            let native = native_of(&archive).ok()?;
            let meta = cmdr_fs::disk::metadata(&native).ok()?;
            if meta.is_dir() {
                continue;
            }
            if !meta.is_file() {
                return None;
            }
            let verdict = self.verdict_at(&archive)?;
            let format = self.local_file_format(&native, &meta, verdict)?;
            return Some((archive, inner, format));
        }
        None
    }

    /// [`confirm_on_disk`](Self::confirm_on_disk) for a path on `parent`: forks on
    /// `parent.supports_local_fs_access()`, ❌ never on whether the path happens to
    /// open locally. A local parent takes the `std::fs` confirm; a remote one confirms
    /// through its own I/O ([`confirm_remote`](Self::confirm_remote)), so a
    /// direct-SMB parent never reads through its possibly-hung OS mount. No
    /// archive-named component means no I/O at all. An added name's bytes decode on
    /// `runtime`'s blocking pool.
    ///
    /// # Errors
    ///
    /// The fault that kept `parent` from saying (the connection dropped, a timeout): the
    /// boundary is neither confirmed nor ruled out, so ❌ never treat it as no archive.
    pub async fn confirm_on_parent(
        &self,
        parent: &dyn Volume,
        path: &AppPath,
        runtime: &Runtime,
    ) -> Result<Option<(AppPathBuf, RelativeAppPathBuf, ArchiveFormat)>, TransportFault> {
        if parent.supports_local_fs_access() {
            return Ok(self.confirm_on_disk(path));
        }
        for (archive, inner) in archive_boundary_candidates_at_in(&self.table, path) {
            let meta = match parent.get_metadata(&archive).await {
                Ok(meta) => meta,
                Err(error) => return error.transport_fault().map_or(Ok(None), Err),
            };
            if meta.is_directory {
                continue;
            }
            let format = self.remote_file_format(parent, &archive, &meta, runtime).await;
            return Ok(format.map(|format| (archive, inner, format)));
        }
        Ok(None)
    }

    /// The format `archive_path` on a REMOTE `parent` is confirmed as, when it's a
    /// real, browsable archive, through the parent's own I/O: the component must be a
    /// FILE (a directory named `foo.zip` loses to normal navigation) whose first bytes
    /// carry the format's magic.
    ///
    /// **A built-in name routes on a read it can't make** (`NotSupported`, a transient
    /// fault): the file can't be ruled out, so the archive layer re-attempts the read
    /// while parsing and refuses typed if it's truly unreadable. Only a SUCCESSFUL read
    /// whose bytes don't match declines. **A name the person ADDED has no format to fall
    /// back on**, so its bytes decide alone (`crate::detect`, remembered per identity):
    /// read by position, or from the start of a read stream on a parent with no
    /// positioned reads (an entry of another archive). A failed read, or bytes no
    /// format reads, leave it a plain file.
    pub async fn confirm_remote(
        &self,
        parent: &dyn Volume,
        archive_path: &AppPath,
        runtime: &Runtime,
    ) -> Option<ArchiveFormat> {
        match parent.get_metadata(archive_path).await {
            Ok(meta) if !meta.is_directory => self.remote_file_format(parent, archive_path, &meta, runtime).await,
            // A real remote folder named `foo.zip`, a missing file, or a metadata
            // fault: don't route.
            _ => None,
        }
    }

    /// What `path`'s last name says about being an archive under this confirm's
    /// table, read as its native text.
    pub(crate) fn verdict_at(&self, path: &AppPath) -> Option<NameVerdict> {
        self.table.verdict(&path.file_name()?.native_text()?)
    }

    /// The format of the local FILE at `native` (with its metadata `meta`), whose name
    /// gave `verdict` ([`local_file_format`]).
    fn local_file_format(
        &self,
        native: &Path,
        meta: &std::fs::Metadata,
        verdict: NameVerdict,
    ) -> Option<ArchiveFormat> {
        local_file_format(native, meta, verdict, Some(&self.memo))
    }

    /// The format of the file `archive_path` on a remote `parent` (with its entry
    /// `meta`), by its name's verdict ([`confirm_remote`](Self::confirm_remote)).
    async fn remote_file_format(
        &self,
        parent: &dyn Volume,
        archive_path: &AppPath,
        meta: &cmdr_fs::entry::FileEntry,
        runtime: &Runtime,
    ) -> Option<ArchiveFormat> {
        let kind: AddedKind = match self.verdict_at(archive_path)? {
            NameVerdict::Known(format) => {
                return match parent.read_range(archive_path, 0, ARCHIVE_MAGIC_PREFIX_LEN).await {
                    Ok(bytes) => bytes_match_archive_magic(format, &bytes).then_some(format),
                    // Can't sniff: route, and let the archive layer refuse typed.
                    Err(_) => Some(format),
                };
            }
            NameVerdict::Added(kind) => kind,
        };
        let key = format!("remote:{}", archive_path.wire());
        let identity = Identity {
            size: meta.size,
            modified: meta.modified_at.map(u128::from),
        };
        let detected = match self.memo.get(&key, identity) {
            Some(remembered) => remembered,
            None => {
                let detected = crate::detect::detect_format_on(parent, archive_path, runtime).await;
                // A read that failed answered `None` too; only a decided answer is
                // remembered, so a fault is asked again.
                if let Some(format) = detected {
                    self.memo.put(&key, identity, Some(format));
                }
                detected
            }
        };
        detected.map(|format| kind.registered_format(format))
    }
}

/// The format of the local FILE at `native` (with its metadata `meta`), whose name gave
/// `verdict`: a built-in name's when its magic matches (by [`file_matches_archive_magic`]'s
/// rules: a cloud-only file and a failed read go by the name), an added name's by its
/// bytes alone (remembered in `memo` per identity, when there is one). A cloud-only file
/// or a failed read leaves an added name a plain file: there's no name to fall back on.
pub(crate) fn local_file_format(
    native: &Path,
    meta: &std::fs::Metadata,
    verdict: NameVerdict,
    memo: Option<&AddedFormatMemo>,
) -> Option<ArchiveFormat> {
    let kind = match verdict {
        NameVerdict::Known(format) => return file_matches_archive_magic(native, format).then_some(format),
        NameVerdict::Added(kind) => kind,
    };
    if cmdr_fs::cloud_files::is_online_only_at(native) {
        return None;
    }
    let key = format!("local:{}", native.to_string_lossy());
    let identity = Identity {
        size: Some(meta.len()),
        modified: meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|since| since.as_nanos()),
    };
    let detected = match memo.and_then(|memo| memo.get(&key, identity)) {
        Some(remembered) => remembered,
        None => {
            let mut failed = false;
            let detected = crate::detect::detect_format_with(|len| {
                super::boundary::read_prefix(native, len).inspect_err(|_| failed = true)
            });
            if !failed && let Some(memo) = memo {
                memo.put(&key, identity, detected);
            }
            detected
        }
    };
    detected.map(|format| kind.registered_format(format))
}

#[cfg(test)]
#[path = "confirmer_test.rs"]
mod tests;

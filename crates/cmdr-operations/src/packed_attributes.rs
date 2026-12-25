//! Whether an original that isn't on a local disk wears something its archive doesn't hold. A
//! compress writes no sidecar for one (`archive_edit/fresh_zip.rs`), so anything a person would
//! miss (`would_be_missed`) keeps it ([`are_plain`]). A move into a zip does write one, off the copy
//! it pulled, so there the values are compared ([`are_held`]). A local one is judged beside its
//! `lstat` (`packed_originals.rs`).

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::time::Duration;

use cmdr_archive::mutator::{
    AttributesPrint, FINDER_INFO_XATTR, RESOURCE_FORK_XATTR, apple_double_would_be_missed, archive_holds_xattrs,
    may_be_missed,
};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_error::LogError;
use cmdr_fs::metadata::Xattr;
use cmdr_fs::volume::{Volume, VolumeError, XattrReadMode};

/// How many items one ask covers: enough that a slow server answers them together, few enough
/// that the answers are still fresh when the last of them goes.
const ASKED_TOGETHER: usize = 256;
/// The longest `._name` read whole, as long as any sidecar in an archive.
const LONGEST_SIDECAR: u64 = 16 * 1024 * 1024;

/// Whether each of `paths` is without anything a person would miss, in order. A path that couldn't
/// say isn't. No frame on a volume that stores no xattrs.
///
/// # Errors
///
/// When the volume went away or the operation stopped: ask again, ❌ never read as an answer.
pub(crate) async fn are_plain(volume: &dyn Volume, paths: &[AppPathBuf]) -> Result<Vec<bool>, VolumeError> {
    are_held(volume, paths, &|_| None).await
}

/// What an archive holds of an original's xattrs; `None` for one it holds none of.
pub(crate) type HeldOf<'a> = &'a (dyn Fn(&AppPath) -> Option<AttributesPrint> + Sync);

/// Whether an archive, which holds `held_of` each of `paths`, holds everything a person would miss of
/// it, in order: the values compared, for a zip that did get a server's attributes. Everything else
/// as in [`are_plain`]. Values are read only where the names leave a doubt.
///
/// # Errors
///
/// As [`are_plain`].
pub(crate) async fn are_held(
    volume: &dyn Volume,
    paths: &[AppPathBuf],
    held_of: HeldOf<'_>,
) -> Result<Vec<bool>, VolumeError> {
    let mut held = Vec::with_capacity(paths.len());
    // By name, so one read covers every item that has it. A `BTreeMap` for a steady order.
    let mut to_read: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut doubts: BTreeMap<usize, (Option<AttributesPrint>, Vec<Xattr>)> = BTreeMap::new();
    for (index, names) in volume.list_xattrs_many(paths).await.into_iter().enumerate() {
        let names = match names {
            Ok(names) => names,
            Err(error) => {
                // One that's gone has nothing left to lose; its delete finds that out.
                held.push(matches!(settle(error)?, VolumeError::NotFound(_)));
                continue;
            }
        };
        let worth: Vec<String> = names.into_iter().filter(|name| may_be_missed(name)).collect();
        held.push(worth.is_empty());
        let in_archive = held_of(&paths[index]);
        // Finder Info mostly says nothing. Anything else that the archive has none of is missing.
        if worth.is_empty() || (in_archive.is_none() && worth.iter().any(|name| name != FINDER_INFO_XATTR)) {
            continue;
        }
        doubts.insert(index, (in_archive, Vec::with_capacity(worth.len())));
        for name in worth {
            to_read.entry(name).or_default().push(index);
        }
    }
    for (name, indexes) in to_read {
        // A resource fork can be many MB, so ❌ never more than one of those in memory.
        let together = if name == RESOURCE_FORK_XATTR { 1 } else { ASKED_TOGETHER };
        for asked in indexes.chunks(together) {
            let asked: Vec<usize> = asked
                .iter()
                .copied()
                .filter(|index| doubts.contains_key(index))
                .collect();
            let of: Vec<AppPathBuf> = asked.iter().map(|index| paths[*index].clone()).collect();
            let values = volume.read_xattr_many(&of, &name, XattrReadMode::Verified).await;
            for (index, value) in asked.into_iter().zip(values) {
                match value {
                    Ok(None) => {}
                    Ok(Some(value)) => {
                        if let Some((_, xattrs)) = doubts.get_mut(&index) {
                            xattrs.push(Xattr {
                                // allowed-native-text: an xattr key, not a path
                                name: OsString::from(&name),
                                value,
                            });
                        }
                    }
                    Err(error) => {
                        held[index] = matches!(settle(error)?, VolumeError::NotFound(_));
                        doubts.remove(&index);
                    }
                }
            }
        }
    }
    for (index, (in_archive, xattrs)) in doubts {
        held[index] = archive_holds_xattrs(&xattrs, in_archive.as_ref());
    }
    Ok(held)
}

/// An error that's an answer about one path, or the `Err` that ends the ask.
fn settle(error: VolumeError) -> Result<VolumeError, VolumeError> {
    if error.transport_fault().is_some() || matches!(error, VolumeError::Cancelled(_)) {
        return Err(error);
    }
    log::debug!(target: "delete", "an original's attributes didn't read: {}", LogError(&error));
    Ok(error)
}

/// Whether the `._name` file at `path`, which the archive doesn't have, is without anything
/// a person would miss. One that can't be read, or isn't an AppleDouble file, isn't.
///
/// # Errors
///
/// As [`are_plain`].
pub(crate) async fn is_plain_sidecar(
    volume: &dyn Volume,
    path: &AppPath,
    listed: &FileEntry,
) -> Result<bool, VolumeError> {
    if listed.size.is_none_or(|size| size > LONGEST_SIDECAR) {
        return Ok(false);
    }
    let read = async {
        let mut stream = volume.open_read_stream(path).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend(chunk?);
            if bytes.len() as u64 > LONGEST_SIDECAR {
                return Ok(None);
            }
        }
        Ok::<_, VolumeError>(Some(bytes))
    };
    match read.await {
        Ok(bytes) => Ok(bytes.is_some_and(|bytes| !apple_double_would_be_missed(&bytes))),
        Err(error) => settle(error).map(|_| false),
    }
}

/// The answers of the last ask, each good for one use.
// DEFAULT-OK: nothing asked yet
#[derive(Default)]
pub(crate) struct Answers {
    held: HashMap<AppPathBuf, bool>,
    asked_at: Option<crate::rt::Instant>,
    took: Duration,
}

impl Answers {
    /// Whether the archive holds everything a person would miss of `file` ([`are_held`]). Asks about the files `with_later` names
    /// in the same go (`file` first, [`ASKED_TOGETHER`] at most), and again once the answers are
    /// over `fresh` old (ten times what an ask takes, for a slow server).
    ///
    /// # Errors
    ///
    /// As [`are_plain`].
    pub(crate) async fn is_held(
        &mut self,
        volume: &dyn Volume,
        file: &AppPath,
        held_of: HeldOf<'_>,
        with_later: impl FnOnce(usize) -> Vec<AppPathBuf>,
        fresh: Duration,
    ) -> Result<bool, VolumeError> {
        let stale = self
            .asked_at
            .is_none_or(|at| crate::rt::since(at) > fresh.max(self.took * 10));
        if !stale && let Some(held) = self.held.remove(file) {
            return Ok(held);
        }
        let asked = with_later(ASKED_TOGETHER);
        let asked_at = crate::rt::now();
        let answers = are_held(volume, &asked, held_of).await?;
        self.took = crate::rt::since(asked_at);
        self.asked_at = Some(asked_at);
        self.held = asked.into_iter().zip(answers).collect();
        Ok(self.held.remove(file).unwrap_or(false))
    }

    /// Lets go of every answer: the server went away since.
    pub(crate) fn forget(&mut self) {
        self.held.clear();
    }
}

#[cfg(test)]
#[path = "packed_attributes_tests.rs"]
mod tests;

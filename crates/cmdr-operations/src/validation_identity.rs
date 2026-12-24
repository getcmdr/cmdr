//! Whether two local paths are one item, by file id: what a copy duplicates, a move leaves in
//! place, and an Overwrite never replaces with itself.

use std::path::Path;

use cmdr_fs::disk as fs;
use cmdr_fs::file_identity::{FileId, Follow, Sameness};

use super::is_real_directory;
use crate::types::{TransferLeaves, WriteOperationError};

/// Whether `source` would land on ITSELF at `destination` (one node, by [`proven_id`]),
/// the self-collision a copy answers by duplicating and a move by leaving it in place.
///
/// Only a PROVEN `Same` counts. ❗ `Unknown` is not a self-collision: it's a name clash
/// like any other, which goes through the conflict flow, where an Overwrite then refuses
/// (`CantTellIfSameFile`) because the two might be one file. A path that isn't there
/// is no file at all, so nothing lands on it. `cmdr_fs::file_identity` module docs.
pub(crate) fn lands_on_itself(source: &Path, destination: &Path) -> bool {
    // The destination first: on a fresh one, nothing there settles it.
    proven_id(destination).is_some_and(|there| proven_id(source) == Some(there))
}

/// Whether `path` is a link itself, whatever it leads to.
pub(crate) fn is_a_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|entry| entry.file_type().is_symlink())
}

/// Whether a move of `source` to `destination` has nothing to do: [`lands_on_itself`], less a link
/// meeting what it leads to (or a second link there). Those are two entries, so one lands on the
/// other like any clash: called "already there", the link stayed and the person heard it had moved.
pub(crate) fn is_already_in_place(source: &Path, destination: &Path) -> bool {
    let entry = |path| FileId::at(path, Follow::NotLinks);
    lands_on_itself(source, destination)
        && match (entry(source), entry(destination)) {
            (Some(source), Some(destination)) => source == destination,
            _ => true,
        }
}

/// The proven id of the item at `path`, or `None` when nothing is there or the OS can't
/// give one. [`lands_on_itself`] for a batch: `lands_on_itself(s, d)` exactly when both ids
/// are `Some` and equal, so a caller hashes ids instead of pairing every source with every
/// destination.
///
/// A link is what it leads to, so another route to the item still finds it. One that leads
/// nowhere has only itself to be, and is that: called "not there", a broken link met a stranger
/// where it met itself, and an Overwrite took it. The two never mix, since what following
/// ends at is no link.
pub(crate) fn proven_id(path: &Path) -> Option<FileId> {
    match present_id(path) {
        Some(id) => id,
        None if is_a_link(path) => FileId::at(path, Follow::NotLinks),
        None => None,
    }
}

/// Whether `source` and `destination` (links followed) are one file, `None` when either
/// isn't there. Read by PATH (`FileId::read_at`), the one reader Windows answers (#1291).
/// `Unknown` is two existing paths the OS can't tell apart. Where the ids can't say, a
/// folder and a file still differ: one node is never both, so that pair is `Different`.
///
/// Asked once per file on every copy, so it costs what the `fs::metadata` pair it replaced
/// did: the destination first, since on a fresh copy it's absent and that one failed read
/// settles it. Only a read that fails for another reason (Windows refusing the handle), or
/// a filesystem with no ids, pays a second look.
pub(crate) fn file_sameness(source: &Path, destination: &Path) -> Option<Sameness> {
    let destination_id = present_id(destination)?;
    let source_id = present_id(source)?;
    Some(match (source_id, destination_id) {
        (Some(source), Some(destination)) if source == destination => Sameness::Same,
        (Some(_), Some(_)) => Sameness::Different,
        _ if kinds_differ(source, destination) => Sameness::Different,
        _ => Sameness::Unknown,
    })
}

/// Refuses replacing `existing` with `incoming` when the OS can't tell whether the two
/// are one file (`Unknown`): the replace would lose the very file it moves. A proven
/// `Same` never gets here, and `Different` or an absent side is an ordinary replace.
pub(crate) fn refuse_if_cant_tell(incoming: &Path, existing: &Path) -> Result<(), WriteOperationError> {
    match file_sameness(incoming, existing) {
        Some(Sameness::Unknown) => Err(WriteOperationError::CantTellIfSameFile {
            path: crate::wire_paths::engine_text(existing),
        }),
        _ => Ok(()),
    }
}

/// Refuses, before anything moves, a top-level folder headed for a folder of its name
/// that the OS can't tell from it. Two folders merge without a question, so the
/// conflict flow never gets to ask; and if the two are one folder, the merge walks a
/// tree into itself (and a cross-FS move then deletes the originals it merged onto).
pub(crate) fn refuse_merging_what_might_be_itself<'a>(
    // The top-level sources that are real folders: a file never merges.
    folders: impl IntoIterator<Item = &'a Path>,
    destination: &Path,
    leaves: &TransferLeaves,
) -> Result<(), WriteOperationError> {
    for source in folders {
        // allowed-std-join: the local engine's own disk, the join `move_gathered` makes
        let Some(landing) = leaves.leaf_of(source).map(|leaf| destination.join(leaf)) else {
            continue;
        };
        if is_real_directory(&landing) {
            refuse_if_cant_tell(source, &landing)?;
        }
    }
    Ok(())
}

/// Whether one of the two (links followed) is a folder and the other isn't. A stat
/// that fails answers `false`: it proves nothing, so the pair stays `Unknown`.
fn kinds_differ(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.is_dir() != b.is_dir(),
        _ => false,
    }
}

/// `None` when nothing stands at `path` (or it can't be stat'd at all), `Some(None)` when
/// something does but its id can't be read.
fn present_id(path: &Path) -> Option<Option<FileId>> {
    match FileId::read_at(path, Follow::Links) {
        Ok(id) => Some(id),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => fs::metadata(path).is_ok().then_some(None),
    }
}

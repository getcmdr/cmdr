//! What the stopped job this one repeats ("Copy the rest", "Move the rest") had brought over already.
//!
//! Its start is the whole job again, so it meets every file that landed. Nobody expects the rest to ask
//! about those or to copy them twice, so one that still looks the same on both sides stays as it is,
//! whatever the policy. One that changed on either side is a clash like any other. ❗ It only ever leaves
//! both files alone, ❌ it never settles that one may go: a move compares the two for that (`both_places.rs`).
//!
//! `DETAILS.md` § "The rest of a stopped job".

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cmdr_fs::disk;
use cmdr_fs::entry::FileEntry;

use crate::types::{Brought, WriteOperationError};

/// Whether an earlier run brought `source`, headed for the taken `place`, over already, with neither side
/// changed since. A side nobody can read is a clash's to report.
pub(crate) fn is_there_already(before: &Brought, source: &Path, place: &Path) -> bool {
    let Some(landed) = before.place_of(source, place) else {
        return false;
    };
    let (Ok(from), Ok(to)) = (disk::symlink_metadata(source), disk::symlink_metadata(landed)) else {
        return false;
    };
    if from.is_symlink() && to.is_symlink() {
        return matches!((disk::read_link(source), disk::read_link(landed)), (Ok(from), Ok(to)) if from == to);
    }
    let dates = (from.modified(), to.modified());
    let same_date = matches!(dates, (Ok(from), Ok(to)) if is_date_of_copy(from, to));
    from.is_file() && to.is_file() && from.len() == to.len() && same_date
}

/// Whether `landed` is the date a disk gives a copy of a file dated `original`: the same one, or as near as
/// the disk keeps it (FAT: even seconds, exFAT: hundredths).
fn is_date_of_copy(original: SystemTime, landed: SystemTime) -> bool {
    let apart = original
        .duration_since(landed)
        .unwrap_or_else(|landed_later| landed_later.duration());
    let since_epoch = landed.duration_since(UNIX_EPOCH).unwrap_or_default();
    let within = match (since_epoch.subsec_nanos(), since_epoch.as_secs() % 2) {
        (0, 0) => Duration::from_secs(2),
        (0, _) => Duration::from_secs(1),
        _ => Duration::from_millis(10),
    };
    apart < within
}

/// Whether `landed` still looks like the copy of `source`, both as their volumes list them. ❗ Without a
/// size or a date nobody can tell, and a date of 0 is none.
pub(crate) fn looks_like_its_copy(source: &FileEntry, landed: &FileEntry) -> bool {
    let are_files = [source, landed]
        .iter()
        .all(|entry| !entry.is_directory && !entry.is_symlink);
    let same_date = match (source.modified_at, landed.modified_at) {
        (Some(original @ 1..), Some(landed @ 1..)) => {
            original == landed || (landed % 2 == 0 && original.abs_diff(landed) == 1)
        }
        _ => false,
    };
    are_files && source.size.is_some() && source.size == landed.size && same_date
}

/// Whether what landed before a job stopped for `error` is sure to be whole. ❗ A drive that was pulled out
/// can have lost bytes it had only in its cache, under a name, a size, and a date that look right.
pub(crate) fn landed_whole(error: &WriteOperationError) -> bool {
    match error {
        WriteOperationError::DeviceDisconnected { .. }
        | WriteOperationError::MoveNotConfirmed { .. }
        | WriteOperationError::WriteNotConfirmed { .. } => false,
        WriteOperationError::NewFilesKept { cause, .. } | WriteOperationError::OriginalsKeptAside { cause, .. } => {
            landed_whole(cause)
        }
        _ => true,
    }
}

/// Whether a job stopped because it had no right to do something: read or write an item, or take an original
/// away. Its rest is worth a press once the person changed that, which needs no other error's cure.
pub(crate) fn is_a_missing_right(error: &WriteOperationError) -> bool {
    match error {
        WriteOperationError::PermissionDenied { .. } => true,
        WriteOperationError::SourceNotRemoved { cause, .. } | WriteOperationError::NewFilesKept { cause, .. } => {
            is_a_missing_right(cause)
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "brought_before_tests.rs"]
mod tests;

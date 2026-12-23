//! Validation helpers for write operations.
//!
//! Source/destination existence and type checks, the destination-inside-source
//! guard, writability and disk-space checks, same-file / same-filesystem inode
//! comparisons, path/name length limits, and symlink-loop detection.

use cmdr_fs::dir_read::hidden_loops::leads_back_to;
use cmdr_fs::disk as fs;
use cmdr_fs::file_identity::{FileId, Follow, NodeStat, Sameness, same_device, same_device_at};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::source_entry::SourceEntry;
use super::types::{PermissionSide, TransferLeaves, WriteOperationError};

/// Refuses a transfer two of whose top-level items would land under one name:
/// each one's leaf ([`TransferLeaves::leaf_of`]), the chosen name where there is
/// one, else its own. Two sources sharing an original name but named apart land
/// apart, since the native engines key each landing on its source
/// (`transfer/named_destination.rs`).
///
/// Two sources landing under one name both want `<destination>/<name>`, and
/// neither engine has an answer for that. A cross-filesystem move stages both
/// under that one name inside `.cmdr-staging-<op>/`, so the second one's children
/// meet the first one's staged files rather than an empty slot: they resolve as
/// conflicts against a copy the user never put there, and the rename phase then
/// looks for a staged tree the first source already carried away. Refusing up
/// front is the only outcome that doesn't ask the user about a clash they didn't
/// create.
///
/// Byte-exact names only. Whether two names differing in case or normalization
/// are one file is the destination filesystem's call, not ours — the same rule
/// `DestNameIndex` follows for a fold-only match — and refusing them here would
/// block a legitimate transfer onto a case-sensitive volume. Names chosen per
/// source are also folded, at the start (`leaf_validation::validate_transfer_leaves`).
pub(crate) fn validate_landings_are_distinct(
    sources: &[PathBuf],
    leaves: &TransferLeaves,
) -> Result<(), WriteOperationError> {
    let mut seen: HashMap<&OsStr, &Path> = HashMap::new();
    for source in sources {
        // A chosen leaf no native name spells is refused, ❌ never joined as app text (`chosen_for`).
        if let Some(chosen) = leaves.chosen_text_without_native(source) {
            return Err(WriteOperationError::InvalidName {
                path: crate::wire_paths::engine_text(source),
                message: format!("Not a name this disk can hold: {chosen:?}").into(),
            });
        }
        // A path with no final component (`/`, a trailing `..`) can't be a
        // selected item; the existence check above already spoke for it.
        let Some(leaf) = leaves.leaf_of(source) else {
            continue;
        };
        if let Some(first) = seen.insert(leaf, source) {
            return Err(WriteOperationError::DuplicateSourceNames {
                name: leaf.to_string_lossy().into_owned(),
                first: crate::wire_paths::engine_text(first),
                second: crate::wire_paths::engine_text(source),
            });
        }
    }
    Ok(())
}

/// The first two of `sources` sharing a byte-exact own name: what
/// [`validate_landings_are_distinct`] refuses when every source keeps its name,
/// and what `TransferLeaves::check_own_names` asks ahead of a start.
pub(crate) fn first_shared_name<'a>(
    sources: impl IntoIterator<Item = &'a Path>,
) -> Option<(&'a OsStr, &'a Path, &'a Path)> {
    let mut seen: HashMap<&OsStr, &Path> = HashMap::new();
    for source in sources {
        let Some(name) = source.file_name() else {
            continue;
        };
        if let Some(first) = seen.insert(name, source) {
            return Some((name, first, source));
        }
    }
    None
}

/// Ensures the destination exists as a directory, creating it (and any missing
/// ancestors) when absent. This is the local copy/move paths' destination gate:
/// a transfer into a not-yet-existing folder creates it first, matching the
/// dialog's "this folder will be created" preview. A path that exists but isn't a
/// directory is rejected (we won't transfer into a file). Symlinks are followed,
/// so a symlink to a real directory is a valid destination.
///
/// A file where the destination, or a folder above it, should be is refused as
/// [`WriteOperationError::DestinationNotAFolder`] naming that file, the same
/// answer the volume engines give. The OS says only `ENOTDIR` (or `EEXIST`) for
/// the path it was asked about, so the file is looked for after the refusal and
/// the path that works pays nothing for it.
pub(crate) fn ensure_destination_dir(destination: &Path) -> Result<(), WriteOperationError> {
    // What a refusal becomes once it's known whether a file is in the way.
    let refused = |fallback: WriteOperationError| match file_in_the_way(destination) {
        Some(in_the_way) => WriteOperationError::DestinationNotAFolder {
            path: crate::wire_paths::engine_text(&in_the_way),
        },
        None => fallback,
    };
    match fs::metadata(destination) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(WriteOperationError::DestinationNotAFolder {
            path: crate::wire_paths::engine_text(destination),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(destination).map_err(|e| match e.kind() {
                // The folder that refused is an ANCESTOR (the deepest one that exists),
                // never the one we failed to create, so the probe walks up to find it.
                std::io::ErrorKind::PermissionDenied => WriteOperationError::permission_denied(
                    crate::wire_paths::engine_text(destination),
                    // The details text, read on every OS: the OS's own sentence. The
                    // advice is the catalog's, per OS (#1235).
                    format!("Couldn't create the destination folder: {e}"),
                    e.raw_os_error(),
                    refusing_folder(destination),
                    Some(PermissionSide::Destination),
                ),
                _ => refused(WriteOperationError::IoError {
                    path: crate::wire_paths::engine_text(destination),
                    message: format!("Couldn't create the destination folder: {e}").into(),
                }),
            })
        }
        Err(e) => Err(refused(WriteOperationError::IoError {
            path: crate::wire_paths::engine_text(destination),
            message: format!("Couldn't access the destination folder: {e}").into(),
        })),
    }
}

/// The nearest thing at or above `destination` that exists, when it doesn't
/// lead to a folder: the file a create tripped over. `None` when that nearest
/// thing is a folder (a link to one included), so the OS's own refusal stands.
fn file_in_the_way(destination: &Path) -> Option<PathBuf> {
    for level in destination.ancestors() {
        if level.as_os_str().is_empty() {
            break;
        }
        match fs::metadata(level) {
            Ok(meta) if meta.is_dir() => return None,
            Ok(_) => return Some(level.to_path_buf()),
            // A link to nothing holds the name without leading to a folder.
            Err(_) if fs::symlink_metadata(level).is_ok() => return Some(level.to_path_buf()),
            Err(_) => {}
        }
    }
    None
}

/// [`validate_destination_not_inside_sources`] for a caller with paths only: each source
/// read here.
pub(crate) fn validate_destination_not_inside_source(
    sources: &[PathBuf],
    destination: &Path,
) -> Result<(), WriteOperationError> {
    let entries: Vec<SourceEntry> = sources.iter().map(|source| SourceEntry::read(source)).collect();
    validate_destination_not_inside_sources(&entries, destination)
}

/// Refuses a destination that is a source folder or sits inside one, off the start's
/// own read of each source (`preflight.rs`), so a file source costs nothing more here.
///
/// The destination is canonicalized (its missing tail kept, `..` and links resolved),
/// and each level of it that exists is read for its file identity (device plus node,
/// links followed). A source folder is inside-or-equal exactly when its own identity is
/// one of those levels. Identity sees through every spelling a folder has: a link, a
/// macOS firmlink, a Windows loopback, mapped, or DFS share beside the drive it shows
/// (#1639), where comparing canonical paths missed the share. A source folder whose
/// filesystem gives no id (a server answering zero) falls back to that canonical-prefix
/// comparison.
///
/// Fails closed: a destination that can't be resolved, a level that exists but can't be
/// read, or a source folder that can't be canonicalized refuses the operation. Pre-fix
/// a failed canonicalize degraded the guard to a naive `starts_with`, and a copy into
/// its own source recursed until the disk filled.
pub(crate) fn validate_destination_not_inside_sources<'e>(
    entries: impl IntoIterator<Item = &'e SourceEntry>,
    destination: &Path,
) -> Result<(), WriteOperationError> {
    let unresolved = |e: std::io::Error| WriteOperationError::IoError {
        path: crate::wire_paths::engine_text(destination),
        message: format!("Couldn't resolve destination path: {e}").into(),
    };
    let canonical_dest = canonicalize_or_nearest_ancestor(destination).map_err(unresolved)?;
    // Read once, and only when a folder source needs it.
    let mut levels: Option<Vec<FileId>> = None;
    for entry in entries {
        let Some(followed) = entry.followed().filter(fs::Metadata::is_dir) else {
            continue;
        };
        let inside = match FileId::of(&followed).or_else(|| FileId::at(&entry.path, Follow::Links)) {
            Some(id) => {
                if levels.is_none() {
                    levels = Some(level_identities(&canonical_dest).map_err(unresolved)?);
                }
                levels.as_ref().is_some_and(|levels| levels.contains(&id))
            }
            None => {
                let canonical_source = fs::canonicalize(&entry.path).map_err(|e| WriteOperationError::IoError {
                    path: crate::wire_paths::engine_text(&entry.path),
                    message: format!("Couldn't resolve source path: {e}").into(),
                })?;
                canonical_dest.starts_with(&canonical_source)
            }
        };
        if inside {
            return Err(WriteOperationError::DestinationInsideSource {
                source: crate::wire_paths::engine_text(&entry.path),
                destination: crate::wire_paths::engine_text(destination),
            });
        }
    }
    Ok(())
}

/// The file identity of each level of `destination` (canonical) that exists, itself
/// included. A level that doesn't exist yet (the destination's missing tail) is skipped,
/// and so is one whose filesystem gives no usable id. A level that exists but can't be
/// read is the `Err`, so the guard fails closed.
fn level_identities(destination: &Path) -> std::io::Result<Vec<FileId>> {
    let mut ids = Vec::new();
    for level in destination.ancestors() {
        if level.as_os_str().is_empty() {
            break;
        }
        match FileId::read_at(level, Follow::Links) {
            Ok(Some(id)) => ids.push(id),
            Ok(None) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(ids)
}

/// Canonicalizes `path`. When the path doesn't exist yet (the legitimate case for
/// a not-yet-created destination), it walks up to the NEAREST existing ancestor,
/// canonicalizes that, and re-appends the missing trailing segments. This lets the
/// destination-inside-source guard resolve symlinks and `..` segments on a dest the
/// op is about to create, even when several levels of it don't exist yet. Any
/// non-NotFound I/O error propagates so the caller can fail closed.
fn canonicalize_or_nearest_ancestor(path: &Path) -> std::io::Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(canonical) => return Ok(canonical),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let mut missing_tail: Vec<std::ffi::OsString> = Vec::new();
    let mut current = path;
    loop {
        // Refuse to fall back on a trailing `..` / `.` / empty segment.
        let name = current
            .file_name()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
        missing_tail.push(name.to_os_string());

        let parent = current
            .parent()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
        match fs::canonicalize(parent) {
            Ok(canonical_parent) => {
                let mut result = canonical_parent;
                for seg in missing_tail.iter().rev() {
                    result.push(seg);
                }
                return Ok(result);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                current = parent;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Asks the OS whether `folder` takes writes from us, answering with the errno when
/// it doesn't and `None` when it does.
///
/// `access(W_OK)` evaluates ACLs as well as the mode bits on macOS, so it's the honest
/// question rather than a mode-bit guess. The one place that asks it: the destination
/// pre-flight below, and `error_classification::refusing_folder` on the refusal path.
///
/// ❗ It's a syscall, so on a hung network mount it blocks like every other one
/// (`file_system/CLAUDE.md`). `None` also for a path the OS can't be handed at all (an
/// interior NUL, which no path the OS produced has), and wherever the probe can't tell
/// (`WriteProbe::Unknown`); the write itself then refuses it.
pub(crate) fn folder_write_refusal(folder: &Path) -> Option<i32> {
    match crate::local_disk::write_probe(folder) {
        crate::local_disk::WriteProbe::Refused(errno) => Some(errno),
        crate::local_disk::WriteProbe::Allowed
        | crate::local_disk::WriteProbe::Unrepresentable
        | crate::local_disk::WriteProbe::Unknown => None,
    }
}

/// The folder whose permissions refuse a write, for a refusal that happened at `path`.
///
/// A `rename(2)` needs write access to BOTH parent folders, a `unlink(2)` to the one it
/// removes from, and a `create_dir_all` to the deepest ancestor that exists; no errno
/// says which of them refused. So instead of inferring one from the operation's shape,
/// we ask the OS. In order: the folder the entry lives in, since its write bit is what
/// governs creating, removing, and renaming an entry, walking up past ancestors that
/// don't exist yet; then the entry itself when it's a folder, since writing INTO one
/// needs its own write bit.
///
/// ❗ `None` when every candidate answers "writable": an ACL the probe and the write
/// read differently, a race, or a read refusal rather than a write one. The message
/// then stays the generic one. ❌ Never name a folder this couldn't prove — a refused
/// move telling the user to check the destination when the SOURCE folder said no is
/// exactly the report (ERR-4TEMD) this exists for.
///
/// On the REFUSAL path only, so the happy path pays nothing: at most two `access(2)`
/// calls plus the walk's stats, on a path the failing syscall just answered for.
pub(crate) fn refusing_folder(path: &Path) -> Option<String> {
    let mut candidate = path.parent();
    while let Some(dir) = candidate {
        if dir.as_os_str().is_empty() {
            break;
        }
        if fs::exists(dir) {
            if folder_write_refusal(dir).is_some() {
                return Some(crate::wire_paths::engine_text(dir));
            }
            break;
        }
        candidate = dir.parent();
    }
    if fs::is_dir(path) && folder_write_refusal(path).is_some() {
        return Some(crate::wire_paths::engine_text(path));
    }
    None
}

/// Checks whether the destination directory is writable, by the OS's write probe
/// (`access(W_OK)` on POSIX). A host with no probe passes, and the write decides.
pub(crate) fn validate_destination_writable(destination: &Path) -> Result<(), WriteOperationError> {
    let Some(errno) = folder_write_refusal(destination) else {
        return Ok(());
    };
    // The probe IS the proof here, so the folder is named with no second guess.
    Err(WriteOperationError::permission_denied(
        crate::wire_paths::engine_text(destination),
        // The details text, read on every OS: the OS's own sentence. The advice is the
        // catalog's, per OS (#1235).
        format!(
            "Destination folder is not writable: {}",
            std::io::Error::from_raw_os_error(errno)
        ),
        Some(errno),
        Some(crate::wire_paths::engine_text(destination)),
        Some(PermissionSide::Destination),
    ))
}

/// Maximum number of offending files to name in the error (the rest are
/// summarized as a count). Keeps the dialog readable on a tree of many big files.
const MAX_OVERSIZED_FILES_TO_REPORT: usize = 10;

/// Blocks the operation when any scanned file exceeds the destination
/// filesystem's per-file size limit (FAT32's 4 GiB cap). All-or-nothing: returns
/// the first such failure carrying up to [`MAX_OVERSIZED_FILES_TO_REPORT`]
/// offenders (largest first) plus the true total count.
///
/// A no-op for any destination without a known cap — the common case (APFS,
/// exFAT, NTFS, ext4, ...) and anything we can't classify — so it never raises a
/// false alarm. Run after the scan and before the first byte is written, so a
/// 5 GB file buried under one of several selected folders is caught up front
/// instead of failing the copy partway through.
pub(crate) fn validate_file_sizes_for_filesystem(
    destination: &Path,
    files: &[super::state::FileInfo],
) -> Result<(), WriteOperationError> {
    use cmdr_fs::filesystem_kind::MaxFileSize;

    let Some(filesystem) = crate::local_disk::filesystem_at(destination) else {
        return Ok(());
    };
    let MaxFileSize::Limited { bytes: max_size } = filesystem.kind.max_file_size() else {
        return Ok(());
    };

    let mut offenders: Vec<&super::state::FileInfo> = files.iter().filter(|f| f.size > max_size).collect();
    if offenders.is_empty() {
        return Ok(());
    }
    // Largest first, so the dialog leads with the worst offender.
    offenders.sort_by_key(|f| std::cmp::Reverse(f.size));

    let total_count = offenders.len();
    let reported = offenders
        .iter()
        .take(MAX_OVERSIZED_FILES_TO_REPORT)
        .map(|f| super::types::OversizedFile {
            name: f
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            size: f.size,
        })
        .collect();

    Err(WriteOperationError::FilesTooLargeForFilesystem {
        filesystem: filesystem.kind,
        max_size,
        files: reported,
        total_count,
    })
}

/// Whether `source` would land on ITSELF at `destination` (one node, links followed),
/// the self-collision a copy answers by duplicating and a move by leaving it in place.
///
/// Only a PROVEN `Same` counts. ❗ `Unknown` is not a self-collision: it's a name clash
/// like any other, which goes through the conflict flow, where an Overwrite then refuses
/// (`CantTellIfSameFile`) because the two might be one file. A path that isn't there
/// is no file at all, so nothing lands on it. `cmdr_fs::file_identity` module docs.
pub(crate) fn lands_on_itself(source: &Path, destination: &Path) -> bool {
    file_sameness(source, destination) == Some(Sameness::Same)
}

/// The proven id `path` (links followed) has, or `None` when it isn't there or the OS can't
/// give one. [`lands_on_itself`] for a batch: `lands_on_itself(s, d)` exactly when both ids
/// are `Some` and equal, so a caller hashes ids instead of pairing every source with every
/// destination.
pub(crate) fn proven_id(path: &Path) -> Option<FileId> {
    present_id(path).flatten()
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

/// Returns `true` when `path` already names something we should treat as a
/// conflict — including dangling symlinks.
///
/// `Path::exists()` follows symlinks: it returns `false` for a symlink whose
/// target is missing. Using it alone for the "does the destination exist?"
/// gate lets a dangling symlink slip past conflict resolution; the subsequent
/// write then follows the symlink and either clobbers wherever it points or
/// surfaces a confusing `ENOENT` from the target's parent. `symlink_metadata` alone
/// answers both: whatever `exists()` finds, its own entry `lstat`s too, and a link
/// (broken or not) answers without its target. One read, asked per item of a move.
pub(crate) fn path_exists_or_is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Is `path` a directory in its own right, rather than a symlink pointing at
/// one? This is the ONE question a move asks before merging two directories.
///
/// `Path::is_dir()` is `fs::metadata`-based, so it says `true` for a link to a directory. A merge that
/// believes it walks `read_dir` through the link and renames the TARGET's entries out of a folder the
/// user never selected; a destination-side link is the mirror image, landing the user's files wherever
/// it points. So a link is an opaque leaf to every move engine: it's renamed as a link, and a link
/// meeting a directory is a type mismatch the conflict resolver decides. `transfer/DETAILS.md` §
/// "Symlinks are opaque to a move", a mounted share's too. ❗ Only a link
/// back up its own path is caught here; any other a share hides is `share_links.rs`'.
pub(crate) fn is_real_directory(path: &Path) -> bool {
    NodeStat::lstat(path).is_ok_and(|stat| stat.metadata().is_dir()) && leads_back_to(path).is_none()
}

#[path = "validation_path_length.rs"]
mod path_length;
pub(crate) use path_length::{validate_path_length, validate_path_length_text};

// ============================================================================
// Symlink loop detection
// ============================================================================

/// Checks if a path creates a symlink loop.
pub(super) fn is_symlink_loop(path: &Path, visited: &HashSet<PathBuf>) -> bool {
    fs::canonicalize(path).is_ok_and(|canonical| visited.contains(&canonical))
}

// ============================================================================
// Filesystem detection
// ============================================================================

/// Whether two paths are known to be on the same filesystem (one device id). A device
/// the OS can't name answers `false`, so a move takes copy-then-delete rather than a
/// rename that might cross volumes. Windows' `Metadata` carries no device, so there the
/// answer comes from the by-path reader (`same_device_at`: the volume's GUID, or a share).
pub(crate) fn is_same_filesystem(source: &Path, destination: &Path) -> std::io::Result<bool> {
    let source_meta = fs::metadata(source)?;
    let dest_meta = fs::metadata(destination)?;
    let sameness = match same_device(&source_meta, &dest_meta) {
        Sameness::Unknown => same_device_at(source, destination),
        known => known,
    };
    Ok(sameness == Sameness::Same)
}

/// [`is_same_filesystem`] off a source's pre-flight read (`preflight.rs`) and the destination's
/// metadata, read once for every source: only a link pays a second read (the comparator
/// follows it, as `fs::metadata` does), and Windows asks by path, its `Metadata` carrying no
/// device. A source that isn't there answers `false`.
pub(crate) fn shares_filesystem(source: &SourceEntry, destination_meta: &fs::Metadata, destination: &Path) -> bool {
    let Some(source_meta) = source.followed() else {
        return false;
    };
    let sameness = match same_device(&source_meta, destination_meta) {
        Sameness::Unknown => same_device_at(&source.path, destination),
        known => known,
    };
    sameness == Sameness::Same
}

#[cfg(test)]
#[path = "validation_identity_tests.rs"]
mod identity_tests;

#[cfg(all(test, unix))] // POSIX permission bits lock the folder
mod refusing_folder_tests {
    //! What ERR-4TEMD needed and didn't get: a refusal that names the folder that
    //! actually said no.
    //!
    //! The user moved two `root:admin` files out of a folder their macOS user can't
    //! change. Both ends of the `rename(2)` are candidates and the errno names
    //! neither, so Cmdr's copy blamed the destination, which was fine, and the user
    //! finished the job with `sudo`. Every case here is about proving the folder
    //! rather than inferring it.
    use super::*;
    use crate::types::PermissionRefusal;
    use std::{fs, os::unix::fs::PermissionsExt};
    use tempfile::TempDir;

    /// Whether this process can be refused by a folder's permission bits at all.
    ///
    /// Root isn't: it bypasses the write bit, so the `0o555` folder below still
    /// takes writes and `refusing_folder` correctly finds nothing to name. Every
    /// test here that needs a folder to REALLY refuse therefore returns early
    /// under root, mirroring the guard `validation_integration_test.rs` uses.
    ///
    /// ❗ The Linux lane runs as root in Docker, so on that lane these four tests
    /// prove nothing and pass. That's the honest answer — the alternative is a
    /// red lane asserting something the environment can't express — but it does
    /// mean macOS is where this behavior is actually covered. Don't "simplify"
    /// the guard away to make the tests look universal.
    fn a_folder_can_refuse_us() -> bool {
        !cmdr_fs::testing::is_root()
    }

    /// A folder nobody can write into until this drops, because `TempDir` can't remove one either.
    struct LockedFolder(PathBuf);

    impl std::ops::Deref for LockedFolder {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for LockedFolder {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    /// A locked folder, and the file sitting in it.
    fn locked_folder_with_file(temp: &TempDir) -> (LockedFolder, PathBuf) {
        let folder = temp.path().join("locked");
        fs::create_dir(&folder).expect("create the folder");
        let file = folder.join("script.js");
        fs::write(&file, b"contents").expect("write the file");
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).expect("lock the folder");
        (LockedFolder(folder), file)
    }

    /// The report's own shape: the refusal happened on the FILE, and the folder it
    /// lives in is what refuses.
    #[test]
    fn the_folder_an_entry_lives_in_is_named() {
        if !a_folder_can_refuse_us() {
            return;
        }
        let temp = TempDir::new().expect("tempdir");
        let (folder, file) = locked_folder_with_file(&temp);

        let named = refusing_folder(&file);

        assert_eq!(named.as_deref(), Some(folder.display().to_string().as_str()));
    }

    /// A folder that takes writes is never named, so a refusal we can't explain keeps
    /// the generic sentence instead of pointing at an innocent folder.
    #[test]
    fn a_writable_folder_is_never_named() {
        let temp = TempDir::new().expect("tempdir");
        let file = temp.path().join("ordinary.txt");
        fs::write(&file, b"contents").expect("write the file");

        assert_eq!(refusing_folder(&file), None);
    }

    /// Writing INTO a folder needs its own write bit, so a refusal ON a folder names
    /// that folder and not its (writable) parent.
    #[test]
    fn a_folder_that_takes_no_writes_itself_is_named() {
        if !a_folder_can_refuse_us() {
            return;
        }
        let temp = TempDir::new().expect("tempdir");
        let (folder, _file) = locked_folder_with_file(&temp);

        let named = refusing_folder(&folder);

        assert_eq!(named.as_deref(), Some(folder.display().to_string().as_str()));
    }

    /// A refused `create_dir_all` is about the deepest ancestor that EXISTS, never the
    /// folder it couldn't create, so the walk skips the ones that aren't there yet.
    #[test]
    fn a_folder_that_cannot_be_created_names_the_deepest_ancestor_that_exists() {
        if !a_folder_can_refuse_us() {
            return;
        }
        let temp = TempDir::new().expect("tempdir");
        let (folder, _file) = locked_folder_with_file(&temp);
        let wanted = folder.join("new").join("deeper");

        let named = refusing_folder(&wanted);

        assert_eq!(named.as_deref(), Some(folder.display().to_string().as_str()));
    }

    /// `classify_io_error` is where the probe has to fire: every local-FS refusal
    /// reaches the typed variant through it.
    #[test]
    fn a_classified_refusal_carries_the_errno_and_the_folder() {
        if !a_folder_can_refuse_us() {
            return;
        }
        let temp = TempDir::new().expect("tempdir");
        let (folder, file) = locked_folder_with_file(&temp);

        let err = super::super::error_classification::classify_io_error(
            &std::io::Error::from_raw_os_error(libc::EACCES),
            crate::wire_paths::engine_text(&file),
        );

        let WriteOperationError::PermissionDenied {
            errno,
            refusal,
            refused_folder,
            ..
        } = err
        else {
            panic!("expected a permission refusal, got {err:?}");
        };
        assert_eq!(errno, Some(libc::EACCES));
        assert_eq!(refusal, PermissionRefusal::FolderPermissions);
        assert_eq!(refused_folder.as_deref(), Some(folder.display().to_string().as_str()));
    }

    /// `EACCES` and `EPERM` are opposite advice, and Rust folds both into one
    /// `ErrorKind`: an administrator can write into a folder whose permissions refuse,
    /// and can't touch what the OS itself protects.
    #[test]
    fn the_errno_decides_whether_administrator_rights_would_help() {
        assert_eq!(
            PermissionRefusal::from_errno(Some(libc::EACCES)),
            PermissionRefusal::FolderPermissions
        );
        assert_eq!(
            PermissionRefusal::from_errno(Some(libc::EPERM)),
            PermissionRefusal::SystemProtected
        );
        assert_eq!(PermissionRefusal::from_errno(None), PermissionRefusal::Unclassified);
        assert_eq!(
            PermissionRefusal::from_errno(Some(libc::EROFS)),
            PermissionRefusal::Unclassified
        );
    }
}

#[cfg(test)]
mod path_exists_or_is_symlink_tests {
    //! Regression for the medium-severity audit finding: the regular-file
    //! copy branch (and both move-op branches) used `Path::exists()` for
    //! conflict detection, which follows symlinks and returns `false` for
    //! a dangling symlink at the destination — the copy then followed the
    //! symlink and silently clobbered (or failed mid-batch with a confusing
    //! ENOENT against the target's parent).
    use super::*;
    use cmdr_fs::testing::symlink;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn flags_dangling_symlink_at_destination() {
        let temp = TempDir::new().unwrap();
        let dest = temp.path().join("notes.txt");
        // Symlink target intentionally never exists.
        symlink(temp.path().join("missing-target"), &dest).unwrap();

        // `Path::exists()` is the pre-fix gate — must return false for a
        // dangling symlink (this is the trap).
        assert!(!dest.exists(), "exists() must NOT see a dangling symlink");
        // Our helper closes the trap.
        assert!(
            path_exists_or_is_symlink(&dest),
            "dangling symlink must be treated as an existing destination"
        );
    }

    #[test]
    fn flags_live_symlink_and_regular_paths() {
        let temp = TempDir::new().unwrap();
        let real = temp.path().join("real.txt");
        fs::write(&real, b"data").unwrap();
        let link = temp.path().join("link.txt");
        symlink(&real, &link).unwrap();

        assert!(path_exists_or_is_symlink(&real));
        assert!(path_exists_or_is_symlink(&link));
    }

    #[test]
    fn returns_false_for_missing_path() {
        let temp = TempDir::new().unwrap();
        assert!(!path_exists_or_is_symlink(&temp.path().join("absent")));
    }
}

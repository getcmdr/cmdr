//! `ArchiveMutator`: applies a changeset to a zip via temp+rename safe-overwrite.
//!
//! This is the data-safety heart of zip editing. It builds the FULL new archive
//! into a same-directory sibling temp, then atomically renames it over the
//! original — so the original is byte-for-byte intact until the final rename, and
//! a cancel or crash at ANY earlier point leaves the original fully readable and
//! the temp abandoned (reaped on the next edit). It is deliberately decoupled
//! from the `Volume` trait and the operation manager: it takes a plain
//! [`Changeset`] plus a [`MutationHooks`] control seam, so it's fully
//! unit-testable without a host or its write-ops machinery. The host's archive-edit
//! driver wraps it with the real event sink, pause gate, and cancel intent.
//!
//! ## Why temp+rename, not append-in-place
//!
//! `zip`'s `ZipWriter::new_append` overwrites the old central directory, so a
//! cancel mid-edit corrupts the archive (the original does NOT survive). Building
//! a fresh archive to a temp and renaming is Cmdr's mandated safe-overwrite
//! (AGENTS.md principle 4) and the only shape where cancel is genuinely free
//! (abandon the temp, no rollback ledger). Retained entries copy verbatim via
//! `raw_copy_file` (name bytes and UTF-8 flag as stored) or, when renamed,
//! `raw_copy_file_rename` (no decompress/recompress — byte-for-byte); only newly
//! added files are compressed. An encrypted entry raw-copies with its flags and
//! still decrypts; one in a scheme the copy can't carry refuses the edit (see
//! `MutationError::EncryptedEntryRetained`).
//!
//! ## An add rewrites only the tail
//!
//! An edit that only adds starts the temp from the original itself, cut at its
//! central directory (a copy-on-write clone where the filesystem has one), and
//! writes just the new entries and a whole new directory behind it
//! ([`super::tail`]). The swap and its guarantees are the same.

use cmdr_fs::log_error::{ErrorLogText, ErrorText, write_plain};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;
use uuid::Uuid;
use zip::write::{FullFileOptions, SimpleFileOptions};
use zip::{CompressionMethod, System, ZipArchive, ZipWriter};

/// `foo.zip` builds into the same-directory sibling `foo.zip.cmdr-tmp-<uuid>`
/// (the app-wide scratch convention, shortened when it wouldn't fit); the
/// sibling placement keeps the final rename atomic on one filesystem.
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{
    self, LandedMetadata, LocalCarried, StagedItem, StagedTimes, apply_landed, apply_staged_local,
};
use cmdr_fs::staging::{StagingTemp, is_staging_temp_in_flight, temp_sibling_prefix};

pub use super::changeset::{AddEntry, AddSource, Changeset, MutationError};
use super::entry_times::local_dos_date_time;
pub use super::entry_times::with_entry_mtime;
pub use super::local_sidecar::{
    apple_double_would_be_missed, archive_holds_xattrs, archive_holds_xattrs_at, local_file_sidecar,
    local_folder_sidecar, may_be_missed, sidecar_holds,
};
use super::original::HeldZip;
pub use super::original::OriginalZip;
use super::plan::{Replacement, RetainedPlan, plan_retained};
pub use super::tail::TailRewrite;
use super::tail::{self, ZipEnd};
use crate::apple_double;
pub use crate::apple_double::{AttributesPrint, FINDER_INFO_XATTR, RESOURCE_FORK_XATTR, would_be_missed};

/// Chunk size for streaming an added file's bytes into the compressor: bounds
/// peak in-flight memory regardless of the file's size (principle 5 — never
/// buffer a whole file), and is the pause/cancel granularity mid-file.
const ADD_CHUNK_BYTES: usize = 128 * 1024;

/// Progress snapshot passed to [`MutationHooks::on_progress`]. Two axes: entries
/// written (retained + mkdir + add) and bytes processed (retained compressed
/// bytes raw-copied + added bytes compressed), so a delete of one file from a
/// big zip shows a real, moving progress bar rather than an instant flash.
///
/// `entries_changed` is a separate, constant tally of the entries the edit
/// actually ADDS, REMOVES, or RENAMES — the user-facing "files processed" count.
/// It is deliberately NOT the written-entry total (`entries_total`, which counts
/// RETAINED entries too): deleting one file from a 3-entry zip changes 1, even
/// though 2 retained entries are rewritten. Drivers report this, not
/// `entries_total`, on the terminal event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MutationProgress {
    /// Entries written into the temp so far, retained ones included.
    pub entries_done: usize,
    /// Entries the rewrite will write in total, retained ones included. ❌ Not the
    /// user-facing count; see the struct doc.
    pub entries_total: usize,
    /// Constant across ticks: the count of entries added, deleted, or renamed
    /// (the user-facing affected-item count). See the struct doc.
    pub entries_changed: usize,
    /// Uncompressed bytes written so far.
    pub bytes_done: u64,
    /// Uncompressed bytes the rewrite will write in total.
    pub bytes_total: u64,
}

/// The control seam the driver injects: cancel, pause, and progress. Every method
/// has a no-op default so tests and uncontrolled edits use [`NoHooks`].
pub trait MutationHooks: Sync {
    /// Checked between entries and between chunks. `true` abandons the temp and
    /// returns [`MutationError::Cancelled`] with the original intact.
    fn is_cancelled(&self) -> bool {
        false
    }
    /// Parks while paused, returning on resume or cancel. Called between entries
    /// and between chunks, AFTER the cancel check (cancel-before-park ordering).
    fn wait_if_paused(&self) {}
    /// Reports cumulative progress; called after every entry and every chunk.
    fn on_progress(&self, _progress: MutationProgress) {}
    /// Announces a path the mutator is about to write, BEFORE the syscall — the
    /// driver registers it with the downloads-watcher ignore set so Cmdr's own
    /// write doesn't fire a "Downloaded …" toast. Called for the temp (before
    /// create) and the final archive path (before the rename). No-op by default.
    fn note_pending(&self, _path: &Path) {}
    /// Hands over the AppleDouble `sidecar` just written for the added item at
    /// `inner` (as the changeset names it): what the archive holds of that
    /// item's xattrs ([`sidecar_holds`]). Not called for an item that got none.
    /// No-op by default.
    fn on_sidecar(&self, _inner: &str, _sidecar: &[u8]) {}
    /// Announces that the edit landed, once per `apply`, with how: `Some` for
    /// a lean append, whose original bytes up to its central directory sit
    /// unchanged at the start of the new archive ([`TailRewrite`]), `None` for
    /// a full rewrite. A remote edit uses it to build the new archive on the
    /// server from the original and upload only the tail. No-op by default.
    fn on_landed(&self, _rewrite: Option<TailRewrite>) {}
    /// Looks at the finished new archive, whole and flushed, before it takes the
    /// original's name. An error stops the edit there, the original intact. Accepts
    /// by default.
    fn check_built(&self, _new_archive: &Path) -> Result<(), MutationError> {
        Ok(())
    }
}

/// No-op hooks for tests and uncontrolled edits.
pub struct NoHooks;
impl MutationHooks for NoHooks {}

/// Applies `changeset` to the zip at `archive_path` via temp+rename safe-overwrite.
///
/// Blocking (opens files, decompresses/compresses, fsyncs) — call it from
/// `spawn_blocking`, never the async executor. The original archive is never
/// touched until the final atomic rename; any earlier failure or cancel removes
/// the temp and returns with the original intact.
///
/// For an edit planned against the archive first, open an [`OriginalZip`]
/// before the plan and call [`apply_to`].
pub fn apply(archive_path: &Path, changeset: &Changeset, hooks: &dyn MutationHooks) -> Result<(), MutationError> {
    apply_to(OriginalZip::open(archive_path)?, changeset, hooks)
}

/// [`apply`] on the zip `original` is.
///
/// Refuses with [`MutationError::ChangedMeanwhile`] when the zip at the path
/// isn't provably that one any more, looked at right before the swap: the newer
/// zip stays as it is and the temp goes. DETAILS § "Another app saves the zip
/// during an edit".
pub fn apply_to(original: OriginalZip, changeset: &Changeset, hooks: &dyn MutationHooks) -> Result<(), MutationError> {
    if hooks.is_cancelled() {
        return Err(MutationError::Cancelled);
    }
    let original = original.hold()?;
    let built = build(&original, changeset, hooks).map_err(|error| match error {
        MutationError::Cancelled => MutationError::Cancelled,
        // A zip saved in place reads as damaged or cut short half way through. ❌ Not when
        // the disk can't tell: a drive that went away is the reason, not another app.
        _ if original.has_changed() => MutationError::ChangedMeanwhile,
        other => other,
    })?;
    swap(original, built, hooks)
}

/// A finished new archive in its temp, ready to take the original's name.
struct Built {
    /// Removes the temp unless the swap lands it.
    guard: TempGuard,
    /// Keeps the temp out of the pane until the rename lands it.
    _staged: StagingTemp,
    landed: LandedMetadata,
    tail_rewrite: Option<TailRewrite>,
}

/// Builds the new archive into a sibling temp, flushed and wearing the
/// original's metadata. Nothing at the original's name changes.
fn build(original: &HeldZip, changeset: &Changeset, hooks: &dyn MutationHooks) -> Result<Built, MutationError> {
    let archive_path = original.path();

    // Reap what a crashed edit of THIS archive left (there is no startup reaper). A temp nobody writes
    // any more is always an abandoned build, the original intact, so reaping here is safe.
    reap_sibling_temps(archive_path);

    let src_file = original.reader().map_err(MutationError::OpenOriginal)?;
    let mut src = ZipArchive::new(src_file).map_err(MutationError::Zip)?;

    // Which original entries the edit keeps, and under what name. Refuses (with
    // no temp made yet) an edit that would keep an encrypted entry.
    let plan = plan_retained(&mut src, original, changeset)?;
    // An edit that only adds keeps the original's bytes and rewrites just the
    // tail behind its central directory (`tail.rs`), when the layout allows.
    let lean = lean_append_end(original, &src, &plan, changeset)?;

    let added_bytes: u64 = changeset.adds.iter().map(add_source_len).sum();
    let new_entries = changeset.mkdirs.len() + changeset.adds.len();
    // The user-facing "files processed" count: entries this edit adds, removes, or
    // renames — never the retained entries it merely rewrites in place.
    let entries_changed = plan.deleted_count + plan.renamed_count + new_entries;
    // A lean append never touches the kept entries, so only the new ones count.
    let (entries_total, bytes_total) = match lean {
        Some(_) => (new_entries, added_bytes),
        None => (plan.entries.len() + new_entries, plan.bytes + added_bytes),
    };
    let mut progress = MutationProgress {
        entries_done: 0,
        entries_total,
        entries_changed,
        bytes_done: 0,
        bytes_total,
    };
    hooks.on_progress(progress);

    // Build the new archive into a same-directory sibling temp. The guard removes
    // it on any early return (error or cancel) so the original stays alone.
    let staged = StagingTemp::mint(archive_path, None);
    let temp_path = staged.path().to_path_buf();
    hooks.note_pending(&temp_path);
    let guard = TempGuard {
        path: temp_path.clone(),
        armed: true,
    };
    let (temp_file, tail_rewrite) = match &lean {
        Some(end) => {
            let (file, rewrite) = append_tail(original, &temp_path, end, changeset, hooks, &mut progress)?;
            (file, Some(rewrite))
        }
        None => (
            rewrite_whole(original, &temp_path, (&mut src, plan), changeset, hooks, &mut progress)?,
            None,
        ),
    };

    // Make the bytes durable. A rewrite yields a fresh inode, so the original's
    // xattrs (Finder tags, quarantine), mode, and creation date then go onto the
    // temp, so an edit doesn't strip what a plain copy keeps; the modification
    // date becomes the edit's. Best-effort: metadata loss never fails a
    // data-safe edit.
    //
    // ❗ The flush goes first, through `sync_file_data`: on a Finder-mounted
    // SMB share, `F_FULLFSYNC` (std's `sync_all`) answers `ENOTSUP`, which
    // failed every edit of a zip there, and writes still buffered when the
    // dates go on reach the server at the real close, which stamps its own
    // mtime (verified against the Docker Samba guest share mounted with
    // `mount_smbfs`, macOS 27.0, 2026-10-12).
    cmdr_fs::durable::sync_file_data(&temp_file).map_err(MutationError::Io)?;
    let landed = carry_archive_metadata(original, &temp_file);
    #[cfg_attr(
        target_family = "wasm",
        allow(
            clippy::drop_non_drop,
            reason = "the browser build's `File` is a placeholder with no `Drop`; natively this closes the temp before the rename"
        )
    )]
    drop(temp_file);
    Ok(Built {
        guard,
        _staged: staged,
        landed,
        tail_rewrite,
    })
}

/// Puts the built archive at the original's name, if the original is still what's there.
fn swap(original: HeldZip, built: Built, hooks: &dyn MutationHooks) -> Result<(), MutationError> {
    // `_staged` first, so a refusal removes the temp before panes may show it.
    let Built {
        _staged,
        mut guard,
        landed,
        tail_rewrite,
    } = built;

    hooks.check_built(&guard.path)?;

    // The atomic swap: on one filesystem this is the single instant the archive
    // changes. A concurrent reader sees either the old-complete or new-complete
    // inode, never a torn read. ❗ Nothing but closing the zip goes between the look
    // and the rename: a save that lands there is the one that's still lost.
    hooks.note_pending(original.path());
    let archive_path = &original.into_unchanged_path()?;
    cmdr_fs::disk::rename(&guard.path, archive_path).map_err(MutationError::Io)?;
    guard.disarm();

    // The ACL and flags only now: a `deny delete` ACL on the temp would have
    // refused the swap (`EACCES`).
    if !landed.is_empty() {
        let report = apply_landed(archive_path, &landed);
        if report.any_refused() {
            log::warn!(target: "archive_mutator", "{} lost some of its metadata in the edit: {report:?}", LogPrivate::file_path(archive_path));
        }
    }

    // Best-effort: fsync the parent dir so the rename itself is durable across a
    // power loss (the bytes are already fsynced above).
    fsync_parent_dir(archive_path);

    hooks.on_landed(tail_rewrite);
    Ok(())
}

/// The original's end records when `changeset` may take the lean append
/// ([`tail::only_adds`]) and its layout allows it ([`ZipEnd::read`]), else
/// `None` for the full rewrite. The `zip` crate must agree on where the
/// central directory starts and how many entries it holds: any doubt takes
/// the full rewrite, which is always correct.
fn lean_append_end(
    original: &HeldZip,
    src: &ZipArchive<File>,
    plan: &RetainedPlan,
    changeset: &Changeset,
) -> Result<Option<ZipEnd>, MutationError> {
    if !tail::only_adds(changeset, plan, src) {
        return Ok(None);
    }
    let mut file = original.reader().map_err(MutationError::OpenOriginal)?;
    let end = ZipEnd::read(&mut file).map_err(MutationError::OpenOriginal)?;
    Ok(end.filter(|end| end.cd_start == src.central_directory_start() && end.entries == src.len() as u64))
}

/// The lean append: the temp starts as the original cut at its central
/// directory, the new entries go after, then [`tail::finish`] writes the whole
/// directory and its end record.
fn append_tail(
    original: &HeldZip,
    temp_path: &Path,
    end: &ZipEnd,
    changeset: &Changeset,
    hooks: &dyn MutationHooks,
    progress: &mut MutationProgress,
) -> Result<(File, TailRewrite), MutationError> {
    checkpoint(hooks)?;
    let temp_file = tail::start_from_original(original, temp_path, end.cd_start).map_err(MutationError::Io)?;
    original.ensure_unchanged()?;
    let mut writer = ZipWriter::new(temp_file);
    // An edit that only adds replaces nothing.
    write_new_entries(&mut writer, changeset, &BTreeMap::new(), hooks, progress)?;
    tail::finish(writer, original, end)
}

/// The full rewrite: every kept entry raw-copied into a fresh temp, then the
/// new ones, then the `zip` crate's central directory.
fn rewrite_whole(
    original: &HeldZip,
    temp_path: &Path,
    (src, plan): (&mut ZipArchive<File>, RetainedPlan),
    changeset: &Changeset,
    hooks: &dyn MutationHooks,
    progress: &mut MutationProgress,
) -> Result<File, MutationError> {
    let mut temp_file = cmdr_fs::disk::create(temp_path).map_err(MutationError::Io)?;

    // Whatever precedes the zip data (a self-extractor stub) goes first,
    // verbatim. The writer then starts at its end and records every offset
    // from the start of the file, the shape `zip -A` gives a self-extractor.
    if plan.prefix_len > 0 {
        checkpoint(hooks)?;
        copy_prefix(original, plan.prefix_len, &mut temp_file)?;
        progress.bytes_done += plan.prefix_len;
        hooks.on_progress(*progress);
    }
    let mut writer = ZipWriter::new(temp_file);
    // The archive comment, as stored. The source's came through the same
    // `u16` length field, so it always fits.
    writer
        .set_raw_comment(Box::from(src.comment()))
        .map_err(MutationError::Zip)?;

    // An archive-root `mimetype` the edit writes goes ahead of every kept entry:
    // an EPUB or OpenDocument reader wants it first.
    write_leading_mimetype(&mut writer, changeset, hooks, progress)?;

    // Retained entries, copied verbatim (no decompress/recompress). One the edit
    // doesn't rename keeps its name bytes and UTF-8 flag as stored; a renamed one
    // takes its new name as flagged UTF-8. A file that replaces one goes into its
    // place. Cancel/pause between entries.
    let mut replacing: Vec<(&Replacement, &AddEntry)> = changeset
        .adds
        .iter()
        .filter_map(|add| Some((plan.replacements.get(add.inner_path.trim_matches('/'))?, add)))
        .collect();
    replacing.sort_by_key(|(replacement, _)| (replacement.before, replacement.dropped));
    let mut replacing = replacing.into_iter().peekable();
    for at in 0..=plan.entries.len() {
        while let Some((replacement, add)) = replacing.next_if(|(replacement, _)| replacement.before == at) {
            write_added_file(&mut writer, add, Some(replacement), changeset, hooks, progress)?;
        }
        let Some(entry) = plan.entries.get(at) else { break };
        checkpoint(hooks)?;
        let file = src.by_index_raw(entry.index).map_err(MutationError::Zip)?;
        match &entry.new_name {
            None => writer.raw_copy_file(file),
            Some(new_name) => writer.raw_copy_file_rename(file, new_name),
        }
        .map_err(MutationError::Zip)?;
        progress.entries_done += 1;
        progress.bytes_done += entry.compressed_size;
        hooks.on_progress(*progress);
    }

    write_new_entries(&mut writer, changeset, &plan.replacements, hooks, progress)?;
    writer.finish().map_err(MutationError::Zip)
}

/// Writes the edit's new folders and files at the writer's position, each
/// followed by its sidecar when it carries xattrs worth keeping. A file that
/// replaces one (`replacements`) is already in that one's place.
fn write_new_entries(
    writer: &mut ZipWriter<File>,
    changeset: &Changeset,
    replacements: &BTreeMap<String, Replacement>,
    hooks: &dyn MutationHooks,
    progress: &mut MutationProgress,
) -> Result<(), MutationError> {
    // Explicit directory entries, each made from a local folder followed by
    // that folder's sidecar when it carries xattrs worth keeping (never into a
    // document, `Changeset::document`).
    for dir in &changeset.mkdirs {
        checkpoint(hooks)?;
        writer
            .add_directory(
                dir.trim_matches('/'),
                with_entry_mtime(SimpleFileOptions::default(), cmdr_fs::rt::wall_now()),
            )
            .map_err(MutationError::Zip)?;
        if let Some(sidecar) = changeset
            .mkdir_sources
            .get(dir)
            .filter(|_| !changeset.document)
            .and_then(|source| local_folder_sidecar(source))
        {
            write_sidecar(writer, dir, &sidecar, cmdr_fs::rt::wall_now())?;
            hooks.on_sidecar(dir, &sidecar);
        }
        progress.entries_done += 1;
        hooks.on_progress(*progress);
    }

    // An archive-root `mimetype` went first (`write_leading_mimetype`).
    let is_written =
        |add: &AddEntry| is_root_mimetype(add) || replacements.contains_key(add.inner_path.trim_matches('/'));
    for add in changeset.adds.iter().filter(|add| !is_written(add)) {
        write_added_file(writer, add, None, changeset, hooks, progress)?;
    }
    Ok(())
}

/// Writes one added file, stream-compressed chunk by chunk (never whole-buffered),
/// in the place of the file it `replaces` or under its inner path, and its sidecar.
fn write_added_file(
    writer: &mut ZipWriter<File>,
    add: &AddEntry,
    replaces: Option<&Replacement>,
    changeset: &Changeset,
    hooks: &dyn MutationHooks,
    progress: &mut MutationProgress,
) -> Result<(), MutationError> {
    checkpoint(hooks)?;
    let inner = add.inner_path.trim_matches('/');
    let name = replaces
        .and_then(|replaced| replaced.stored_name.as_deref())
        .unwrap_or(inner);
    let mut options = add_entry_options(add, changeset.compression_level);
    if let Some(mode) = changeset.modes.get(inner) {
        // ❗ A mode names a Unix creator: the `zip` crate declares the host's own (DOS on Windows), whose
        // readers take the attributes for a read-only flag, so a script would stop being one.
        options = options.unix_permissions(mode & 0o777).system(System::Unix);
    }
    if changeset.edited && replaces.is_some_and(|replaced| replaced.was_stored) {
        // No level goes with it: the `zip` crate refuses one on a stored entry.
        options = options
            .compression_method(CompressionMethod::Stored)
            .compression_level(None);
    }
    writer.start_file(name, options).map_err(MutationError::Zip)?;
    let sidecar = stream_added_entry(writer, add, hooks, progress)?;
    if let Some(sidecar) = sidecar.filter(|_| !changeset.document && !changeset.edited) {
        let modified = add_source_mtime(add).unwrap_or_else(cmdr_fs::rt::wall_now);
        write_sidecar(writer, &add.inner_path, &sidecar, modified)?;
        hooks.on_sidecar(&add.inner_path, &sidecar);
    }
    progress.entries_done += 1;
    hooks.on_progress(*progress);
    Ok(())
}

/// The entry an EPUB (OCF) or OpenDocument reader reads FIRST to learn what the
/// document is: at the archive root, the zip's first entry, STORED, with no
/// extra field. A zip that isn't such a document doesn't care where it sits.
const MIMETYPE_ENTRY: &str = "mimetype";

/// Whether `add` writes the archive-root [`MIMETYPE_ENTRY`].
pub(super) fn is_root_mimetype(add: &AddEntry) -> bool {
    add.inner_path.trim_matches('/') == MIMETYPE_ENTRY
}

/// Writes the edit's archive-root `mimetype`, when it has one, at the writer's
/// position, which the full rewrite calls ahead of every kept entry. The shape
/// OCF and ODF ask for: STORED, dated by the DOS field alone, no extra field (so
/// not [`with_entry_mtime`]'s `UT` one), and no sidecar. A kept `mimetype` needs
/// none of this: the raw copy keeps every entry in place, as stored. The lean
/// append never writes one ([`tail::only_adds`]), since it can only add at the end.
fn write_leading_mimetype(
    writer: &mut ZipWriter<File>,
    changeset: &Changeset,
    hooks: &dyn MutationHooks,
    progress: &mut MutationProgress,
) -> Result<(), MutationError> {
    for add in changeset.adds.iter().filter(|add| is_root_mimetype(add)) {
        checkpoint(hooks)?;
        let modified = add_source_mtime(add).unwrap_or_else(cmdr_fs::rt::wall_now);
        let mut options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        if let Some(dos_time) = local_dos_date_time(modified, &TimeZone::system()) {
            options = options.last_modified_time(dos_time);
        }
        writer.start_file(MIMETYPE_ENTRY, options).map_err(MutationError::Zip)?;
        stream_added_entry(writer, add, hooks, progress)?;
        progress.entries_done += 1;
        hooks.on_progress(*progress);
    }
    Ok(())
}

/// Cancel/pause boundary between entries and chunks. Checks cancel first (so a
/// cancel while paused still bails), parks if paused, then re-checks cancel.
fn checkpoint(hooks: &dyn MutationHooks) -> Result<(), MutationError> {
    if hooks.is_cancelled() {
        return Err(MutationError::Cancelled);
    }
    hooks.wait_if_paused();
    if hooks.is_cancelled() {
        return Err(MutationError::Cancelled);
    }
    Ok(())
}

/// Streams one added entry's bytes into the (already-opened) writer entry,
/// chunk-by-chunk, gating cancel/pause between chunks and reporting byte
/// progress. Never holds the whole file in memory. Answers the local source's
/// AppleDouble sidecar, read off the fd it already holds, when it carries
/// xattrs worth keeping.
fn stream_added_entry(
    writer: &mut ZipWriter<File>,
    add: &AddEntry,
    hooks: &dyn MutationHooks,
    progress: &mut MutationProgress,
) -> Result<Option<Vec<u8>>, MutationError> {
    match &add.source {
        AddSource::Bytes(bytes) => {
            for chunk in bytes.chunks(ADD_CHUNK_BYTES) {
                checkpoint(hooks)?;
                writer.write_all(chunk).map_err(MutationError::Io)?;
                progress.bytes_done += chunk.len() as u64;
                hooks.on_progress(*progress);
            }
        }
        AddSource::LocalPath(path) => {
            let mut file = cmdr_fs::disk::open(path).map_err(|source| MutationError::ReadSource {
                inner_path: add.inner_path.clone(),
                source,
            })?;
            let mut buf = vec![0u8; ADD_CHUNK_BYTES];
            loop {
                checkpoint(hooks)?;
                let read = file.read(&mut buf).map_err(|source| MutationError::ReadSource {
                    inner_path: add.inner_path.clone(),
                    source,
                })?;
                if read == 0 {
                    break;
                }
                writer.write_all(&buf[..read]).map_err(MutationError::Io)?;
                progress.bytes_done += read as u64;
                hooks.on_progress(*progress);
            }
            return Ok(local_file_sidecar(&file));
        }
    }
    Ok(None)
}

/// Writes `sidecar` as the `__MACOSX` entry of the item at `inner`, dated like
/// the item (ditto does the same).
fn write_sidecar(
    writer: &mut ZipWriter<File>,
    inner: &str,
    sidecar: &[u8],
    modified: std::time::SystemTime,
) -> Result<(), MutationError> {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer
        .start_file(sidecar_entry_name(inner), with_entry_mtime(options, modified))
        .map_err(MutationError::Zip)?;
    writer.write_all(sidecar).map_err(MutationError::Io)
}

/// The `__MACOSX` entry that carries the AppleDouble sidecar of the archive
/// item at `inner` (`a/b` → `__MACOSX/a/._b`), the shape Finder's Compress
/// writes and every macOS extractor reads.
pub fn sidecar_entry_name(inner: &str) -> String {
    apple_double::sidecar_entry_name(inner)
}

/// Whether `inner` is the archive-root `__MACOSX` folder or inside it: where a
/// zip's sidecars live, hidden from listings, so a planner never puts an item
/// there (it could never be seen again, and an extract would read it as one).
pub fn is_in_sidecar_folder(inner: &str) -> bool {
    apple_double::is_in_macosx_folder(inner)
}

/// The write options for an added entry: Deflated compression at `compression_level`
/// (`None` = the crate default, level 6), plus a modification time: the source
/// file's for a `LocalPath` add (a copy/move INTO the archive), so the archived
/// copy carries the original's mtime, and the write time for an in-memory `Bytes`
/// add (mkfile / resident payload, which has no source file).
///
/// The level is CLAMPED to 1..=9: the `zip` crate hard-errors (`UnsupportedArchive`)
/// on an out-of-range deflate level at the first entry write rather than clamping, so
/// a bad setting value or MCP `set_setting` must not be able to fail the whole edit.
fn add_entry_options(add: &AddEntry, compression_level: Option<i64>) -> FullFileOptions<'static, 'static> {
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(compression_level.map(|level| level.clamp(1, 9)));
    with_entry_mtime(options, add_source_mtime(add).unwrap_or_else(cmdr_fs::rt::wall_now))
}

/// A `LocalPath` add's source mtime; `None` for in-memory bytes (or a source
/// that won't stat), which the caller dates now.
fn add_source_mtime(add: &AddEntry) -> Option<std::time::SystemTime> {
    match &add.source {
        AddSource::LocalPath(path) => cmdr_fs::disk::metadata(path).and_then(|meta| meta.modified()).ok(),
        AddSource::Bytes(_) => None,
    }
}

/// The uncompressed byte length of an add source, for the progress total. A
/// missing local source counts as 0 (the read later surfaces the real error).
fn add_source_len(add: &AddEntry) -> u64 {
    match &add.source {
        AddSource::Bytes(bytes) => bytes.len() as u64,
        AddSource::LocalPath(path) => cmdr_fs::disk::metadata(path).map(|m| m.len()).unwrap_or(0),
    }
}

/// Copies the first `len` bytes of the original archive into the temp.
fn copy_prefix(original: &HeldZip, len: u64, temp: &mut File) -> Result<(), MutationError> {
    let source = original.reader().map_err(MutationError::OpenOriginal)?;
    let copied = io::copy(&mut source.take(len), temp).map_err(MutationError::Io)?;
    if copied != len {
        return Err(MutationError::Io(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the archive ended before the data ahead of its first entry did",
        )));
    }
    Ok(())
}

/// Removes any `foo.zip.cmdr-tmp-*` sibling of the archive (an abandoned build
/// from a crashed edit), ❌ never one still being written, by a copy or a compress that
/// replaces the zip. Best-effort — a failure here never blocks the edit.
fn reap_sibling_temps(archive_path: &Path) {
    let (Some(parent), Some(file_name)) = (archive_path.parent(), archive_path.file_name()) else {
        return;
    };
    // The mint's own prefix, so a temp shortened to fit is matched too.
    let prefix = temp_sibling_prefix(&file_name.to_string_lossy());
    let Ok(entries) = cmdr_fs::dir_read::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && !is_staging_temp_in_flight(&name) {
            let _ = cmdr_fs::disk::remove_file(entry.path());
        }
    }
}

/// fsyncs the archive's parent directory so a just-completed rename is durable.
/// Best-effort (opening a dir can fail on some filesystems). Through
/// `open_dir_to_sync`, since Windows refuses a plain `File::open` of a folder.
fn fsync_parent_dir(archive_path: &Path) {
    if let Some(parent) = archive_path.parent()
        && let Ok(dir) = cmdr_fs::durable::open_dir_to_sync(parent)
    {
        let _ = dir.sync_all();
    }
}

/// Puts the original archive's metadata that may sit on a staged temp onto the
/// rebuilt `temp` (through its fd), and answers what goes on only after the
/// swap: its ACL and user flags. The shared helper (`cmdr_fs::metadata`) owns
/// the order. `com.apple.FinderInfo` is copied VERBATIM, a faithful copy that
/// keeps the custom-icon flag, so the `tags.rs` FinderInfo gotcha doesn't apply.
fn carry_archive_metadata(original: &HeldZip, temp: &File) -> LandedMetadata {
    let path = original.path();
    let meta = match original.metadata() {
        Ok(meta) => meta,
        Err(e) => {
            log::warn!(target: "archive_mutator", "couldn't read the metadata of {}: {e}", LogPrivate::file_path(path));
            return LandedMetadata::default();
        }
    };
    let carried = LocalCarried::read(original.file(), &meta);
    // The birth date is the archive's own, but the modification date is the
    // edit's: the contents just changed, so sorting by date surfaces it and a
    // size + mtime backup check (rsync's default) can't skip it. Set here, in
    // the one dates call, so a Finder-mounted SMB share keeps it too.
    let times = StagedTimes {
        modified: Some(cmdr_fs::rt::wall_now()),
        accessed: meta.accessed().ok(),
    };
    // Windows: the zip's download mark, and whatever another program keeps with it. Before the dates.
    let kept_streams = cmdr_fs::extra_streams::carry_other_streams(original.file(), temp);
    let report = apply_staged_local(StagedItem::File(temp), &carried, times);
    if report.any_refused() || !kept_streams {
        log::warn!(target: "archive_mutator", "the rebuilt {} took only some of its metadata: {report:?}", LogPrivate::file_path(path));
    }
    LandedMetadata::of_source_acl(path).with_flags(carried.carried().flags)
}

/// Removes the in-progress temp on any early return (error or cancel), so a
/// failed edit never leaves the original with a half-built sibling around. The
/// happy path disarms it right after the atomic rename (the temp no longer
/// exists under `path`).
struct TempGuard {
    path: PathBuf,
    armed: bool,
}

impl TempGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = cmdr_fs::disk::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
#[path = "mutator_test.rs"]
mod mutator_test;

// Real Finder xattrs on the sources, and `ditto` reading the result back
#[cfg(all(test, target_os = "macos"))]
#[path = "mutator_apple_double_test.rs"]
mod mutator_apple_double_test;

#[cfg(test)]
#[path = "mutator_raw_names_test.rs"]
mod mutator_raw_names_test;

#[cfg(test)]
#[path = "mutator_archive_shape_test.rs"]
mod mutator_archive_shape_test;

#[cfg(test)]
#[path = "mutator_encrypted_test.rs"]
mod mutator_encrypted_test;

#[cfg(test)]
#[path = "mutator_tail_test.rs"]
mod mutator_tail_test;

#[cfg(test)]
#[path = "mutator_document_test.rs"]
mod mutator_document_test;

#[cfg(test)]
#[path = "mutator_backslash_test.rs"]
mod mutator_backslash_test;

#[cfg(test)]
#[path = "mutator_random_zips_test.rs"]
mod mutator_random_zips_test;

#[cfg(test)]
#[path = "mutator_changed_meanwhile_test.rs"]
mod mutator_changed_meanwhile_test;

#[cfg(test)]
#[path = "mutator_out_of_sight_test.rs"]
mod mutator_out_of_sight_test;

#[cfg(test)]
#[path = "mutator_edited_file_test.rs"]
mod mutator_edited_file_test;

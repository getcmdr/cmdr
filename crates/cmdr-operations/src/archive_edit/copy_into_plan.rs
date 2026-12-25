//! Planning a copy/move INTO a zip: walk the local sources, resolve each
//! collision with an archive entry through [`super::conflicts`] (a pre-resolved
//! policy, or the interactive Stop prompt), and build the one
//! `{ add + mkdir + delete }` changeset the mutator applies. Blocking, run inside
//! the managed op against the working copy `copy_into.rs` hands it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::OperationEventSink;
use super::super::conflict::{ApplyToAll, IncomingItem};
use super::super::endings::{LeftOut, LeftOutCounts};
use super::super::state::WriteOperationState;
use cmdr_fs::listed_once::is_out_of_reach;

use super::super::types::{ConflictResolution, TransferLeaves, WriteOperationError};
use super::conflicts::{ArchiveClash, ConflictMode, conditional_overwrites, find_unique_inner, resolve_effective};
use super::edit_error::EditError;
use super::routing::entry_name_text;
use cmdr_archive::mutator::{self, AddEntry, AddSource, Changeset};
use cmdr_archive::{ArchiveByteSource, ArchiveFormat, ArchiveIndex, LocalFileSource};
use cmdr_operation_log::types::SkipReason;

/// The zip can't hold the name, or no listing would show it.
const NAME_REFUSED: LeftOut = LeftOut::Because(SkipReason::NameRefused);
/// The walk couldn't read it, or its folder.
const UNREADABLE: LeftOut = LeftOut::Because(SkipReason::UnverifiablePrecondition);

/// Why an item that's neither a file nor a folder stays out: a link, which Cmdr doesn't pack, or a
/// fifo, socket, or device.
fn not_packable(is_link: bool) -> LeftOut {
    LeftOut::Because(match is_link {
        true => SkipReason::LinkNotHeld,
        false => SkipReason::NoContent,
    })
}

/// The planned changeset for a copy/move-into, plus the source entries it leaves out, by reason
/// (a conflict resolved to Skip, or a symlink / special file a zip can't hold). Any of them, or
/// one no path reaches, suppresses the source deletion on a move.
pub(super) struct CopyIntoPlan {
    pub(super) changeset: Changeset,
    pub(super) left_out: LeftOutCounts,
    /// The local items no path reaches, a path per listed row (`cmdr_fs::listed_once`). Not in
    /// `left_out`.
    pub(super) unreached: Vec<PathBuf>,
}

/// What to plan: the sources, where they go, who hears how far the walk got, and what stops it.
#[derive(Clone, Copy)]
pub(super) struct CopyInto<'a> {
    /// The archive to plan against: the real one, or a remote one's pulled copy.
    pub(super) archive_path: &'a Path,
    pub(super) absolute_sources: &'a [PathBuf],
    pub(super) dest_inner: &'a str,
    pub(super) leaves: &'a TransferLeaves,
    /// Told of every item right before it's planned, so an operation that asks about one has a
    /// `write-progress` to say it waits with (`WriteOperationState::announce_human_wait`).
    pub(super) on_walked: &'a dyn Fn(Walked),
    /// Asked before every item, and once more after the last: parks a paused operation, and
    /// `true` ends the plan as cancelled (`WriteOperationState::stop_or_park_sync`).
    pub(super) stop_or_park: &'a dyn Fn() -> bool,
}

/// What the planning walk has found so far, the item in hand included.
// DEFAULT-OK: nothing found is the truthful start of a walk.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Walked {
    pub(super) files: usize,
    pub(super) dirs: usize,
    pub(super) bytes: u64,
}

impl Walked {
    fn file(&mut self, bytes: u64) -> Self {
        self.files += 1;
        self.bytes += bytes;
        *self
    }

    fn dir(&mut self) -> Self {
        self.dirs += 1;
        *self
    }
}

/// Walks the local sources and builds the `{ add + delete + mkdir }` changeset
/// under a pre-resolved policy (no prompting). Blocking — call from `spawn_blocking`.
pub(super) fn build_copy_into_changeset(
    request: CopyInto<'_>,
    conflict: ConflictResolution,
) -> Result<CopyIntoPlan, EditError> {
    build_copy_into_changeset_inner(request, &mut ConflictMode::Policy(conflict))
}

/// Walks the local sources and builds the changeset with INTERACTIVE per-file
/// conflict prompts (the Stop UX). Blocking (parses the index, walks the tree, and
/// blocks on each prompt's oneshot) — call from `spawn_blocking` inside the managed
/// op so `resolve_write_conflict(operation_id)` can answer.
pub(super) fn build_copy_into_changeset_interactive(
    request: CopyInto<'_>,
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &Arc<WriteOperationState>,
) -> Result<CopyIntoPlan, EditError> {
    let mut latch = ApplyToAll::default();
    let mut mode = ConflictMode::Interactive {
        events,
        operation_id,
        state,
        apply_to_all: &mut latch,
    };
    build_copy_into_changeset_inner(request, &mut mode)
}

/// The shared copy-into walk. Resolves each FILE collision, and each folder
/// meeting a FILE, via `mode`, against an earlier item of the batch as well as
/// the archive; folder-over-folder merges silently (an existing folder is never
/// re-added and never prompts, the app-wide rule).
fn build_copy_into_changeset_inner(
    request: CopyInto<'_>,
    mode: &mut ConflictMode<'_>,
) -> Result<CopyIntoPlan, EditError> {
    let CopyInto {
        archive_path,
        absolute_sources,
        dest_inner,
        leaves,
        on_walked,
        stop_or_park,
    } = request;
    let source = LocalFileSource::open(archive_path).map_err(|e| {
        EditError::Op(WriteOperationError::WriteError {
            path: crate::wire_paths::engine_text(archive_path),
            message: cmdr_fs::error_detail::ErrorDetail::from_io(&e),
        })
    })?;
    let source: Arc<dyn ArchiveByteSource> = Arc::new(source);
    let base = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Zip, None)
        .map_err(|e| unreadable_archive(archive_path, e))?;
    let mut index = Views {
        base,
        revealed: None,
        source,
    };

    let mut plan = Planned::default();
    let mut walked = Walked::default();

    for src in absolute_sources {
        if stop_or_park() {
            return Err(EditError::Cancelled);
        }
        // The name the item lands as, as entry text. One with none (`caf\xE9.txt`) is
        // refused and counted, so a move keeps it (`routing::entry_name_text`).
        let landing = match leaves.chosen_for(src) {
            Some(chosen) => Some(chosen),
            None => src.file_name(),
        };
        let Some(leaf) = landing.and_then(entry_name_text) else {
            plan.left_out.add(NAME_REFUSED, 1);
            continue;
        };
        let base_inner = join_inner_str(dest_inner, leaf);
        // The root `__MACOSX` is where the zip's sidecars live, hidden from every
        // listing: an item landing there could never be seen again, and an
        // extract would read it as metadata. Skipped and counted, like a symlink.
        if mutator::is_in_sidecar_folder(&base_inner) {
            plan.left_out.add(NAME_REFUSED, 1);
            continue;
        }
        let meta = cmdr_fs::disk::symlink_metadata(src).map_err(|e| {
            EditError::Op(WriteOperationError::ReadError {
                path: crate::wire_paths::engine_text(src),
                message: cmdr_fs::error_detail::ErrorDetail::from_io(&e),
            })
        })?;

        if meta.is_dir() {
            // Where each walked folder landed, so its children follow a folder
            // that Rename moved to a free name.
            let mut landed_dirs: HashMap<PathBuf, String> = HashMap::new();
            let mut walk = cmdr_fs::dir_read::walk(src);
            while let Some(entry) = walk.next() {
                if stop_or_park() {
                    return Err(EditError::Cancelled);
                }
                let Ok(entry) = entry else {
                    // An unreadable folder or entry never reaches the zip, so
                    // it counts as skipped: a move then keeps its source.
                    plan.left_out.add(UNREADABLE, 1);
                    continue;
                };
                let inner = if entry.depth() == 0 {
                    base_inner.clone()
                } else {
                    // A skipped folder's children are never walked, so every
                    // parent has landed somewhere.
                    let Some(parent_inner) = entry.path().parent().and_then(|parent| landed_dirs.get(parent)) else {
                        plan.left_out.add(UNREADABLE, 1);
                        continue;
                    };
                    // A child whose name isn't text is refused and counted, a folder
                    // with its subtree, ❌ never joined as a lossy `caf\u{FFFD}.txt`
                    // that could overwrite a real entry of that name.
                    let Some(name) = entry_name_text(entry.file_name()) else {
                        plan.left_out.add(NAME_REFUSED, 1);
                        if entry.file_type().is_dir() {
                            walk.skip_current_dir();
                        }
                        continue;
                    };
                    join_inner_str(parent_inner, name)
                };
                let file_type = entry.file_type();
                let at = Arriving {
                    inner,
                    src_path: entry.path(),
                };
                if file_type.is_dir() {
                    on_walked(walked.dir());
                    match plan_dir(at, archive_path, &mut index, mode, &mut plan)? {
                        Some(landed) => {
                            landed_dirs.insert(entry.path().to_path_buf(), landed);
                        }
                        None => {
                            plan.left_out.add(LeftOut::AlreadyThere, 1);
                            walk.skip_current_dir();
                        }
                    }
                } else if file_type.is_file() {
                    let size = match entry.metadata() {
                        Ok(meta) => meta.len(),
                        // Listed, and no lookup finds it: it stays out, ❌ never the end of the edit.
                        Err(error) if is_out_of_reach(entry.path(), &error) => {
                            plan.unreached.push(entry.path().to_path_buf());
                            continue;
                        }
                        // Only the tally reads the size, so a file that won't say counts none.
                        Err(_) => 0,
                    };
                    on_walked(walked.file(size));
                    plan_file_add(at, archive_path, index.current(), mode, &mut plan)?;
                } else {
                    // A symlink or special file (fifo/socket/device) inside the
                    // tree: a zip can't represent it, so it can't be added. Count
                    // it as skipped — that suppresses the source deletion on a
                    // MOVE (data safety: the whole subtree stays put rather than
                    // being deleted with the symlink unarchived) and surfaces the
                    // skip to the user.
                    plan.left_out.add(not_packable(file_type.is_symlink()), 1);
                }
            }
            // A link back up its own path, on a share that lists it as a folder:
            // left out like any link, so a move keeps its source.
            plan.left_out
                .add(LeftOut::Because(SkipReason::LinkLoop), walk.loops_left_out());
            plan.unreached.extend_from_slice(walk.unreached());
        } else if meta.is_file() {
            on_walked(walked.file(meta.len()));
            let at = Arriving {
                inner: base_inner,
                src_path: src,
            };
            plan_file_add(at, archive_path, index.current(), mode, &mut plan)?;
        } else {
            // A top-level symlink or special file, same reasoning as above: it
            // can't be archived, so it's skipped (never silently deleted on a
            // move by falling through with an empty changeset).
            plan.left_out.add(not_packable(meta.file_type().is_symlink()), 1);
        }
    }

    // A cancel on the last item: ❌ never a rewrite of a zip nobody wants changed any more.
    if stop_or_park() {
        return Err(EditError::Cancelled);
    }

    Ok(CopyIntoPlan {
        changeset: Changeset {
            adds: plan.adds,
            mkdirs: plan.mkdirs,
            mkdir_sources: plan.mkdir_sources,
            deletes: plan.deletes,
            replaced_files: plan.replaced_files,
            // A replaced FOLDER goes whole (`deletes`); a replaced FILE keeps
            // what it hid (`replaced_files`).
            deletes_spare_hidden: false,
            renames: Vec::new(),
            // The per-edit level is set on this changeset later, in
            // `archive_copy_into_start`, from the operation config.
            compression_level: None,
            // Set there too, from the archive's name.
            document: false,
        },
        left_out: plan.left_out,
        unreached: plan.unreached,
    })
}

/// The archive's tree as the plan sees it: as it reads now, or, once a folder
/// replaced a FILE that hid entries beneath it, as it will read with those
/// files gone (`ArchiveIndex::zip_without_files`). Those entries stay in the
/// zip (`Changeset::replaced_files`), so they surface in the folder, and the
/// folder's own items have to meet them as the clashes they are.
struct Views {
    base: ArchiveIndex,
    revealed: Option<ArchiveIndex>,
    source: Arc<dyn ArchiveByteSource>,
}

impl Views {
    fn current(&self) -> &ArchiveIndex {
        self.revealed.as_ref().unwrap_or(&self.base)
    }

    /// The tree once every file in `replaced_by_folders` is gone, read from the
    /// archive as it stands (the base view still names those files).
    fn reveal(&mut self, replaced_by_folders: &[String], archive_path: &Path) -> Result<(), EditError> {
        let revealed = self
            .base
            .zip_without_files(self.source.as_ref(), replaced_by_folders)
            .map_err(|e| unreadable_archive(archive_path, e))?;
        self.revealed = Some(revealed);
        Ok(())
    }
}

/// The archive couldn't be read to plan against.
fn unreadable_archive(archive_path: &Path, error: cmdr_archive::ArchiveError) -> EditError {
    EditError::Op(WriteOperationError::WriteError {
        path: crate::wire_paths::engine_text(archive_path),
        message: cmdr_fs::error_detail::ErrorDetail::of(error),
    })
}

/// One walked source item and the inner path it's headed for.
struct Arriving<'a> {
    inner: String,
    src_path: &'a Path,
}

/// What one item of this batch put at a name.
struct Claim {
    /// The local source that lands there.
    src: PathBuf,
    is_dir: bool,
}

/// The changeset as the walk builds it, plus every name it claims and what
/// lands there, so a later item of the same batch meets an earlier one as the
/// clash it is: same kinds, or a folder and a file, which the zip can't hold
/// both of (every reader drops an entry whose parent is a file). The same
/// question the rest of the app asks, never a guess from the archive alone.
// DEFAULT-OK: an empty plan is the truthful start of a walk: nothing claimed yet.
#[derive(Default)]
struct Planned {
    adds: Vec<AddEntry>,
    mkdirs: Vec<String>,
    /// The local folder each mkdir comes from, whose xattrs ride its sidecar.
    mkdir_sources: HashMap<String, PathBuf>,
    deletes: Vec<String>,
    /// Archive FILES an Overwrite replaces: each takes that entry alone, ❌ never
    /// what's hidden beneath it (`Changeset::replaced_files`).
    replaced_files: Vec<String>,
    /// The ones a FOLDER replaces, whose hidden entries surface in it.
    replaced_by_folders: Vec<String>,
    /// Every inner path an add or a mkdir claims (dedup, Rename uniqueness,
    /// and the clash an earlier item of the batch makes).
    claimed: HashMap<String, Claim>,
    /// A conflict resolved to Skip, a symlink or special file a zip can't hold,
    /// or an earlier item a later one replaced: each keeps a move's sources.
    left_out: LeftOutCounts,
    unreached: Vec<PathBuf>,
}

impl Planned {
    fn claim(&self, inner: &str) -> Option<&Claim> {
        self.claimed.get(inner)
    }

    fn is_claimed(&self, inner: &str) -> bool {
        self.claimed.contains_key(inner)
    }

    fn add_file(&mut self, inner: String, src: &Path) {
        self.claimed.insert(
            inner.clone(),
            Claim {
                src: src.to_path_buf(),
                is_dir: false,
            },
        );
        self.adds.push(AddEntry {
            inner_path: inner,
            source: AddSource::LocalPath(src.to_path_buf()),
        });
    }

    fn add_dir(&mut self, inner: String, src: &Path) {
        self.claimed.insert(
            inner.clone(),
            Claim {
                src: src.to_path_buf(),
                is_dir: true,
            },
        );
        self.mkdir_sources.insert(inner.clone(), src.to_path_buf());
        self.mkdirs.push(inner);
    }

    /// A later item of the batch replaces what an earlier one planned at
    /// `inner`, an answered Overwrite: the earlier item, and for a folder
    /// everything planned under it, comes out of the changeset. It never
    /// reaches the zip, so it counts as skipped, and a move then keeps every
    /// source rather than delete one whose bytes went nowhere.
    /// An Overwrite replaces the archive FILE at `inner`.
    fn replace_file(&mut self, inner: &str) {
        if !self.replaced_files.iter().any(|replaced| replaced == inner) {
            self.replaced_files.push(inner.to_string());
        }
    }

    fn supersede(&mut self, inner: &str) {
        let under = |path: &str| path == inner || path.strip_prefix(inner).is_some_and(|rest| rest.starts_with('/'));
        let files_before = self.adds.len();
        self.adds.retain(|add| !under(&add.inner_path));
        let files = files_before - self.adds.len();
        self.mkdirs.retain(|dir| !under(dir));
        self.mkdir_sources.retain(|dir, _| !under(dir));
        self.claimed.retain(|path, _| !under(path));
        self.left_out.add(LeftOut::AlreadyThere, files.max(1));
    }
}

/// Resolves one file's clash (via `mode`) with what's at its name, an earlier
/// item of this batch first, else an archive entry, and plans its add (and a
/// delete, for an archive entry it overwrites).
fn plan_file_add(
    at: Arriving<'_>,
    archive_path: &Path,
    index: &ArchiveIndex,
    mode: &mut ConflictMode<'_>,
    plan: &mut Planned,
) -> Result<(), EditError> {
    let Arriving { inner, src_path } = at;
    let in_index = index.exists(&inner);
    let planned = plan.claim(&inner).map(|claim| (claim.src.clone(), claim.is_dir));
    if !in_index && planned.is_none() {
        plan.add_file(inner, src_path);
        return Ok(());
    }

    let planned_source = planned.as_ref().map(|(src, _)| src.as_path());
    let clash = ArchiveClash {
        inner: &inner,
        src_path,
        incoming: IncomingItem::Leaf,
        destination_is_directory: match &planned {
            Some((_, is_dir)) => *is_dir,
            None => index.is_directory(&inner) == Some(true),
        },
        planned_source,
    };
    let resolution = resolve_effective(mode, clash, archive_path, index)?;
    let overwrites = match resolution {
        ConflictResolution::Skip => false,
        ConflictResolution::Stop => {
            // Only reachable under a pre-resolved `Policy(Stop)` (the
            // interactive path never returns Stop). Treat as a hard collision.
            return Err(EditError::Op(WriteOperationError::DestinationExists { path: inner }));
        }
        ConflictResolution::Overwrite => true,
        ConflictResolution::Rename => {
            let free = find_unique_inner(&inner, index, |path| plan.is_claimed(path));
            plan.add_file(free, src_path);
            return Ok(());
        }
        ConflictResolution::OverwriteSmaller | ConflictResolution::OverwriteOlder => {
            conditional_overwrites(resolution, index, &inner, src_path, planned_source)
        }
    };
    if !overwrites {
        plan.left_out.add(LeftOut::AlreadyThere, 1);
        return Ok(());
    }
    if planned.is_some() {
        plan.supersede(&inner);
    }
    match index.is_directory(&inner) {
        // A folder the person answered Overwrite for goes whole, the raw subtree
        // with it: they saw it named, contents and all.
        Some(true) => plan.deletes.push(inner.clone()),
        Some(false) => plan.replace_file(&inner),
        None => {}
    }
    plan.add_file(inner, src_path);
    Ok(())
}

/// Plans one walked source folder and answers the inner path it lands at, or
/// `None` when it's skipped (the caller counts it and skips its subtree).
///
/// A folder at that name, one this batch planned or an archive folder, merges
/// silently. A FILE there, planned by an earlier item or in the archive, is a
/// type-crossing clash resolved through `mode` like any other: the zip can't
/// hold the file and a folder of that name both, so only an Overwrite a person
/// answered for this shape replaces the file, Rename moves the folder to a free
/// name, and everything else skips it.
fn plan_dir(
    at: Arriving<'_>,
    archive_path: &Path,
    views: &mut Views,
    mode: &mut ConflictMode<'_>,
    plan: &mut Planned,
) -> Result<Option<String>, EditError> {
    let Arriving { inner, src_path } = at;
    let index = views.current();
    let planned_file = match plan.claim(&inner) {
        // A folder this batch already planned: merge into it.
        Some(Claim { is_dir: true, .. }) => return Ok(Some(inner)),
        Some(Claim { src, is_dir: false }) => Some(src.clone()),
        None => None,
    };
    let meets_a_file = planned_file.is_some() || index.is_directory(&inner) == Some(false);
    if !meets_a_file {
        if !index.exists(&inner) {
            plan.add_dir(inner.clone(), src_path);
        }
        // Else an archive folder: merge into it.
        return Ok(Some(inner));
    }

    let clash = ArchiveClash {
        inner: &inner,
        src_path,
        incoming: IncomingItem::Directory,
        destination_is_directory: false,
        planned_source: planned_file.as_deref(),
    };
    match resolve_effective(mode, clash, archive_path, index)? {
        ConflictResolution::Overwrite => {
            if planned_file.is_some() {
                plan.supersede(&inner);
            }
            if index.is_directory(&inner) == Some(false) {
                // The archive's file goes alone, and what it hid beneath it
                // surfaces in this folder: plan the rest against that view.
                plan.replace_file(&inner);
                plan.replaced_by_folders.push(inner.clone());
                views.reveal(&plan.replaced_by_folders, archive_path)?;
                if views.current().is_directory(&inner) == Some(true) {
                    // Entries surfaced: their folder is already there, so the
                    // incoming one merges into it, as into any archive folder.
                    return Ok(Some(inner));
                }
            }
            plan.add_dir(inner.clone(), src_path);
            Ok(Some(inner))
        }
        ConflictResolution::Rename => {
            let free = find_unique_inner(&inner, index, |path| plan.is_claimed(path));
            plan.add_dir(free.clone(), src_path);
            Ok(Some(free))
        }
        ConflictResolution::Stop => {
            // Only under a pre-resolved `Policy(Stop)`, as in `plan_file_add`.
            Err(EditError::Op(WriteOperationError::DestinationExists { path: inner }))
        }
        // `resolution_for_clash` already reduced a conditional variant to
        // Skip across types; nothing here can compare a folder to a file.
        ConflictResolution::Skip | ConflictResolution::OverwriteSmaller | ConflictResolution::OverwriteOlder => {
            Ok(None)
        }
    }
}

/// Joins an archive-inner parent (possibly empty) and a child name into one
/// `/`-separated inner path.
fn join_inner_str(parent: &str, child: &str) -> String {
    let parent = parent.trim_matches('/');
    let child = child.trim_matches('/');
    if parent.is_empty() {
        child.to_string()
    } else {
        format!("{parent}/{child}")
    }
}

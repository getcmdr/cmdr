//! Level-by-level rename-merge for same-volume moves.
//!
//! A same-volume move is a server-side `rename` — instant, transfers no bytes.
//! When a top-level source folder lands on an existing same-named dest folder,
//! a flat `rename(source, dest, force=false)` fails with `AlreadyExists`, so the
//! move walks the source folder level by level and renames each child into the
//! merged destination instead. Folders always merge (no prompt, no policy for
//! the folder itself); only file / cross-type clashes consult the file policy
//! through the shared `resolve_volume_conflict` resolver.
//!
//! ## Why renames, not byte streams
//!
//! Each child rides along on a single `rename` — a whole subtree moves with one
//! server-side call, never descended unless its own name clashes with a
//! same-named dest directory (a dir-vs-dir merge). This is what keeps a
//! same-volume move feeling instant: a non-conflicting move of a 10k-file folder
//! is one rename, and even a conflicting merge only descends levels that actually
//! collide.
//!
//! ## Source-dir cleanup, inside-out
//!
//! After a level's children are processed, we attempt
//! `volume.delete_directory(source_dir)`, which is "EMPTY directory only", so a
//! non-empty source (a skipped child, an errored child, content left behind by a
//! clash) fails benignly and the directory — and all its ancestors — survive. An
//! all-moved level empties and is deleted; each level ends before its parent
//! does, so the spine goes deepest-first. We NEVER delete a source directory while any
//! content remains.
//!
//! **The refusal IS the guarantee, and it's the only one on this path.** A child
//! the user chose to Skip never reached the destination, so the copy under
//! `source_dir` is the only one in existence; unlike the cross-volume sweep
//! (`cleanup.rs::remove_tree`) there is no `preserve` set here and nothing else
//! re-checks. ❌ Never make this cleanup recursive or forceful, and ❌ never
//! "tidy up" the directory a skip leaves standing: that deletes exactly the file
//! the user chose to keep, with no probe error and no race to blame. MTP shipped
//! a recursive `delete` for months and this is the path that lost data on it, so
//! the promise is now held by
//! `cmdr_fs::volume::conformance::assert_delete_leaves_a_non_empty_dir_intact`,
//! which every backend's suite runs. Pinned by
//! `move_merge_tests.rs::same_volume_move_folder_merge_never_loses_a_byte_under_every_policy`
//! and, end to end on a virtual device, `operations_host/backend_suites/rename_merge_mtp_tests.rs`.
//!
//! ## Case-insensitive backends and TOCTOU
//!
//! The dest level's `DestNameIndex` settles an exact name and a name held in
//! another Unicode form (a byte-exact share would take the latter as free and
//! rename a look-alike in beside it). A CASE-only match stays the backend's call,
//! and SMB servers and APFS are typically case-insensitive: `Foo.txt` vs
//! `foo.txt` collides at the backend with no index hit. An unexpected
//! `AlreadyExists` from a child rename is therefore treated as a late-detected
//! conflict and routed through the resolver — never a hard error.
//! Per-level decisions already made via the map are tracked in a
//! `name → MergeChildResolution` map so a late collision on an already-resolved
//! child finalizes its stored decision instead of re-prompting.

use super::super::super::endings::NotLanded;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_operation_log::types::OperationId;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

#[path = "rename_merge_outcomes.rs"]
mod outcomes;

use super::super::super::conflict::ApplyToAll;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::share_links::WayIn;
use super::super::super::state::WriteOperationState;
use super::super::super::types::{VolumeCopyConfig, WriteOperationError};
use super::super::dest_name_index::{DestLookup, DestNameIndex};
use super::super::volume_outage::{OutageFailure, through_outages};
use super::conflict::{ClashOutcome, ResolvedConflict, resolve_volume_conflict};
use super::cut_off_rename::rename_riding_out_drops;
use super::displaced_destination::{DisplacedDestination, displace_destination};
use super::listed_name::{ListedName, listed_path};
use super::one_step_replace::{FileReplaced, replace_file};
use super::preflight::entry_kind_through_outages;
use super::strategy::Replaces;
use super::transfer_error::{FailedAt, PathRole, PathedVolumeError, failed_path_text, map_volume_error};
use crate::removal::placeholder::{Cleared, clear_on_volume};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

/// Context every level of the rename-merge reads, so each one can resolve
/// its clashing children through the same file-policy machinery the top-level
/// move uses (Stop-wait, the op-wide apply-to-all latch, conditional reduce,
/// type mismatches).
pub(super) struct RenameMergeCtx<'a> {
    pub volume: &'a Arc<dyn Volume>,
    pub events: &'a dyn OperationEventSink,
    pub operation_id: &'a OperationId,
    pub config: &'a VolumeCopyConfig,
    /// Carries the cancel `intent`, the `conflict_slot` a Stop-mode prompt is
    /// answered through, and the `conflict_dispatch_lock` the resolver uses to
    /// serialize the human.
    pub state: &'a Arc<WriteOperationState>,
    /// Op-wide apply-to-all latch, shared between the top-level dispatch and
    /// every deep merge level so a "…all" choice applies everywhere.
    pub apply_to_all: &'a Mutex<ApplyToAll>,
    /// Set `true` when a deep child REPLACED an existing dest entry (a file→file
    /// overwrite, or a dir subtree over a dest file). The operation-log capture
    /// reads it so a same-volume move whose merge overwrote anything finalizes
    /// `not_rollbackable` (moving the subtree back can't restore the overwritten
    /// entry). Shared across levels (every level reads the same `ctx`).
    pub overwrote: &'a std::sync::atomic::AtomicBool,
    /// Set `true` once any child was renamed across, or an emptied source folder went, so a merge
    /// that stops partway knows whether it did something an undo can't take back. Shared across
    /// levels, as `overwrote` is.
    pub moved_any: &'a std::sync::atomic::AtomicBool,
    /// How many children were renamed across, for what a merge that stops partway says it moved.
    /// Shared across levels, as `overwrote` is.
    pub renamed: &'a std::sync::atomic::AtomicUsize,
    /// Set `true` once any child stayed for its clash, so a merge that moved nothing knows it
    /// left something. Shared across levels, as `overwrote` is.
    pub left_any: &'a std::sync::atomic::AtomicBool,
    /// Set `true` once a child failed and the move carried on past it (`failed_item.rs`).
    pub failed_any: &'a std::sync::atomic::AtomicBool,
}

/// May this entry be MERGED into, rather than renamed as one opaque thing?
///
/// Only a real directory may. The listing reports a symlink whose target is a
/// directory as `is_directory: true` (`cmdr-local`'s `reading.rs`:
/// `metadata.is_dir() || target_is_dir`), and a merge that believes it lists the
/// TARGET and renames the target's children out of a folder the user never
/// selected — or, on the destination side, lands their files through the link,
/// outside the folder they picked. `is_symlink` rides along on every `FileEntry`
/// for exactly this. A link facing a real directory is a cross-type clash for
/// the file policy, like any other. `transfer/DETAILS.md` § "Symlinks are opaque
/// to a move"; the local engines' twin is `validation::is_real_directory`.
pub(super) fn merges_as_a_directory(entry: &FileEntry) -> bool {
    entry.is_directory && !entry.is_symlink
}

/// The decision recorded for a child whose name hit the dest map, so a
/// late-detected (case-folded / TOCTOU) `AlreadyExists` on the SAME child can
/// finalize that decision instead of re-prompting.
#[derive(Clone)]
enum MergeChildResolution {
    /// The resolver said Skip — leave both sides untouched.
    Skip,
    /// The resolver said Proceed. `replace` names the file a file→file
    /// Overwrite replaces (set it aside, then rename onto its name): a
    /// safe-replace's `orig`, or `write_path` itself for an in-place one.
    Proceed { write_path: AppPathBuf, replace: Replaces },
}

/// Recursively merges `source_dir` into the existing `dest_dir` on the same
/// volume using server-side renames. `dest_dir` is assumed to already exist as a
/// directory (the caller entered this path BECAUSE of a dir-vs-dir collision).
///
/// On a successfully-emptied source level the source directory is deleted; a
/// level holding any skipped / errored / unmoved child survives, and so do its
/// ancestors (the parent's own `delete` fails benignly while the child remains).
///
/// `note_both_halves` is invoked with `(source, dest)` for every child rename so
/// the downloads watcher's ignore set suppresses both halves (a same-volume move
/// into `~/Downloads` must not toast "Downloaded …" per deep child).
///
/// The levels the merge is inside live on a `Vec`, outermost first, and one
/// loop runs them all: ❌ never a future per level, which overflowed a copy
/// worker's stack on a deep enough tree (#1541, `DETAILS.md` § "The walk keeps
/// its depth on the heap"). Every way a child merges as a folder (dir vs dir, a
/// case-folded late collision, a Proceed onto a folder) was the last thing its
/// parent did for that child, so each answers a [`MergeInto`] and the loop
/// opens it; a failure anywhere ends the whole merge, as `?` did.
pub(super) async fn rename_merge_directory(
    ctx: &RenameMergeCtx<'_>,
    source_dir: &AppPath,
    dest_dir: &AppPath,
    note_both_halves: &NoteBothHalves<'_>,
) -> Result<(), WriteOperationError> {
    // The start asked about the merges it could see; this one may have appeared since.
    let direct = direct_way_through(ctx, source_dir, dest_dir).await?;
    let direct = direct.as_ref().map(|volume| RenameMergeCtx { volume, ..*ctx });
    let ctx = direct.as_ref().unwrap_or(ctx);
    let mut inside: Vec<MergeLevel> = Vec::new();
    let mut opening = Some(MergeInto {
        source: source_dir.to_owned(),
        dest: dest_dir.to_owned(),
    });
    loop {
        if let Some(next) = opening.take() {
            match MergeLevel::open(ctx, next).await {
                Ok(level) => inside.push(level),
                // Nothing in it was moved yet, so it stays whole: its parent answers for it.
                Err(e) => match inside.last() {
                    Some(parent) if parent.leaves_out_child(ctx, &e).await => {}
                    _ => return Err(e),
                },
            }
        }
        let level = inside
            .last_mut()
            .expect("the merge returns once its root level ends, so it is always inside one");
        match level.advance(ctx, note_both_halves).await {
            Ok(None) => {}
            Ok(Some(child)) => {
                opening = Some(child);
                continue;
            }
            Err(e) if level.leaves_out_child(ctx, &e).await => continue,
            Err(e) => return Err(e),
        }
        let level = inside.pop().expect("the level that ended is on top");
        level.finish(ctx).await;
        if inside.is_empty() {
            return Ok(());
        }
    }
}

/// The direct connection a merge on a share the OS mounted runs over, where its links are told
/// from its folders (`../../share_links.rs`). `None` where `ctx.volume` shows them itself, or the
/// person agreed to go on without knowing.
///
/// # Errors
///
/// As `share_links::way_into`, and `DestinationExists` where either end turns out to be a link:
/// nothing was renamed, and starting again asks what to do with it.
async fn direct_way_through(
    ctx: &RenameMergeCtx<'_>,
    source_dir: &AppPath,
    dest_dir: &AppPath,
) -> Result<Option<Arc<dyn Volume>>, WriteOperationError> {
    let Some(volume_id) = ctx
        .state
        .source_volume_id()
        .filter(|_| crate::share_links::may_hide_links(ctx.volume.as_ref()))
    else {
        return Ok(None);
    };
    let folders = [source_dir.to_owned()];
    let accepted = ctx.state.accepts_hidden_links();
    let way = crate::share_links::way_into(ctx.state.scope().host(), volume_id, &folders, accepted).await?;
    let WayIn::Direct { volume, .. } = way else {
        return Ok(None);
    };
    for end in [source_dir, dest_dir] {
        if volume.entry_kind(end).await.map_err(|e| map_rename_error(end, e))? != EntryKind::Directory {
            return Err(WriteOperationError::DestinationExists {
                path: failed_path_text(dest_dir),
            });
        }
    }
    Ok(Some(volume))
}

/// What hears `(source, dest)` for every child rename: the downloads watcher's ignore set.
pub(super) type NoteBothHalves<'a> = dyn Fn(&AppPath, &AppPath) + Sync + 'a;

/// A source folder to merge into a destination folder that exists already.
struct MergeInto {
    source: AppPathBuf,
    dest: AppPathBuf,
}

/// One level the merge is inside: both listings, how far through the source's
/// it is, and what it decided for its children.
struct MergeLevel {
    source_dir: AppPathBuf,
    /// The dest level in the volume's spelling, its canonical twin looked up
    /// once for every child's join (a row-spelled value would be re-read per child).
    dest_dir_app: AppPathBuf,
    dest_index: DestNameIndex,
    source_entries: Vec<FileEntry>,
    next: usize,
    /// Per-level decisions for children whose name hit the dest map. A
    /// late-detected `AlreadyExists` (case-fold / TOCTOU) for one of these
    /// finalizes the stored decision rather than re-prompting. Orthogonal to
    /// the op-wide apply-to-all latch: the latch answers "how to handle future
    /// clashes," this map answers "which children of THIS level we already
    /// handled."
    resolved_children: HashMap<String, MergeChildResolution>,
}

impl MergeLevel {
    async fn open(ctx: &RenameMergeCtx<'_>, into: MergeInto) -> Result<Self, WriteOperationError> {
        if ctx.state.work_stopped() {
            return Err(WriteOperationError::Cancelled {
                message: "Operation cancelled by user".into(),
            });
        }
        let MergeInto { source, dest } = into;
        // List both levels once. The dest level pre-exists (we're merging into it),
        // so index it for collision detection: an exact name, or one spelled in
        // another Unicode form, which a byte-exact share would otherwise rename a
        // twin in beside (`look_alike.rs`). A case-only match stays the backend's
        // call, caught late below if it refuses.
        let dest_index = DestNameIndex::build(volume_list(ctx, &dest).await?);
        let source_entries = volume_list(ctx, &source).await?;
        let dest_dir_app = match dest.to_canonical() {
            Ok(canonical) => canonical.into_owned(),
            Err(_) => dest,
        };
        Ok(Self {
            source_dir: source,
            dest_dir_app,
            dest_index,
            source_entries,
            next: 0,
            resolved_children: HashMap::new(),
        })
    }

    /// Moves this level's children from where it left off, and answers the
    /// first that merges as a folder, which the merge opens next; `None` once
    /// every child is handled.
    async fn advance(
        &mut self,
        ctx: &RenameMergeCtx<'_>,
        note_both_halves: &NoteBothHalves<'_>,
    ) -> Result<Option<MergeInto>, WriteOperationError> {
        let Self {
            ref source_dir,
            ref dest_dir_app,
            ref dest_index,
            ref source_entries,
            ref mut next,
            ref mut resolved_children,
        } = *self;
        while let Some(entry) = source_entries.get(*next) {
            *next += 1;
            // The cooperative boundary, per child. A child with no destination
            // counterpart rides one server-side rename that carries its WHOLE
            // subtree, so this is the only place a paused merge can stop, and a
            // single iteration is unbounded.
            if ctx.state.stop_or_park_async().await {
                return Err(WriteOperationError::Cancelled {
                    message: "Operation cancelled by user".into(),
                });
            }

            // The child as its listing row names it, typed (`listed_name.rs::listed_path`).
            let child_source = listed_path(entry)
                .map(Cow::into_owned)
                .map_err(|e| map_rename_error(source_dir, e))?;
            // ❗ Listed names are the server's word: ❌ never join one raw, or `../x`
            // renames the entry out of the folder being merged.
            let under = |name: &str| {
                ListedName::new(name)
                    .map_err(VolumeError::from)
                    .and_then(|name| name.under(dest_dir_app))
                    .map_err(|e| map_rename_error(&child_source, e))
            };
            let asked = under(&entry.name.wire())?;
            // A look-alike is a hit on the entry that's there, addressed by ITS
            // name from here on. A move keeps the name it moves, so a free name is
            // never respelled.
            let (child_dest, dest_hit) = match dest_index.lookup(Some(&*entry.name.wire())) {
                DestLookup::Present(hit) => (asked, Some(*hit)),
                DestLookup::LookAlike(hit) => (under(&hit.name.wire())?, Some(*hit)),
                DestLookup::Ambiguous => {
                    return Err(WriteOperationError::DestinationExists {
                        path: failed_path_text(&asked),
                    });
                }
                DestLookup::Absent | DestLookup::Unknown => (asked, None),
            };
            // Both by what they are, asked only where they meet (`as_met_at_a_clash`).
            let (entry, dest_hit) = match &dest_hit {
                Some(hit) => (
                    met(ctx, &child_source, entry).await?,
                    Some(met(ctx, &child_dest, hit).await?),
                ),
                None => (Cow::Borrowed(entry), None),
            };
            let (entry, dest_hit) = (entry.as_ref(), dest_hit.as_deref());

            if merges_as_a_directory(entry) && dest_hit.is_some_and(merges_as_a_directory) {
                // Real dir vs real dir: always merge, never prompt. A symlink on
                // either side is a leaf and falls to the resolver below.
                return Ok(Some(MergeInto {
                    source: child_source,
                    dest: child_dest,
                }));
            }

            let merges_into = if let Some(_hit) = dest_hit {
                // File or cross-type clash: consult the file policy.
                let (decision, at_the_name) = resolve_child(ctx, &child_source, entry, &child_dest).await?;
                resolved_children.insert(entry.name.wire().into_owned(), decision.clone());
                apply_child_decision(ctx, entry, &child_source, decision, at_the_name, note_both_halves).await?
            } else {
                // No exact-match hit: try a plain rename. A whole subtree (or symlink, or
                // file) rides along on this one server-side call — never descended.
                note_both_halves(&child_source, &child_dest);
                // A dropped session's lost reply settles from both ends
                // (`cut_off_rename.rs`).
                match rename_riding_out_drops(ctx.state, ctx.volume, &child_source, &child_dest, entry.is_directory)
                    .await
                {
                    Ok(()) => {
                        ctx.child_renamed();
                        None
                    }
                    // The exact-match map missed it, but the backend rejects the
                    // name — a case-folded (SMB/APFS) or TOCTOU collision. Treat it
                    // as a late-detected conflict; the backend is the authority.
                    Err(e) if matches!(e.volume_error(), VolumeError::AlreadyExists(_)) => {
                        late_detected_collision(
                            ctx,
                            &child_source,
                            entry,
                            &child_dest,
                            resolved_children,
                            note_both_halves,
                        )
                        .await?
                    }
                    Err(e) => return Err(e.into_write_error()),
                }
            };
            if merges_into.is_some() {
                return Ok(merges_into);
            }
        }
        Ok(None)
    }

    /// Source-dir cleanup, inside-out: empty-only delete. A level still holding a
    /// skipped / errored / unmoved child fails benignly and survives, and so do
    /// its ancestors. Never deletes a source dir while content remains, and
    /// never a file of its name (`Volume::delete_directory`).
    async fn finish(self, ctx: &RenameMergeCtx<'_>) {
        match ctx.volume.delete_directory(&self.source_dir, None).await {
            Ok(()) => ctx.moved_any.store(true, std::sync::atomic::Ordering::Relaxed),
            Err(VolumeError::NotFound(_)) => {}
            Err(_non_empty_or_other) => {
                // Non-empty (children left behind) or a transient backend error:
                // leave the directory in place. This is the intended outcome for any
                // skip/error path — the source folder survives with its unmoved
                // content.
            }
        }
    }
}

/// `entry` at `path` as it is, where it meets an entry of its name
/// (`hidden_links::as_met_at_a_clash`).
async fn met<'e>(
    ctx: &RenameMergeCtx<'_>,
    path: &AppPath,
    entry: &'e FileEntry,
) -> Result<Cow<'e, FileEntry>, WriteOperationError> {
    crate::hidden_links::as_met_at_a_clash(ctx.volume.as_ref(), path, entry)
        .await
        .map_err(|e| map_rename_error(path, e))
}

/// Handles an `AlreadyExists` that the exact-match dest map didn't predict
/// (case-insensitive backend or a TOCTOU appearance). Branches on whether THIS
/// child was already resolved at this level:
/// - already resolved (Overwrite/Proceed) → finalize the stored decision.
/// - already resolved Skip → nothing to do.
/// - not yet resolved → a fresh case-folded collision: re-list the dest level to
///   find the case-folded match, merge into it for dir-vs-dir, else resolve as a
///   file / cross-type clash.
///
/// `Some`: the child merges as a folder into that destination, which the walk
/// opens next.
async fn late_detected_collision(
    ctx: &RenameMergeCtx<'_>,
    child_source: &AppPath,
    entry: &FileEntry,
    child_dest: &AppPath,
    resolved_children: &mut HashMap<String, MergeChildResolution>,
    note_both_halves: &NoteBothHalves<'_>,
) -> Result<Option<MergeInto>, WriteOperationError> {
    if let Some(stored) = resolved_children.get(&*entry.name.wire()).cloned() {
        // We already prompted/decided for this child; its rename collided on the
        // case-folded name. Finalize the stored decision — NEVER re-prompt. Its
        // aside or its placeholder, if it had one, went with the first attempt.
        let went = AtTheName::default();
        return apply_child_decision(ctx, entry, child_source, stored, went, note_both_halves).await;
    }

    // A genuinely new collision the exact-match map missed. Re-list the dest to
    // locate the case-folded sibling and learn its type. The app path's own split:
    // a POSIX server's `a\b` is one name on every host.
    let dest_parent = child_dest.parent().unwrap_or(child_dest);
    let target_name = entry.name.wire().to_lowercase();
    let dest_entry = volume_list(ctx, dest_parent)
        .await?
        .into_iter()
        .find(|e| e.name.wire().to_lowercase() == target_name);

    // The dest's actual (case-folded) path: a merge's renames land in the directory the
    // backend already has, and an Overwrite/Rename acts on the entry it really holds.
    let actual_dest = dest_entry
        .as_ref()
        .and_then(|d| sibling_named(dest_parent, &d.name.wire()))
        .unwrap_or_else(|| child_dest.to_owned());
    let entry = met(ctx, child_source, entry).await?;
    let entry = entry.as_ref();
    let dest_is_a_folder = match &dest_entry {
        Some(found) => merges_as_a_directory(met(ctx, &actual_dest, found).await?.as_ref()),
        None => false,
    };

    if merges_as_a_directory(entry) && dest_is_a_folder {
        // Case-folded dir-vs-dir: merge like any other dir-dir.
        return Ok(Some(MergeInto {
            source: child_source.to_owned(),
            dest: actual_dest,
        }));
    }

    // File or cross-type case-folded clash.
    let (decision, at_the_name) = resolve_child(ctx, child_source, entry, &actual_dest).await?;
    resolved_children.insert(entry.name.wire().into_owned(), decision.clone());
    apply_child_decision(ctx, entry, child_source, decision, at_the_name, note_both_halves).await
}

/// What resolving a clash did at the name the child lands on, for the rename to answer for.
// DEFAULT-OK: nothing done there is exactly what an untouched name is.
#[derive(Default)]
struct AtTheName {
    /// What it set aside for a cross-type Overwrite.
    aside: Option<DisplacedDestination>,
    /// Whether it put an empty file there to hold the name (a Keep both on a local disk,
    /// ❌ never on a server).
    placeholder: bool,
}

/// Runs the shared conflict resolver for one clashing child and maps its outcome
/// onto a `MergeChildResolution`, plus what it did at the name. Dir-vs-dir never reaches here — the caller merges that.
async fn resolve_child(
    ctx: &RenameMergeCtx<'_>,
    child_source: &AppPath,
    entry: &FileEntry,
    child_dest: &AppPath,
) -> Result<(MergeChildResolution, AtTheName), WriteOperationError> {
    // The source listing entry already tells us the type and size, saving the
    // resolver a redundant `is_directory` probe. Deep children aren't top-level
    // sources, so there's no preflight hint to reuse. A symlink is a LEAF here
    // however its target reads, so the resolver hears "file" and treats the
    // clash as the cross-type one it is.
    let source_is_directory_hint = Some(merges_as_a_directory(entry));
    let source_size_hint = if merges_as_a_directory(entry) { None } else { entry.size };

    let resolved = resolve_volume_conflict(
        ctx.volume,
        child_source,
        ctx.volume,
        child_dest,
        ctx.config,
        ctx.events,
        ctx.operation_id,
        ctx.state,
        ctx.apply_to_all,
        source_size_hint,
        None, // dest size hint: the resolver stats only on the Stop path
        source_is_directory_hint,
        None,
    )
    .await;

    match resolved.map_err(|e| e.into_write_error())? {
        // Said once per child: a stored decision that comes round again never gets here.
        ClashOutcome::Leave(why) => {
            ctx.state.settle(NotLanded::LeftOut(why).ending(0), 1);
            ctx.left_any.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok((MergeChildResolution::Skip, AtTheName::default()))
        }
        ClashOutcome::Land(ResolvedConflict {
            write_path,
            replaces,
            reserved_placeholder,
            displaced,
        }) => Ok((
            MergeChildResolution::Proceed {
                write_path,
                replace: replaces,
            },
            AtTheName {
                aside: displaced,
                placeholder: reserved_placeholder,
            },
        )),
    }
}

/// Applies a resolved child decision via renames (the same-volume move never
/// streams bytes): Skip leaves both sides; Proceed renames the source onto the
/// resolved path. A file→file safe-replace is one forced rename where the server
/// replaces in one step, and otherwise sets the original ASIDE and renames onto
/// the freed slot (`one_step_replace.rs`), as the top-level Overwrite does.
///
/// `Some`: the child merges as a folder into that destination, which the walk
/// opens next.
async fn apply_child_decision(
    ctx: &RenameMergeCtx<'_>,
    entry: &FileEntry,
    child_source: &AppPath,
    decision: MergeChildResolution,
    // What it set aside is the rename's below to answer for, like any other displaced entry.
    AtTheName { aside, placeholder }: AtTheName,
    note_both_halves: &NoteBothHalves<'_>,
) -> Result<Option<MergeInto>, WriteOperationError> {
    // The resolved name, and the file this write replaces there, if any.
    let (write_path, replace) = match decision {
        MergeChildResolution::Skip => return Ok(None),
        MergeChildResolution::Proceed { write_path, replace } => {
            let replace = replace.replaced_file(&write_path);
            (write_path, replace)
        }
    };
    if merges_as_a_directory(entry) {
        // A directory child that resolved to Proceed is a cross-type
        // Overwrite/Rename (dir source vs a same-named dest FILE). The resolver
        // already cleared/relocated the dest entry. If `write_path` is now a
        // same-named dest directory (shouldn't happen — dir-vs-dir recurses
        // earlier), merge into it; otherwise rename the subtree across, clearing
        // a reserved placeholder FILE first (a directory can't `rename` over a
        // file).
        // ❌ Never `.unwrap_or(false)` here. A guessed `false` falls through to
        // the `exists()` + `delete` below, so an unanswerable stat on a real
        // destination DIRECTORY reaches a delete on the user's folder. "It isn't
        // there" is an answer and stays one; anything else fails the item.
        // (The resolver above now propagates the same probe, so an unanswerable
        // dest usually fails before reaching here. This is the transient-fault
        // residue, and defense in depth on the last destructive branch of the
        // family.)
        //
        // `entry_kind`, ❌ never `is_directory`: a LINK that took the name since
        // the resolver freed it is not a directory to merge into, and a
        // following backend's `is_directory` says it is. Merging renames the
        // source's files into the link's target. The rename below refuses the
        // taken name instead.
        let write_path_is_dir =
            match entry_kind_through_outages(ctx.state, ctx.volume, &write_path, PathRole::Source).await {
                Ok(kind) => kind == EntryKind::Directory,
                Err(e) if matches!(e.volume_error(), VolumeError::NotFound(_)) => false,
                Err(e) => return Err(e.into_write_error()),
            };
        if write_path_is_dir {
            return Ok(Some(MergeInto {
                source: child_source.to_owned(),
                dest: write_path,
            }));
        }
        // Replacing a dest FILE with this dir subtree destroys it: an overwrite.
        // ❗ It goes ASIDE, never straight to a delete — the rename that replaces
        // it is a separate call the backend can refuse. The resolver has usually
        // done that already; anything that appeared at the name since goes the
        // same way.
        let displaced = match aside {
            Some(aside) => Some(aside),
            None => displace_destination(ctx.state, ctx.volume, &write_path, false)
                .await
                .map_err(|e| e.into_write_error())?,
        };
        if displaced.is_some() {
            ctx.overwrote.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        note_both_halves(child_source, &write_path);
        return rename_replacing(ctx, child_source, &write_path, true, displaced)
            .await
            .map(|()| None);
    }

    // File child. For a file→file safe-replace (Overwrite), one replacing rename,
    // or the original aside and then a rename onto its name (the rename is the
    // commit). For Rename / a fresh path, rename straight across — clearing a
    // reserved placeholder first.
    let (target, displaced) = match replace {
        // Overwrite: `orig` is the existing dest. Where one rename can't replace it,
        // the name has to be free first (`rename(force=false)` can't replace, and
        // MTP's `rename(force=true)` wouldn't delete it either).
        // ❗ Free it by renaming the file ASIDE, never by deleting it: the
        // replacing rename is a separate call, and a backend that refuses it
        // after a delete leaves the user with neither copy.
        Some(orig) => {
            // `orig` is the resolved name itself (`Replaces::replaced_file`), as the volume spells it.
            note_both_halves(child_source, &write_path);
            let displaced = match replace_file(ctx.state, ctx.volume, child_source, &write_path).await? {
                FileReplaced::Landed => {
                    ctx.overwrote.store(true, std::sync::atomic::Ordering::Relaxed);
                    ctx.child_renamed();
                    return Ok(None);
                }
                FileReplaced::SetAside(displaced) => displaced,
            };
            // A file→file safe-replace: mark the op as having overwritten (not
            // rollbackable).
            if displaced.is_some() {
                ctx.overwrote.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            (orig, displaced)
        }
        // A cross-type Overwrite: the resolver already set the FOLDER at the
        // name aside, so the name is free and the aside answers to the rename.
        None if aside.is_some() => {
            ctx.overwrote.store(true, std::sync::atomic::Ordering::Relaxed);
            (write_path, aside)
        }
        // Rename / fresh: `write_path` is the resolved (unique) name. On a
        // local-FS dest the resolver RESERVED it with an O_CREAT|O_EXCL
        // placeholder (the TOCTOU guard the streaming writer would truncate),
        // so `rename(force=false)` would collide with our own placeholder.
        // Clear it first; the name stays reserved logically and the rename lands
        // the source there. ❗ Only that empty file (`removal/placeholder.rs`):
        // whatever else is there, and anything at all on a server, is somebody
        // else's, and the rename below refuses the taken name.
        None => {
            if placeholder {
                // Ours to clear, so no longer the post-loop's to take back.
                ctx.state.claimed_names.release_placeholder(&write_path);
                if clear_on_volume(ctx.volume.as_ref(), &write_path).await != Cleared::Yes {
                    log::warn!(
                        target: "move",
                        "the held name {} isn't Cmdr's empty file any more, so it stays",
                        LogPrivate::path(&write_path)
                    );
                }
            }
            (write_path, None)
        }
    };
    note_both_halves(child_source, &target);
    rename_replacing(ctx, child_source, &target, false, displaced)
        .await
        .map(|()| None)
}

/// Renames `child_source` onto `target`, answering for the entry the rename is
/// replacing: dropped once the rename lands, put back when it doesn't.
///
/// The put-back can refuse too (the same dead link that refused the rename), and
/// then the user's file wears a ` (recovered)` name beside where it belongs. That
/// path is typed onto the failure, because it is the only place their file is.
async fn rename_replacing(
    ctx: &RenameMergeCtx<'_>,
    child_source: &AppPath,
    target: &AppPath,
    is_folder: bool,
    displaced: Option<DisplacedDestination>,
) -> Result<(), WriteOperationError> {
    match rename_riding_out_drops(ctx.state, ctx.volume, child_source, target, is_folder).await {
        Ok(()) => {
            ctx.child_renamed();
            if let Some(displaced) = displaced {
                displaced.discard(ctx.volume).await;
            }
            Ok(())
        }
        Err(e) => {
            let cause = e.into_write_error();
            let Some(displaced) = displaced else { return Err(cause) };
            Err(match displaced.restore(ctx.volume).await {
                None => cause,
                Some(kept) => WriteOperationError::OriginalsKeptAside {
                    cause: Box::new(cause),
                    recovered: vec![kept.of(target)],
                },
            })
        }
    }
}

/// Lists a directory on the volume, mapping the error through the shared
/// `map_volume_error` (which preserves the typed `Cancelled` variant so the
/// post-loop reclassifies cancellation rather than reporting a transport error).
///
/// Every level the merge reads, source or destination, comes through here, so
/// a link the backend's listing called a folder is marked before
/// [`merges_as_a_directory`] reads it (`crate::hidden_links`, #613). A listing
/// is safe to run twice, so a dropped share is waited for (`through_outages`).
async fn volume_list(ctx: &RenameMergeCtx<'_>, path: &AppPath) -> Result<Vec<FileEntry>, WriteOperationError> {
    through_outages(ctx.state, &[ctx.volume], || async {
        crate::hidden_links::list_marking_hidden_links(ctx.volume.as_ref(), path)
            .await
            .map_err(|e| PathedVolumeError::new(PathRole::Source, path, e))
    })
    .await
    .map_err(PathedVolumeError::into_write_error)
}

/// Maps a rename / list `VolumeError` into a `WriteOperationError` via the shared
/// `map_volume_error`, which keeps `VolumeError::Cancelled` as the typed
/// `WriteOperationError::Cancelled`.
fn map_rename_error(path: &(impl FailedAt + ?Sized), e: VolumeError) -> WriteOperationError {
    map_volume_error(&failed_path_text(&path.failed_at()), PathRole::Source, e)
}

/// The destination's own entry `name` (its listing's word) in `parent`, by the
/// typed join (`listed_name.rs::ListedName`): ❌ never a raw `Path::join`, which
/// lands a listed `../x` outside the folder and, on Windows, puts a `\` into a
/// POSIX volume's path. `None` for a name that isn't one plain name here.
fn sibling_named(parent: &AppPath, name: &str) -> Option<AppPathBuf> {
    ListedName::new(name).ok()?.under(parent).ok()
}

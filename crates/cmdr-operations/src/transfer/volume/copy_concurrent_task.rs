//! One top-level source, copied end to end, as the concurrent driver's window
//! runs it.
//!
//! Everything the task needs arrives owned on [`CopyTask`], so the future is
//! `'static` and spawns on its own (the probe's task-local scope is set inside
//! it, in [`run_copy_task`]). The two result payloads carry back what the phase
//! runner's rollback and journal have to know.
//!
//! Conflict resolution is NOT here. It runs on the driver before a task is built
//! (`copy_concurrent_source.rs`), so a Stop prompt holds back its source and
//! every later one instead of copying into a destination the user is still
//! being asked about. Pinned by
//! `copy_concurrent_tests.rs::a_top_level_conflict_prompt_holds_back_its_source_and_every_later_one`.

use super::super::super::endings::NotLanded;
use crate::rt::Instant;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_operation_log::types::OperationId;
use std::collections::HashMap;
use std::sync::Arc;

use super::super::super::conflict::ApplyToAll;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::journal::LandedFrom;
use super::super::super::journal_landed;
use super::super::super::ledger::WrittenFile;
use super::super::super::state::WriteOperationState;
use super::super::super::types::VolumeCopyConfig;
use super::super::transfer_driver::{LeafProgressLedger, SourceLeaves};
use super::super::transfer_probe::{CURRENT_TASK_PROBE, TaskProbeHandle};
use super::displaced_destination::DisplacedLedger;
use super::failed_item::{Ends, Failed};
use super::link_carry::LinkCarry;
use super::merge_ctx::{CreatedPaths, FileWindow, MergeCtx, MergeProbe};
use super::preflight::{SourceFileFacts, SourceHint};
use super::refused_item::{NAME_REFUSED, RefusalSubject, name_refused_at, no_content_reason, skip_if_refused};
use super::strategy::{LandingName, Replaces, copy_single_path, staging_for};
use super::transfer_error::PathedVolumeError;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::SkipReason;

/// Success payload for one concurrent copy task.
///
/// `recorded_path` is the top-level landed path (the original's own name after
/// an overwrite): what the result handler records for rollback for a top-level
/// file source.
/// `created_files` / `created_dirs` carry the per-file destinations and newly-created subdirectories from a
/// DIRECTORY source's recursive copy, so rollback removes exactly what the op
/// wrote into a (possibly pre-existing, merged) dest directory and never the
/// directory root.
pub(super) struct CopyTaskSuccess {
    pub(super) recorded_path: AppPathBuf,
    pub(super) source_is_dir: bool,
    pub(super) bytes: u64,
    /// When a FILE source was last modified, for its journal row.
    pub(super) source_modified: Option<u64>,
    /// Whether this source replaced any existing dest file (a top-level file→file
    /// swap, or a deep-merge child overwrite). Feeds the operation-log
    /// eligibility: a copy that overwrote isn't rollbackable (the original is gone).
    pub(super) overwrote: bool,
    pub(super) created_files: Vec<WrittenFile<AppPathBuf>>,
    pub(super) created_dirs: Vec<AppPathBuf>,
    /// The originals of the files that landed under another name, for the journal.
    pub(super) landed_from: LandedFrom,
    /// The landed files' own modified times, read back here in the task (so the
    /// driver loop never awaits the destination) when the operation journals.
    pub(super) landed: journal_landed::LandedReadBack,
    /// The top-level source this task copied.
    pub(super) source_path: AppPathBuf,
    /// `CreatedPaths::left_anything_out`: `false` means the whole subtree landed
    /// durably (the move op may drop it from the archive).
    pub(super) left_anything_out: bool,
    /// Something inside it failed, and the copy carried on past it.
    pub(super) any_failed: bool,
    /// Why a folder that landed nothing was left out, where one typed reason
    /// covers every skip in it (`CreatedPaths::skip_reason`).
    pub(super) skip_reason: Option<SkipReason>,
}

/// How one concurrent copy task ended, short of failing.
pub(super) enum CopyTaskEnd {
    /// The source landed (all of it, or what its merge didn't skip).
    Landed(Box<CopyTaskSuccess>),
    /// Left out as one counted item: the destination refused its own name and
    /// the person skipped it (`refused_item.rs`), or it has no bytes and no way
    /// to land as itself. Nothing of it landed, so there's nothing to
    /// journal or roll back, ❌ never a `recorded_path`. `created_dirs` is any
    /// folder the walk made before the refusal, which rollback still owns.
    Skipped {
        source_path: AppPathBuf,
        created_dirs: Vec<AppPathBuf>,
        why: NotLanded,
    },
}

/// Failure payload for one concurrent copy task.
///
/// `failed_path` is the dest item path, which for a directory source is the dest
/// dir root its finished children journal under. ❌ It is NOT the path to
/// report: `failure` carries the item the walker actually failed on (deep
/// inside the subtree, not the top-level item the user selected) and the side
/// that refused, and is the only one of the two a user can act on. Keep them
/// separate. ❌ Nothing cleans `failed_path`: a staged write never leaves a
/// partial at a final name, which is the user's (a free name someone may have
/// taken, a claimed name our landing may have cleared, a swap's original).
///
/// `source_is_dir` plus `created_files` / `created_dirs` carry the per-file
/// rollback ledger for a DIRECTORY source interrupted mid-stream. Without it the
/// post-loop rollback would have nothing per-file to reverse, and the dest
/// directory ROOT holds pre-existing dest-only files on a merge. With it, the
/// files roll back per-file and the newly-created dirs are pruned empty-only, so
/// a merged dir holding a sentinel survives.
///
/// `source_path` and `overwrote` are here for the same reason the success
/// payload carries them: the children this task DID finish are committed files
/// at the destination, so they get journaled exactly like a completed source's.
/// An interrupted operation is still a ledger of what it wrote.
pub(super) struct CopyTaskFailure {
    pub(super) failed_path: AppPathBuf,
    /// What the user is told: the failing item, its side, and, for a finalize
    /// that deleted the original and then couldn't land the new bytes, where
    /// the user's only complete copy went (`new_data_at`).
    pub(super) failure: PathedVolumeError,
    pub(super) source_path: AppPathBuf,
    pub(super) source_is_dir: bool,
    pub(super) overwrote: bool,
    pub(super) created_files: Vec<WrittenFile<AppPathBuf>>,
    pub(super) created_dirs: Vec<AppPathBuf>,
    /// The ones among `created_dirs` something was still to go into.
    pub(super) unfinished_dirs: Vec<AppPathBuf>,
    /// See [`CopyTaskSuccess::landed_from`].
    pub(super) landed_from: LandedFrom,
}

/// Everything one task owns for the life of one top-level source.
///
/// Owned, not borrowed: it is what makes [`run_copy_task`]'s future `'static`,
/// so it spawns into the driver's `JoinSet` with no lifetime and the phases around
/// it stay free to hold `&mut` on the window.
pub(super) struct CopyTask {
    pub(super) events: Arc<dyn OperationEventSink>,
    pub(super) operation_id: OperationId,
    pub(super) state: Arc<WriteOperationState>,
    pub(super) source_volume: Arc<dyn Volume>,
    pub(super) dest_volume: Arc<dyn Volume>,
    /// Per-task merge context inputs: deep file clashes inside a directory
    /// source landing on a merged dest honor the file policy, sharing the
    /// op-wide apply-to-all latch with every other task and the top-level
    /// dispatch.
    pub(super) config: VolumeCopyConfig,
    pub(super) apply_to_all: Arc<std::sync::Mutex<ApplyToAll>>,
    pub(super) source_path: AppPathBuf,
    pub(super) source_is_dir: bool,
    /// What the preflight scan already learned about a FILE source. A top-level
    /// dispatch carries no mode here (the scan counts bytes), so a file landing
    /// on a local destination resolves one after its bytes cross.
    pub(super) source_facts: SourceFileFacts,
    /// What the scan counted for it.
    pub(super) leaves: SourceLeaves,
    /// Where this task's file lands: the original's own name under
    /// [`Replaces::Swap`].
    pub(super) dest_path: AppPathBuf,
    /// What the write does to a file at the name: under `Swap`, its landing
    /// replaces the original after a successful write.
    pub(super) replaces: Replaces,
    /// Whether `dest_path` holds the placeholder a `Rename` pick reserved on
    /// disk, which is all the landing may clear there
    /// (`staged_write.rs::LandingName`).
    pub(super) dest_name_claimed: bool,
    /// The destination folder can't hold the source's name (`listed_name.rs::
    /// TopLevel::Refused`): `dest_path` is display text only, nothing is written,
    /// and the task asks about the item, per item.
    pub(super) dest_name_refused: bool,
    /// Something stood at the name and the resolver settled it (`MergeCtx::root_was_there`).
    pub(super) dest_name_was_taken: bool,
    /// The operation's one file-copy window, shared with every merge walker.
    pub(super) window: FileWindow,
    /// The operation's ledger of cross-type asides, which a deep clash inside
    /// this source adds to.
    pub(super) displaced: Arc<DisplacedLedger>,
    /// Which symlinks this operation lands as symlinks.
    pub(super) links: Arc<LinkCarry>,
    /// This source's rollback ledger: the files it streams and the dirs it newly
    /// creates. Shared with the driver, which keeps a handle so a task it
    /// ABANDONS at the cancel-drain deadline still hands over what it landed
    /// (`copy_concurrent.rs::ConcurrentDriver::finish`).
    pub(super) created: Arc<CreatedPaths>,
    /// The in-flight table plus this source's row, so every leaf of a directory
    /// source's subtree opens a row numbered under it.
    pub(super) merge_probe: Option<MergeProbe>,
    /// This task's in-flight-table row, held for the task's whole life.
    pub(super) task_probe: Option<TaskProbeHandle>,
    /// The operation's byte ledger. This task mints its own source view from
    /// it, so its leaves and every sibling task's add up instead of competing
    /// for one shared high-water slot.
    pub(super) leaf_ledger: Arc<LeafProgressLedger>,
    pub(super) last_progress: Arc<std::sync::Mutex<Instant>>,
}

/// Streams one top-level source item end to end.
///
/// The `Err` payload is a struct rather than a `VolumeError` because it carries
/// the per-file rollback ledger ([`CopyTaskFailure`]). Boxed, since that ledger
/// would otherwise size every `Ok` too.
pub(super) async fn run_copy_task(task: CopyTask) -> Result<CopyTaskEnd, Box<CopyTaskFailure>> {
    let CopyTask {
        events,
        operation_id,
        state,
        source_volume,
        dest_volume,
        config,
        apply_to_all,
        source_path,
        source_is_dir,
        source_facts,
        leaves,
        dest_path,
        replaces,
        dest_name_claimed,
        dest_name_refused,
        dest_name_was_taken,
        window,
        displaced,
        links,
        created,
        merge_probe,
        // Held for the task's whole life; dropping it (completion, abort, panic)
        // removes the row from the in-flight table.
        task_probe,
        leaf_ledger,
        last_progress,
    } = task;

    let probe_handle = task_probe.as_ref().map(TaskProbeHandle::probe);
    // This task's view of the operation's byte ledger. Every file it streams —
    // the top-level one, or each leaf of a directory source's subtree — mints
    // its own handle from this, so the bar shows the SUM of what is moving
    // rather than whichever file happens to be furthest along. The throttle
    // clock is the operation's, shared with every sibling task, so the event
    // rate the user sees is the operation's and not each task's.
    let source_progress = leaf_ledger.for_source(&source_path, Arc::clone(&last_progress));
    // Deep merge children are never top-level sources, so the resolver never
    // keys into per-source hints for them — an empty map is correct.
    let merge_hints: HashMap<AppPathBuf, SourceHint> = HashMap::new();
    let merge_ctx = MergeCtx {
        events: &*events,
        operation_id: &operation_id,
        config: &config,
        state: &state,
        apply_to_all: &apply_to_all,
        source_hints: &merge_hints,
        window: window.clone(),
        displaced: &displaced,
        probe: merge_probe,
        locked: None,
        links: Some(&links),
        // An archive source runs on the serial driver (one op at a time).
        batch: None,
        root_was_there: dest_name_was_taken,
    };
    // A top-level FILE source IS a leaf, so it takes its slot from the same
    // op-wide window a directory's children take theirs from. Otherwise a batch
    // mixing files and folders would carry `W` file tasks PLUS the walkers' `W`
    // leaves — twice the width the user's setting asked for, on one connection.
    //
    // ❌ A DIRECTORY source takes none. A walker that held a slot while waiting
    // for its own children to get theirs would deadlock the operation outright at
    // width 1.
    let leaf_permit = if source_is_dir { None } else { window.reserve().await };
    let source_facts_size = source_facts.size;
    let staging = staging_for(
        &replaces,
        if dest_name_claimed {
            LandingName::ClaimedByTheCaller
        } else {
            LandingName::ExpectedFree
        },
    );
    let result = if dest_name_refused {
        Err(name_refused_at(&dest_path))
    } else {
        let copy_fut = copy_single_path(
            &source_volume,
            &source_path,
            Some(source_is_dir),
            source_facts,
            &dest_volume,
            &dest_path,
            &state,
            &created,
            &source_progress,
            Some(&merge_ctx),
            staging,
        );
        // Bind this task's probe as a task-local for the whole copy, so
        // `stream_pipe_file` and `CheckpointStream` can record their phases without
        // threading a handle through every signature.
        match probe_handle {
            Some(probe) => CURRENT_TASK_PROBE.scope(probe, copy_fut).await,
            None => copy_fut.await,
        }
    };
    // The write is over, so its slot goes back before anything below can
    // wait on a person.
    drop(leaf_permit);
    let created_files = std::mem::take(&mut *created.files.lock_ignore_poison());
    let unfinished_dirs = created.dirs_to_fill();
    let created_dirs = std::mem::take(&mut *created.dirs.lock_ignore_poison());
    // The destination refused this source's OWN name (a deep one is its
    // walker's to ask about): ask, here on the spawned task, which may wait on
    // a person. A folder that landed anything is no longer one refused item.
    // A carried link joined the ledger like a walked leaf.
    let by_leaves = source_is_dir || !created_files.is_empty();
    let result = match result {
        Err(e) if created_files.is_empty() => {
            if !source_is_dir && let Some(reason) = no_content_reason(&e) {
                return Ok(CopyTaskEnd::Skipped {
                    source_path,
                    created_dirs,
                    why: NotLanded::because(reason),
                });
            }
            // Listed, and the rest goes on (`failed_item.rs`).
            let ends = Ends {
                state: &state,
                source: &source_volume,
                destination: &dest_volume,
            };
            let failed = Failed {
                source: &source_path,
                dest: &dest_path,
                is_folder: source_is_dir,
                files: 1,
                is_uncounted: false,
                replaces: replaces.overwrites(),
            };
            if ends.leaves_out_source(failed, leaves, false, &e).await {
                return Ok(CopyTaskEnd::Skipped {
                    source_path,
                    created_dirs,
                    why: NotLanded::FAILED,
                });
            }
            let subject = RefusalSubject {
                source: &source_path,
                dest: &dest_path,
                source_size: source_facts_size,
                source_is_directory: source_is_dir,
            };
            match skip_if_refused(&merge_ctx, &subject, e).await {
                Ok(()) => {
                    return Ok(CopyTaskEnd::Skipped {
                        source_path,
                        created_dirs,
                        why: NAME_REFUSED,
                    });
                }
                Err(e) => Err(e),
            }
        }
        other => other,
    };
    match result {
        // Landed at `dest_path`, which names the original for a top-level
        // overwrite (a swap's landing ran inside the write).
        Ok(bytes) => Ok(CopyTaskEnd::Landed(Box::new(CopyTaskSuccess {
            landed: if state.journal_volumes.is_some() {
                journal_landed::LandedReadBack::read_back(
                    state.scope(),
                    &*dest_volume,
                    &dest_path,
                    by_leaves,
                    &created_files,
                )
                .await
            } else {
                journal_landed::LandedReadBack::default()
            },
            recorded_path: dest_path,
            source_is_dir: by_leaves,
            bytes,
            source_modified: created.source_modified(),
            // Overwrote iff a top-level file→file Overwrite replaced a file (a
            // swap, or an in-place write on a whole-publishing destination), OR
            // a deep-merge child replaced an existing dest file. Feeds the
            // operation-log eligibility (a copy that overwrote can't roll back).
            overwrote: replaces.overwrites() || created.any_overwrote(),
            created_files,
            created_dirs,
            landed_from: created.take_landed_from(),
            source_path,
            left_anything_out: created.left_anything_out(),
            any_failed: created.any_failed(),
            skip_reason: created.skip_reason(),
        }))),
        // A failure (incl. a mid-stream cancel, and a landing that couldn't
        // finish). A failed top-level write replaced nothing it can be blamed
        // for: a swap that got past its delete told the journal itself
        // (`staged_write.rs::land`). For a DIRECTORY source, carry the per-file
        // ledger so the result handler records the individual files instead of
        // the dir root.
        Err(e) => Err(Box::new(CopyTaskFailure {
            failed_path: dest_path,
            failure: e,
            source_path,
            source_is_dir,
            overwrote: created.any_overwrote(),
            created_files,
            created_dirs,
            unfinished_dirs,
            landed_from: created.take_landed_from(),
        })),
    }
}

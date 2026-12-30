//! Everything the backend BROADCASTS about a write operation: the payload of
//! every `write-*` / `scan-*` event, and the enums that exist only to ride one.
//!
//! The rule that decides what belongs here: a struct the app broadcasts as an
//! event payload lives in this file, and so does an enum whose only carrier is
//! one of them. A name two homes speak (an event AND a status query, say) is
//! vocabulary and stays in the parent `types`.
//!
//! These are plain `serde` + `specta` types. The wire event, with its name,
//! is the app's: `operations_host/wire.rs` wraps each one, and ❗ every doc
//! comment and `#[serde]` attribute here reaches `bindings.ts` verbatim.
//!
//! The builders are elsewhere on purpose: `WriteProgressEvent::new` /
//! `with_scan_meta` and `WriteErrorEvent::new` live in `event_sinks.rs` beside
//! the collector sinks.

use cmdr_fs::volume::VolumeId;
use cmdr_operation_log::types::OperationId;
use serde::{Deserialize, Serialize};

use cmdr_operation_log::rollback::SkipBreakdown;

use super::{
    AskedAboutArchive, AttributeSkips, CompareVolumes, ConflictId, KnownSize, LeftOutOfArchive, MayBeDeletedItems,
    NotTransferred, OperationSnapshot, OutOfReach, ProgressAxis, RecoveredOriginal, SkipReasonCount, StagedLeftovers,
    TopLevelSkipped, TransferActivity, TransferTally, TrashRefusedItems, WriteOperationError, WriteOperationPhase,
    WriteOperationType,
};

// ============================================================================
// Progress and terminal events
// ============================================================================

/// Progress event payload for write operations.
///
/// `bytes_per_second`, `files_per_second`, and `eta_seconds` are populated by
/// `eta::EtaEstimator` from `enrich_progress_event`. They're optional because
/// the estimator returns `None` for both rates and ETA during the warm-up
/// window (first ~800 ms of a phase or before the second sample lands).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteProgressEvent {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    pub phase: WriteOperationPhase,
    /// Filename only, not full path.
    pub current_file: Option<String>,
    /// Absolute parent directory currently being scanned (Scanning phase only).
    /// Lets the UI show "in directory: …" alongside the filename so users
    /// get a sense of where in the tree the walker is.
    #[serde(default)]
    pub current_dir: Option<String>,
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Directories discovered so far (Scanning phase only; 0 outside scanning).
    /// `WriteProgressEvent` already carries `files_done`; some UIs want to show
    /// the dir count separately while the walker is mid-tree. Populated by
    /// `with_scan_meta`.
    #[serde(default)]
    pub dirs_done: usize,
    /// Smoothed bytes/second toward the phase target. `None` during warm-up.
    #[serde(default)]
    pub bytes_per_second: Option<u64>,
    /// Smoothed files/second toward the phase target. `None` during warm-up.
    #[serde(default)]
    pub files_per_second: Option<f32>,
    /// Seconds remaining, combining both axes via `max(ETA_bytes, ETA_files)`.
    /// `None` during warm-up or when both rates are zero (operation stalled).
    #[serde(default)]
    pub eta_seconds: Option<u32>,
    /// The axis that decides the ETA, held steady by hysteresis
    /// (`eta.rs`). Every folder bar in the transfer tree fills along it. `None`
    /// before the estimator has seen the event.
    #[serde(default)]
    pub bottleneck: Option<ProgressAxis>,
    /// Index-derived expected file count, for rendering a progress bar during
    /// the scanning phase before the foolproof re-scan finishes. `None` when
    /// the index doesn't cover all sources, or outside the scanning phase.
    #[serde(default)]
    pub expected_files_total: Option<u64>,
    /// Pairs with `expected_files_total`. See its doc.
    #[serde(default)]
    pub expected_bytes_total: Option<u64>,
    /// The operation reads again what the confirmation dialog counted, and
    /// `expected_files_total` is that count, so the UI says it's checking the
    /// files rather than finding them.
    #[serde(default)]
    pub counted_before: bool,
    /// Live in-flight count + stall classification, from the transfer probe —
    /// or, for an operation that keeps no in-flight table (local copy, delete,
    /// trash), just the wait on a person. `None` means the operation is moving
    /// and has nothing extra to say, so the UI shows nothing extra.
    #[serde(default)]
    pub activity: Option<TransferActivity>,
    /// Which step of a multi-step operation this phase belongs to. A fresh
    /// compress onto a destination that can't take a stream zips locally first
    /// and then uploads, so it says 1 of 2 while compressing and 2 of 2 while
    /// transferring. `None` for single-step work, including a direct compress.
    #[serde(default)]
    pub step: Option<ProgressStep>,
    /// The work outgrew the scan's count, so a total was raised to what's done
    /// (it never sits below it). The UI says it's still counting, and the ETA is
    /// absent. Never set on a rollback's frames, whose raised total is only where
    /// its draining bar starts.
    #[serde(default)]
    pub outgrew_totals: bool,
    /// Set on a transfer that holds a file whose length shows only at its end
    /// (a single `.gz`): `bytes_done` / `bytes_total` (the bar, the rate, and
    /// the ETA) are then how far it is through its WORK, the compressed bytes
    /// its decode has consumed, and this says what was WRITTEN, which is the
    /// size to show. `None`, the ordinary case, means every length is known
    /// and `bytes_done` is the bytes written.
    #[serde(default)]
    pub size_estimate: Option<SizeEstimate>,
    /// How many files it couldn't transfer and went on without so far (`carry_on.rs`). `files_done`
    /// has them, since it's done with them.
    #[serde(default)]
    pub files_left_behind: usize,
}

/// The sizes a transfer can tell while one of its files' length is unknown.
/// Rides on [`WriteProgressEvent::size_estimate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SizeEstimate {
    /// Bytes written so far, exact.
    pub bytes_written: u64,
    /// What the whole transfer will write: extrapolated from how far its files
    /// of unknown length are through their compressed bytes, or counted by a
    /// measuring pass. `None` while there's nothing to base it on yet (no byte
    /// of such a file written).
    pub bytes_total: Option<u64>,
    /// Every file of unknown length has been read to its end, so `bytes_total`
    /// is exact and the UI stops calling it an estimate.
    pub exact: bool,
}

/// Step `number` of `total` in a multi-step operation. Rides on
/// [`WriteProgressEvent::step`]; the backend decides it, the frontend only words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProgressStep {
    pub number: u8,
    pub total: u8,
}

/// Completion event payload.
///
/// `files_processed` counts every file the operation considered (transferred + skipped), in
/// LEAVES for a copy or move (a folder's files each count, never the folder as one), so the
/// done dialog's "N / total" meets the scan's file total. `files_skipped` is the subset that was skipped via
/// conflict resolution (bulk pre-known-conflict skip, per-iter Skip from the resolver, or
/// closure-side Skip such as same-inode self-copy), or left out for a reason of its own
/// (`skip_reasons`), a delete's or trash's included. The FE uses both to compose user-facing summaries
/// like "Copy complete: 3 copied, 2 skipped" instead of the misleading "0 files".
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteCompleteEvent {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    pub files_processed: usize,
    pub files_skipped: usize,
    pub bytes_processed: u64,
    /// What a cross-filesystem move found in the source that its copy phase
    /// never carried, and therefore left where it was. `None` (the ordinary
    /// case) means every source went, and the FE says nothing about it.
    #[serde(default)]
    pub appeared_during_move: Option<AppearedDuringMove>,
    /// Which of the TOP-LEVEL items the user picked landed nothing at all.
    /// `None` from an engine that doesn't track it, and the FE then words the
    /// summary from `files_skipped` alone. See [`TopLevelSkipped`].
    #[serde(default)]
    pub top_level_skipped: Option<TopLevelSkipped>,
    /// What a batch trash had to leave where it was. `None` (the ordinary case)
    /// means every item the operation touched went, and the FE says nothing
    /// about it. See [`TrashRefusedItems`].
    #[serde(default)]
    pub refused: Option<TrashRefusedItems>,
    /// What a trash reported done that may be deleted for good. `None`, the ordinary
    /// case, means nothing. See [`MayBeDeletedItems`].
    #[serde(default)]
    pub may_be_deleted: Option<MayBeDeletedItems>,
    /// What the destination couldn't store of the sources' metadata (creation
    /// dates on a server without them, Finder tags on a phone), counted only
    /// where a source item had something worth keeping. `None`, the ordinary
    /// case, means nothing a person would miss stayed behind, and the FE says
    /// nothing. See [`MetadataLeftBehind`].
    #[serde(default)]
    pub metadata_left_behind: Option<MetadataLeftBehind>,
    /// The closing flush couldn't confirm a copy's output is on the disk (an
    /// `fsync` answered with an error), so the files landed but may not
    /// survive a power loss or an unplugged drive. `None`, the ordinary case,
    /// means the flush confirmed everything, and the FE says nothing. A move
    /// never completes with this: it keeps its sources and stops with
    /// `MoveNotConfirmed` instead. See [`DurabilityUnconfirmed`].
    #[serde(default)]
    pub durability_unconfirmed: Option<DurabilityUnconfirmed>,
    /// The Locked items a move left in place: skipped on the person's answer, or
    /// locked by the system. `None`, the ordinary case, means it left none, and
    /// the FE says nothing. See [`LockedKept`].
    #[serde(default)]
    pub locked_kept: Option<LockedKept>,
    /// What a delete or trash found already gone and counted as done. `None`,
    /// the ordinary case, means every item was there. See [`AlreadyGone`].
    #[serde(default)]
    pub already_gone: Option<AlreadyGone>,
    /// What a Change attributes operation couldn't change, counted per typed reason.
    /// `None`, the ordinary case and every other operation's, means it skipped
    /// nothing. See [`AttributeSkips`].
    #[serde(default)]
    pub attribute_skips: Option<AttributeSkips>,
    /// What a compress left out of its new archive. `None`, the ordinary case and every other
    /// operation's, means it packed everything. See [`LeftOutOfArchive`].
    #[serde(default)]
    pub left_out: Option<LeftOutOfArchive>,
    /// Why items were left out, counted per typed reason, for a copy, move,
    /// synchronize run, zip edit, or batch rename: a link with no contents to copy, a name the destination
    /// can't store. The rest of `files_skipped` had no reason of its own, which
    /// for a copy or move is a file that already existed. Empty, the ordinary
    /// case, means no reason came up.
    #[serde(default)]
    pub skip_reasons: Vec<SkipReasonCount>,
    /// What stayed behind because no path on this computer reaches it. `None`, the ordinary case,
    /// means everything was in reach. See [`OutOfReach`].
    #[serde(default)]
    pub out_of_reach: Option<OutOfReach>,
    /// What came of a compress that asked about an archive Cmdr couldn't open. `None`, the
    /// ordinary case and every other operation's, means it never asked. See [`AskedAboutArchive`].
    #[serde(default)]
    pub asked_about_archive: Option<AskedAboutArchive>,
    /// The entries a synchronize run kept under another name while it replaced a file with a
    /// folder or a folder with a file: what turned up in an old folder since the review, and
    /// what had landed of a replacement that wasn't complete. Empty, the ordinary case and every
    /// other operation's, means it kept none.
    #[serde(default)]
    pub kept_aside: Vec<RecoveredOriginal>,
    /// How many files the archive a copy, a move, or a synchronize run read from holds that no listing shows,
    /// so they didn't come along: their names aren't safe to put in a folder, or another entry has
    /// their place. Zero, the ordinary case, says nothing. Counted for the whole archive, whichever
    /// items were picked: a refused name says nothing true about the folder it belongs to.
    #[serde(default)]
    pub unlisted_in_archive: usize,
    /// The files came out of a disk image nobody compared with its checksums: it's on a server,
    /// where that means downloading all of it, or it has none. A damaged one can read wrong
    /// without a word, so the completion says it. `false` for every other source.
    #[serde(default)]
    pub source_unchecked: bool,
    /// How many folders a delete removed, for one that only took empty ones: `files_processed`
    /// counts none of them.
    #[serde(default)]
    pub folders_removed: usize,
    /// Every item had left while the operation waited its turn, and `write-sources-gone`
    /// (`NothingLeft`) said so already.
    #[serde(default)]
    pub nothing_left: bool,
    /// How many files a copy left out because the person asked for only some
    /// (`VolumeCopyConfig::only_files`). In none of the counts above: they were never part of the
    /// copy. Zero, the ordinary case, says nothing.
    #[serde(default)]
    pub left_out_by_filter: usize,
    /// What a copy or move couldn't transfer and carried on past, each with its reason. `None`, the
    /// ordinary case, means it left nothing out for a failure. ❗ With one, the operation didn't do
    /// all it was asked. Its files are among `files_skipped`. See [`NotTransferred`].
    #[serde(default)]
    pub not_transferred: Option<NotTransferred>,
    /// How many files the stopped job this one takes the rest of had brought already, so this one left
    /// them as they are. Among `files_skipped`, though nobody chose to skip them. Zero, the ordinary
    /// case, says nothing.
    #[serde(default)]
    pub files_brought_before: usize,
}

impl WriteCompleteEvent {
    /// A completion with its counts and nothing more to say, for a caller that adds
    /// only what its engine can report.
    pub(crate) fn counted(
        operation_id: &OperationId,
        operation_type: WriteOperationType,
        files_processed: usize,
        files_skipped: usize,
        bytes_processed: u64,
    ) -> Self {
        Self {
            operation_id: operation_id.to_string(),
            operation_type,
            files_processed,
            files_skipped,
            bytes_processed,
            appeared_during_move: None,
            top_level_skipped: None,
            refused: None,
            may_be_deleted: None,
            metadata_left_behind: None,
            durability_unconfirmed: None,
            locked_kept: None,
            already_gone: None,
            attribute_skips: None,
            left_out: None,
            skip_reasons: Vec::new(),
            out_of_reach: None,
            asked_about_archive: None,
            kept_aside: Vec::new(),
            unlisted_in_archive: 0,
            source_unchecked: false,
            folders_removed: 0,
            nothing_left: false,
            left_out_by_filter: 0,
            not_transferred: None,
            files_brought_before: 0,
        }
    }
}

/// A copy that landed every file but couldn't prove them durable, for the
/// warning beside its completion. Typed, never a sentence: the FE words it,
/// and the log keeps the path and the errno.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DurabilityUnconfirmed {
    /// The destination's name as the volume list shows it, or `None` when the
    /// operation didn't capture its sides.
    pub volume_name: Option<String>,
}

/// The metadata a copy or move couldn't carry to its destination, per class,
/// for the one calm note on its completion
/// (`transfer/volume/DETAILS.md` § "Copies keep the source's metadata").
///
/// Not a failure and ❌ never folded into the skip counts: every byte landed.
/// Typed, never a sentence: the FE words it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MetadataLeftBehind {
    /// One entry per class that lost anything, in [`LostMetadataClass`]'s
    /// order. Never empty: an operation that lost nothing reports `None`.
    pub classes: Vec<LostMetadata>,
}

/// How many items lost one class of metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct LostMetadata {
    pub class: LostMetadataClass,
    /// Files and folders that had a value in this class and arrived without it.
    pub item_count: u32,
}

/// A class of metadata as a person sees it, which is coarser than the
/// engine's (`cmdr_fs::metadata::MetadataClasses`): only the ones a person can
/// notice are ever reported. atime, ACLs, and the quarantine never are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LostMetadataClass {
    /// A creation date earlier than the item's last edit, on a file or a folder.
    CreationDates,
    /// A file's permission bits, when they differ from what a fresh file gets.
    Permissions,
    /// Finder's Locked and Hidden, and the rarer user flags.
    LockedAndHidden,
    /// Finder tags and comments, custom icons, resource forks, and apps' own
    /// extended attributes.
    ExtendedAttributes,
    /// A folder's modification date.
    FolderDates,
    /// Windows' alternate data streams: what another app keeps beside a file's or folder's own
    /// bytes, and what no copy to a server, a phone, or a bucket carries. The download mark (`Zone.Identifier`) never counts.
    AlternateStreams,
}

/// The top-level items a delete or trash found already gone when it started:
/// something else moved or deleted them first (ERR-X84HN: another app moved a
/// file out of a folder a pane still showed). Their absence is what the person
/// asked for, so the operation counts them as done and completes, ❌ never a
/// `SourceNotFound` failure. `delete/already_gone.rs`.
///
/// ❗ Only a POSITIVE absence (`NotFound`) lands here. "We couldn't look" stays
/// with the engine, whose own typed error says what really happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AlreadyGone {
    /// How many of the top-level items were already gone.
    pub item_count: usize,
    /// How many top-level items the operation was asked to handle, so the FE
    /// can tell "all of it was gone" from "some of it was".
    pub total_count: usize,
    /// The gone item's own name when exactly one was gone, so the note can
    /// name it. `None` for several.
    pub name: Option<String>,
}

/// What a move's source sweep left in place because the move didn't carry it:
/// items that turned up in a source folder after the scan counted it (a
/// download finishing, a sync client landing a file), and originals someone
/// saved over after their copy started, whose new bytes never reached the
/// destination. The sweep leaves both (and whatever holds them) alone, and the
/// operation says so instead of reporting a clean move.
///
/// Typed, never a sentence: the FE words this in ten locales.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppearedDuringMove {
    /// How many items appeared and stayed behind. A whole unknown subtree
    /// counts once, since that's the item the user would recognize in the pane.
    pub item_count: u32,
    /// How many originals changed after their copy started and stayed behind.
    /// The destination holds the version the copy read.
    pub changed_count: u32,
    /// How many originals stayed because nothing could show whether they
    /// changed: a phone that reports no dates, or a server that didn't answer for
    /// one of them.
    pub unproven_count: u32,
    /// How many of `unproven_count` stayed only because their device gives no dates,
    /// and may go once somebody says so (`answer_undated_originals`). 0 when nothing
    /// may.
    pub undated_count: u32,
    /// How many originals stayed because they wear something the archive doesn't hold: Finder
    /// tags, a comment, a custom icon, a resource fork, being hidden or locked, or Windows'
    /// alternate data streams. Counted by the delete of a compress's originals and by a move into
    /// a zip.
    pub not_held_count: u32,
    /// How many originals a move left where they were because their alternate data streams didn't
    /// go along (a drive that can't store them, or a server, a phone, or a bucket, where Cmdr sends none), and the person confirmed without having been told
    /// (`VolumeCopyConfig::warned_of_lost_streams`). Their contents did arrive.
    pub streams_kept_count: u32,
    /// Only the delete of a compress's originals sets it: the archive they went into wasn't
    /// found as that compress made it (deleted, replaced, or its drive gone), so every one of
    /// them stayed.
    pub archive_unconfirmed: bool,
    /// The name (not the path) of the source folder holding them, for the
    /// sentence: a folder source's own name, a file source's parent's. When
    /// several sources kept something, the first one's.
    pub folder_name: String,
    /// How many top-level sources kept something. `1` in the ordinary case; the
    /// FE reads a higher number as "and others" rather than naming them all.
    pub folder_count: u32,
}

/// Error event payload.
///
/// `error` is the typed `WriteOperationError` variant. The FE renders all
/// user-facing copy (title, explanation, suggestion) plus the category/retry
/// classification from this typed variant via `transfer-error-messages.ts`.
/// No rendered prose crosses IPC.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteErrorEvent {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    pub error: WriteOperationError,
    /// How far the operation had got when it stopped, read from its live status
    /// before it unregisters. `None` when nothing was measured yet, or for a
    /// refusal that happened before any work started.
    pub progress_at_stop: Option<ProgressAtStop>,
    /// What a synchronize run had already trashed that may be deleted for good, as
    /// `WriteCompleteEvent::may_be_deleted` says for one that ran through.
    #[serde(default)]
    pub may_be_deleted: Option<MayBeDeletedItems>,
    /// What a copy or move had failed on and carried on past before it stopped, as
    /// `WriteCompleteEvent::not_transferred` says for one that ran through.
    #[serde(default)]
    pub not_transferred: Option<NotTransferred>,
}

/// What an operation had done at the moment it stopped, so the copy can say how
/// far it got rather than only that it stopped.
///
/// Typed, never a sentence: the FE words this in ten locales, and the counts are
/// formatted there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProgressAtStop {
    pub files_done: u32,
    /// `0` while the scan hadn't finished counting.
    pub files_total: u32,
    pub bytes_done: u64,
    /// `0` while the scan hadn't finished counting.
    pub bytes_total: u64,
    /// A cross-filesystem move only: originals the source sweep had already
    /// removed, in top-level items.
    pub sources_removed: Option<u32>,
    /// A cross-filesystem move only: originals still standing in the source, in
    /// top-level items.
    pub sources_left: Option<u32>,
    /// A move that renames only: how many items had already gone to their new place, by
    /// the record the operation log counts from too (a folder it was merging counts what of
    /// it had moved). `None` for one that copies first: its originals are all still there.
    #[serde(default)]
    pub items_moved: Option<u32>,
    /// What became of every file, for a copy or move that goes on past an item that fails
    /// (`carry_on.rs`). `None` for any other, and where nobody knows how many there were.
    #[serde(default)]
    pub tally: Option<TransferTally>,
    // What the operation did, as its history counts it: without the skipped items that `files_done`
    // (the bar's count) holds. For the host's record of how it ended, so it doesn't cross the wire.
    #[serde(skip)]
    #[specta(skip)]
    pub items_done: u64,
}

/// A queued operation found, when its turn came, that some of the top-level
/// sources it was started with are gone: moved or deleted while it waited.
///
/// The counts are top-level items, never a walk: one existence probe per source
/// is all the check costs. `next` says whether the operation is now parked on
/// the person (`continue_without_gone_sources` carries it on, a cancel ends it)
/// or has already finished because nothing was left. `queued_sources.rs`, and
/// `DETAILS.md` § "Sources that left while an operation queued".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteSourcesGoneEvent {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    /// How many top-level sources the operation was started with.
    pub total_count: usize,
    /// How many of them are gone now.
    pub gone_count: usize,
    /// The first few gone sources' paths, in the caller's order, so a prompt can
    /// name them. Capped: `gone_count` is the honest total.
    pub gone_sample: Vec<String>,
    pub next: SourcesGoneNext,
}

/// A move found Locked items among what it's about to move, and asks before any
/// byte moves whether to unlock them for it.
///
/// Locked is Finder's Locked (`uchg`/`uappnd`) or an ACL denying `delete`: both
/// refuse the rename or the delete a move needs. The move parks until
/// `answer_locked_sources` says [`LockedSourcesAnswer`], or a cancel ends it.
/// Items the SYSTEM locked (`schg`) are never asked about: no answer could move
/// them, so they're skipped and counted in [`LockedKept`]. `locked_sources.rs`,
/// and `DETAILS.md` § "Moving Locked items".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteLockedSourcesEvent {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    /// How many Locked items the move found, at any depth.
    pub locked_count: usize,
    /// The first few Locked items' paths, in the order the move found them, so a
    /// prompt can name them. Capped: `locked_count` is the honest total.
    pub locked_sample: Vec<String>,
}

/// The person's answer to a [`WriteLockedSourcesEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LockedSourcesAnswer {
    /// Unlock each Locked item right before the move takes it, and lock it again
    /// where it lands, so it ends up Locked at its new place.
    MoveAnyway,
    /// Leave the Locked items where they are, and move the rest.
    Skip,
}

/// The Locked items a move left where they were, for one calm line beside its
/// completion. `None` on [`WriteCompleteEvent::locked_kept`] means it left none.
/// Typed, never a sentence: the FE words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LockedKept {
    /// Locked items the person chose to skip.
    pub skipped: u32,
    /// Items the system locked (`schg`), which no answer can move.
    pub system_locked: u32,
}

/// What a queued operation does about sources that left while it waited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SourcesGoneNext {
    /// Some sources are still there. The operation waits for the person: carry
    /// on with the rest, or cancel.
    AwaitingAnswer,
    /// Every source is gone. The operation has completed with nothing to do;
    /// this event only says why.
    NothingLeft,
}

/// How much of what a cancelled operation had written got undone.
///
/// Three states, because two can't tell "no reversal ran" from "the reversal ran
/// and left things behind" — which it does whenever it meets a file something
/// else changed since.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::enum_variant_names,
    reason = "The shared postfix is the point: these are the same words `RollbackState` uses for a history reversal, so one vocabulary describes both."
)]
pub enum CancelRollbackOutcome {
    /// No reversal ran, or it stopped before reaching a single item: everything
    /// the operation wrote is still where it landed.
    NotRolledBack,
    /// Everything the operation still claimed is undone.
    RolledBack,
    /// The reversal ran but left items behind — see [`CancelRollback::skips`].
    PartiallyRolledBack,
}

/// The originals a move still had in their old place when it was stopped,
/// though their copies were already at the destination.
///
/// **Independent of `outcome`, the same way `staged_leftovers` is.** No
/// reversal ran here and none can: the bytes are across a filesystem boundary,
/// so carrying them home would be a second full transfer the user never asked
/// for. `NotRolledBack` says that truthfully and says all it can. What it can't
/// say is that some of the move ALREADY LANDED — what it moved is at the
/// destination and durable, some originals are gone for good, and at least one
/// counted here is a duplicate of files that now live somewhere else. Without
/// this the readout stays silent on all of it, which is the one reading a user
/// who pressed Rollback must not be left with.
///
/// Set by the moves that copy before they delete: the local cross-FS
/// move's phase-4 source sweep (`transfer/move_op/cross_fs.rs`), once the whole
/// copy is at the destination and durable, the cross-volume move
/// (`transfer/volume/held_sweeps.rs`), once it kept a landed original, which it
/// can while it still copies, a move into a zip (`archive_edit/copy_into.rs`), once
/// the zip holds everything, and a move out of one (`archive_edit/move_out.rs`), once
/// anything is out: a canceled one leaves every entry in the zip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OriginalsStillInPlace {
    /// Top-level items — the ones the user picked, files and folders alike, and
    /// the same unit the sweep's own progress counts in. Everything that isn't
    /// gone, items the move never got to included. A folder the stop caught
    /// halfway counts as one: part of it is still in place. Never zero: the sweep
    /// asks about a stop right before a file goes, so a stop always leaves at
    /// least the item it was about to take.
    pub count: u32,
    /// The same in files, which is what the message says. `None` where nobody counted them (a move
    /// out of a zip) or none is left (empty folders).
    pub files: Option<StoppedMoveFiles>,
}

/// Where the files of a move that stopped are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StoppedMoveFiles {
    /// Out of their old place, and at the destination: the number the history says.
    pub moved: u32,
    /// Still in their old place, a copy of some at the destination too. The ones the move left out or
    /// never got to count. Never zero.
    pub left: u32,
}

impl OriginalsStillInPlace {
    /// `items` picked items, `moved` files gone from their old place, and `left` still in it, where
    /// that's known.
    pub(crate) fn counted(items: usize, moved: usize, left: Option<usize>) -> Self {
        let wire = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
        Self {
            count: wire(items),
            files: left.filter(|left| *left > 0).map(|left| StoppedMoveFiles {
                moved: wire(moved),
                left: wire(left),
            }),
        }
    }
}

/// What the reversal after a cancel managed to undo, and what it left alone.
///
/// Reuses [`SkipBreakdown`] so a cancelled transfer and a Roll back from history
/// report their leftovers in one vocabulary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct CancelRollback {
    pub outcome: CancelRollbackOutcome,
    /// Items undone, counting the ones already in the desired end state.
    pub reversed: u32,
    /// One group per reason, with the complete count and one example filename.
    pub skips: Vec<SkipBreakdown>,
    /// Cmdr's own unfinished writes the cleanup couldn't take off the
    /// destination at once, one group per fate. Empty in the ordinary case,
    /// where it took them all.
    ///
    /// Independent of `outcome`: the ledger really can be reversed to the last
    /// entry while gigabytes of scratch sit at the destination, and `outcome`
    /// answers only for the ledger. It's the READOUT's job never to call that
    /// combination clean (`src/lib/file-operations/transfer/cancel-rollback-toast.ts`).
    pub staged_leftovers: Vec<StagedLeftovers>,
    /// The originals a landed cross-FS move, a move into a zip that's already
    /// written, or a move out of a zip hadn't cleared when it stopped. `None`
    /// everywhere else, which is every other operation Cmdr can cancel.
    ///
    /// Independent of `outcome` for the reason [`OriginalsStillInPlace`] gives,
    /// and the READOUT owes it a line even though `outcome` is `NotRolledBack`
    /// (`src/lib/file-operations/transfer/cancel-rollback-toast.ts`).
    pub originals_still_in_place: Option<OriginalsStillInPlace>,
    /// Originals that could not take their old names back and therefore kept a
    /// ` (recovered)` sibling name. Independent of `outcome`: a reversal can
    /// remove everything it wrote and still have to put an original beside a
    /// name another writer occupied.
    pub recovered: Vec<RecoveredOriginal>,
    /// What a stopped trash had already reported done that may be deleted for good, as
    /// `WriteCompleteEvent::may_be_deleted` says for one that ran through.
    #[serde(default)]
    pub may_be_deleted: Option<MayBeDeletedItems>,
    /// How many of a stopped delete's requests the server never answered: each of these items may be
    /// gone or still there, and `files_processed` counts none of them.
    #[serde(default)]
    pub deletes_unanswered: u32,
}

impl CancelRollback {
    /// No reversal ran: the operation stopped and kept what it had written.
    pub const fn none() -> Self {
        Self {
            outcome: CancelRollbackOutcome::NotRolledBack,
            reversed: 0,
            skips: Vec::new(),
            staged_leftovers: Vec::new(),
            originals_still_in_place: None,
            recovered: Vec::new(),
            may_be_deleted: None,
            deletes_unanswered: 0,
        }
    }

    /// Whether everything the operation took is back in its old place, under its old name.
    #[must_use]
    pub fn put_everything_back(&self) -> bool {
        self.outcome == CancelRollbackOutcome::RolledBack && self.recovered.is_empty()
    }

    /// Whether all that the operation landed is still where it put it.
    pub fn took_nothing_back(&self) -> bool {
        self.outcome == CancelRollbackOutcome::NotRolledBack
    }

    /// Account for the originals a landed cross-FS move hadn't cleared yet, so
    /// the summary the user reads says where their files actually are.
    #[must_use]
    pub const fn with_originals_still_in_place(mut self, originals: OriginalsStillInPlace) -> Self {
        self.originals_still_in_place = Some(originals);
        self
    }

    /// Name what the stop's cleanup couldn't take off the destination at once,
    /// so the summary the user reads accounts for it.
    #[must_use]
    pub fn with_staged_leftovers(mut self, leftovers: Vec<StagedLeftovers>) -> Self {
        self.staged_leftovers = leftovers;
        self
    }

    /// Name what a stopped trash may have deleted for good.
    #[must_use]
    pub fn with_may_be_deleted(mut self, items: Option<MayBeDeletedItems>) -> Self {
        self.may_be_deleted = items;
        self
    }

    /// Say how many deletes a stopped one never got an answer for.
    #[must_use]
    pub const fn with_deletes_unanswered(mut self, items: u32) -> Self {
        self.deletes_unanswered = items;
        self
    }

    /// Name originals that had to keep another name, so the cancellation
    /// summary can point the user at them.
    #[must_use]
    pub fn with_recovered(mut self, recovered: Vec<RecoveredOriginal>) -> Self {
        self.recovered = recovered;
        self
    }
}

/// Typed `operations-changed` Tauri event carrying the thin registry snapshot
/// (membership + lifecycle status, NOT 200 ms progress). The struct name
/// kebab-cases to `operations-changed`. The queue window subscribes to it for
/// the row set and to the per-file `write-progress` stream for live bars.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct OperationsChanged {
    pub operations: Vec<OperationSnapshot>,
}

/// Cancelled event payload.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteCancelledEvent {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    pub files_processed: usize,
    /// What the reversal undid, if one ran at all.
    pub rollback: CancelRollback,
    /// What a copy or move had failed on and carried on past before it was stopped, as
    /// `WriteCompleteEvent::not_transferred` says for one that ran through.
    #[serde(default)]
    pub not_transferred: Option<NotTransferred>,
}

/// Settled event payload. Emitted exactly once per write operation, after the
/// spawned background task has fully returned (success, error, cancelled, or
/// panic). Pairs with the terminal outcome event (`write-complete` /
/// `write-cancelled` / `write-error`): the FE waits for `write-settled` before
/// clearing the "Cancelling…" dialog so the user isn't tempted to dispatch a
/// new op while the volume is still tearing down (USB session teardown on MTP,
/// for example).
///
/// Ordering contract: this event is emitted AFTER the terminal outcome event
/// for the same `operation_id`. The FE buffers any out-of-order delivery
/// defensively; the BE guarantees the BE-side emit order.
///
/// `volume_id` is populated when the source volume is known at the time the
/// guard is set up. Local-FS operations leave it `None` (they don't have a
/// volume_id concept beyond the implicit "root"). The FE doesn't currently
/// filter on volume_id — the per-op `operation_id` is the binding signal —
/// but it's carried for future diagnostics and consistency.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteSettledEvent {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    /// Source volume id when known (MTP/SMB volume ops). `None` for local-FS
    /// operations.
    #[serde(default)]
    #[serde(with = "cmdr_fs::volume::stored_volume_id::option")]
    #[specta(type = Option<String>)]
    pub volume_id: Option<VolumeId>,
    /// Which items the operation left out, and why, for a transfer that keeps a
    /// skip list (copy, move, compress). `None` for one that keeps none, ❌ never
    /// "nothing skipped" (that's `Some` with `total: 0`). See
    /// [`SkippedItems`](super::SkippedItems).
    #[serde(default)]
    pub skipped: Option<super::SkippedItems>,
}

/// Conflict event payload (emitted when Stop mode encounters a conflict).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteConflictEvent {
    pub operation_id: String,
    /// Which clash this is, within its operation. The answer must name it back
    /// (`resolve_write_conflict`), so an answer for a clash the operation has
    /// already left behind can't land on the one it is parked on now. See
    /// [`ConflictId`].
    pub conflict_id: ConflictId,
    pub source_path: String,
    pub destination_path: String,
    /// Source size. Files are always `Exact` (`metadata.len()`); folder
    /// sources use their recursive total when known: the pre-flight scan's on
    /// a cross-volume transfer (`Exact`), the drive index's on a local one
    /// (`Exact`, or `AtLeast` while the index has counted only part of the
    /// subtree). `None` ("unknown") for a folder source with neither (the
    /// same-volume move fast path runs no pre-flight scan; the index may not
    /// cover the path, or can't vouch for its number right now), which the FE
    /// renders as `(unknown)`, mirroring `destination_size`.
    pub source_size: Option<KnownSize>,
    /// Destination size. Files are always `Exact` (`metadata.len()`). A local
    /// folder's comes from the drive index: `Exact` only when the whole subtree
    /// is counted and settled, `AtLeast` (rendered `≥`) when only part of it
    /// is, `None` ("unknown") when the index doesn't cover it (network mounts,
    /// MTP, paths outside the index scope) or can't vouch for its number (stale,
    /// or a write still in flight under it). The FE renders `(unknown)` for
    /// `None` and enables "Overwrite all smaller" only for an `Exact` size.
    pub destination_size: Option<KnownSize>,
    /// Unix timestamp in seconds.
    pub source_modified: Option<i64>,
    /// Unix timestamp in seconds.
    pub destination_modified: Option<i64>,
    pub destination_is_newer: bool,
    /// `destination_size - source_size` when both are `Exact`. `None` when
    /// either is unknown or only a floor: a difference against a lower bound
    /// would badge a partly counted folder "(larger)" or not on a guess.
    pub size_difference: Option<i64>,
    /// `true` when the source side is a directory. Lets the FE render the
    /// distinct "replace a folder with a file" / "replace a file with a folder"
    /// warning instead of the generic file-over-file dialog.
    #[serde(default)]
    pub source_is_directory: bool,
    /// `true` when the destination side is a directory. See
    /// `source_is_directory`.
    #[serde(default)]
    pub destination_is_directory: bool,
    /// `true` when the destination entry holds the source's name in another
    /// Unicode spelling (`café` composed vs decomposed): it looks like the same
    /// name, but a byte-exact volume stores it as a different one.
    /// `destination_path` is that entry's own path, so an Overwrite replaces it
    /// and it keeps its stored spelling. The dialog says so, since nothing on
    /// screen can show the difference. `look_alike.rs::is_look_alike_clash`.
    #[serde(default)]
    pub destination_is_look_alike: bool,
    /// `Some` ⇒ this is NOT a clash: the destination refused to store the
    /// item under its name, and nothing exists at `destination_path`. The only
    /// answers are Skip (this item, or every refused name from here on with
    /// apply-to-all) and cancelling the operation; any other resolution stops
    /// the operation with the refusal as its error. Both sizes but the
    /// source's, both mtimes, and the directory flags carry nothing for it.
    /// `refused_name.rs`.
    #[serde(default)]
    pub refused_name: Option<RefusedNameReason>,
    /// The volumes the two files are on, for opening them in the compare window.
    /// `Some` only for two plain files it can open: never for a folder or a link
    /// on either side, an archive edit, or a refused name.
    #[serde(default)]
    pub compare_volumes: Option<CompareVolumes>,
    /// `true` when the engine compares the two files byte for byte by itself
    /// while the person decides: both on a local disk, with the same size. Its
    /// verdict arrives as `write-conflict-compared`.
    #[serde(default)]
    pub comparing: bool,
}

/// Why a destination refused an item's name, for a
/// [`WriteConflictEvent::refused_name`] prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub enum RefusedNameReason {
    /// The name is longer than the destination can store
    /// (`WriteOperationError::NameTooLong`).
    TooLong,
    /// The destination can't store the name for another reason: a reserved
    /// name (`CON`), or a character its filesystem can't hold
    /// (`WriteOperationError::InvalidName`).
    NotAllowed,
}

/// A Stop-mode clash is over: the operation took an answer for it and carried
/// on. The counterpart to [`WriteConflictEvent`], and it closes the same loop
/// the id opened.
///
/// The prompt goes out to EVERY webview, so several surfaces can be showing one
/// clash, and only the surface whose own `resolve_write_conflict` call returned
/// learns what happened to it. Every other one — the queue window's copy of the
/// prompt, the main window's host, a surface that never called anything because
/// an AGENT answered over MCP — would sit there asking a question that has no
/// answer left to give, and (being a modal) refusing to let anything new start.
/// So the operation says so as it resumes, and each surface drops the clash it
/// names.
///
/// Emitted only when an answer actually reached the operation. A cancel takes
/// the clash away without one, and the surfaces drop it because the operation
/// itself is gone.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteConflictResolvedEvent {
    pub operation_id: String,
    /// The clash that is over. Named, ❌ never implied: by the time this lands,
    /// the operation may already be parked on the NEXT one, and a surface that
    /// dropped "whatever it is showing" would throw away a live question.
    pub conflict_id: ConflictId,
}

/// Progress event during scanning phase (emitted in dry-run mode).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct ScanProgressEvent {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    pub files_found: usize,
    pub bytes_found: u64,
    pub conflicts_found: usize,
    /// For activity indication.
    pub current_path: Option<String>,
}

/// Detailed information about a single conflict.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct ConflictInfo {
    pub source_path: String,
    pub destination_path: String,
    /// In bytes.
    pub source_size: u64,
    /// In bytes.
    pub destination_size: u64,
    /// Unix timestamp in seconds.
    pub source_modified: Option<u64>,
    /// Unix timestamp in seconds.
    pub destination_modified: Option<u64>,
    pub destination_is_newer: bool,
    pub is_directory: bool,
}

/// Result of a dry-run operation.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct DryRunResult {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    pub files_total: usize,
    pub bytes_total: u64,
    pub conflicts_total: usize,
    /// Sampled subset (max 200 for large sets).
    pub conflicts: Vec<ConflictInfo>,
    /// True if `conflicts` is a sample (`conflicts_total > conflicts.len()`).
    pub conflicts_sampled: bool,
}

// ============================================================================
// Scan preview events
// ============================================================================

/// Progress event for scan preview (shown in Copy dialog).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct ScanPreviewProgressEvent {
    pub preview_id: String,
    pub files_found: usize,
    pub dirs_found: usize,
    pub bytes_found: u64,
    /// For activity indication.
    pub current_path: Option<String>,
    /// Absolute parent directory currently being scanned. Lets the UI show
    /// "in directory: …" alongside the filename.
    #[serde(default)]
    pub current_dir: Option<String>,
    /// Index-derived expected file count, sampled once at scan start. Lets
    /// the FE render a real progress bar from second one of the scan.
    /// `None` when the index doesn't cover all sources.
    #[serde(default)]
    pub expected_files_total: Option<u64>,
    /// Pairs with `expected_files_total`.
    #[serde(default)]
    pub expected_bytes_total: Option<u64>,
    /// The walk has met a file the cloud provider has evicted ("online-only"),
    /// so trashing this selection would download it just to fill a folder the
    /// person is about to empty. The delete confirmation reads it live and flips
    /// itself to the permanent delete. Always `false` for a scan whose sources
    /// aren't in a cloud drive: the tally is only armed there.
    /// See `delete/cloud_trash.rs`.
    #[serde(default)]
    pub online_only_found: bool,
}

/// Estimated compressed output size for a Compress operation, split by
/// compressibility class so the frontend can re-scale to the selected deflate
/// level via its baked per-class curve without a re-scan. Each field is
/// estimated **level-6** deflate bytes; at level 6 the shown estimate is their
/// sum. `None` on the carrying event when unavailable (non-compress scan, or a
/// remote source where sampling is suppressed). Built by
/// `compress_estimate::CompressEstimator`; see
/// `docs/notes/compress-size-estimate-spike.md` for the accuracy evidence.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompressedSizeEstimate {
    /// Estimated level-6 bytes for files whose sampled ratio is < 0.35.
    pub compressible_bytes: u64,
    /// Estimated level-6 bytes for files whose sampled ratio is in [0.35, 0.8).
    pub medium_bytes: u64,
    /// Estimated level-6 bytes for files whose sampled ratio is >= 0.8.
    pub incompressible_bytes: u64,
}

/// Completion event for scan preview.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct ScanPreviewCompleteEvent {
    pub preview_id: String,
    pub files_total: usize,
    pub dirs_total: usize,
    /// Write footprint (un-dedup'd): the bytes a copy actually writes and the
    /// headline the Copy dialog shows. See `CopyScanResult::total_bytes`.
    pub bytes_total: u64,
    /// `du`-equivalent source footprint (hardlinks counted once). Equals
    /// `bytes_total` when there are no hardlinks; when it's smaller, the
    /// dialog shows a "X will be written, source is Y" hint.
    pub dedup_bytes_total: u64,
    /// Estimated compressed size, present only for a compress-mode scan over a
    /// local source. `None` for copy/move scans and for remote (SMB/MTP)
    /// sources (sampling suppressed). The estimate rides the complete event
    /// only; while scanning the dialog shows a loading affordance.
    #[serde(default)]
    pub estimated_compressed_bytes: Option<CompressedSizeEstimate>,
    /// The finished walk's online-only verdict, the same flag
    /// `ScanPreviewProgressEvent::online_only_found` carries. `false` here is the
    /// definitive "nothing evicted in this tree", which is what releases a delete
    /// confirmation waiting to know whether it's a trash or a delete.
    #[serde(default)]
    pub online_only_found: bool,
    /// A delete's selected items that can't be removed whole, since a folder in
    /// them takes no changes from us or something in them is locked. The confirmation offers no permanent delete
    /// of these, so none ever stops halfway. Empty for every other walk.
    /// See `delete/unwritable_folders.rs`.
    #[serde(default)]
    pub blocked_sources: Vec<super::BlockedDeleteSource>,
    /// A transfer's names that Windows can't use as they are, counted from the
    /// walk, for the dialog to warn about before anything is copied. `None`
    /// for a delete's or a compress's walk.
    #[serde(default)]
    pub name_portability: Option<super::NamePortabilityTally>,
    /// Files whose length shows only at their end (a single `.gz`,
    /// `Volume::unknown_length_files`), which `bytes_total` counts as nothing:
    /// the dialog shows the size as a floor ("at least …") when there are any.
    #[serde(default)]
    pub unknown_length_files: usize,
    /// How many files the copy leaves out because the person asked for only some, in none of the
    /// totals above. Zero without a filter.
    #[serde(default)]
    pub left_out_by_filter: usize,
}

/// Error event for scan preview.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct ScanPreviewErrorEvent {
    pub preview_id: String,
    pub message: String,
    /// `true` when the walk didn't stop on its own: the watchdog gave up on a
    /// volume that had counted nothing for `SCAN_INACTIVITY_LIMIT`. The dialog
    /// says "not responding" and offers a retry for this one, and a plainer
    /// "couldn't size this" for every other message. A typed flag because the
    /// message is prose: classifying on its wording would break on the first
    /// copy edit.
    #[serde(default)]
    pub timed_out: bool,
}

/// Cancelled event for scan preview.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct ScanPreviewCancelledEvent {
    pub preview_id: String,
}

#[cfg(test)]
mod write_conflict_event_serde_tests {
    use super::*;

    fn sample_event(source_size: Option<u64>) -> WriteConflictEvent {
        let source_size = source_size.map(|bytes| KnownSize::Exact { bytes });
        WriteConflictEvent {
            operation_id: "op-1".to_string(),
            conflict_id: ConflictId(3),
            source_path: "/src/photos".to_string(),
            destination_path: "/dst/photos".to_string(),
            source_size,
            destination_size: Some(KnownSize::Exact { bytes: 4_096 }),
            source_modified: Some(1_700_000_000),
            destination_modified: Some(1_700_000_001),
            destination_is_newer: true,
            size_difference: source_size.and_then(KnownSize::exact).map(|s| 4_096_i64 - s as i64),
            source_is_directory: true,
            destination_is_directory: true,
            destination_is_look_alike: false,
            refused_name: None,
            compare_volumes: None,
            comparing: false,
        }
    }

    #[test]
    fn write_conflict_event_round_trips_with_known_source_size() {
        let event = sample_event(Some(1_024));
        let json = serde_json::to_string(&event).unwrap();
        // camelCase on the wire (matches the FE binding).
        assert!(
            json.contains("\"sourceSize\":{\"kind\":\"exact\",\"bytes\":1024}"),
            "json was: {json}"
        );
        let back: WriteConflictEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back.source_size, Some(KnownSize::Exact { bytes: 1_024 }));
        assert_eq!(back.size_difference, Some(4_096 - 1_024));
        assert!(back.source_is_directory);
        assert!(back.destination_is_directory);
    }

    #[test]
    fn write_conflict_event_round_trips_with_unknown_source_size() {
        let event = sample_event(None);
        let json = serde_json::to_string(&event).unwrap();
        // `None` serializes as JSON null — the FE renders `(unknown)`.
        assert!(json.contains("\"sourceSize\":null"), "json was: {json}");
        let back: WriteConflictEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back.source_size, None);
        assert_eq!(back.size_difference, None);
    }

    /// The `≥` the FE renders hangs off this spelling.
    #[test]
    fn a_lower_bound_size_names_itself_on_the_wire() {
        let json = serde_json::to_string(&KnownSize::AtLeast { bytes: 12_288 }).unwrap();
        assert_eq!(json, "{\"kind\":\"atLeast\",\"bytes\":12288}");
    }
}

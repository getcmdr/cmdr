//! Conflict resolution for write operations.
//!
//! The two-bucket `ApplyToAll` latch model, the Stop-mode oneshot wait, the
//! conditional-variant reduction (`OverwriteSmaller` / `OverwriteOlder`), and
//! the helpers that build conflict events / conflict info and sample conflicts
//! for the dialog.
//!
//! Policy only. The ` (N)` name a Rename resolution lands on comes from
//! `unique_name.rs`, which carries no conflict policy of its own.

use cmdr_fs::disk as fs;
use cmdr_operation_log::types::OperationId;
use cmdr_operation_log::types::SkipReason;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::brought_before::is_there_already;
use super::conflict_compare::{self, ClashCompare};
use super::endings::LeftOut;
use super::error_classification::classify_io_error;
use super::event_sinks::OperationEventSink;
use super::host::EngineHost;
use super::look_alike::is_look_alike_clash;
use super::removal::replacing_locally;
use super::state::WriteOperationState;
use super::types::{
    ConflictId, ConflictInfo, ConflictResolution, DestinationEntry, KnownSize, SkipCause, WriteConflictEvent,
    WriteConflictResolvedEvent, WriteOperationConfig, WriteOperationError,
};
use super::unique_name::hold_unique_name;
use super::validation::{is_a_link, is_real_directory, lands_on_itself, path_exists_or_is_symlink};

/// What the resolver said about the name a landing takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Onto {
    /// Nothing was there. An entry that turned up meanwhile is refused.
    FreeName,
    /// The person's own entry, which they let go of (an Overwrite).
    Replaced,
    /// A fresh name for a Keep both. `placeholder`: whether Cmdr's own empty file holds it, which
    /// makes way at the landing, ❗ only while it's still that (`removal/placeholder.rs`): the
    /// write before it takes as long as the file is big, and somebody may have saved there.
    /// Anything else at the name is refused.
    HeldName { placeholder: bool },
}

/// Result of applying a conflict resolution.
#[derive(Debug)]
pub(super) struct ResolvedDestination {
    /// The path to write to
    pub path: PathBuf,
    /// What the landing may meet at `path`, and make way for itself.
    pub onto: Onto,
}

/// Looks up a directory's recursive size from the drive index. Returns `None`
/// when the index doesn't cover the path (network mount, MTP, outside-scope
/// path, indexer not yet initialised). The BE intentionally never *walks*
/// the tree to compute this — `(unknown)` on the FE is the legitimate
/// fallback when the cached value isn't available.
fn lookup_indexed_size(host: &EngineHost, path: &Path) -> Option<KnownSize> {
    host.index().recursive_size(path)
}
use cmdr_fs::log_private::LogPrivate;

// ============================================================================
// Apply-to-all state (per-shape latches)
// ============================================================================

/// Which shape a clash is, as far as the apply-to-all latches care.
///
/// The two cross-type directions get their own buckets because the dialog puts
/// a DIFFERENT question for each: replacing a folder with a file throws a tree
/// away, replacing a file with a folder throws the file away, and the prompt
/// names both kinds (`build_conflict_event`'s `source_is_directory` /
/// `destination_is_directory`). An answer to one of those questions is consent
/// to that act and to nothing else, so it may not leak into the other shapes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ClashKind {
    /// Both sides the same kind of entry: file↔file, folder↔folder, link↔link.
    SameKind,
    /// A leaf landing on a real directory.
    FileOverFolder,
    /// A directory landing on a leaf.
    FolderOverFile,
}

impl ClashKind {
    /// Classifies a clash from what is ARRIVING and whether the destination is
    /// a real directory.
    ///
    /// `destination_is_real_dir: None` is a destination that wouldn't stat, and
    /// reads as `SameKind` on purpose: an unanswerable type is never grounds
    /// for a destructive cross-type act, and the write below refuses an
    /// occupied name of its own accord.
    pub(super) fn of(incoming: IncomingItem, destination_is_real_dir: Option<bool>) -> Self {
        match (incoming, destination_is_real_dir) {
            (IncomingItem::Leaf, Some(true)) => Self::FileOverFolder,
            (IncomingItem::Directory, Some(false)) => Self::FolderOverFile,
            _ => Self::SameKind,
        }
    }

    /// Whether enacting a resolution here would replace one kind of entry with
    /// another.
    pub(super) const fn is_cross_type(self) -> bool {
        !matches!(self, Self::SameKind)
    }
}

/// Per-operation "apply to all" latch state for conflict resolution.
///
/// One bucket per [`ClashKind`], so a choice only ever carries to clashes that
/// put the same question. See `apply_to_all_tests` for the full rule set; the
/// short version:
///
/// - A choice latched on a clash applies to subsequent clashes of that same
///   shape.
/// - From the same-kind bucket, only Skip / Rename reach a cross-type clash.
///   An Overwrite there answered a question about two files.
/// - A cross-type choice that was the **first** clash of the whole operation
///   spreads to the same-kind bucket too (the person had seen nothing else, so
///   they were answering for the operation). It never spreads to the OTHER
///   cross-type bucket: that is a different destructive act.
// DEFAULT-OK: nothing latched and no clash seen yet is precisely the state before the
// operation's first conflict.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct ApplyToAll {
    same_kind: Option<ConflictResolution>,
    file_over_folder: Option<ConflictResolution>,
    folder_over_file: Option<ConflictResolution>,
    /// `false` until the first clash (any kind) has been resolved. Used to
    /// decide whether a "* all" choice in a cross-type dialog should spread to
    /// the same-kind bucket — only if that clash was the very first one the
    /// user saw.
    has_seen_clash: bool,
}

impl ApplyToAll {
    /// What a file landing on a file now gets without a prompt, if a person
    /// latched one: the policy the operation reports from then on
    /// (`conflict_policy_cell.rs`). The cross-type buckets answer narrower
    /// questions and stay out of it.
    pub(super) const fn blanket(&self) -> Option<ConflictResolution> {
        self.same_kind
    }
}

/// Records a person's answer AND reports the policy it latched, if any: every
/// Stop prompt's answer goes through here.
pub(super) fn record_answer(
    state: &WriteOperationState,
    latches: &mut ApplyToAll,
    kind: ClashKind,
    resolution: ConflictResolution,
    apply_to_all: bool,
) {
    apply_to_all_record(latches, kind, resolution, apply_to_all);
    if let Some(policy) = latches.blanket() {
        state.conflict_policy.latch(policy);
    }
}

/// A resolution the latches answered with, plus whether a person answered it
/// on a prompt for THIS clash shape.
#[derive(Clone, Copy, Debug)]
pub(super) struct LatchedResolution {
    resolution: ConflictResolution,
    /// `true` only when the value came from the bucket for THIS cross-type
    /// shape. Nothing but an answered prompt naming both kinds fills one, which
    /// is what can make the carry consent where a blanket policy isn't.
    answered_for_this_shape: bool,
}

impl LatchedResolution {
    /// The answer a person just gave on a Stop prompt for this very clash. Same
    /// standing as a carry latched on this shape: they saw both kinds named.
    const fn answered_now(resolution: ConflictResolution) -> Self {
        Self {
            resolution,
            answered_for_this_shape: true,
        }
    }

    /// This answer, held to what it may enact at `kind`. For the sites that
    /// already have a latch and so never need the configured fallback.
    pub(super) fn at(self, kind: ClashKind, destination: LogPrivate<'_>) -> ConflictResolution {
        resolution_for_clash(Some(self), self.resolution, kind, destination)
    }
}

/// Returns the latched resolution that applies to the next clash of `kind`, or
/// `None` if nothing is latched for it yet.
pub(super) fn apply_to_all_effective(state: &ApplyToAll, kind: ClashKind) -> Option<LatchedResolution> {
    let blanket = |resolution| LatchedResolution {
        resolution,
        answered_for_this_shape: false,
    };
    // Only the non-destructive same-kind carries reach across types.
    let same_kind_carry = || match state.same_kind {
        Some(r @ (ConflictResolution::Skip | ConflictResolution::Rename)) => Some(blanket(r)),
        _ => None,
    };
    match kind {
        ClashKind::SameKind => state.same_kind.map(blanket),
        ClashKind::FileOverFolder => state
            .file_over_folder
            .map(LatchedResolution::answered_now)
            .or_else(same_kind_carry),
        ClashKind::FolderOverFile => state
            .folder_over_file
            .map(LatchedResolution::answered_now)
            .or_else(same_kind_carry),
    }
}

/// Records a user response. `apply_to_all == false` doesn't latch but still
/// flips `has_seen_clash`, so a later cross-type "* all" choice won't be
/// considered "first" and won't spread to the same-kind bucket.
pub(super) fn apply_to_all_record(
    state: &mut ApplyToAll,
    kind: ClashKind,
    resolution: ConflictResolution,
    apply_to_all: bool,
) {
    let was_first_clash = !state.has_seen_clash;
    state.has_seen_clash = true;
    if !apply_to_all {
        return;
    }
    let bucket = match kind {
        ClashKind::SameKind => &mut state.same_kind,
        ClashKind::FileOverFolder => &mut state.file_over_folder,
        ClashKind::FolderOverFile => &mut state.folder_over_file,
    };
    *bucket = Some(resolution);
    // A cross-type answer that was the operation's first clash spreads to the
    // same-kind bucket: nothing else had been shown, so it was an answer for
    // the operation. The other cross-type bucket is left alone.
    if kind.is_cross_type() && was_first_clash {
        state.same_kind = Some(resolution);
    }
}

// ============================================================================
// Cross-type clashes
// ============================================================================

/// What is ARRIVING at a destination, told by the caller that knows.
///
/// A plain `fs::metadata` of the source path gets this wrong for a link: it
/// follows the link, so a link to a folder reads as a folder, while every local
/// engine moves or copies the link itself as a leaf. The cross-volume engine
/// has no local path to stat at all. So the caller says, and both the clash
/// classification and the prompt's "file" / "folder" labels read this one
/// answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum IncomingItem {
    /// A file, or a symlink — a leaf whatever a link points at.
    Leaf,
    /// A directory, with its subtree behind it.
    Directory,
}

impl IncomingItem {
    /// What the entry at a local source path is, read with `symlink_metadata`
    /// so a link stays a leaf (`validation::is_real_directory` holds the why).
    pub(super) fn of_local_source(source: &Path) -> Self {
        if is_real_directory(source) {
            Self::Directory
        } else {
            Self::Leaf
        }
    }

    /// The same answer from a caller that already resolved the question, like
    /// the cross-volume engine's `resolve_source_is_directory`.
    pub(super) const fn of_directory_flag(is_directory: bool) -> Self {
        if is_directory { Self::Directory } else { Self::Leaf }
    }
}

/// The resolution that decides this clash: the latch's answer if there is one,
/// otherwise the configured policy, reduced to `Skip` when it would replace one
/// kind of entry with another without anyone having consented to that.
///
/// `Overwrite`, `OverwriteSmaller`, and `OverwriteOlder` are all answers about
/// two FILES — "the one at the destination is stale, put the source there". The
/// act behind them across types is a different thing: replacing a folder with a
/// file throws a whole tree away, and replacing a file with a folder throws the
/// file away, and nobody picking a policy in the transfer dialog was shown
/// either. The conditional variants can't even ask their own question there — a
/// directory's `len()` is its inode's own size, so every ordinary file looks
/// "bigger" and "Overwrite all smaller" deleted destination folders wholesale.
///
/// **Consent is what separates the two, and it is per SHAPE, not per item.** A
/// person answering a cross-type prompt saw both kinds named in it, so a plain
/// `Overwrite` from them replaces — including the "* all" carry it latched,
/// which the dialog labels for exactly that act ("Overwrite folders with
/// files"). Refusing the carry would make the checkbox a trap: the first item
/// replaces and every one after it is skipped, with nothing on screen saying
/// so. What has no consent is a policy nobody looked at per item: the
/// configured `conflict_resolution`, and a same-kind carry reaching across
/// types.
///
/// ❗ **The conditional variants are refused across types no matter who asked.**
/// The dialog offers "Overwrite all smaller" / "Overwrite all older" on a
/// cross-type prompt too, but neither label names the cross-type act, and
/// neither can ask its own question here: a directory's `len()` is its inode's
/// own size, so every ordinary file looks "bigger" and `OverwriteSmaller` would
/// clear destination folders wholesale. Only a plain `Overwrite` is consent.
///
/// All three engines (local, cross-volume, in-archive) call this, so the rule
/// is one rule.
pub(super) fn resolution_for_clash(
    latched: Option<LatchedResolution>,
    configured: ConflictResolution,
    kind: ClashKind,
    destination: LogPrivate<'_>,
) -> ConflictResolution {
    let answered_here = latched.is_some_and(|l| l.answered_for_this_shape);
    let resolution = latched.map_or(configured, |l| l.resolution);
    if !kind.is_cross_type() {
        return resolution;
    }
    match resolution {
        // The one button that names the act, clicked on a prompt for this shape.
        ConflictResolution::Overwrite if answered_here => ConflictResolution::Overwrite,
        ConflictResolution::Overwrite | ConflictResolution::OverwriteSmaller | ConflictResolution::OverwriteOlder => {
            log::info!(
                target: "conflict_resolution",
                // allowed-log-private: `destination` arrives as a `LogPrivate`
                "{resolution:?}: skipping {destination}, because a folder and a file can only replace each other on an explicit Overwrite answered for that clash"
            );
            ConflictResolution::Skip
        }
        other => other,
    }
}

/// What a clash with an entry THIS operation placed, or was asked to carry, resolves to
/// (`placed_entries.rs`, `picked_items.rs`): Rename keeps both, and everything else, every
/// overwrite and Stop included, skips the later item without asking.
///
/// An Overwrite's consent covers what was at the destination before the
/// operation, ❌ never an item the same batch just put there: a move has
/// usually swept that item's source by now, so replacing it loses the item
/// outright (#1691). A skipped item keeps its source, so the later one stays
/// where it was and is reported skipped. The same goes for an item the person
/// picked for this very run (`picked_items.rs`), had its turn or not: they asked
/// for it to be carried. ❌ No prompt: the only answer that
/// could destroy nothing the person didn't have is Skip or Rename, and the
/// dialog would offer Overwrite. Runs on the effective resolution (policy and
/// latch), before the Stop arm, in both engines' resolvers.
/// `transfer/DETAILS.md` § "An item the batch itself placed".
pub(super) fn resolution_onto_own_landing(
    resolution: ConflictResolution,
    destination: LogPrivate<'_>,
) -> ConflictResolution {
    match resolution {
        ConflictResolution::Rename | ConflictResolution::Skip => resolution,
        ConflictResolution::Stop
        | ConflictResolution::Overwrite
        | ConflictResolution::OverwriteSmaller
        | ConflictResolution::OverwriteOlder => {
            log::info!(
                target: "conflict_resolution",
                // allowed-log-private: `destination` arrives as a `LogPrivate`
                "{resolution:?}: skipping the item bound for {destination}, which this operation placed there itself or carries"
            );
            ConflictResolution::Skip
        }
    }
}

/// Whether `resolution` could end with the entry at the destination replaced, a question still to
/// be answered included. The other two never do, so they need no look at what stands there.
pub(super) fn may_replace(resolution: ConflictResolution) -> bool {
    !matches!(resolution, ConflictResolution::Rename | ConflictResolution::Skip)
}

/// [`resolution_for_clash`] for the answer a person has just given on a Stop
/// prompt for this very clash.
///
/// The Stop arm can't skip this step: the dialog's "Overwrite all smaller" /
/// "Overwrite all older" buttons reach it directly, and the conditional
/// reduction behind them compares an incoming file against a DIRECTORY INODE's
/// size. Every ordinary file wins that comparison, so the first cross-type item
/// a person answered that way lost its destination folder.
pub(super) fn answered_resolution_for_clash(
    resolution: ConflictResolution,
    kind: ClashKind,
    destination: LogPrivate<'_>,
) -> ConflictResolution {
    LatchedResolution::answered_now(resolution).at(kind, destination)
}

// ============================================================================
// Conflict handling helpers
// ============================================================================

/// What a clash gets when nobody is there to ask (`types::StartAnswers`): the
/// operation's own answer in place of `Stop`. The start held the policy to that
/// answer (`held_to_its_answers`), so only a person's latch could still say Stop
/// here, and an operation with answers has no person. Every other resolution,
/// and every operation without answers, passes through. All three engines'
/// resolvers call it right before their Stop arm.
pub(super) fn without_a_person(state: &WriteOperationState, resolution: ConflictResolution) -> ConflictResolution {
    match (&state.answers, resolution) {
        (Some(answers), ConflictResolution::Stop) => answers.on_clash.policy(),
        _ => resolution,
    }
}

/// A clash an operation skips without asking its resolver (a folder meeting a folder on an
/// agent's move, or any clash an op that must stay rollbackable meets after its check): the
/// skip list names it with what stays at the destination. The caller leaves the source where
/// it is.
pub(super) fn note_clash_skip(state: &WriteOperationState, source: &Path, dest_path: &Path) {
    state.skips.record(
        crate::wire_paths::engine_text(source),
        local_destination_entry(state.scope().host(), dest_path),
    );
}

/// What stands at a local clash's destination, for the skip list: its kind,
/// asked of the ENTRY (a link is a link), and its size (a file's length, a
/// folder's from the drive index, ❌ never a walk).
fn local_destination_entry(host: &EngineHost, dest_path: &Path) -> SkipCause {
    let (destination, destination_size) = match fs::symlink_metadata(dest_path) {
        Ok(meta) if meta.file_type().is_symlink() => (DestinationEntry::Link, None),
        Ok(meta) if meta.is_dir() => (DestinationEntry::Folder, lookup_indexed_size(host, dest_path)),
        Ok(meta) => (DestinationEntry::File, Some(KnownSize::Exact { bytes: meta.len() })),
        Err(_) => (DestinationEntry::Unknown, None),
    };
    SkipCause::Conflict {
        destination,
        destination_size,
    }
}

/// What a clash comes to.
#[derive(Debug)]
pub(super) enum ClashOutcome {
    /// The item lands here.
    Land(ResolvedDestination),
    /// It stays where it is, for this reason.
    Leave(LeftOut),
}

/// Resolves a file conflict based on the configured resolution mode.
/// Returns where the item lands, or why it's skipped.
/// Also returns whether the resolution should be applied to all future conflicts.
///
/// A skip lands in the operation's skip list with what stood at the destination
/// (`skip_list.rs`).
#[allow(
    clippy::too_many_arguments,
    reason = "Recursive fn requires passing state through multiple levels"
)]
pub(super) fn resolve_conflict(
    source: &Path,
    dest_path: &Path,
    incoming: IncomingItem,
    config: &WriteOperationConfig,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    apply_to_all_resolution: &mut ApplyToAll,
) -> Result<ClashOutcome, WriteOperationError> {
    let mut why = LeftOut::AlreadyThere;
    let resolved = decide_conflict(
        source,
        dest_path,
        incoming,
        config,
        events,
        operation_id,
        state,
        apply_to_all_resolution,
        &mut why,
    )?;
    let kept = match resolved {
        // An answer that lands on the taken name replaces what stands there.
        Some(landing) if landing.path == dest_path && incoming == IncomingItem::Leaf => {
            match overwrite_keeps_both(source, dest_path, state) {
                Some(kept) => kept,
                None => return Ok(ClashOutcome::Land(landing)),
            }
        }
        Some(landing) => return Ok(ClashOutcome::Land(landing)),
        None => (local_destination_entry(state.scope().host(), dest_path), why),
    };
    let (cause, why) = kept;
    state.skips.record(crate::wire_paths::engine_text(source), cause);
    Ok(ClashOutcome::Leave(why))
}

/// Why an Overwrite of `dest_path` leaves both sides, or `None` when it goes ahead: `source` is a
/// link that leads to what it would replace (`removal/replace.rs`), or the two are one file, so
/// there's nothing to replace it with (a hard link, or a link a mounted share calls a file). ❌ Not
/// where a link stands at `dest_path`: that goes, and what it leads to stays, `source` included (a
/// file moved back over the link left in its place).
fn overwrite_keeps_both(source: &Path, dest_path: &Path, state: &WriteOperationState) -> Option<(SkipCause, LeftOut)> {
    if !is_a_link(source) {
        let one_file = !is_a_link(dest_path) && lands_on_itself(source, dest_path);
        return one_file.then(|| {
            (
                local_destination_entry(state.scope().host(), dest_path),
                LeftOut::AlreadyThere,
            )
        });
    }
    let (cause, reason) = replacing_locally(source, dest_path).kept_both()?;
    log::info!(
        target: "conflict_resolution",
        "Overwrite: keeping {}, since the incoming link leads to it or can't be followed ({reason:?})",
        LogPrivate::path(dest_path)
    );
    Some((cause, LeftOut::Because(reason)))
}

/// [`resolve_conflict`]'s decision, before the skip list hears of it. `why` is what a `None` is for,
/// changed only where it isn't the clash itself.
#[allow(
    clippy::too_many_arguments,
    reason = "Recursive fn requires passing state through multiple levels"
)]
fn decide_conflict(
    source: &Path,
    dest_path: &Path,
    incoming: IncomingItem,
    config: &WriteOperationConfig,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    apply_to_all_resolution: &mut ApplyToAll,
    why: &mut LeftOut,
) -> Result<Option<ResolvedDestination>, WriteOperationError> {
    // Pre-fetch metadata once; reused for the conflict event and the
    // conditional-variant reduction. Kept as the stat's answer: the event shows
    // what it got, and a conditional ❌ never reads a failure as "unknown"
    // ([`reduce_with_stats`], #1694).
    let source_stat = fs::metadata(source);
    let dest_stat = fs::metadata(dest_path);
    let (source_meta, dest_meta) = (source_stat.as_ref().ok(), dest_stat.as_ref().ok());
    // Whether the destination is a folder is asked of the ENTRY, not of what it
    // points at: a symlink is a leaf whatever its target is, so a link facing a
    // real directory is a cross-type clash. `dest_meta` follows links and would
    // call that pair folder-on-folder, which is the one answer that walks into
    // the link. `validation::is_real_directory` holds the why.
    let destination_is_real_dir = path_exists_or_is_symlink(dest_path).then(|| is_real_directory(dest_path));
    let kind = ClashKind::of(incoming, destination_is_real_dir);
    let brought = state.placed.before.get();
    if incoming == IncomingItem::Leaf && brought.is_some_and(|before| is_there_already(before, source, dest_path)) {
        return Ok(None);
    }

    // Determine effective conflict resolution. A policy nobody looked at per
    // item — the config's, or a same-kind "* all" reaching across types — never
    // replaces a folder with a file or a file with a folder; a carry latched on
    // this very shape does, because a person answered for it.
    let latched = apply_to_all_effective(apply_to_all_resolution, kind);
    let resolution = resolution_for_clash(latched, config.conflict_resolution, kind, LogPrivate::path(dest_path));
    // An entry this operation placed itself, or was asked to carry, is never replaced by
    // another item of it, and nobody is asked ([`resolution_onto_own_landing`], #1691).
    let resolution = if state.placed.holds(dest_path) {
        resolution_onto_own_landing(resolution, LogPrivate::path(dest_path))
    } else if may_replace(resolution) && state.picked.holds(dest_path, source) {
        *why = LeftOut::Because(SkipReason::AlsoPicked);
        resolution_onto_own_landing(resolution, LogPrivate::path(dest_path))
    } else {
        resolution
    };
    // A target binding is the cross-volume engine's only (DETAILS § "Binding the targets").
    debug_assert!(
        state.expected_targets.is_none(),
        "the local engine runs no target binding"
    );
    let resolution = without_a_person(state, resolution);

    match resolution {
        ConflictResolution::Stop => {
            // Emit conflict event for frontend to handle. The kinds it names
            // are the kinds `kind` was classified from, so the prompt asks
            // about the act an Overwrite would really do: a link is a leaf on
            // either side, whatever it points at. Folder sizes come from the
            // drive index — we never walk a tree synchronously to compute one.
            // `None` is the legitimate "(unknown)" rendering on the FE.
            let source_is_directory = incoming == IncomingItem::Directory;
            let destination_is_directory = destination_is_real_dir == Some(true);
            let source_side = ClashSide {
                path: source,
                meta: source_meta,
                is_directory: source_is_directory,
                size_for_dir: if source_is_directory {
                    lookup_indexed_size(state.scope().host(), source)
                } else {
                    None
                },
            };
            let destination_side = ClashSide {
                path: dest_path,
                meta: dest_meta,
                is_directory: destination_is_directory,
                size_for_dir: if destination_is_directory {
                    lookup_indexed_size(state.scope().host(), dest_path)
                } else {
                    None
                },
            };
            // Arm the conflict slot BEFORE emitting the event. A responder (the
            // FE's `resolve_write_conflict`, which answers through the slot) can
            // only answer a conflict it has observed; if the event reached it
            // before the slot was armed, the answer would land on nothing and
            // the `blocking_recv` below would hang. Arming first makes the
            // sender available the instant the event is in the responder's
            // hands. The slot's lock is released inside `arm` — never held
            // across the emit or the recv. Mirrors the volume side's
            // `transfer/volume/conflict_prompt.rs`.
            //
            // Arming also mints this clash's id and builds the event around it,
            // so the question the slot holds and the one on the wire are the
            // same value: an answer has to name that id, and one meant for a
            // clash this operation has already left behind can't decide the
            // next one.
            let compare = ClashCompare::of_local(state, source, dest_path);
            let (tx, rx) = tokio::sync::oneshot::channel();
            let event = state
                .conflict_slot
                .arm_comparing(tx, compare.files, |conflict_id| WriteConflictEvent {
                    compare_volumes: compare.volumes,
                    ..build_conflict_event(operation_id, conflict_id, &source_side, &destination_side)
                });
            let event_conflict_id = event.conflict_id;
            if state.withdraw_question_if_stopped() {
                return Err(cancelled_by_person());
            }

            // The operation has parked on a person, and from here it emits
            // nothing until they answer. Announced BEFORE the prompt goes out,
            // and while the slot is armed: a surface can answer synchronously
            // from inside `emit_conflict` (the FE effectively does), and this
            // window's own wait would be over before it was ever mentioned.
            state.announce_human_wait(events);

            events.emit_conflict(event);
            conflict_compare::start(state, operation_id, event_conflict_id);

            // Wait for user to call resolve_write_conflict.
            // The sender is dropped on cancel_write_operation, which unblocks the
            // receiver immediately. No timeout needed (the old 30s timeout was a
            // safety net; sender-drop is strictly better).
            // `blocking_recv` because this local-FS conflict path is synchronous
            // and runs inside `spawn_blocking`, so it blocks its blocking-pool
            // thread on the oneshot. The async volume path (`transfer/volume/conflict_prompt.rs`)
            // uses `rx.await` instead.
            match rx.blocking_recv() {
                Ok(response) => {
                    // The wait is over: the slot is spent, so this tick carries no
                    // wait at all and every window puts the speed back. The next
                    // file's own progress would eventually say the same thing, and
                    // on a Skip near the end of a copy there may not be one.
                    state.announce_human_wait(events);
                    // This clash is over. Said out loud, because only ONE surface
                    // learns it from its own call's return value: everyone else
                    // showing the same prompt (the queue window, the main
                    // window's host, anything watching after an agent answered
                    // over MCP) would keep asking a question with no answer left
                    // to give. Volume twin: `transfer/volume/conflict_prompt.rs`.
                    events.emit_conflict_resolved(WriteConflictResolvedEvent {
                        operation_id: operation_id.to_string(),
                        conflict_id: event_conflict_id,
                    });
                    // Save the original (unreduced) variant under the right bucket so
                    // subsequent conflicts re-evaluate the conditional variants against
                    // their own metadata, not the file that originally prompted.
                    record_answer(
                        state,
                        apply_to_all_resolution,
                        kind,
                        response.resolution,
                        response.apply_to_all,
                    );
                    // Hold the answer to what it can consent to at this shape,
                    // then reduce conditional variants to Overwrite / Skip
                    // against this file's already-fetched metadata, and apply.
                    let answered =
                        answered_resolution_for_clash(response.resolution, kind, LogPrivate::path(dest_path));
                    let effective = reduce_with_stats(answered, (source, &source_stat), (dest_path, &dest_stat))?;
                    apply_resolution(effective, dest_path, state)
                }
                Err(_) => {
                    // Sender dropped = operation cancelled
                    Err(cancelled_by_person())
                }
            }
        }
        ConflictResolution::Skip => Ok(None),
        ConflictResolution::Overwrite => apply_resolution(ConflictResolution::Overwrite, dest_path, state),
        ConflictResolution::Rename => apply_resolution(ConflictResolution::Rename, dest_path, state),
        ConflictResolution::OverwriteSmaller | ConflictResolution::OverwriteOlder => {
            let effective = reduce_with_stats(resolution, (source, &source_stat), (dest_path, &dest_stat))?;
            apply_resolution(effective, dest_path, state)
        }
    }
}

/// The cancel that ended a clash.
fn cancelled_by_person() -> WriteOperationError {
    WriteOperationError::Cancelled {
        message: "Operation cancelled by user".into(),
    }
}

/// [`reduce_conditional_resolution`] over both sides' stats, for a resolution
/// that may be conditional. A conditional needs both sides' facts, and a stat
/// that FAILED is ❌ never "unknown" (#1694): it fails the item, reported and
/// named, where reading it as unknown skipped the file the person approved with
/// no word. Only `NotFound` is an answer (nothing there to compare, which
/// skips). Any other resolution passes through without looking at the stats.
fn reduce_with_stats(
    resolution: ConflictResolution,
    (source, source_stat): (&Path, &std::io::Result<fs::Metadata>),
    (dest, dest_stat): (&Path, &std::io::Result<fs::Metadata>),
) -> Result<ConflictResolution, WriteOperationError> {
    if !matches!(
        resolution,
        ConflictResolution::OverwriteSmaller | ConflictResolution::OverwriteOlder
    ) {
        return Ok(resolution);
    }
    fn facts<'a>(
        path: &Path,
        stat: &'a std::io::Result<fs::Metadata>,
    ) -> Result<Option<&'a fs::Metadata>, WriteOperationError> {
        match stat {
            Ok(meta) => Ok(Some(meta)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(classify_io_error(e, crate::wire_paths::engine_text(path))),
        }
    }
    Ok(reduce_conditional_resolution(
        resolution,
        facts(source, source_stat)?,
        facts(dest, dest_stat)?,
    ))
}

/// Maps the conditional variants (`OverwriteSmaller` / `OverwriteOlder`) to a
/// concrete `Overwrite` or `Skip` for the file at hand, based on its source/dest
/// metadata. Non-conditional variants pass through unchanged. Comparisons are
/// strict: equal sizes / equal mtimes / missing metadata all reduce to `Skip`,
/// so a borderline file is never silently overwritten.
///
/// It compares two files and nothing else. A clash whose sides are different
/// KINDS never gets here under a blanket policy —
/// [`resolution_for_clash`] has already turned it into a `Skip` —
/// which is why a folder's `len()` (its own inode's size, not its contents')
/// can't decide anything.
///
/// Logs the *reason* on Skip (kept vs missing-metadata vs equal) so users
/// running an SMB / MTP copy who pick "Overwrite all older" against a backend
/// that doesn't surface `modified_at` can see in the operation log why every
/// conflict was skipped, rather than wondering why nothing happened.
fn reduce_conditional_resolution(
    resolution: ConflictResolution,
    source_meta: Option<&fs::Metadata>,
    dest_meta: Option<&fs::Metadata>,
) -> ConflictResolution {
    match resolution {
        ConflictResolution::OverwriteSmaller => {
            match (source_meta.map(fs::Metadata::len), dest_meta.map(fs::Metadata::len)) {
                (Some(src), Some(dst)) if dst < src => ConflictResolution::Overwrite,
                (Some(src), Some(dst)) => {
                    log::info!(
                        target: "conflict_resolution",
                        // allowed-log-private: `src` and `dst` are byte sizes
                        "OverwriteSmaller: skipping — destination not strictly smaller (src={src}, dst={dst})"
                    );
                    ConflictResolution::Skip
                }
                _ => {
                    log::info!(
                        target: "conflict_resolution",
                        "OverwriteSmaller: skipping — size unknown for source or destination"
                    );
                    ConflictResolution::Skip
                }
            }
        }
        ConflictResolution::OverwriteOlder => {
            let src_time = source_meta.and_then(|m| m.modified().ok());
            let dst_time = dest_meta.and_then(|m| m.modified().ok());
            match (src_time, dst_time) {
                (Some(src), Some(dst)) if dst < src => ConflictResolution::Overwrite,
                (Some(_), Some(_)) => {
                    log::info!(
                        target: "conflict_resolution",
                        "OverwriteOlder: skipping — destination not strictly older than source"
                    );
                    ConflictResolution::Skip
                }
                _ => {
                    log::info!(
                        target: "conflict_resolution",
                        "OverwriteOlder: skipping — modified time unknown for source or destination"
                    );
                    ConflictResolution::Skip
                }
            }
        }
        other => other,
    }
}

/// Applies a specific conflict resolution to a destination path.
/// Returns None for Skip, or ResolvedDestination with path and overwrite flag.
fn apply_resolution(
    resolution: ConflictResolution,
    dest_path: &Path,
    state: &Arc<WriteOperationState>,
) -> Result<Option<ResolvedDestination>, WriteOperationError> {
    match resolution {
        ConflictResolution::Stop => {
            // Should not happen - Stop waits for user input
            Err(WriteOperationError::DestinationExists {
                path: crate::wire_paths::engine_text(dest_path),
            })
        }
        ConflictResolution::Skip => Ok(None),
        ConflictResolution::Overwrite => {
            // Through the mount of a share, replacing a link writes over what it leads to.
            #[cfg(not(target_family = "wasm"))]
            crate::share_links::refuse_links_given_away_on_disk(state, [dest_path])?;
            // Don't delete here - the copy function will use safe overwrite pattern
            Ok(Some(ResolvedDestination {
                path: dest_path.to_path_buf(),
                onto: Onto::Replaced,
            }))
        }
        ConflictResolution::Rename => {
            // Find a unique name by appending " (1)", " (2)", etc. `hold_unique_name`
            // atomically RESERVES the chosen name by creating a 0-byte placeholder
            // file (TOCTOU guard, see its doc comment). `Onto::HeldName` tells the
            // landing, which clears that file and ❗ nothing else. Taken for a free
            // name, the landing would refuse Cmdr's own file; taken for an Overwrite,
            // it would replace whatever somebody saved there meanwhile.
            let unique = hold_unique_name(dest_path, state.scope().host());
            Ok(Some(ResolvedDestination {
                path: unique.path,
                onto: Onto::HeldName {
                    placeholder: unique.held,
                },
            }))
        }
        ConflictResolution::OverwriteSmaller | ConflictResolution::OverwriteOlder => {
            // Conditional variants are always reduced to Overwrite / Skip by
            // `reduce_conditional_resolution` before reaching this function.
            unreachable!("conditional conflict resolutions must be reduced before apply_resolution")
        }
    }
}

/// One side of a clash, as the prompt describes it.
struct ClashSide<'a> {
    path: &'a Path,
    /// The stat the sizes and mtimes come from. `None` when it wouldn't stat.
    meta: Option<&'a fs::Metadata>,
    /// Whether this side is a real directory, as the clash was classified: a
    /// link is a leaf whatever it points at, so this is never read off `meta`
    /// (which follows links).
    is_directory: bool,
    /// Recursive size when `is_directory`, from the drive index: exact, a
    /// floor, or `None` when the index can't vouch for one (not covered, stale,
    /// a write in flight), which surfaces to the FE as `(unknown)`
    /// (`OperationIndex::recursive_size`). Ignored for a leaf, which uses
    /// `meta.len()`.
    size_for_dir: Option<KnownSize>,
}

/// Builds a `WriteConflictEvent` from the two sides of a clash. Extracted from
/// `resolve_conflict` so the event's shape can be unit-tested in isolation.
/// The `source_is_directory` / `destination_is_directory` flags are what let
/// the FE Stop dialog say "you're about to replace a folder with a file" rather
/// than taking an "Overwrite" click as consent to drop an entire directory tree.
fn build_conflict_event(
    operation_id: &OperationId,
    conflict_id: ConflictId,
    source: &ClashSide<'_>,
    destination: &ClashSide<'_>,
) -> WriteConflictEvent {
    let (source_meta, dest_meta) = (source.meta, destination.meta);
    let destination_is_newer = match (source_meta, dest_meta) {
        (Some(s), Some(d)) => {
            let src_time = s.modified().ok();
            let dst_time = d.modified().ok();
            matches!((src_time, dst_time), (Some(src), Some(dst)) if dst > src)
        }
        _ => false,
    };

    // Files: use `metadata.len()` directly. Directories: use the caller-
    // supplied recursive total (the BE never walks a tree for a prompt).
    let file_size = |m: Option<&fs::Metadata>| m.map(|m| KnownSize::Exact { bytes: m.len() });
    let source_size = if source.is_directory {
        source.size_for_dir
    } else {
        file_size(source_meta)
    };
    let destination_size = if destination.is_directory {
        destination.size_for_dir
    } else {
        file_size(dest_meta)
    };
    // Collapse to `None` unless both sides are exact: a "(larger)" badge
    // against a floor would be a guess, and a 40 GB folder counted to 12 KB
    // would wear it.
    let size_difference = match (
        destination_size.and_then(KnownSize::exact),
        source_size.and_then(KnownSize::exact),
    ) {
        (Some(d), Some(s)) => Some(d as i64 - s as i64),
        _ => None,
    };

    let unix_secs = |m: Option<&fs::Metadata>| -> Option<i64> {
        m?.modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs() as i64)
    };

    WriteConflictEvent {
        operation_id: operation_id.to_string(),
        conflict_id,
        source_path: crate::wire_paths::engine_text(source.path),
        destination_path: crate::wire_paths::engine_text(destination.path),
        source_size,
        destination_size,
        source_modified: unix_secs(source_meta),
        destination_modified: unix_secs(dest_meta),
        destination_is_newer,
        size_difference,
        source_is_directory: source.is_directory,
        destination_is_directory: destination.is_directory,
        destination_is_look_alike: is_look_alike_clash(source.path, destination.path),
        refused_name: None,
        compare_volumes: None,
        comparing: false,
    }
}

// ============================================================================
// Conflict info helpers
// ============================================================================

/// Calculates destination path for a source file relative to source root.
pub(super) fn calculate_dest_path(
    path: &Path,
    source_root: &Path,
    dest_root: &Path,
) -> Result<PathBuf, WriteOperationError> {
    // If path is the source root itself, use the filename in dest_root
    if path == source_root {
        let file_name = path.file_name().ok_or_else(|| WriteOperationError::IoError {
            path: crate::wire_paths::engine_text(path),
            message: "Invalid source path".into(),
        })?;
        // allowed-std-join: the local dry run's native roots
        return Ok(dest_root.join(file_name));
    }

    // Otherwise, strip the source root's parent and join with dest_root
    let source_parent = source_root.parent().unwrap_or(source_root);
    let relative = path
        .strip_prefix(source_parent)
        .map_err(|_| WriteOperationError::IoError {
            path: crate::wire_paths::engine_text(path),
            message: "Failed to calculate relative path".into(),
        })?;

    // allowed-std-join: the local dry run's native roots
    Ok(dest_root.join(relative))
}

/// Creates ConflictInfo for a source/destination pair.
pub(super) fn create_conflict_info(
    source: &Path,
    dest: &Path,
    source_metadata: &fs::Metadata,
) -> Result<Option<ConflictInfo>, WriteOperationError> {
    let dest_metadata = match fs::symlink_metadata(dest) {
        Ok(m) => m,
        Err(_) => return Ok(None), // No conflict if dest doesn't exist
    };

    let source_modified = source_metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());

    let dest_modified = dest_metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());

    let destination_is_newer = match (source_modified, dest_modified) {
        (Some(s), Some(d)) => d > s,
        _ => false,
    };

    Ok(Some(ConflictInfo {
        source_path: crate::wire_paths::engine_text(source),
        destination_path: crate::wire_paths::engine_text(dest),
        source_size: source_metadata.len(),
        destination_size: dest_metadata.len(),
        source_modified,
        destination_modified: dest_modified,
        destination_is_newer,
        is_directory: source_metadata.is_dir(),
    }))
}

/// Samples conflicts if there are too many, using reservoir sampling.
pub(super) fn sample_conflicts(conflicts: Vec<ConflictInfo>, max_count: usize) -> (Vec<ConflictInfo>, bool) {
    if conflicts.len() <= max_count {
        return (conflicts, false);
    }

    // Use reservoir sampling for uniform random selection
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut sampled: Vec<ConflictInfo> = conflicts.iter().take(max_count).cloned().collect();

    for (i, conflict) in conflicts.iter().enumerate().skip(max_count) {
        // Deterministic "random" based on path hash for reproducibility
        let mut hasher = DefaultHasher::new();
        conflict.source_path.hash(&mut hasher);
        i.hash(&mut hasher);
        let hash = hasher.finish();
        let j = (hash as usize) % (i + 1);

        if j < max_count {
            sampled[j] = conflict.clone();
        }
    }

    (sampled, true)
}

// The tests are split by topic into `#[path]` children so this module stays
// readable; the ` (N)` naming suites live with their code in `unique_name.rs`.
#[cfg(test)]
#[path = "conflict_apply_to_all_tests.rs"]
mod apply_to_all_tests;
#[cfg(test)]
#[path = "conflict_event_tests.rs"]
mod build_conflict_event_tests;
#[cfg(test)]
#[path = "conflict_conditional_tests.rs"]
mod conditional_resolution_tests;
#[cfg(test)]
#[path = "conflict_stop_tests.rs"]
mod stop_branch_park_tests;

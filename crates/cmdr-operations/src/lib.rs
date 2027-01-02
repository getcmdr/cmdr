// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// These three can't go with them: `unused_crate_dependencies` is judged per
// compilation unit, and `missing_docs` and `unreachable_pub` are this crate's own
// contract, as in every crate whose surface is capped: the re-exports below are
// the API, so a `pub` deep in a private module is a promise nobody can keep.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]
// The browser build (`wasm32`, the demo's engine) leaves the local-disk engine's
// trees out (`#[cfg(not(target_family = "wasm"))]` on each), so the helpers shared
// modules keep for it go unused on that target. Expected, not rot.
#![cfg_attr(
    target_family = "wasm",
    allow(
        dead_code,
        unused_imports,
        unused_qualifications,
        reason = "shared modules keep helpers only the local engine calls, which the browser build doesn't compile, and there `rt::Instant` and `rt::time::Instant` are one type"
    )
)]
// The internals `testing` re-exports for a host's test cells are `pub` so it can;
// without the feature nothing reaches them, so only a `testing` build (every lint
// lane's, through the dev-dependencies) can say which `pub` is truly unreachable.
#![cfg_attr(
    not(feature = "testing"),
    allow(
        unreachable_pub,
        reason = "only a `testing` build can tell which `pub` is truly unreachable"
    )
)]
// Off Unix the POSIX-only test files (`#![cfg(unix)]`: they drive
// `LocalPosixVolume`, modes, or errnos) aren't compiled, so the re-exports and
// shared fixtures they use go unused there. macOS and Linux still judge them.
#![cfg_attr(
    all(test, target_os = "windows"),
    allow(
        dead_code,
        unused_imports,
        reason = "the POSIX-only test files that use these fixtures and imports are gated off Windows"
    )
)]
// `clippy.toml` refuses an ambient spawn and a global `sync(2)` in the engine; a
// test drives the engine from threads and tasks of its own, as a host does.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests drive the engine from their own threads and tasks, as a host would"
    )
)]

//! The write engine: copy, move, delete, trash, rename, create, and zip edits as
//! managed operations with streaming progress, behind one [`Operations`] handle
//! the host builds once. The re-exports below ARE the API; every module but
//! `host` (and the `testing`-gated fixtures) is private.
//!
//! All operations run in background tasks and emit progress events at configurable intervals.
//! Operations support batch processing (multiple source files) and cancellation.
//!
//! Safety features:
//! - Path canonicalization to prevent ".." and symlink bypass of recursion checks
//! - Destination writability check before starting
//! - Pre-flight disk space validation after scan
//! - Inode identity check to prevent copy-over-self via symlinks/hard links
//! - Path/name length validation (255-byte name, 1024-byte path)
//! - Special file filtering (skips sockets, FIFOs, devices)
//! - macOS copyfile(3) for full metadata preservation (xattrs, ACLs, resource forks)
//! - Symlink preservation (not dereferenced)
//! - Symlink loop detection to prevent infinite recursion
//! - Atomic cross-filesystem moves using staging directory

//noinspection RsUnusedImport
// We dev-depend on ourselves so the `testing` feature is on for dev targets and
// off for the lib (see `Cargo.toml`). That makes `cmdr_operations` an extern
// crate of its own test target, which `unused_crate_dependencies` reports.
#[cfg(test)]
use cmdr_operations as _;
//noinspection RsUnusedImport
// Used by `benches/`, a separate compilation unit the lint can't see from here.
#[cfg(test)]
use criterion as _;
//noinspection RsUnusedImport
// Used by `tests/backend_suites/transfer_table/`, a separate compilation unit too.
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
use cmdr_mtp as _;

mod archive_edit;
mod attributes;
mod attributes_request;
mod both_places;
#[cfg(test)]
mod both_places_tests;
mod brought_before;
#[cfg(not(target_family = "wasm"))]
mod cancellable;
mod carried_protected;
mod carry;
mod carry_on;
#[cfg(all(test, unix))] // Archives on a real disk, as the other archive cells read them.
mod carry_on_archive_tests;
#[cfg(test)]
mod carry_on_drive_tests;
#[cfg(test)]
mod carry_on_history_tests;
#[cfg(test)]
mod carry_on_local_tests;
#[cfg(test)]
mod carry_on_only_some_files_tests;
#[cfg(test)]
mod carry_on_retry_attack_tests;
#[cfg(test)]
mod carry_on_retry_tests;
#[cfg(test)]
mod carry_on_several_folders_tests;
#[cfg(test)]
mod carry_on_unreadable_tests;
#[cfg(test)]
mod carry_on_unsure_tests;
#[cfg(test)]
mod carry_on_volume_tests;
mod check_ended;
mod comparing_progress;
mod compress_estimate;
mod conflict;
mod conflict_checks;
mod conflict_compare;
mod conflict_look;
mod conflict_policy_cell;
mod conflict_preflight;
mod conflict_slot;
mod create;
mod delete;
mod displaced_entry;
#[cfg(not(target_family = "wasm"))]
mod durability;
mod ending_said;
mod endings;
mod error_classification;
mod eta;
mod event_sinks;
mod extract;
mod finished_trees;
#[cfg(not(target_family = "wasm"))]
mod free_space;
mod handle;
// Two engines share nothing.
#[cfg(test)]
mod copy_original_undo_tests;
mod created_kind;
#[cfg(test)]
mod handle_tests;
mod held_by_archive;
mod held_volumes;
mod hidden_links;
mod home_folder;
pub mod host;
mod human_wait;
mod in_flight_temps;
mod instant_outage;
mod interrupted_jobs;
mod journal;
mod journal_landed;
mod journal_search;
mod leaf_validation;
mod local_disk;
// The local-filesystem copy, move, delete, and trash starters.
#[cfg(all(test, not(target_family = "wasm")))]
mod deep_twins_tests;
#[cfg(test)]
mod foreign_escape_move_tests;
mod ledger;
mod left_behind;
#[cfg(not(target_family = "wasm"))]
mod local_start;
#[cfg(all(test, unix))] // Links and POSIX paths are what these cells move.
mod local_undo_tests;
mod look_alike;
#[cfg(test)]
mod look_alike_instant_tests;
mod manager;
mod metadata_losses;
mod metadata_walk;
mod mount_boundary;
mod mounted_dates;
#[cfg(all(test, target_os = "macos"))] // A share macOS mounted, whose dates are the subject.
mod mounted_dates_mount_test;
#[cfg(test)]
mod mounted_dates_tests;
#[cfg(all(test, target_os = "macos"))] // A share macOS mounted, whose listing is the subject.
mod mounted_twins_test;
mod mounted_walk;
mod moved_temp;
mod mutation_error;
mod mutation_reply;
mod name_rules;
mod node_id;
#[cfg(test)]
mod non_utf8_name_tests;
mod not_sure;
mod one_file;
mod operation_intent;
mod out_of_reach;
mod outage_slot;
#[cfg(not(target_family = "wasm"))]
mod overwrite;
#[cfg(test)]
mod own_rollback_tests;
mod packed_attributes;
mod packed_originals;
mod picked_items;
mod placed_entries;
mod preflight;
mod protected_check;
#[cfg(test)]
mod rename_listing_patch_tests;
mod same_places;
mod source_entry;
#[cfg(test)]
mod typed_new_name_tests;
// The engine half of "paste clipboard content as a file"; its only caller is macOS.
#[cfg(test)]
mod adopted_volumes_tests;
#[cfg(test)]
mod agent_landing_tests;
#[cfg(test)]
mod agent_trash_tests;
/// Two cloud folders one provider ID used to name (#2521).
#[cfg(all(test, unix))]
mod cloud_twin_folders_tests;
#[cfg(target_os = "macos")]
mod create_numbered;
#[cfg(test)]
mod golden_trace_tests;
/// A transfer through a link, undone (#2596).
#[cfg(all(test, unix))]
mod linked_way_undo_tests;
mod locked_sources;
mod locked_sources_slot;
mod put_back;
mod put_back_waits;
mod queued_sources;
mod quit_answers;
mod raised_totals;
mod refused_destination;
mod refused_name;
mod refused_names_latch;
#[cfg(test)]
mod remembering_phone_test_support;
mod removal;
mod rename;
mod rename_probe;
mod reversal;
#[cfg(test)]
mod reversal_test_support;
mod reversibility;
mod rollback;
mod routed_writes;
#[cfg(test)]
mod routed_writes_tests;
mod routing;
#[cfg(test)]
mod routing_table_tests;
mod rt;
mod save_back;
mod save_landed;
#[cfg(not(target_family = "wasm"))]
mod scan;
mod scan_bridge;
mod scan_cache;
mod scan_oracle;
mod scan_preview;
mod scan_source_tracker;
#[cfg(not(target_family = "wasm"))]
mod scan_walker;
mod scan_watchdog;
mod scope;
mod scratch_dir;
mod serving_root;
#[cfg(test)]
mod serving_root_tests;
#[cfg(test)]
mod settled_volume_id_tests;
mod share_links;
#[cfg(all(test, feature = "shuttle"))]
mod shuttle_support;
mod sidecar_pairs;
mod skip_list;
mod source_binding;
mod source_keys;
mod sources_gone_slot;
#[cfg(test)]
mod start_answers_tests;
#[cfg(not(target_family = "wasm"))]
mod start_clock;
mod unopenable_archive;
mod unopenable_archive_slot;
#[cfg(not(target_family = "wasm"))]
use start_clock::StartClock;
mod state;
mod status_cache;
mod stayed;
mod stream_losses;
mod summary;
mod sync_primitives;
mod synchronize;
#[cfg(not(target_family = "wasm"))]
mod tag_rename;
mod target_binding;
mod target_names;
mod transfer;
mod transfer_destination;
mod transfer_sides;
mod transfer_tree;
mod trash_landing;
mod tree_view;
#[cfg(test)]
mod tree_view_tests;
mod twin_names;
#[cfg(test)]
mod two_spellings_tests;
mod types;
mod unanswered_rename;
mod unblocked_removal;
/// The delete of what a move left for want of a date (#2552).
#[cfg(test)]
mod undated_originals_tests;
#[cfg(test)]
mod undo_test_support;
mod unique_name;
mod validation;
mod volume_streams;
#[cfg(test)]
mod volume_undo_tests;
#[cfg(all(test, target_os = "windows"))] // Only Win32 rewrites the names these cells use.
mod windows_literal_name_tests;
#[cfg(all(test, target_os = "windows"))] // `MAX_PATH` is Win32's.
mod windows_long_path_tests;
mod wire_paths;
mod write_start;

use std::sync::Arc;

// ============================================================================
// The public API: what code outside the engine may name. Every submodule but
// `host` (the seams the host answers) is private, so the compiler keeps
// callers on this list; behavior is `Operations` methods, these are the types
// they take and return, plus the few engine-free helpers.
// ============================================================================

// The handle and its builder.
pub use carried_protected::CarriedProtected;
pub use handle::OperationsBuilder;
/// Why a second `Operations::claim_ledger` refused.
pub use in_flight_temps::AlreadyClaimed;
pub use left_behind::LeftBehind;
pub use quit_answers::{QuitAnswer, QuitOutcome};

// The two event sink seams. The app builds its Tauri-backed answers
// (`TauriEventSink`, `TauriScanPreviewSink`) and hands them to a start; the
// engine itself never constructs a sink. `write-conflict` carries an
// `ArmedConflict`.
pub use conflict_slot::ArmedConflict;
pub use event_sinks::{OperationEventSink, ScanPreviewEventSink};

// The queue: `operations-changed`'s payload and what the queue controls answer.
pub use manager::{
    OperationSnapshot, OperationsChanged, PauseAllOutcome, PauseOutcome, QueueMoveDirection, QueueMoveOutcome,
    StartNowOutcome,
};

// The live transfer tree's one IPC answer: a window of rows for the dialog and
// the queue (`transfer_tree/CLAUDE.md`), whose rows `cmdr://state` reads too.
pub use transfer_tree::{TransferTreeRow, TransferTreeView, TransferTreeViewRequest, TreeRowKind, TreeRowState};
pub use tree_view::TransferTreeViewError;

// Instant mutations: the typed refusal, the reply-within-a-deadline contract
// (`mutation_reply.rs`), and rename's batch and validity vocabulary.
pub use create::CreateOutcome;
pub use mutation_error::MutationError;
pub use mutation_reply::{MUTATION_REPLY_DEADLINE, Replied, reply_or_hand_off, reply_within};
pub use mutation_reply::{MutationReply, MutationSettled};
pub use rename::{BulkRenameRow, RenameStartError, RenameTarget, RenameValidityResult, RenamesStarted};

// Pre-flight: the transfer dialog's conflict check, a preview's cost facts
// (the S3 estimate prices them), the source binding a reviewed batch supplies
// (`source_binding.rs`), and an undo's report.
pub use conflict_preflight::CONFLICT_CHECK_BUDGET;
pub use conflict_preflight::{SourceItemInput, VolumeScanError};
pub use rollback::UndoReport;
pub use scan_cache::ScanCostFacts;
pub use source_binding::{ExpectedSources, LocalContent, RemoteContent, SourceFingerprint, SourceUnread};

// Synchronizing two folders (`synchronize.rs`): the reviewed plan a run takes,
// what each landing is expected to hold (`target_binding.rs`), and what a start
// hands back (the run's id and its parts' ids, for an undo of the whole run).
pub use synchronize::{SyncDeleteHow, SyncRun, SyncSide, SyncStarted, SyncStep};
pub use target_binding::TargetExpectation;

// Changing attributes (`attributes/`): what `start_change_attributes` takes, and the
// dialog's summary of the selection before it.
pub use attributes::{AttributesConfig, AttributesSummary};
pub use attributes_request::{AttributeChangeRequest, AttributeDos, AttributeFlag, AttributesInsideChoice};

// Saving a file edited in the person's own app back to its server (`save_back.rs`), and undoing the
// edit.
pub use rollback::{EditUndo, EditUndone};
pub use save_back::{
    EditEntry, OriginalLook, SaveBack, SaveLanded, SaveOutcome, SaveProgress, SaveRefusal, StartedSave,
};

// Renaming a Finder tag across files (`tag_rename/`): what `start_tag_rename` takes.
#[cfg(not(target_family = "wasm"))]
pub use tag_rename::{TagRenameConfig, TagRenameReach};

// Engine-free helpers the IPC edge asks before or beside an operation: the F8
// routing question, where a path's trash is, the bare unjournaled trash move
// (for the app's own leftovers, which no undo should list), the look-alike name
// check, why named items can't land (`TransferLeaves::check_landings`' answer),
// whether two paths are one local file, and anchoring a volume-relative
// destination (`routing.rs`).
#[cfg(not(target_family = "wasm"))]
pub use delete::cloud_trash::routing_for_selection as trash_routing_for_selection;
#[cfg(not(target_family = "wasm"))]
pub use delete::trash::{move_to_trash_sync, trash_dir_for_path};
pub use delete::trash_routing::TrashRoutingAnswer;
pub use leaf_validation::LandingClash;
pub use look_alike::held_in_another_spelling;
pub use rename::same_local_file;
pub use rename_probe::local_move_is_rename;
pub use routing::{EarlyTransfer, PreparedAs, resolve_dest_path};

// Asked before an agent's write: is it fully rollbackable (`reversibility.rs`)?
pub use reversibility::{PlannedWrite, Reversibility, ReversibilityQuery, ReversibilityUnknown};

// What the last run never finished (`interrupted_jobs.rs`).
pub use interrupted_jobs::InterruptedJob;

// The wire vocabulary: payloads, configs, and typed outcomes.
pub use types::{
    ArchiveExamination, AskedAboutArchive, ClashAnswer, CompareVolumes, CompressEncryption, ConflictCompareVerdict,
    ConflictId, ConflictResolution, ConflictResolutionOutcome, ExtractLanding, HomeFolderAction, KnownSize,
    LeftoversKeptEvent, LifecycleStatus, LockedSourcesAnswer, LockedSourcesAnswerOutcome, MayBeDeletedItems,
    OperationStatus, ReadOnlySide, RenamedItemBack, RetryOutcome, ScanPreviewCancelledEvent, ScanPreviewCompleteEvent,
    ScanPreviewErrorEvent, ScanPreviewProgressEvent, ScanPreviewPurpose, ScanPreviewRefusal, ScanPreviewStartResult,
    SourceItemOutcome, SourcesGoneAnswerOutcome, TransferActivity, TransferLeaves, UndatedOriginalsAnswer,
    UndatedOriginalsOutcome, UnopenableArchiveAnswer, UnopenableArchiveAnswerOutcome, VolumeCopyConfig,
    WriteCancelledEvent, WriteCompleteEvent, WriteConflictCompareProgressEvent, WriteConflictComparedEvent,
    WriteConflictEvent, WriteConflictResolvedEvent, WriteErrorEvent, WriteLockedSourcesEvent, WriteOperationConfig,
    WriteOperationError, WriteOperationPhase, WriteOperationStartResult, WriteOperationType, WriteProgressEvent,
    WriteSettledEvent, WriteSourceItemDoneEvent, WriteSourceItemsDoneEvent, WriteSourcesGoneEvent,
    WriteUnopenableArchiveEvent,
};
// What an agent's operation answers by itself, and the skip list it settles with
// (`types/start_answers.rs`).
pub use types::{AgreedGround, DestinationEntry, LinkDoubt, SkipCause, SkippedItem, SkippedItems, StartAnswers};

// What the app-side test cells reach beyond the list above.
#[cfg(any(test, feature = "testing"))]
pub mod testing;
// A settled preview's cached totals, which only a test reads back
// (`Operations::get_scan_preview_totals`).
#[cfg(any(test, feature = "testing"))]
pub use types::ScanPreviewTotals;

// The golden-trace scenarios and their normalizer, for every host that replays
// them (this crate's cells and the browser demo's wasm test build).
#[cfg(any(test, feature = "golden"))]
pub mod golden;

// The generated write-sequences harness the `write_sequences` fuzz target
// drives (`fuzzing/CLAUDE.md`).
#[cfg(feature = "fuzzing")]
pub mod fuzzing;

// ============================================================================
// Reach for the engine's own modules: siblings and the tests below name these
// at the root. Private, so nothing outside the engine can.
// ============================================================================

use summary::{path_summary, transfer_summary};
use transfer::volume::copy_volumes_with_progress;

// What `OperationSnapshot`'s field docs link to. Those docs reach `bindings.ts`
// verbatim, so the name comes to them rather than the other way round.
#[cfg(doc)]
use manager::OperationDescriptor;

#[cfg(any(test, feature = "testing"))]
use event_sinks::CollectorEventSink;
#[cfg(test)]
use state::OperationIntent;
#[cfg(test)]
use transfer::volume::{move_volumes_with_progress, move_within_same_volume_with_progress};
#[cfg(test)]
use validation::{
    ensure_destination_dir, is_same_filesystem, lands_on_itself, validate_destination_not_inside_source,
    validate_destination_writable, validate_landings_are_distinct, validate_path_length,
};

// ============================================================================
// The engine handle
// ============================================================================

/// The write engine: a cheap-to-clone handle, every clone sharing one state.
///
/// The host builds one with [`Operations::builder`] and holds it; a test or a
/// tool builds its own. Two engines share nothing: an operation registered in
/// one is invisible to the other.
#[derive(Clone)]
pub struct Operations {
    inner: Arc<Inner>,
    /// The id the start this handle speaks for reserved, `None` on every other handle
    /// (`routing/early.rs`).
    starting: Option<cmdr_operation_log::types::OperationId>,
}

/// The engine's state: the seams it asks, and everything it keeps between two
/// calls. One per [`Operations`]; nothing here is process-wide.
///
/// Defined here at the module root, the parent of every module that works on a
/// part of it, so those modules hang off one hub instead of circling through a
/// sibling.
pub(crate) struct Inner {
    /// Everything the engine reaches the host through, shared with each
    /// operation's scope.
    host: Arc<host::EngineHost>,
    /// The journal every operation this engine runs is recorded in.
    operation_log: cmdr_operation_log::OperationLog,
    /// Admission, lanes, and the queue's records.
    manager: Arc<manager::OperationManager>,
    /// Every live operation's state, by id.
    registry: Arc<state::WriteOperationRegistry>,
    /// Every registered operation's status, and the busy-volume set.
    status: Arc<status_cache::StatusCache>,
    /// The stores each operation's scope shares.
    stores: Arc<EngineStores>,
}

/// What the engine keeps between two calls that its operations reach through
/// their scope: the scan previews, the in-flight ledger, the lanes' outage
/// records, and the transfer probes.
///
/// Here at the hub, beside [`Inner`], for the same reason `Inner` is: the
/// modules that own each store also work on operation states, so a scope
/// naming those modules would circle back through `state`. The scope names
/// this type instead.
pub(crate) struct EngineStores {
    previews: Arc<scan_cache::ScanPreviews>,
    /// The transfer dialog's conflict checks in flight, so a closed dialog's stops.
    conflict_checks: Arc<conflict_checks::ConflictChecks>,
    /// What this engine has on a disk that isn't the user's file yet. In
    /// memory until the engine's one claim points it at a data dir.
    ledger: in_flight_temps::Ledger,
    /// Set by the claim, once ever (`Operations::claim_ledger`).
    ledger_claimed: std::sync::atomic::AtomicBool,
    /// One outage record per lane, shared by every transfer waiting on it.
    outages: Arc<transfer::volume_outage::Outages>,
    /// Every live transfer's in-flight table, for its stall watchdog and the
    /// activity each progress event carries.
    probes: Arc<transfer::transfer_probe::Probes>,
    /// The background passes finishing what stopped transfers couldn't clean
    /// up at once, and the quit's switch for them.
    leftover_cleanups: transfer::leftover_cleanup::LeftoverCleanups,
    /// What finished compresses packed, for the delete of their originals.
    packed_originals: packed_originals::PackedOriginalsStore,
    /// Whose turn it is to rewrite each zip.
    zip_turns: archive_edit::ZipTurns,
    /// What finished moves left standing for want of a date, for the delete a person may ask for.
    undated_originals: transfer::volume::UndatedOriginalsStore,
}

impl EngineStores {
    fn new(operation_log: cmdr_operation_log::OperationLog) -> Self {
        Self {
            previews: Arc::new(scan_cache::ScanPreviews::new()),
            conflict_checks: Arc::default(),
            ledger: in_flight_temps::Ledger::new(operation_log),
            ledger_claimed: std::sync::atomic::AtomicBool::new(false),
            outages: Arc::new(transfer::volume_outage::Outages::new()),
            probes: Arc::new(transfer::transfer_probe::Probes::new()),
            leftover_cleanups: transfer::leftover_cleanup::LeftoverCleanups::new(),
            packed_originals: packed_originals::PackedOriginalsStore::default(),
            zip_turns: archive_edit::ZipTurns::default(),
            undated_originals: transfer::volume::UndatedOriginalsStore::default(),
        }
    }

    /// What finished compresses packed (`packed_originals.rs`).
    pub(crate) fn packed_originals(&self) -> &packed_originals::PackedOriginalsStore {
        &self.packed_originals
    }

    /// Whose turn it is to rewrite each zip (`archive_edit/zip_turns.rs`).
    pub(crate) fn zip_turns(&self) -> &archive_edit::ZipTurns {
        &self.zip_turns
    }

    /// What finished moves left standing for want of a date (`transfer/volume/undated_originals.rs`).
    pub(crate) fn undated_originals(&self) -> &transfer::volume::UndatedOriginalsStore {
        &self.undated_originals
    }

    /// The background cleanup passes of stopped transfers.
    pub(crate) fn leftover_cleanups(&self) -> &transfer::leftover_cleanup::LeftoverCleanups {
        &self.leftover_cleanups
    }

    /// Every live transfer's probe, shared, since a registration's guard holds
    /// the table until it deregisters.
    pub(crate) fn probes(&self) -> &Arc<transfer::transfer_probe::Probes> {
        &self.probes
    }

    /// The lanes' outage records, shared, since a waiter's membership holds
    /// them until it leaves.
    pub(crate) fn outages(&self) -> &Arc<transfer::volume_outage::Outages> {
        &self.outages
    }

    /// The in-flight ledger every operation on this engine records into.
    pub(crate) fn ledger(&self) -> &in_flight_temps::Ledger {
        &self.ledger
    }

    /// Takes the ledger's one claim: `true` the first time, `false` ever after.
    pub(crate) fn take_ledger_claim(&self) -> bool {
        !self.ledger_claimed.swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// The transfer dialog's conflict checks in flight.
    pub(crate) fn conflict_checks(&self) -> &Arc<conflict_checks::ConflictChecks> {
        &self.conflict_checks
    }

    /// Every scan preview this engine knows about, in flight or settled.
    pub(crate) fn previews(&self) -> &scan_cache::ScanPreviews {
        &self.previews
    }

    /// The same, shared, for a part of the engine that keeps its own handle on
    /// it (the manager).
    pub(crate) fn previews_arc(&self) -> &Arc<scan_cache::ScanPreviews> {
        &self.previews
    }
}

#[cfg(test)]
mod approved_op_parity_tests;
#[cfg(test)]
mod finished_header_tests;
#[cfg(test)]
mod journal_before_queue_tests;
#[cfg(test)]
mod journal_capture_tests;
#[cfg(test)]
mod journal_capture_volume_tests;
#[cfg(test)]
mod journal_landed_node_tests;
#[cfg(test)]
mod journal_root_shape_tests;
#[cfg(test)]
mod journal_row_shape_tests;
#[cfg(test)]
mod landed_node_undo_tests;
#[cfg(test)]
mod named_leaf_entry_tests;
// The local move engine's own entry, driven by the engine's cells only.
#[cfg(test)]
mod cross_alphabet_undo_tests;
#[cfg(all(test, not(target_family = "wasm")))]
mod local_move_entry;
#[cfg(test)]
mod named_leaf_undo_tests;
#[cfg(test)]
mod named_leaves_tests;
#[cfg(test)]
mod named_leaves_volume_tests;
// One move door: the local engine runs every local move, whichever start reached it (typed-core TC2a).
#[cfg(test)]
mod one_move_door_tests;
#[cfg(test)]
mod only_some_files_tests;
#[cfg(test)]
mod repeated_sources_tests;
#[cfg(test)]
mod trailing_separator_tests;
// Every write path announces each own write before the syscall that makes it.
#[cfg(test)]
mod own_write_announce_tests;
#[cfg(test)]
mod scan_bridge_tests;
// How long a 200,000-file move takes to start and to cancel (#1952); ignored, run by hand.
#[cfg(test)]
mod move_start_scale_tests;
// How long each move start takes to start, door against door (typed-core TC2a's bound); ignored, run by hand.
#[cfg(test)]
mod move_door_bench_tests;
// A local move that renames in place frees the scan preview it never reads (#1949).
#[cfg(test)]
mod rename_preview_tests;
// A walk that stops on a missing or unreadable item fails its operation naming that item.
#[cfg(test)]
mod scan_failure_tests;
// A selected folder counts, whichever backend scanned it.
#[cfg(test)]
mod scan_folder_count_tests;
#[cfg(test)]
mod scan_pause_tests;
#[cfg(test)]
mod scan_preview_listing_progress_tests;
#[cfg(test)]
mod scan_preview_oracle_tests;
#[cfg(test)]
mod scan_preview_routing_tests;
#[cfg(test)]
mod scan_preview_tests;
// A transfer's preview builds the operation's live tree, and only a transfer's.
#[cfg(test)]
mod scan_preview_tree_tests;
#[cfg(test)]
mod scan_watchdog_tests;
#[cfg(test)]
mod settle_event_tests;
// The one cooperative-stop boundary every serial loop here asks at.
#[cfg(test)]
mod cancel_while_preparing_tests;
#[cfg(test)]
mod copy_cancel_before_first_file_tests;
#[cfg(test)]
mod deep_chain_test_support;
#[cfg(test)]
mod fat_on_linux_test_support;
#[cfg(test)]
mod free_space_tests;
#[cfg(test)]
mod hidden_loop_tests;
#[cfg(test)]
mod hidden_loop_write_tests;
#[cfg(test)]
#[cfg(unix)] // A real disk's links and nodes.
mod local_clash_tests;
#[cfg(test)]
mod local_deep_tree_tests;
#[cfg(test)]
mod source_check_cancel_tests;
#[cfg(test)]
mod source_list_test_support;
#[cfg(test)]
mod stop_or_park_tests;
#[cfg(any(test, feature = "testing"))]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_integration_test;

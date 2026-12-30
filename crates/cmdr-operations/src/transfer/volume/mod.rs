//! Cross-volume transfer: copy and move across Local ↔ MTP ↔ SMB ↔ archive
//! backends, with the shared merge / conflict / staging engine underneath.
//!
//! This module is a **facade**. Every submodule below is private to `volume`,
//! and the `use` block re-exports the handful of items outside code actually
//! calls, so a caller writes `transfer::volume::move_between_volumes` and never
//! names a submodule. That keeps the merge engine, the conflict resolver, and
//! the staging plumbing free to move around inside this directory, and it is
//! why `move.rs` can be `r#move` without the keyword escape leaking anywhere.
//!
//! Semantics, flows, and decisions: `../DETAILS.md` § "Volume copy + move".
//! Must-know invariants: `../CLAUDE.md`.

mod both_places;
mod cleanup;
#[cfg(test)]
mod cleanup_test_support;
mod conflict;
mod conflict_conditional;
mod conflict_prompt;
mod copy;
mod copy_concurrent;
mod copy_concurrent_context;
mod copy_concurrent_settle;
mod copy_concurrent_source;
mod copy_concurrent_task;
mod copy_serial;
mod copy_start;
mod cut_off_rename;
mod displaced_destination;
mod empty_folders;
pub(crate) mod extract_quarantine;
mod failed_item;
// It carries its own `//!` header. ❌ No outer `///` here: rustdoc
// concatenates it with the child's header and resolves the merged doc in THIS
// scope, so the child's links to its own items break.
mod folder_metadata;
mod folders_that_stay;
#[cfg(test)]
mod folding_disk_test_support;
mod free_folder_name;
mod held_file;
mod held_source;
mod held_sweeps;
mod item_identity;
mod landed_flags;
mod landing;
mod link_carry;
mod links_last;
#[cfg(all(test, unix))] // A real disk's links, modes, and dates.
mod links_last_test_support;
mod listed_name;
mod local_mounts;
mod merge;
mod merge_ctx;
mod merge_leaves;
mod merge_left_by_agent;
/// `move` is a Rust keyword, so the module is `r#move`. Nothing outside this
/// facade names it: the move entry points are re-exported below.
mod r#move;
/// The cross-volume copy-then-delete engine `r#move` dispatches to. Split out of
/// it so the dispatcher and the engine read as the two decisions they are.
mod move_cross;
mod move_file;
#[cfg(not(target_family = "wasm"))]
mod move_file_native;
mod move_hints;
mod move_same;
mod move_same_item;
mod name_length;
mod naming;
mod one_step_replace;
mod piped_file;
mod preflight;
mod refused_item;
mod remembered_source;
mod removals;
mod rename_carries;
mod rename_merge;
mod replaced_by_link;
mod same_place;
mod scan_wait;
mod sequential_batch;
mod sequential_extract;
mod server_side_copy;
mod source_check;
mod source_ledger;
mod source_reads;
mod source_sweep;
mod sources_at_turn;
mod stoppable_extract;
mod strategy;
mod stream_pipe;
mod top_level_conflict;
mod transfer_error;
mod undated_originals;
mod unreached_rows;

// The public surface. Everything else in here is an implementation detail of
// `volume/`; add a re-export rather than widening a submodule's visibility.
// The cross-volume starters are `Operations` methods.
pub use copy::copy_volumes_with_progress;
pub(crate) use copy::space_at;
pub(crate) use source_check::check_source;
// An instant rename settles a cut-off rename by the move's own look (`../../instant_outage.rs`).
#[cfg(not(target_family = "wasm"))]
pub(crate) use cleanup::remove_replaced_tree;
pub(crate) use cut_off_rename::rename_settled;
pub(crate) use displaced_destination::{DisplacedDestination, displace_destination, displace_destination_as};
/// The cross-volume copy body, reused as the extract phase of an out-of-zip
/// move (`archive_edit`).
pub(crate) use item_identity::same_item_key;
/// Whether an extract's own folder can keep its name.
pub(crate) use landing::refuses_folder_name;
/// Whether a synchronize run's replacement would clear a place for nothing.
pub(crate) use link_carry::{OtherCopies, copy_would_land_nothing, links_among};
/// The one way a listed name joins under a folder (the remote zip edit's temp reap).
pub(crate) use listed_name::{ListedName, TopLevel, label_of, lands_at, listed_path, own_name};
pub(crate) use merge_ctx::LeftInside;
/// Move ONE file across two volumes, staged and mid-file cancelable, with no
/// driver above it (the operation-log rollback's cross-volume restore).
pub(crate) use move_file::{
    MoveFileRefusal, flush_landed_natively, land_file, move_file_across_volumes, prove_durable, remove_landed_source,
};
pub(crate) use preflight::wait_for_gone_volumes;
/// Which originals a sweep took, which every caller of one hands in.
pub(crate) use removals::Removals;
/// A move's source sweep, for an into-zip move: stamp what it carries before
/// reading it, then remove exactly that once the archive commits.
pub(crate) use replaced_by_link::share_one_namespace;
pub(crate) use source_ledger::{CarriedSource, stamp_source};
pub(crate) use source_sweep::{Sparing, Swept, leftover_folder_name, sweep_carried_source};
pub(crate) use sources_at_turn::{Planned, PlansAtTurn, SourcesAtTurn, Turn};
/// Pull a remote path down to a local scratch copy (remote zip edits).
pub(crate) use strategy::{Pulled, pull_path_to_local};
/// The refusal for a volume id the registry had nothing for, shared by the
/// transfer routing and the volume delete so both name an unconnected phone or
/// server the same way.
pub(crate) use transfer_error::unregistered_volume_error;
/// The one place a `VolumeError` becomes a typed `WriteOperationError`; the
/// delete walker maps its own volume failures through it too.
pub(crate) use transfer_error::{
    PathRole, PathedVolumeError, WriteFailure, failed_path_text, map_failure_after_wait, map_finalize_failure,
    map_volume_error, source_not_removed,
};
/// The originals a move left for want of a date, for the delete a person may ask for.
pub(crate) use undated_originals::{UndatedCheck, UndatedOriginals, UndatedOriginalsStore};
/// The rows of a folder's listing that no path reaches, for the volume delete's own walk.
pub(crate) use unreached_rows::take_out_unreached;

/// A both-local transfer's source as the native engines walk it: re-rooted on
/// its volume's local path (`join`, so an absolute path wins over the root).
/// The one rule the both-local facades and the routed start's leaf validation
/// share, so the leaves' keys and the sources can't be re-rooted two ways.
pub(crate) fn on_local_root(src_root: &std::path::Path, source: &std::path::Path) -> std::path::PathBuf {
    // allowed-std-join: a both-local transfer's native root
    src_root.join(source)
}

/// Both volumes' local roots when a transfer between them runs on the native engines (both
/// ends sit on a local path), else `None` for the cross-volume engine. The one fork the
/// both-local facades, the routed start's leaf validation, and the ahead-of-start
/// `TransferLeaves::check_own_names` share, so they can't disagree on which engine runs.
pub(crate) fn native_roots(
    source_volume: &dyn cmdr_fs::volume::Volume,
    dest_volume: &dyn cmdr_fs::volume::Volume,
) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    source_volume
        .local_path()
        .and_then(|root| crate::wire_paths::native_root(&root))
        .zip(
            dest_volume
                .local_path()
                .and_then(|root| crate::wire_paths::native_root(&root)),
        )
}

// Driven directly by the SMB/MTP integration suites and the volume-journal
// capture tests, which bypass the Tauri command layer.
#[cfg(any(test, feature = "testing"))]
#[allow(unused_imports, reason = "used by integration suites outside the crate")]
pub use r#move::move_volumes_with_progress;
#[cfg(any(test, feature = "testing"))]
#[allow(unused_imports, reason = "used by integration suites outside the crate")]
pub use move_same::move_within_same_volume_with_progress;
// A synchronize run's set-asides move through it (`synchronize/run.rs`).
#[cfg(not(any(test, feature = "testing")))]
pub(crate) use move_same::move_within_same_volume_with_progress;

/// The one statement of what a finished operation must have left behind, shared
/// by the copy matrix, the move matrix, and the coverage grid.
#[cfg(any(test, feature = "testing"))]
mod safety_oracle;
// The network-server scenarios (`crates/cmdr-operations/src/network_*_test_support.rs`)
// assert through the same oracle, so a live backend is held to the words the
// in-memory grid is.
/// How many sources a copy between two volumes runs at once, which the
/// harness records per step to name the driver it took (`fuzzing/routes.rs`).
#[cfg(feature = "fuzzing")]
pub(crate) use copy::transfer_concurrency;
/// What the local-disk sequences build their snapshots and undo steps from (`fuzzing/local/`).
#[cfg(all(test, feature = "fuzzing"))]
pub(crate) use safety_oracle::UndoTransferAct;
/// The step oracle, which the generated-sequences harness judges every step
/// through (`fuzzing/judge.rs`).
#[cfg(feature = "fuzzing")]
pub(crate) use safety_oracle::{
    AttributesAct, Crash, CrashedAct, JournalRow, Judged, KeptNotice, Leniency, Node, Outcome, ProgramWatch, Snapshot,
    StepAct, Transfer, UndoAct, ZipChange, assert_crash_was_safe, assert_step_was_safe, entry_path, messages,
};
#[cfg(any(test, feature = "testing"))]
#[allow(unused_imports, reason = "used by the network scenario suites outside this facade")]
pub use safety_oracle::{SafetySpec, assert_operation_was_safe};

/// The forwarding macro every `Volume` double builds on (`forward_volume_methods!`).
#[cfg(any(test, feature = "testing"))]
#[path = "forward_volume_test_support.rs"]
mod forward_volume;
/// Its arm per `Volume` method (`forward_volume_arm!`).
#[cfg(any(test, feature = "testing"))]
#[path = "forward_volume_arms_test_support.rs"]
mod forward_volume_arms;
/// What the macro's `traced by` shape names at run time (only the fuzzing
/// harness traces).
#[cfg(feature = "fuzzing")]
#[path = "forward_volume_traced_test_support.rs"]
mod forward_volume_traced;
#[cfg(feature = "fuzzing")]
pub(crate) use forward_volume_traced::{
    CannotFail, FailsWithError, FaultProbe, Firing, TracedArg, TracesNothing, TracesPaths, fire_on_result, then_after,
};
/// The macro's coverage of the trait, and its full forward over a live inner volume.
#[cfg(test)]
mod forward_volume_tests;

/// The shared fault injector (`FaultyVolume`).
#[cfg(any(test, feature = "testing"))]
#[path = "faulty_volume_test_support.rs"]
mod faulty_volume;

/// A volume on which something else holds a path (`HeldVolume`).
#[cfg(test)]
#[path = "held_volume_test_support.rs"]
pub(crate) mod held_volume;
/// A server whose stat follows links (`StatsThroughLinks`).
#[cfg(test)]
#[path = "stats_through_links_test_support.rs"]
pub(crate) mod stats_through_links;

/// A destination's flush report parks its task on the destination (ERR-Z3MBR).
#[cfg(test)]
mod flush_wait_tests;

/// The coverage grid: op × cache state × outcome, and the shape axis.
#[cfg(test)]
mod safety_grid_tests;

/// A source whose reads and removals a test hears, so a Cancel lands at an exact original.
#[cfg(test)]
#[path = "watched_source_test_support.rs"]
pub(crate) mod watched_source;

/// A source whose requests take their time, so several are under way at once.
#[cfg(test)]
#[path = "round_trips_test_support.rs"]
pub(crate) mod round_trips;

#[cfg(test)]
mod cancel_on_a_phone_tests;
/// Every engine walk deletes a folder it walked as a folder (issue #510).
#[cfg(test)]
mod folder_delete_kind_tests;

// The SMB integration suite lives outside `cmdr-operations`, so it reaches the
// fault injector through the facade rather than by widening the submodule.
#[cfg(any(test, feature = "testing"))]
#[allow(
    unused_imports,
    reason = "used by SMB integration tests in file_system::volume::backends"
)]
pub use faulty_volume::{FaultyOp, FaultyVolume};
// The forwarding macro, for a double outside this facade that lies about one
// method of a LIVE volume (`network_gated_source_test_support.rs`'s gated reads).
#[cfg(any(test, feature = "testing"))]
#[allow(unused_imports, reason = "used by the network scenario suites outside this facade")]
pub(crate) use faulty_volume::forward_volume_methods;

/// Duplicating in place at the volume seam: both engines, plus the folded-leaf
/// identity rule that stands in for `dev+ino` out here.
#[cfg(test)]
mod self_collision_tests;

/// Fixtures every same-volume rename-merge suite starts from, over `LocalVolume`.
#[cfg(test)]
mod rename_merge_test_support;

/// What a safe-replace's swap does when the original won't go, or the new bytes
/// can't take its name.
#[cfg(test)]
mod swap_landing_tests;

/// A file→file Overwrite at each of the five sites a safe-replace lands, across
/// success and each refusal.
#[cfg(test)]
mod safe_replace_grid_tests;

/// The routes a plain `InMemoryVolume` reaches through its server knobs.
#[cfg(test)]
mod double_routes_tests;

/// The same Overwrite at the same five sites, with the share dropping inside
/// the swap: the landing waits, settles, and finishes or keeps the new bytes.
#[cfg(test)]
mod swap_outage_tests;

/// What each engine does when the destination won't say whether a name is taken.
#[cfg(test)]
mod dest_precheck_failure_tests;

/// A refusal deep in a folder transfer is named against the side that refused.
#[cfg(test)]
mod failure_side_tests;

/// A name copied or moved between volumes that spell names differently lands as itself, or is
/// refused.
#[cfg(test)]
mod cross_alphabet_names_tests;

/// A name the destination refuses asks Skip / Skip all / Stop per item.
#[cfg(test)]
mod refused_name_tests;

/// A top-level folder skipped whole still fills both progress bars.
#[cfg(test)]
mod skipped_folder_progress_tests;

/// A name the destination's RULES refuse is refused before any write.
#[cfg(test)]
mod refused_class_tests;

/// A top-level source's name lands whole, and a drive folder asks about one it can't hold (#1457).
#[cfg(test)]
mod top_level_name_tests;

/// Two items of one batch landing on one name never cost the first (#1691).
#[cfg(test)]
mod batch_landing_tests;
/// A link whose target is gone is that skip where links can't be stored (#2287).
#[cfg(test)]
mod broken_link_tests;
/// The local disk behind a stat that follows links, for the broken-link suites.
#[cfg(all(test, unix))]
pub(crate) mod follows_links_test_support;
/// A stopped transfer names the new files its stop kept at the destination.
#[cfg(test)]
mod kept_new_data_tests;
/// A child with no bytes to copy is one skipped item, not a failed folder.
#[cfg(test)]
mod no_content_skip_tests;
/// Nor does any item the person picked cost another its place (#2454).
#[cfg(test)]
mod picked_items_tests;

/// A source that doesn't deliver its declared length fails the file (#538).
#[cfg(test)]
mod source_length_tests;

/// A source whose length shows only at its end copies in one decode, and a
/// known-length copy beside it keeps its exact length and total.
#[cfg(test)]
mod unknown_length_tests;

/// A copied folder keeps its source folder's dates, stamped after its contents.
#[cfg(test)]
mod folder_metadata_tests;

/// A copy keeps Hidden and Locked, Locked only once each item has its final name.
#[cfg(test)]
mod copy_flags_tests;
/// A copy onto local disk keeps creation dates and a routed source's mode.
#[cfg(test)]
mod copy_metadata_tests;
/// A copy out of a local FAT folder leaves its AppleDouble sidecars behind.
#[cfg(test)]
mod copy_sidecar_tests;
/// An extract carries a downloaded archive's Mark of the Web onto each file.
// Windows-only cells: the mark is an NTFS alternate data stream, read back as one.
#[cfg(all(test, target_os = "windows"))]
mod extract_mark_of_the_web_tests;

/// Every backend pair keeps or reports each class: the loss note's matrix.
#[cfg(test)]
mod metadata_loss_tests;

/// Bringing one file home between two of this computer's drives, attacked between its steps.
#[cfg(test)]
mod move_file_tests;
/// Another program's data beside a file (Windows): what a move does with the original.
#[cfg(test)]
mod other_streams_tests;
#[cfg(test)]
#[path = "stream_disk_test_support.rs"]
pub(crate) mod stream_disk;

/// An agent's copy never dereferences a link inside a tree, on any route (#1993 M8b1).
#[cfg(test)]
mod agent_link_tests;
#[cfg(test)]
mod copy_hold_tests;

/// A selected local link copied to another volume lands as what it points at.
#[cfg(test)]
mod copy_selected_link_tests;
/// A folder tree of any depth copies and moves on a copy worker's stack (#1541).
#[cfg(test)]
mod deep_tree_tests;
/// What the completion and the history say about how each item ended (#2528).
#[cfg(test)]
mod endings_tests;
/// The same rule on a backend whose listings never mark a link (Samba, #613).
#[cfg(test)]
mod hidden_link_backend_tests;
/// A listed name that isn't one plain path component (`../x`, `/x`) never
/// lands outside the destination.
#[cfg(test)]
mod hostile_names_tests;
mod link_cycle;
/// A followed link never leads the copy back into a folder it's already in (ERR-BGEKC).
#[cfg(test)]
mod link_cycle_tests;
/// The same rule on a backend whose `is_directory` follows a link (ADB, SFTP).
#[cfg(test)]
mod link_following_backend_tests;
/// What each walker does with a listing row's own path: a `..` row is refused, a name
/// holding `\` is one name.
#[cfg(test)]
mod listed_row_tests;
/// What the merge walk does across levels, call by call (#1541).
#[cfg(test)]
mod merge_walk_tests;
/// A same-volume move's top-level hints read each source in its own folder.
#[cfg(test)]
mod preflight_hints_tests;
/// A copy's own scan over a share that drops mid-walk waits for it.
#[cfg(test)]
mod preflight_outage_tests;
#[cfg(test)]
mod preflight_stop_tests;
#[cfg(test)]
mod rename_merge_cancel_tests;
#[cfg(test)]
mod rename_merge_case_fold_tests;
#[cfg(test)]
mod rename_merge_held_name_tests;
#[cfg(test)]
mod rename_merge_pause_tests;
#[cfg(test)]
mod rename_merge_stat_tests;
/// A symlink is an opaque entry to the merge, never a directory to descend.
#[cfg(test)]
mod rename_merge_symlink_tests;
#[cfg(test)]
mod rename_merge_tests;
#[cfg(test)]
mod rename_merge_walk_tests;
/// A source listing one name twice: the second item is a clash for the policy.
#[cfg(test)]
mod repeated_name_tests;
/// Two copies on one drive at once, as "Start now" makes them.
#[cfg(test)]
mod started_beside_tests;

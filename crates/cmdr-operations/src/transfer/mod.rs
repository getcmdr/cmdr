//! Transfer operations: copy and move, both local-FS and volume-aware.
//!
//! All transfer entry points use the shared driver in [`transfer_driver`] and
//! the same `OperationEventSink` plumbing. Public symbols are re-exported up
//! to `super::*` so external callers keep using
//! `crate::<symbol>` paths.
//!
//! See `CLAUDE.md` in this directory for copy + move semantics, conflict
//! resolution, transfer driver design, platform-specific copy backends, and
//! volume-aware copy/move details.

#[cfg(not(target_family = "wasm"))]
mod bad_spot;
pub(super) mod checkpoint_stream;
#[cfg(not(target_family = "wasm"))]
pub(super) mod chunked_copy;
#[cfg(not(target_family = "wasm"))]
pub(super) mod copy;
#[cfg(not(target_family = "wasm"))]
pub(super) mod copy_strategy;
pub(super) mod cut_off_call;
pub(super) mod dest_name_index;
#[cfg(not(target_family = "wasm"))]
mod failed_local;
pub(crate) mod headed_folders;
pub(crate) mod interrupted_landing;
pub(super) mod left_in_source;
pub(super) mod leftover_cleanup;
#[cfg(not(target_family = "wasm"))]
mod links_left_out;
#[cfg(target_os = "linux")]
pub(super) mod linux_copy;
#[cfg(target_os = "macos")]
pub(crate) mod macos_copy;
#[cfg(not(target_family = "wasm"))]
pub(super) mod move_op;
mod named_destination;
pub(super) mod original_look;
/// The "Removing the originals…" stage every move that copies first ends on.
pub(super) mod originals_progress;
pub(super) mod recovered_name;
pub(super) mod retry;
mod staged_paths;
pub(super) mod staged_write;
pub(super) mod transfer_driver;
pub(super) mod transfer_probe;
/// Cross-volume copy + move. A facade: `volume/mod.rs` re-exports what outside
/// code calls, and every module under it is private to that directory.
pub(super) mod volume;
pub(super) mod volume_outage;
#[cfg(target_os = "windows")]
pub(super) mod windows_copy;

// Fresh archive creation is a generated cross-volume write and uses the same
// tracked sibling staging as ordinary files rather than growing a parallel temp
// lifecycle in `archive_edit`.
pub(super) use staged_write::StagedWrite;

// Re-export for the nested integration tests below (and to mirror the
// pre-split `crate::CopyTransaction` test path).
#[cfg(test)]
#[allow(unused_imports, reason = "used by transaction_integration_test")]
pub(crate) use super::ledger::CopyTransaction;

/// Every capability answer a volume gives the engine, for wrapper cells.
#[cfg(test)]
pub(crate) mod capability_answers_test_support;
#[cfg(test)]
mod conflict_policy_latch_tests;
#[cfg(test)]
mod conflict_prompt_sides_tests;
#[cfg(test)]
pub(crate) mod conflict_responder_test_support;
#[cfg(test)]
mod copy_integration_test;
#[cfg(test)]
mod cross_type_policy_tests;
#[cfg(test)]
mod endings_tests;
#[cfg(test)]
mod folder_over_file_rollback_tests;
#[cfg(test)]
mod hardlink_progress_tests;
#[cfg(test)]
mod link_over_its_file_tests;
#[cfg(test)]
mod links_left_out_tests;
#[cfg(test)]
pub(crate) mod liveness_test_support;
#[cfg(test)]
mod metadata_fork_tests;
#[cfg(test)]
mod metadata_matrix_tests;
#[cfg(test)]
mod move_integration_test;
/// A local move of a read-only file on Windows, the platform's Locked (#1331).
#[cfg(all(test, windows))]
mod move_read_only_windows_tests;
#[cfg(test)]
mod named_leaves_engine_tests;
#[cfg(any(test, feature = "testing"))]
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        unused_imports,
        reason = "the arming API serves this crate's cells and harnesses; a `testing` build that compiles none of them calls none of it"
    )
)]
pub(crate) mod outage_volume_test_support;
#[cfg(test)]
mod picked_items_tests;
#[cfg(test)]
mod self_collision_tests;
#[cfg(test)]
pub(crate) mod silent_server_test_support;
#[cfg(test)]
mod unknown_identity_tests;
/// A local copy or move carries a Windows link as the same kind of link (#1376, #1394).
#[cfg(all(test, windows))]
mod windows_link_carry_tests;
// The real-detach pins (macOS, `#[ignore]`d, run by `pnpm check disk-images`). ❗ The
// `macos` gate is load-bearing: the harness it uses (`cmdr_fs::testing::disk_images`)
// is macOS-only, so without it the Linux test build doesn't compile.
#[cfg(all(test, target_os = "macos"))]
mod real_image;
#[cfg(test)]
mod transaction_integration_test;
#[cfg(test)]
mod type_mismatch_rename_tests;

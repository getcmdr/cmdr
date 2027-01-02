//! Delete and trash operations, both local-FS and volume-aware.
//!
//! The local-FS walker scans (`scan_sources`), then `fs::remove_file`s. The volume-aware
//! variant uses the `Volume` trait so MTP / SMB / future remote backends
//! work the same way. Trash routes to the OS-native trash (macOS
//! `trashItemAtURL`, Linux `trash` crate).
//!
//! See `CLAUDE.md` in this directory for delete walker semantics, the
//! oracle-aware fast path, trash, and the volume-delete preview-reuse path.

mod after_a_wait;
pub(crate) mod already_gone;
mod checked_file;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod cloud_trash;
mod completed;
mod entry_stop;
mod folder_stayed;
mod locked_files;
mod packed_sweep;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod packed_trash;
mod run;
mod source_countdown;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod trash;
pub(crate) mod trash_routing;
mod undated_originals;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod unwritable_folders;
mod volume_files;
mod volume_loops;
mod volume_scan;
mod volume_start;
mod volume_walker;
#[cfg(not(target_family = "wasm"))]
mod walker;

pub(crate) use checked_file::delete_checked_file;
pub(crate) use locked_files::first_locked_path;
pub(crate) use volume_walker::delete_volume_file_read_as;
#[cfg(any(test, feature = "testing"))]
pub(crate) use volume_walker::delete_volume_files_with_progress_inner;
#[cfg(not(target_family = "wasm"))]
pub(crate) use walker::delete_files_with_progress_inner;

/// The volume delete driver, reachable from the SMB integration suite, which
/// sits outside `cmdr-operations` and drives the real walker rather than the
/// IPC command.
///
/// A thin `pub(crate)` wrapper rather than a re-export: the walker function
/// itself stays `pub(crate)`, so nothing in production gains a
/// wider path to it.
#[cfg(any(test, feature = "testing"))]
pub async fn delete_volume_files_for_test(
    volume: std::sync::Arc<dyn cmdr_fs::volume::Volume>,
    volume_id: &cmdr_fs::volume::VolumeId,
    events: &dyn super::event_sinks::OperationEventSink,
    operation_id: &cmdr_operation_log::types::OperationId,
    state: &std::sync::Arc<super::state::WriteOperationState>,
    sources: &[cmdr_fs::app_path::AppPathBuf],
    config: &super::types::WriteOperationConfig,
) -> Result<(), super::types::WriteOperationError> {
    delete_volume_files_with_progress_inner(volume, volume_id, events, operation_id, state, sources, config).await
}

/// A delete or trash of an item that's already gone completes (ERR-X84HN).
#[cfg(test)]
mod already_gone_tests;
/// What a cancel does to a delete, and what the cancelled event admits.
#[cfg(test)]
mod delete_cancel_tests;
#[cfg(test)]
mod delete_integration_test;
/// A delete on a share that drops mid-delete waits for it, re-checking each entry.
#[cfg(test)]
mod delete_outage_tests;
#[cfg(test)]
mod delete_volume_reuse_tests;
/// A delete takes each `._` file it listed and none it didn't.
#[cfg(test)]
mod dotted_files_tests;
/// What a delete or trash says of each item: the message, the stopped one, and the history agree.
#[cfg(test)]
mod endings_tests;
#[cfg(test)]
mod hardlink_progress_tests;
/// A volume delete removes a symbolic link and never walks into its target (#505).
#[cfg(test)]
mod link_delete_tests;
/// The local walker removes a folder link as the link and never walks into it (#1386).
#[cfg(test)]
mod local_link_delete_tests;
/// Several files of a volume delete on their way at once: what stops it, and what it counts.
#[cfg(test)]
mod overlap_property_tests;
#[cfg(test)]
mod overlap_test_support;
#[cfg(test)]
mod overlap_tests;
#[cfg(test)]
mod preview_binding_tests;
/// A delete the OS stops partway counts what it already removed.
#[cfg(test)]
mod refused_progress_tests;
// The nested-mount pins (macOS, `#[ignore]`d, run by `pnpm check disk-images`). The
// `macos` gate is load-bearing: the harness is macOS-only.
/// The volume delete's scan refuses a climbing row and deletes a `foo\..` file as one name.
#[cfg(test)]
mod listed_row_tests;
/// The same delete beside the undo of its compress: the archive or the originals always stay.
#[cfg(test)]
mod packed_archive_tests;
/// The same delete keeps an item whose tags or other attributes the archive doesn't hold.
#[cfg(test)]
mod packed_attributes_tests;
/// On a server, that delete takes a few originals side by side, each on its own answer.
#[cfg(test)]
mod packed_group_tests;
/// On a server, that delete asks about each original again right before it goes.
#[cfg(test)]
mod packed_last_look_tests;
/// The same delete of a file whose name Win32 rewrites, beside the neighbor it would reach.
#[cfg(all(test, target_os = "windows"))] // Only Win32 rewrites the names these cells use.
mod packed_literal_name_tests;
/// The same delete beside the `._name` files that go along with their items.
#[cfg(test)]
mod packed_sidecar_tests;
/// The delete of a compress's originals keeps what changed since it read them.
#[cfg(test)]
mod packed_sweep_tests;
/// The trash of a compress's originals keeps what changed since it read them.
#[cfg(test)]
mod packed_trash_tests;
#[cfg(all(test, target_os = "macos"))]
mod real_image;
#[cfg(test)]
mod trash_pause_tests;
#[cfg(test)]
mod volume_cancel_tests;
/// A volume delete of a tree of any depth runs on a worker's stack (#1541).
#[cfg(test)]
mod volume_deep_tree_tests;
#[cfg(test)]
mod volume_hardlink_progress_tests;
/// A volume delete reports each top-level source as it finishes.
#[cfg(test)]
mod volume_source_done_tests;
#[cfg(test)]
mod volume_symlink_tests;
#[cfg(test)]
mod wire_path_shape_tests;

//! The archive-edit operation: runs a zip mutation (`ArchiveMutator`) as a real
//! managed write op, so it inherits the queue, lane admission, pause/resume,
//! cancel, progress/ETA, busy-volumes eject guard, and the `write-settled`
//! contract every other transfer/delete gets.
//!
//! A zip edit is NOT a metadata syscall — it's a temp+rename rewrite, O(archive)
//! or O(added) for an add — so it flows through `manager::spawn_managed` (a
//! progress bar, the parent drive's lane) like copy/delete, NOT the instant path
//! rename/mkdir take for a plain filesystem. The driver is net-new but mirrors the volume-delete branch's
//! shape: a deferred async start owns the op end to end (settle guard, the
//! mutator run on the blocking pool, the terminal event, `on_settled`).
//!
//! ## Module map
//!
//! - [`routing`]: the shared detection/path primitives every route builds on —
//!   the archive-boundary path helpers, the zip-only write guard, the
//!   duplicate-existence oracle, and the instant-op sink builder.
//! - [`engine`]: the single apply chokepoint (`run_managed_edit`, LOCAL vs
//!   REMOTE dispatch), the mutator control-seam `MutatorHooks`, error mapping,
//!   and the post-commit source deletion.
//! - [`remote`]: the REMOTE leg of existing-archive mutation (pull, apply
//!   locally, upload to a temp name, swap).
//! - `fresh_plan` + `fresh_openable` + `fresh_compress` + `fresh_zip` + `fresh_validate`: fresh-source
//!   planning and identity checks, the managed seedless driver, its bounded
//!   producer, and the staged-ZIP validation that gates publication.
//! - [`edit_error`]: `EditError`, the cancel-vs-fault split every stage returns.
//! - [`conflicts`]: how a copy/move-into collision resolves (pre-resolved policy
//!   or interactive Stop-mode prompt).
//! - [`copy_into`]: the copy/move INTO a zip flow — route, changeset planning,
//!   and its managed-op driver.
//! - [`own_archive`]: the routed start's refusal of a copy or move out of a zip
//!   that would land on that zip itself.
//! - [`move_out`]: the MOVE whose source is inside a zip (extract, then a batch
//!   `{ delete }` on a fully clean extract — all-or-nothing).
//! - [`driver`]: the generic changeset driver (`archive_edit_start`) plus the
//!   thin in-archive delete route that feeds it.
//!
//! ## What crosses the seam
//!
//! The caller hands an [`ArchiveEditRequest`]: the archive path, its parent drive
//! id (source of the lane + the eject-busy id), a resolved `Changeset`, a queue
//! summary, and — for an into-archive MOVE only — the local sources to delete
//! AFTER the edit durably commits (the move invariant: never lose both copies).
//! Conflicts are resolved into the changeset before it reaches here, so the
//! mutator stays deterministic.

mod compress;
mod conflicts;
mod copy_into;
mod copy_into_plan;
mod driver;
mod edit_error;
mod engine;
mod fresh_7z;
mod fresh_compress;
mod fresh_growth;
mod fresh_listing;
mod fresh_openable;
mod fresh_pipeline;
mod fresh_plan;
mod fresh_publish;
mod fresh_rows;
mod fresh_sidecar_room;
mod fresh_sidecars;
mod fresh_spool;
mod fresh_validate;
mod fresh_zip;
mod fresh_zip_error;
mod left_out;
mod move_out;
mod off_thread;
mod opened_zip;
mod outage_wait;
mod own_archive;
mod remote;
mod remote_tail;
mod routing;
mod sources_left;

pub use driver::ArchiveEditRequest;
pub(crate) use own_archive::refuse_landing_on_its_own_archive;
pub use routing::archive_inner_exists;
pub(crate) use routing::{archive_and_inner, ensure_archive_writable, join_inner_path, normalize_inner_path};
// The remote edit, exposed for the live-SMB / MTP integration suites one level up.
#[cfg(any(test, feature = "testing"))]
pub use {edit_error::EditError, remote::pull_apply_upload_swap};

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod backslash_zip_tests;
#[cfg(test)]
mod compress_7z_tests;
#[cfg(test)]
mod compress_encrypted_tests;
#[cfg(test)]
mod compress_remote_tests;
#[cfg(test)]
mod compress_source_changed_tests;
#[cfg(test)]
mod compress_source_id_tests;
#[cfg(test)]
mod compress_tests;
#[cfg(test)]
mod compress_too_big_tests;
#[cfg(test)]
mod compress_undo_tests;
#[cfg(test)]
mod copy_into_attributes_tests;
#[cfg(test)]
mod copy_into_clash_tests;
#[cfg(test)]
mod copy_into_drift_tests;
#[cfg(test)]
mod copy_into_interactive_tests;
#[cfg(test)]
mod copy_into_remote_tests;
#[cfg(test)]
mod copy_into_stop_tests;
#[cfg(test)]
mod copy_into_tests;
#[cfg(test)]
mod copy_into_twins_tests;
#[cfg(test)]
mod copy_into_unchanged_tests;
#[cfg(test)]
mod driver_tests;
#[cfg(test)]
mod endings_tests;
#[cfg(test)]
mod entry_names_tests;
#[cfg(test)]
mod move_into_stop_tests;
#[cfg(test)]
mod move_out_links_tests;
#[cfg(test)]
mod move_out_tests;
#[cfg(test)]
mod own_archive_tests;
#[cfg(test)]
mod routing_tests;
#[cfg(test)]
mod start_now_tests;
#[cfg(test)]
mod unlisted_files_tests;
#[cfg(all(test, target_os = "windows"))] // Only Win32 rewrites the names these cells use.
mod windows_literal_name_tests;
#[cfg(test)]
mod zip_changed_meanwhile_tests;

//! `Volume` doubles that misbehave on `delete`, for the suites about what a transfer removes: one
//! that deletes more than it was asked to, and one that won't give up a file.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use super::faulty_volume::forward_volume_methods;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{Volume, VolumeError};

// ========================================================================
// A volume that lies: `delete` recurses, against the trait contract.
// ========================================================================

/// Wraps an `InMemoryVolume` but makes `delete` recursive, so a guard that
/// leans on `Volume::delete`'s "a single file or **empty** directory" contract
/// has something to fail against.
///
/// Every shipping backend honors that contract, and
/// `cmdr_fs::volume::conformance::assert_delete_leaves_a_non_empty_dir_intact`
/// keeps it that way. This double is for the backend that doesn't exist yet: a
/// guard that only survives because a promise held is a guard that breaks the
/// day someone writes a new `Volume`. Any code path that must not over-delete
/// gets pointed at this volume and has to protect the user's data by itself.
pub(super) struct RecursiveDeleteVolume {
    inner: Arc<cmdr_fs::volume::InMemoryVolume>,
}

impl RecursiveDeleteVolume {
    pub(super) fn wrapping(inner: Arc<cmdr_fs::volume::InMemoryVolume>) -> Arc<Self> {
        Arc::new(Self { inner })
    }
}

impl Volume for RecursiveDeleteVolume {
    cmdr_fs::plain_volume_answers!(plain => delete_directory);
    forward_volume_methods!(
        inner => name, root, list_directory, get_metadata, exists, is_directory, resolved_path, backend_kind,
        links_land_last, listings_end_early, node_identity, reached_node, supports_local_fs_access, tells_links_apart,
        undecided_folder, unlisted_files, create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    /// Recursive delete: contractually wrong, but plausible for some backends.
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if self.inner.is_directory(path).await.unwrap_or(false) {
                let entries = self.inner.list_directory(path, None).await?;
                for entry in entries {
                    let child = crate::transfer::volume::listed_path(&entry)?;
                    // Recurse: child might also be a non-empty directory.
                    Box::pin(self.delete(&child)).await.ok();
                }
            }
            self.inner.delete(path).await
        })
    }
}

// ========================================================================
// Source that won't give up one file (the move's source-delete phase).
// ========================================================================

/// A source volume that deletes like a real backend: it refuses to remove a
/// directory that still holds entries, and it refuses outright to delete the one
/// file named by `undeletable`.
///
/// Both halves matter. The named file is the leaf a user can act on; the
/// non-empty-directory refusal is what turns that leaf into the parent's
/// `ENOTEMPTY` on the way out, which is the failure the report used to name
/// instead. `InMemoryVolume` alone can't stage this: its `delete` drops a
/// directory entry whether or not the directory still has children.
pub(super) struct UndeletableSource {
    inner: Arc<cmdr_fs::volume::InMemoryVolume>,
    /// Filename (exact) whose delete always fails.
    undeletable: String,
    error: VolumeError,
}

impl UndeletableSource {
    pub(super) fn new(undeletable: &str, error: VolumeError) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(
                cmdr_fs::volume::InMemoryVolume::new("undeletable-source").with_space_info(10_000_000, 10_000_000),
            ),
            undeletable: undeletable.to_owned(),
            error,
        })
    }
}

impl Volume for UndeletableSource {
    cmdr_fs::plain_volume_answers!(plain => delete_directory);
    // The scan/conflict surface a SOURCE volume needs comes along here too: the
    // trait's defaults are `NotSupported`, which fails the transfer long before
    // its delete phase.
    forward_volume_methods!(
        inner => name, root, max_concurrent_ops, list_directory, get_metadata, exists, is_directory, create_directory,
        create_directory_all, create_file, rename, get_space_info, open_read_stream,
        create_directory_errors_on_existing_dir, supports_unknown_length_writes, write_from_stream, supports_export,
        operations_are_local, supports_local_fs_access, scan_for_copy, scan_for_conflicts, resolved_path, backend_kind,
        links_land_last, listings_end_early, node_identity, reached_node, tells_links_apart, undecided_folder,
        unlisted_files, flush_writes, unknown_length_files,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let path_app = path;
            let path_std = crate::testing::std_view(path);
            let path: &Path = &path_std;
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy() == self.undeletable.as_str())
            {
                return Err(self.error.clone());
            }
            // A real backend's `delete` is "file or EMPTY directory"; refuse a
            // directory that still has contents, the way `remove_dir` does.
            if self.inner.is_directory(path_app).await.unwrap_or(false)
                && !self.inner.list_directory(path_app, None).await?.is_empty()
            {
                return Err(VolumeError::IoError {
                    message: "Directory not empty".into(),
                    raw_os_error: None,
                });
            }
            self.inner.delete(path_app).await
        })
    }
}

//! [`FileEntry`] as it crosses IPC: every field, with `shownSize` derived at
//! serialization from the sizes the entry holds right then, so no writer of
//! `size`, `physical_size`, or the `recursive_*` sizes can leave it stale.
//!
//! The mirror borrows, so serializing clones nothing. Adding a field to
//! `FileEntry` means adding it here too; the exhaustive destructure in
//! `Serialize for FileEntry` refuses to compile until you do.

use super::{FileEntry, ShownSizes, TagRef};
use serde::Serialize;
use std::borrow::Cow;

/// The wire shape of [`FileEntry`]. `bindings.ts` describes it from `FileEntry`'s
/// own derive (whose `shown_size` field carries `#[specta(type = ShownSizes)]`),
/// so the field docs live there, once.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileEntryWire<'a> {
    name: Cow<'a, str>,
    path: Cow<'a, str>,
    is_directory: bool,
    is_symlink: bool,
    is_hidden: bool,
    is_archive: bool,
    is_package: bool,
    size: Option<u64>,
    physical_size: Option<u64>,
    inode: Option<u64>,
    modified_at: Option<u64>,
    created_at: Option<u64>,
    added_at: Option<u64>,
    permissions: u32,
    owner: &'a str,
    group: &'a str,
    icon_id: &'a str,
    tags: &'a [TagRef],
    recursive_size: Option<u64>,
    recursive_physical_size: Option<u64>,
    recursive_file_count: Option<u64>,
    recursive_dir_count: Option<u64>,
    recursive_has_symlinks: Option<bool>,
    recursive_size_complete: Option<bool>,
    recursive_size_stale: Option<bool>,
    redirect_to_path: &'a Option<String>,
    git_meta: &'a Option<crate::git_meta::GitEntryMeta>,
    restic_meta: &'a Option<crate::restic_meta::ResticSnapshotMeta>,
    share_meta: &'a Option<crate::share_meta::ShareMeta>,
    server_meta: &'a Option<crate::server_meta::ServerMeta>,
    in_cold_storage: bool,
    /// What the row's Size cell shows under each "Size display" setting
    /// ([`FileEntry::shown_sizes`]): the frontend picks one and decides nothing.
    shown_size: ShownSizes,
}

impl Serialize for FileEntry {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let shown_size = self.shown_sizes();
        let FileEntry {
            name: _,
            path,
            is_directory,
            is_symlink,
            is_hidden,
            is_archive,
            is_package,
            size,
            physical_size,
            inode,
            // Backend-internal: never crosses IPC.
            node_id: _,
            // Crosses as `name` ([`FileEntry::listed_name`]).
            label: _,
            modified_at,
            created_at,
            added_at,
            permissions,
            owner,
            group,
            icon_id,
            tags,
            recursive_size,
            recursive_physical_size,
            recursive_file_count,
            recursive_dir_count,
            recursive_has_symlinks,
            recursive_size_complete,
            recursive_size_stale,
            redirect_to_path,
            git_meta,
            restic_meta,
            share_meta,
            server_meta,
            in_cold_storage,
            // Holds nothing: filled below from the sizes as they are now.
            shown_size: _,
        } = self;
        FileEntryWire {
            name: self.listed_name(),
            path: path.wire(),
            is_directory: *is_directory,
            is_symlink: *is_symlink,
            is_hidden: *is_hidden,
            is_archive: *is_archive,
            is_package: *is_package,
            size: *size,
            physical_size: *physical_size,
            inode: *inode,
            modified_at: *modified_at,
            created_at: *created_at,
            added_at: *added_at,
            permissions: *permissions,
            owner,
            group,
            icon_id,
            tags,
            recursive_size: *recursive_size,
            recursive_physical_size: *recursive_physical_size,
            recursive_file_count: *recursive_file_count,
            recursive_dir_count: *recursive_dir_count,
            recursive_has_symlinks: *recursive_has_symlinks,
            recursive_size_complete: *recursive_size_complete,
            recursive_size_stale: *recursive_size_stale,
            redirect_to_path,
            git_meta,
            restic_meta,
            share_meta,
            server_meta,
            in_cold_storage: *in_cold_storage,
            shown_size,
        }
        .serialize(serializer)
    }
}

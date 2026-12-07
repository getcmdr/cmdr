//! [`DirStats`] as it crosses IPC: every field, with `shownSize` derived at
//! serialization from the recursive sizes the reading holds right then
//! (`cmdr_fs::entry::ShownSizes::of`, the one copy of the "Size display" rule).
//! The exhaustive destructure below refuses to compile until a new `DirStats`
//! field is added here too. `bindings.ts` describes the shape from `DirStats`'s
//! own derive, so the field docs live there, once.

use super::DirStats;
use cmdr_fs::entry::ShownSizes;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DirStatsWire<'a> {
    path: &'a str,
    recursive_size: u64,
    recursive_physical_size: u64,
    recursive_file_count: u64,
    recursive_dir_count: u64,
    recursive_has_symlinks: bool,
    recursive_size_pending: bool,
    recursive_size_complete: bool,
    recursive_size_stale: bool,
    shown_size: ShownSizes,
}

impl DirStats {
    /// What the folder's Size cell shows under each "Size display" setting.
    pub fn shown_sizes(&self) -> ShownSizes {
        ShownSizes::of(Some(self.recursive_size), Some(self.recursive_physical_size))
    }
}

impl Serialize for DirStats {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let DirStats {
            path,
            recursive_size,
            recursive_physical_size,
            recursive_file_count,
            recursive_dir_count,
            recursive_has_symlinks,
            recursive_size_pending,
            // Rust-only: never crosses IPC.
            recursive_size_pending_changes_in: _,
            recursive_size_complete,
            recursive_size_stale,
            // Holds nothing: filled below from the sizes as they are now.
            shown_size: _,
        } = self;
        DirStatsWire {
            path,
            recursive_size: *recursive_size,
            recursive_physical_size: *recursive_physical_size,
            recursive_file_count: *recursive_file_count,
            recursive_dir_count: *recursive_dir_count,
            recursive_has_symlinks: *recursive_has_symlinks,
            recursive_size_pending: *recursive_size_pending,
            recursive_size_complete: *recursive_size_complete,
            recursive_size_stale: *recursive_size_stale,
            shown_size: self.shown_sizes(),
        }
        .serialize(serializer)
    }
}

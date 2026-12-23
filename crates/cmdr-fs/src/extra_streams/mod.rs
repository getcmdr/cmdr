//! Extra data streams: what an NTFS file or folder holds beside its bytes (Windows' alternate
//! data streams, `report.docx:tags`), and whether a volume can hold them. FAT and exFAT can't, and
//! Windows' own copy drops them there without a word (#1841).
//!
//! [`ZONE_IDENTIFIER`] doesn't count: it's Windows' mark on a downloaded file, not a person's or an
//! app's data, and File Explorer drops it on a stick too. Every other named stream does, an empty
//! one included: Cmdr can't know what another app keeps there.
//!
//! macOS and Linux have no such streams, so there nothing is ever carried or dropped.

mod platform;

use std::path::Path;

/// The Mark of the Web's stream: which zone a downloaded file came from.
pub const ZONE_IDENTIFIER: &str = "Zone.Identifier";

/// Whether the open `file` holds an extra stream. One call on the handle, nothing opened;
/// `false` when the filesystem can't say.
pub use platform::holds_extra_stream;

/// [`holds_extra_stream`] for the item at `path` itself, a folder too, ❌ never a link's target.
/// It opens for attributes alone, so it reads no bytes, blocks nobody, and downloads no
/// online-only file. `false` for an item it can't open: right for a note, ❌ never for a delete,
/// which asks [`try_holds_extra_stream_at`].
pub use platform::holds_extra_stream_at;

/// [`holds_extra_stream_at`] for whoever is about to delete the item: an item that can't be opened
/// or whose streams don't list is an error, ❌ never "none". A drive that has no streams at all (FAT,
/// exFAT) still answers `false`.
///
/// # Errors
///
/// When nothing could say.
pub use platform::try_holds_extra_stream_at;

/// Whether the volume the open `file` is on keeps extra streams; `None` when Windows can't say, and
/// always on macOS and Linux.
pub use platform::volume_of_open_keeps_extra_streams;

/// Whether the volume holding `path` keeps extra streams, asked of the nearest folder that exists;
/// `None` when Windows can't say, and always on macOS and Linux.
pub fn volume_keeps_extra_streams(path: &Path) -> Option<bool> {
    path.ancestors().find_map(platform::keeps_extra_streams)
}

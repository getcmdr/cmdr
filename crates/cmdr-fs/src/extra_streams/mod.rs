//! Extra data streams: what an NTFS file or folder holds beside its bytes (Windows' alternate
//! data streams, `report.docx:tags`), and whether a volume can hold them. FAT and exFAT can't, and
//! Windows' own copy drops them there without a word (#1841).
//!
//! What Windows writes by itself doesn't count ([`is_windows_own`]): its marks on a downloaded file,
//! not a person's or an app's data, which File Explorer drops on a stick too. Nor does a sync app's
//! note on a file it holds (`crate::metadata::is_sync_note`), or a Finder Info or resource fork a Mac
//! emptied to clear it. Every other named stream does, an empty one included: Cmdr can't know what
//! another app keeps there.
//!
//! macOS and Linux have no such streams, so there nothing is ever carried or dropped.

/// `metadata`'s Windows arm reads and writes one stream at a time through it.
pub(crate) mod platform;

use std::path::Path;

/// The streams Windows writes by itself, which nobody would miss.
const WINDOWS_OWN: [&str; 3] = [
    // The Mark of the Web: which zone a downloaded file came from.
    "Zone.Identifier",
    // What SmartScreen made of a download, which Edge puts beside the mark (textslashplain.com,
    // "Downloads and the Mark-of-the-Web", the note of March 2022; ❗ not seen on a real PC yet).
    "SmartScreen",
    // File Explorer's on each `Thumbs.db`, a cache it rebuilds ([MS-FSCC], the stream names the
    // Windows Shell uses).
    "encryptable",
];

/// Whether the stream called `name` is Windows' own, on a disk or as a server lists it.
pub fn is_windows_own(name: &str) -> bool {
    WINDOWS_OWN.iter().any(|own| name.eq_ignore_ascii_case(own))
}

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

/// [`holds_extra_stream`], but for the streams that hold attributes (`crate::metadata::stream_names`):
/// what a copy that carries those, and no stream, leaves behind.
pub use platform::holds_another_programs_stream;

/// [`holds_another_programs_stream`] for the item at `path` itself, as [`holds_extra_stream_at`] asks.
pub use platform::holds_another_programs_stream_at;

/// [`holds_another_programs_stream`] for whoever is about to delete the item, as
/// [`try_holds_extra_stream_at`] asks.
///
/// # Errors
///
/// When nothing could say.
pub use platform::try_holds_another_programs_stream_at;

/// Copies every stream of the open `from` onto the open `to`, a new item, but for the ones that hold
/// attributes (`crate::metadata::stream_names`), which go on with the metadata: another program's
/// data, and Windows' own marks. For a path that lands an item without Windows' own copy. ❗ Before
/// the dates. `false` when one that counts stayed behind. Always `true` on macOS and Linux.
pub use platform::carry_other_streams;

/// [`carry_other_streams`] between the items at two paths, folders and links too, ❌ never through a
/// link.
pub use platform::carry_other_streams_at;

/// Whether the item at `copy` has every stream of `original` that counts, attributes included, each
/// as long. ❗ `false` for any doubt. Always `true` on macOS and Linux.
pub use platform::wears_every_stream_of;

/// Whether the volume the open `file` is on keeps extra streams; `None` when Windows can't say, and
/// always on macOS and Linux.
pub use platform::volume_of_open_keeps_extra_streams;

/// Whether the volume holding `path` keeps extra streams, asked of the nearest folder that exists;
/// `None` when Windows can't say, and always on macOS and Linux.
pub fn volume_keeps_extra_streams(path: &Path) -> Option<bool> {
    path.ancestors().find_map(platform::keeps_extra_streams)
}

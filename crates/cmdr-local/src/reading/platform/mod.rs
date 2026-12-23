//! The local reader's per-OS half: how a path reaches the OS, which lister runs, and what an
//! entry's stat says beyond std's portable fields. The listing loop, the tally, and the
//! entry's shape stay in `reading.rs`, the same on every OS.

use cmdr_fs::dir_read::ReadDir;
use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::entry::FileEntry;

use super::{ListingDir, ListingTally, Pick};

#[cfg(unix)]
mod unix;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// What an entry's own stat says beyond std's portable fields, per OS.
// DEFAULT-OK: the zero value is "the OS says nothing more": no allocation figure, no mode,
// no owner, not hidden by a flag. Each arm fills what its stat carries.
#[derive(Default)]
pub(crate) struct OsFields {
    /// Bytes the file takes on disk (`st_blocks * 512` on POSIX), files only.
    pub(crate) physical_size: Option<u64>,
    /// POSIX mode bits, `0` where the OS has none.
    pub(crate) permissions: u32,
    /// The owning user's name, empty when unknown.
    pub(crate) owner: String,
    /// The owning group's name, empty when unknown.
    pub(crate) group: String,
    /// The OS's own hidden flag: `UF_HIDDEN` on macOS, `FILE_ATTRIBUTE_HIDDEN` on Windows.
    pub(crate) flag_hidden: bool,
    /// The flags the listing reports on the row (`None` where the OS lists none, or the entry wears none):
    /// BSD user flags off macOS's `st_flags`.
    pub(crate) listed_flags: Option<cmdr_fs::metadata::ListedFlags>,
    /// The number a mounted share's server gives the file (`FileEntry::node_id`), macOS only.
    pub(crate) node: Option<u64>,
}

const _: fn(&Path) -> io::Result<Metadata> = lstat;
const _: fn(&Path) -> io::Result<Metadata> = stat;
const _: fn(&Path) -> io::Result<ReadDir> = read_dir;
/// `located`'s answer: the path the OS opens, and the app path rows carry where it differs.
pub(crate) type Located<'a> = (Cow<'a, Path>, Option<AppPathBuf>);
const _: fn(&Path) -> io::Result<Located<'_>> = located;
const _: fn(&Path, &str) -> Option<PathBuf> = text_child;
const _: fn(&Path) -> Option<PathBuf> = app_spelling_of;
const _: fn(&Path) -> io::Result<bool> = named_exactly;
const _: fn(&Metadata) -> OsFields = os_fields;
const _: fn(&Metadata) -> u32 = mode_of;
/// `read_entries`' shape: the folder, its `/.hidden` names, the tally, and who picks the lister.
type ReadEntries = fn(&ListingDir<'_>, &HashSet<String>, Option<&ListingTally>, Pick) -> io::Result<Vec<FileEntry>>;
const _: ReadEntries = read_entries;
const _: fn(&Path, FileEntry) -> FileEntry = finish_single_entry;
const _: fn(&Path) -> bool = added_is_supported;
const _: fn(&Path) -> cmdr_fs::volume::UnicodeForms = unicode_forms_of;
const _: fn(&Path) -> bool = lists_names_respelled;
#[cfg(any(test, feature = "testing"))]
const _: fn(&Path) -> Option<u64> = added_at_by_path;

/// A native path a caller outside the volumes hands the reader (`get_single_entry`,
/// `list_directory_core`): the path the OS opens, and the app path its rows carry where that
/// differs from today's text of the OS path (`None` on macOS and Linux, where it doesn't).
/// On Windows either spelling (`C:\x`, `C:/x`) crosses through `from_native`.
pub(crate) use imp::located;

/// The app spelling of a path the OS handed back (a change watch's event path), where it
/// differs from the OS path's text: `C:/x` for `\\?\C:\x` on Windows, `None` on macOS and Linux.
pub(crate) use imp::app_spelling_of;

/// Whether the entry at the OS path `os` is on disk under exactly that last name. On Windows
/// a stat of `a.txt` also answers for `A.txt`, so this asks the folder for the name it holds;
/// macOS and Linux answer `true` without a syscall, as their stat always did.
pub(crate) use imp::named_exactly;

/// The child `name` of the OS folder `dir` by the name's TEXT, the join every row took before
/// app paths: on macOS and Linux `dir.join(name)`, its escapes undecoded. Windows has none (its
/// `\\?\` folder joins no `/`), so a name the typed join can't carry names nothing there.
pub(crate) use imp::text_child;

/// The entry at the OS path `path` itself, a link not followed.
pub(crate) use imp::lstat;

/// The entry at `path`, a link followed to its target.
pub(crate) use imp::stat;

/// The names in the folder at `path`, as the OS lists them.
pub(crate) use imp::read_dir;

/// [`OsFields`] from an entry's stat. Resolves owner names, so call it once per entry.
pub(crate) use imp::os_fields;

/// The mode bits alone, for a log line.
pub(crate) use imp::mode_of;

/// Every entry of `path`, unsorted, through the lister this OS and `pick` choose.
pub(crate) use imp::read_entries;

/// `entry`, built by `get_single_entry` from its own stat, made equal to its row in its
/// folder's listing (the added date macOS fills, the birth time Linux withholds).
pub(crate) use imp::finish_single_entry;

/// Whether a listing of the folder `dir` carries the added date.
pub(crate) use imp::added_is_supported;

/// What two Unicode forms of one name are in the folder `dir`.
pub(crate) use imp::unicode_forms_of;

/// Whether the folder `dir` may list names in another spelling than the disk holds.
pub(crate) use imp::lists_names_respelled;

/// The added date of the entry at `path`, where the OS records one.
#[cfg(any(test, feature = "testing"))]
pub(crate) use imp::added_at_by_path;

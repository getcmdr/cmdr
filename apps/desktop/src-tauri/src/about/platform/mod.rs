//! What each OS answers about a local item: the facts that ask the OS itself (the
//! download record, Spotlight, the code signature, the default app) and the few
//! `stat` fields that differ per OS. A platform seam (`docs/guides/platform-seams.md`).
//!
//! Every fn here is blocking and some reach a framework over XPC: call them from
//! the about pool's 8 MB-stack threads, ❌ never the async executor or rayon.

use cmdr_about::card::OsCaps;
use cmdr_about::fact::{AboutTarget, Fact, UnknownWhy};
use cmdr_about::owner::{HomeFolders, KnownApp};
use cmdr_about::payload::{AppRef, Signature, Usage};
use cmdr_about::provenance::Download;

#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

#[cfg(unix)]
mod unix;

/// Reads one xattr by name for [`download_record`], as the decoders take it: `None`
/// for no record, and past the cap a buffer one byte over it.
pub(crate) type ReadXattr<'a> = &'a mut dyn FnMut(&str) -> Option<Vec<u8>>;

/// What `stat` says beyond the portable fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StatExtras {
    /// Any execute bit is set.
    pub(crate) executable: bool,
    /// A cloud drive evicted the bytes, so reading them would download the file.
    pub(crate) online_only: bool,
    /// What the item occupies on disk. `None`: the OS doesn't say.
    pub(crate) physical_size: Option<u64>,
    /// How many names point at the node. `None`: the OS doesn't count them.
    pub(crate) hard_links: Option<u64>,
    /// The permission bits (`0o7777`). `None`: the OS keeps no mode (Windows).
    pub(crate) mode: Option<u32>,
}

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() -> OsCaps = os_caps;
    let _: fn(&str) -> HomeFolders = home_folders;
    let _: fn(&std::fs::Metadata) -> StatExtras = stat_extras;
    let _: fn(&std::path::Path) -> Fact<Download> = download;
    let _: fn(ReadXattr<'_>) -> Fact<Download> = download_record;
    let _: fn(&std::path::Path) -> Fact<Usage> = last_opened;
    let _: fn(&std::path::Path) -> Fact<AppRef> = default_app;
    let _: fn(&std::path::Path, AboutTarget, Option<&str>) -> Fact<Signature> = signature;
    let _: fn() -> Vec<KnownApp> = installed_apps;
    let _: fn(&str) -> Option<KnownApp> = app_with_id;
    let _: fn(&str) -> Result<Vec<String>, UnknownWhy> = receipts;
}

/// What this OS keeps about any item, for the plan.
pub(crate) use imp::os_caps;

/// Where the home folder's standard children are on this computer's own disk, whose
/// folder layout it follows (a Mac's only on macOS), for the owner row: on Linux where `user-dirs.dirs` puts them (read once, again when it changes).
/// Blocking: a `stat` of that file.
pub(crate) use imp::home_folders;

/// The `stat` fields that differ per OS.
pub(crate) use imp::stat_extras;

/// What the OS recorded about the item's download: macOS's quarantine and
/// `kMDItemWhereFroms` xattrs, Linux's `user.xdg.*` ones. Each xattr is read
/// capped, ❌ never whole (an attacker sizes it). An item with none answers
/// `Unknown(NoRecord)`.
pub(crate) use imp::download;

/// [`download`] from xattrs some other reader fetches: `read` answers one xattr
/// by name, as the decoders take it (`None` for no record, past the cap a buffer
/// one byte over it). For an item a volume reads through its own calls.
pub(crate) use imp::download_record;

/// When the item was last opened and how often, from the OS's use history.
/// Nothing recorded is `Unknown(NoRecord)`, ❌ never "never opened".
pub(crate) use imp::last_opened;

/// The app the OS opens the item with.
pub(crate) use imp::default_app;

/// The code signature the item carries, and whether its main executable matches
/// it (one bounded check, resources never hashed). ❌ Never deep validation.
pub(crate) use imp::signature;

/// The apps in the OS's app folders (macOS) or its desktop entries (Linux), from
/// a cached scan: ❌ never a scan per card. ❌ Never an app on another volume.
pub(crate) use imp::installed_apps;

/// The app with this id elsewhere on this computer's own disk (a helper under
/// `/Library`, a flatpak), or `None`. ❌ Never one on another volume or thrown away.
pub(crate) use imp::app_with_id;

/// The package ids of the installer receipts that list the path, under a
/// deadline. Only asked on an OS whose `OsCaps::install_receipts` is on.
pub(crate) use imp::receipts;

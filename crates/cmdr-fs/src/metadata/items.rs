//! The values the class modules and the per-OS seam both speak: an xattr, the item a staged
//! apply writes to, and the dates it sets.
//!
//! A leaf so `platform/` can take them without importing the class modules that call it.
//! ❌ Don't move them back beside their callers (`carried.rs`, `staged.rs`): each would then
//! import the seam that imports it.

use std::ffi::OsString;
use std::fs::File;
use std::path::Path;
use std::time::SystemTime;

/// One extended attribute: its name and its whole value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Xattr {
    /// The full name, namespace included (`com.apple.metadata:_kMDItemUserTags`,
    /// `user.app`).
    pub name: OsString,
    /// The value, opaque bytes.
    pub value: Vec<u8>,
}

/// Windows' Mark of the Web as an xattr: the `Zone.Identifier` alternate data stream a
/// browser writes on a download, its value the stream's bytes (`[ZoneTransfer]`,
/// `ZoneId=3`, …). ❗ No attribute on a Windows disk (`stream_names.rs`): nothing lists,
/// reads, or removes it as one. Only an extract hands it over, for a file it writes.
pub const MARK_OF_THE_WEB_XATTR: &str = "Zone.Identifier";

/// macOS's twin, Gatekeeper's quarantine.
pub const QUARANTINE_XATTR: &str = "com.apple.quarantine";

/// Whether `name` is a download's mark (macOS's quarantine, Windows' Mark of the Web):
/// a copy carries one like any xattr, but a destination that can't hold it loses
/// nothing a person would miss.
pub fn is_download_mark(name: &std::ffi::OsStr) -> bool {
    name == QUARANTINE_XATTR || name == MARK_OF_THE_WEB_XATTR
}

/// Whether `name` says where or when a file was downloaded: what every Mac browser writes beside
/// the quarantine, and its Linux twins.
pub fn is_download_record(name: &std::ffi::OsStr) -> bool {
    const RECORDS: [&str; 4] = [
        "com.apple.metadata:kMDItemWhereFroms",
        "com.apple.metadata:kMDItemDownloadedDate",
        "user.xdg.origin.url",
        "user.xdg.referrer.url",
    ];
    RECORDS.iter().any(|record| name == *record)
}

/// Whether `name` is a sync app's own note on a file it holds: where the file stands with Dropbox
/// or Google Drive. Nobody put it there, and it means nothing outside that app's folder. An
/// attribute on macOS and Linux (there with a `user.` in front), an alternate data stream on
/// Windows, whose names ignore case.
///
/// ❗ By whole name, ❌ never by prefix: `com.dropbox.ignored` is a person's own setting, and in
/// `com.dropbox.apple.…` Dropbox keeps a Mac's tags and comments on Windows. Where each name comes
/// from, and why OneDrive has none: `DETAILS.md` § "Comparing two files' metadata".
pub fn is_sync_note(name: &std::ffi::OsStr) -> bool {
    const NOTES: [&str; 5] = [
        "com.dropbox.attrs",
        "com.dropbox.attributes",
        "com.dropbox.internal",
        "com.google.drivefs.item-id#S",
        // macOS's own on a folder in any of them. Its `N` asks every copy to leave it behind.
        "com.apple.fileprovider.dir#N",
    ];
    name.to_str().is_some_and(|name| {
        let name = name.strip_prefix("user.").unwrap_or(name);
        NOTES.iter().any(|note| name.eq_ignore_ascii_case(note))
    })
}

/// What [`apply_staged`](super::apply_staged) writes to.
#[derive(Debug, Clone, Copy)]
pub enum StagedItem<'a> {
    /// A file the copy holds open: every step goes through its fd, so there's
    /// no path lookup, and an fd write on a `0444` file isn't refused the way a
    /// path write is.
    File(&'a File),
    /// An item with no fd to hand (a folder). Follows nothing: a folder isn't a
    /// link.
    Path(&'a Path),
    /// A symlink's OWN metadata (`XATTR_NOFOLLOW`, `FSOPT_NOFOLLOW`), never its
    /// target's. Takes no mode. Its dates are macOS-only: Linux would need
    /// `utimensat(AT_SYMLINK_NOFOLLOW)`, and they answer `NotApplicable` there.
    Link(&'a Path),
}

/// The dates [`apply_staged`](super::apply_staged) sets beside
/// [`CarriedMetadata::created`](super::CarriedMetadata::created), in the
/// same call. `None` leaves that date as the filesystem stamped it.
// DEFAULT-OK: "set neither", which leaves the item's own dates alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StagedTimes {
    /// The modification date: a stream's `modified_at`, a local source's mtime.
    pub modified: Option<SystemTime>,
    /// The access date, carried only where it costs nothing extra (a local
    /// source's stat). Never reported.
    pub accessed: Option<SystemTime>,
}

impl StagedTimes {
    /// The mtime and atime as one `FileTimes` (the birth date, where an OS can set one, is
    /// its arm's to add).
    pub(super) fn file_times(self) -> std::fs::FileTimes {
        let mut file_times = std::fs::FileTimes::new();
        if let Some(modified) = self.modified {
            file_times = file_times.set_modified(modified);
        }
        if let Some(accessed) = self.accessed {
            file_times = file_times.set_accessed(accessed);
        }
        file_times
    }
}

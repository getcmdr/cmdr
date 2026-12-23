//! Whether two local files wear the same metadata, for a clash's prompt that has found their
//! bytes equal: "Same contents" is only the whole story when the Finder tags, the comment, the
//! resource fork, and apps' own attributes match too.
//!
//! The rule, in plain code every OS tests:
//!
//! - **What the system keeps for itself never counts** ([`is_system_kept`]): quarantine,
//!   provenance, when the file was last opened, where it was downloaded from, a sync app's own
//!   bookkeeping. Nobody put those there, and they differ between ordinary copies, so counting
//!   them would raise a false alarm, which here is worse than missing a real difference.
//! - **Values are compared by what they say** ([`Meaning`]), so an attribute that says nothing
//!   (tags cleared to an empty list, an all-zero FinderInfo) equals one that isn't there.
//! - **A side that can't be read is [`MetadataComparison::Unknown`]**, ❌ never "the same": the
//!   lenient readers a copy uses answer an empty list there, so nothing here goes through them.
//!
//! Only the xattrs count, the resource fork among them. Which names, and why: `DETAILS.md` §
//! "Comparing two files' metadata".

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::Path;

use super::{MetadataComparison, is_download_mark, platform};
use crate::finder_tags::{FINDER_TAGS_XATTR, decode_strict, tag_key};
use crate::log_private::LogPrivate;

/// Compares what the local files `left` and `right` wear beyond their bytes. Blocking: two
/// listings and a few small reads, plus the resource forks in slices when both have one of the
/// same length. Asks `stopped` between reads.
pub fn compare_local_metadata(left: &Path, right: &Path, stopped: &dyn Fn() -> bool) -> MetadataComparison {
    let opened = |path: &Path| match crate::disk::open(path) {
        Ok(file) => Some(LocalAttributes { file }),
        Err(e) => {
            log::debug!(target: "metadata", "couldn't open {} to compare its metadata: {e}", LogPrivate::path(path));
            None
        }
    };
    match (opened(left), opened(right)) {
        (Some(left), Some(right)) => compare_attributes(&left, &right, stopped),
        _ => MetadataComparison::Unknown,
    }
}

/// Finder's comment, a plist string.
const FINDER_COMMENT_XATTR: &str = "com.apple.metadata:kMDItemFinderComment";
/// Finder's flags, and a classic file's type and creator.
const FINDER_INFO_XATTR: &str = "com.apple.FinderInfo";
/// The resource fork, where a custom icon lives: read in slices, since it can be hundreds of MB.
const RESOURCE_FORK_XATTR: &str = "com.apple.ResourceFork";
/// How much of each fork is in memory at once.
const FORK_SLICE: usize = 1 << 20;

/// One file's attributes, as the comparison asks for them: the OS's for a file on disk, a
/// test's script otherwise.
trait AttributeReader {
    /// Every attribute's name.
    fn names(&self) -> io::Result<Vec<OsString>>;
    /// One attribute's value; `None` when it went since the listing. ❌ Never asked for the fork.
    fn value(&self, name: &OsStr) -> io::Result<Option<Vec<u8>>>;
    /// The resource fork's length.
    fn fork_len(&self) -> io::Result<u64>;
    /// Up to `buf.len()` bytes of the resource fork from `position`: how many, `0` past its end.
    fn read_fork(&self, buf: &mut [u8], position: usize) -> io::Result<usize>;
}

/// A file on this machine's disk. Every read fails where the OS arm has no attributes to read.
struct LocalAttributes {
    file: File,
}

impl AttributeReader for LocalAttributes {
    fn names(&self) -> io::Result<Vec<OsString>> {
        platform::list_xattrs(&self.file)
    }

    fn value(&self, name: &OsStr) -> io::Result<Option<Vec<u8>>> {
        platform::read_xattr(&self.file, name)
    }

    fn fork_len(&self) -> io::Result<u64> {
        platform::measure_fork(&self.file)
    }

    fn read_fork(&self, buf: &mut [u8], position: usize) -> io::Result<usize> {
        platform::read_fork_at(&self.file, buf, position)
    }
}

/// Attributes the system or an app keeps for itself, by name.
const SYSTEM_KEPT: [&str; 11] = [
    // Which process wrote the file, which apps may open it, and that it's macOS's own.
    "com.apple.provenance",
    "com.apple.macl",
    "com.apple.rootless",
    // The encoding a text was saved in, which every Cocoa app notes and nothing else does.
    "com.apple.TextEncoding",
    // Where and when it was downloaded, like the quarantine: two downloads of one file.
    "com.apple.metadata:kMDItemWhereFroms",
    "com.apple.metadata:kMDItemDownloadedDate",
    "user.xdg.origin.url",
    "user.xdg.referrer.url",
    // That it's a screenshot (its kind and place: the prefixes below).
    "com.apple.metadata:kMDItemIsScreenCapture",
    // That a disk image was already verified.
    "com.apple.diskimages.recentcksum",
    "com.apple.diskimages.fsck",
];

/// [`SYSTEM_KEPT`], for the names that go on with an ID, a detail, or a flag.
const SYSTEM_KEPT_PREFIXES: [&str; 15] = [
    // The protected namespace (`com.apple.system.Security` is the ACL).
    "com.apple.system.",
    // When it was last opened, in both spellings macOS 27 writes.
    "com.apple.lastuseddate",
    "com.apple.last-used.",
    // Where "Put Back" takes it from the Trash.
    "com.apple.trash.put-back.",
    // Finder's own notes while it copies.
    "com.apple.finder.copy",
    // A label encrypted per machine.
    "com.apple.metadata:kMDLabel_",
    "com.apple.metadata:kMDItemScreenCapture",
    // What the Photos library notes on its originals.
    "com.apple.assetsd.",
    // Which sync app holds it, and where it stands.
    "com.apple.file-provider",
    "com.apple.fileprovider.",
    "com.apple.clouddocs.",
    "com.apple.icloud.",
    "com.dropbox.",
    "user.com.dropbox.",
    "com.google.drivefs.",
];

/// Whether `name` is the system's own bookkeeping, which often differs between two ordinary
/// copies and which nobody would miss.
fn is_system_kept(name: &OsStr) -> bool {
    is_download_mark(name)
        || name.to_str().is_some_and(|name| {
            SYSTEM_KEPT.contains(&name)
                || SYSTEM_KEPT_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
                || never_follows_a_copy(name)
        })
}

/// Whether `name` ends in flags asking a copy to leave the attribute behind, so an ordinary copy
/// lacks it by design. Flags are the letters after a `#` (`<xattr_flags.h>`): `N` is never
/// copied, `B` only by a backup, `X` only by a save.
fn never_follows_a_copy(name: &str) -> bool {
    const EVERY_FLAG: &str = "CPNSBX";
    const LEAVE_BEHIND: [char; 3] = ['N', 'B', 'X'];
    name.rsplit_once('#')
        .is_some_and(|(_, flags)| flags.chars().all(|flag| EVERY_FLAG.contains(flag)) && flags.contains(LEAVE_BEHIND))
}

/// THE rule for what two files' metadata comparing says, over whatever reads it.
fn compare_attributes(
    left: &impl AttributeReader,
    right: &impl AttributeReader,
    stopped: &dyn Fn() -> bool,
) -> MetadataComparison {
    compared(left, right, stopped).unwrap_or_else(|e| {
        log::debug!(target: "metadata", "couldn't compare two files' metadata: {e}");
        MetadataComparison::Unknown
    })
}

/// [`compare_attributes`], a read that fails left to it. Anything but the tags differing ends
/// it; a tag difference waits for the rest, since only "nothing else differs" makes it the answer.
fn compared(
    left: &impl AttributeReader,
    right: &impl AttributeReader,
    stopped: &dyn Fn() -> bool,
) -> io::Result<MetadataComparison> {
    let counted =
        |side: Vec<OsString>| -> BTreeSet<OsString> { side.into_iter().filter(|name| !is_system_kept(name)).collect() };
    let (ours, theirs) = (counted(left.names()?), counted(right.names()?));
    let mut tags_differ = false;
    for name in ours.union(&theirs).filter(|name| *name != RESOURCE_FORK_XATTR) {
        if stopped() {
            return Ok(MetadataComparison::Unknown);
        }
        let our_value = if ours.contains(name) { left.value(name)? } else { None };
        let their_value = if theirs.contains(name) {
            right.value(name)?
        } else {
            None
        };
        if Meaning::of(name, our_value.as_deref()) == Meaning::of(name, their_value.as_deref()) {
            continue;
        }
        if name != FINDER_TAGS_XATTR {
            return Ok(MetadataComparison::OthersDiffer);
        }
        tags_differ = true;
    }
    let forked = |names: &BTreeSet<OsString>| names.contains(OsStr::new(RESOURCE_FORK_XATTR));
    let our_len = if forked(&ours) { left.fork_len()? } else { 0 };
    let their_len = if forked(&theirs) { right.fork_len()? } else { 0 };
    Ok(match compare_forks((left, our_len), (right, their_len), stopped)? {
        Forks::Differ => MetadataComparison::OthersDiffer,
        Forks::Stopped => MetadataComparison::Unknown,
        Forks::Match if tags_differ => MetadataComparison::TagsDiffer,
        Forks::Match => MetadataComparison::Same,
    })
}

enum Forks {
    Match,
    Differ,
    Stopped,
}

/// Two resource forks of the lengths given (0: none), a slice of each at a time.
fn compare_forks(
    (left, our_len): (&impl AttributeReader, u64),
    (right, their_len): (&impl AttributeReader, u64),
    stopped: &dyn Fn() -> bool,
) -> io::Result<Forks> {
    if our_len != their_len {
        return Ok(Forks::Differ);
    }
    let len = usize::try_from(our_len).map_err(io::Error::other)?;
    let mut ours = vec![0; len.min(FORK_SLICE)];
    let mut theirs = ours.clone();
    let mut at = 0;
    while at < len {
        if stopped() {
            return Ok(Forks::Stopped);
        }
        let slice = (len - at).min(FORK_SLICE);
        read_fork_slice(left, &mut ours[..slice], at)?;
        read_fork_slice(right, &mut theirs[..slice], at)?;
        if ours[..slice] != theirs[..slice] {
            return Ok(Forks::Differ);
        }
        at += slice;
    }
    Ok(Forks::Match)
}

/// Fills `slice` from the fork at `position`. A fork that ends early changed under the read.
fn read_fork_slice(side: &impl AttributeReader, slice: &mut [u8], position: usize) -> io::Result<()> {
    let mut filled = 0;
    while filled < slice.len() {
        match side.read_fork(&mut slice[filled..], position + filled)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            read => filled += read,
        }
    }
    Ok(())
}

/// What an attribute's value says, so two spellings of one thing compare equal.
#[derive(Debug, PartialEq, Eq)]
enum Meaning<'a> {
    /// Nothing: it isn't there, or it holds an empty value of its kind.
    Nothing,
    /// Finder tags, as a set: the order says nothing.
    Tags(BTreeSet<(String, u8)>),
    /// Text, out of its plist.
    Text(String),
    Bytes(Cow<'a, [u8]>),
}

impl<'a> Meaning<'a> {
    fn of(name: &OsStr, value: Option<&'a [u8]>) -> Self {
        let Some(value) = value else { return Self::Nothing };
        let known = match name.to_str() {
            Some(FINDER_TAGS_XATTR) => Self::of_tags(value),
            Some(FINDER_COMMENT_XATTR) => Self::of_comment(value),
            Some(FINDER_INFO_XATTR) => Self::of_finder_info(value),
            _ => None,
        };
        known.unwrap_or(Self::Bytes(Cow::Borrowed(value)))
    }

    fn of_tags(value: &[u8]) -> Option<Self> {
        let tags = decode_strict(value).ok()?;
        if tags.is_empty() {
            return Some(Self::Nothing);
        }
        Some(Self::Tags(
            tags.iter()
                .map(|tag| (tag_key(&tag.name).into_owned(), tag.color))
                .collect(),
        ))
    }

    fn of_comment(value: &[u8]) -> Option<Self> {
        let text = plist::Value::from_reader(io::Cursor::new(value)).ok()?.into_string()?;
        Some(if text.is_empty() {
            Self::Nothing
        } else {
            Self::Text(text)
        })
    }

    /// The type, the creator, and the flags a person or an app set. The rest is Finder's and the
    /// kernel's own: the tag color it mirrors, whether it has seen the file, whether it shows the
    /// extension (a save panel decides that by itself), where the icon sat, and the dates, IDs,
    /// and counters that share the block.
    fn of_finder_info(value: &[u8]) -> Option<Self> {
        /// On the desktop (0x0001), the label color (0x000E), "Hide extension" (0x0010), and
        /// "Finder has seen it" (0x0100).
        const FINDERS_OWN_FLAGS: u16 = 0x0001 | 0x000E | 0x0010 | 0x0100;
        let info: &[u8; 32] = value.try_into().ok()?;
        let flags = u16::from_be_bytes([info[8], info[9]]) & !FINDERS_OWN_FLAGS;
        let mut kept = info[..8].to_vec();
        kept.extend(flags.to_be_bytes());
        kept.extend(&info[24..26]);
        Some(if kept.iter().all(|byte| *byte == 0) {
            Self::Nothing
        } else {
            Self::Bytes(Cow::Owned(kept))
        })
    }
}

#[cfg(test)]
#[path = "compared_tests.rs"]
mod tests;

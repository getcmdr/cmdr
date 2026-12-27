//! The one answer to "is this still the same file?", asked right before a person's file goes or
//! gets replaced. A [`Stamp`] is how a file looked; [`Stamp::compare`] holds it to how it looks now.
//!
//! ❗ [`StillThe::CantTell`] is an answer of its own, and it keeps the file unless the caller
//! writes down why it may go. ❌ Never fold it into "same": two missing dates are equal, and on a
//! server without dates that would let a save of the same size go.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::{FileEntry, ListedNode};
use cmdr_fs::metadata::{CarriedMetadata, UserFlags};
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::Volume;

use super::super::ledger::{NodeId, WrittenIdentity};

/// What comparing two looks at one path came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StillThe {
    /// The same file, untouched.
    Same,
    /// Another file, or one somebody wrote to. So is one that says less, or more, than it did.
    Changed,
    /// Nothing differs, but without a size or a date a save may not show.
    CantTell,
}

/// How old a file on a server or phone must be when it's stamped: its clock is
/// whole seconds and may run a little behind this computer's.
const LISTED_SETTLE: Duration = Duration::from_secs(10);
/// The same on a local disk that keeps coarse dates (FAT's two seconds).
const COARSE_SETTLE: Duration = Duration::from_secs(2);
/// The same on a local disk with sub-millisecond dates, whose clock still moves
/// in ticks of a few milliseconds.
const FINE_SETTLE: Duration = Duration::from_millis(100);

/// What a local file's `lstat` says of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LocalStamp {
    pub(crate) size: u64,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) node: Option<NodeId>,
    /// The inode's change time, which a save that puts the old date back
    /// (`rsync -t`, `cp -p`) still moves. `None` where it proves nothing or
    /// moves without a save: Windows, a hard-linked file (deleting its other
    /// link moves it), and an online-only one (the compress's own read downloads
    /// it). `None` too where nobody asked ([`Stamp::of_stat`]).
    pub(crate) changed: Option<(i64, i64)>,
    /// The `._name` file beside it, which holds its tags on a disk that can't
    /// (FAT, exFAT, `cmdr_fs::apple_double`): macOS deletes it along with the file,
    /// so new tags are a change of the file, one no date of its own shows. `None` too where nobody
    /// asked.
    pub(crate) sidecar: Option<SidecarStamp>,
    /// Its flags. Not part of the comparison: a change of them moves `changed`.
    pub(crate) flags: UserFlags,
}

/// What an `lstat` of a file's `._name` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SidecarStamp {
    pub(crate) size: u64,
    pub(crate) modified: Option<SystemTime>,
}

impl LocalStamp {
    /// What `metadata`, `path`'s own `lstat`, says by itself.
    fn of_stat(path: &Path, metadata: &cmdr_fs::disk::Metadata) -> Self {
        Self {
            size: metadata.len(),
            modified: metadata.modified().ok(),
            node: WrittenIdentity::node_of_stat(path, metadata),
            changed: None,
            sidecar: None,
            flags: CarriedMetadata::of_local_stat(metadata).flags,
        }
    }
}

impl SidecarStamp {
    /// Asked on every disk, ❌ never behind a probe of what the disk keeps: a wrong
    /// "no" would lose tags, and an ordinary `._name` elsewhere only keeps its file.
    ///
    /// # Errors
    ///
    /// When the disk couldn't say, ❌ never read as "none there".
    fn beside(path: &Path) -> std::io::Result<Option<Self>> {
        let Some(name) = path.file_name() else { return Ok(None) };
        if name.as_encoded_bytes().starts_with(b"._") {
            return Ok(None);
        }
        let mut sidecar = std::ffi::OsString::from("._");
        sidecar.push(name);
        // allowed-std-join: the local disk's own path, beside a file it just named
        match cmdr_fs::disk::symlink_metadata(path.with_file_name(sidecar)) {
            Ok(metadata) => Ok(Some(Self {
                size: metadata.len(),
                modified: metadata.modified().ok(),
            })),
            // The second two: a name so long that the disk has no room for the `._`.
            Err(error)
                if matches!(
                    OsErrorClass::of_io(&error),
                    Some(OsErrorClass::NotFound | OsErrorClass::NameTooLong | OsErrorClass::InvalidArgument)
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

/// What a volume's row of a file says of it, listed or asked by a stat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ListedStamp {
    size: Option<u64>,
    /// The row is a link's own. A local disk gives such a row no size, and none is needed: a link
    /// holds nothing but where it leads, and pointing it elsewhere makes a new one with a new date.
    is_link: bool,
    /// Unix seconds, whole ones.
    modified_at: Option<u64>,
    node: Option<ListedNode>,
    /// `FileEntry::inode`, where the caller compares it ([`Stamp::of_source`]).
    inode: Option<u64>,
    /// When the file was made, of an original without a date of its own alone ([`Stamp::of_source`]): a
    /// camera may say when it took a photo and nothing else. It shows another file, ❌ never a save.
    created_at: Option<u64>,
    /// The date by a local file's own `lstat`, where the caller asked ([`Stamp::dated_on_disk`]):
    /// finer than the row's whole seconds.
    on_disk: Option<SystemTime>,
}

/// How a file looked, by the most exact answer its volume has: an `lstat` on a
/// local disk, else its row.
///
/// Both looks have to ask the same way: a row says less than an `lstat`, and an object store's
/// listing gives another date than its stat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stamp {
    Local(LocalStamp),
    Listed(ListedStamp),
}

impl Stamp {
    /// The file `entry` describes. Epoch 0 counts as no date: a server without one fills the field
    /// with it.
    pub(crate) fn of_listed(entry: &FileEntry) -> Self {
        Self::Listed(ListedStamp {
            size: entry.size,
            is_link: entry.is_symlink,
            modified_at: entry.modified_at.filter(|seconds| *seconds > 0),
            node: entry.node_id,
            inode: None,
            created_at: None,
            on_disk: None,
        })
    }

    /// [`Self::of_listed`] for an original a move carries off `volume`, with the inode a phone or a
    /// hard-linked local file has too. A local disk always has a date, so its epoch 0 is one, and a
    /// row without one means a date before 1970, which no row can hold: a save would bring a later one.
    ///
    /// ❌ Not for a look kept past the operation: a phone numbers its files anew each time it connects.
    pub(crate) fn of_source(volume: &dyn Volume, entry: &FileEntry) -> Self {
        let modified_at = if volume.supports_local_fs_access() {
            Some(entry.modified_at.unwrap_or_default())
        } else {
            entry.modified_at.filter(|seconds| *seconds > 0)
        };
        Self::Listed(ListedStamp {
            size: entry.size,
            is_link: entry.is_symlink,
            modified_at,
            node: entry.node_id,
            inode: entry.inode,
            created_at: entry.created_at.filter(|_| modified_at.is_none()),
            on_disk: None,
        })
    }

    /// This row's look with the date that the file's own `lstat` gives. ❗ Without it a local file
    /// saved twice within a second, at the same length, looks untouched. `None` for a volume that
    /// isn't a local disk.
    #[must_use]
    pub(crate) fn dated_on_disk(self, on_disk: Option<SystemTime>) -> Self {
        match self {
            Self::Listed(row) => Self::Listed(ListedStamp { on_disk, ..row }),
            Self::Local(_) => self,
        }
    }

    /// [`Self::of_source`] for the file at `path` that looked like `before` earlier in the move.
    ///
    /// ❗ A local row numbers a file only while it has several names, so deleting the others takes the
    /// number out of the last one's row. That's no save, but a file saved by rename loses it too, so
    /// the disk is asked which file is there.
    pub(crate) async fn of_source_since(before: &Self, volume: &dyn Volume, path: &AppPath, entry: &FileEntry) -> Self {
        let now = Self::of_source(volume, entry);
        match (before, now) {
            (Self::Listed(ListedStamp { inode: Some(_), .. }), Self::Listed(row @ ListedStamp { inode: None, .. })) => {
                let node = volume.node_identity(path).await.ok().flatten();
                Self::Listed(ListedStamp {
                    inode: node.map(|node| node.inode),
                    ..row
                })
            }
            _ => now,
        }
    }

    /// The local file at `path` by what `metadata`, its own `lstat`, says alone: its change time and
    /// its `._name` aren't asked about. For a caller that looks twice within one operation.
    pub(crate) fn of_stat(path: &Path, metadata: &cmdr_fs::disk::Metadata) -> Self {
        Self::Local(LocalStamp::of_stat(path, metadata))
    }

    /// The local file at `path`, the link itself for a link. A syscall: call it
    /// off the async runtime.
    pub(crate) fn of_local(path: &Path) -> std::io::Result<Self> {
        let metadata = cmdr_fs::disk::symlink_metadata(path)?;
        let changed =
            crate::local_disk::change_time(&metadata).filter(|_| !cmdr_fs::cloud_files::is_online_only_at(path));
        Ok(Self::Local(LocalStamp {
            changed,
            sidecar: SidecarStamp::beside(path)?,
            ..LocalStamp::of_stat(path, &metadata)
        }))
    }

    /// Whether `now` is the same file, untouched, as far as both can say.
    pub(crate) fn compare(&self, now: &Self) -> StillThe {
        let (alike, shows_saves) = match (self, now) {
            (Self::Local(before), Self::Local(now)) => (
                before.size == now.size
                    && before.modified == now.modified
                    && before.node == now.node
                    && (before.changed.is_none() || before.changed == now.changed)
                    && before.sidecar == now.sidecar,
                before.modified.is_some() && before.sidecar.is_none_or(|sidecar| sidecar.modified.is_some()),
            ),
            (Self::Listed(before), Self::Listed(now)) => {
                let shows_saves = (before.size.is_some() || before.is_link) && before.modified_at.is_some();
                (before == now, shows_saves)
            }
            _ => (false, false),
        };
        match (alike, shows_saves) {
            (false, _) => StillThe::Changed,
            (true, true) => StillThe::Same,
            (true, false) => StillThe::CantTell,
        }
    }

    /// [`Self::compare`] for a row alone, which holds no [`Self::dated_on_disk`]. Good for a first
    /// pass over a listing, ❌ never for the last look before a delete.
    pub(crate) fn compare_with_a_row(&self, now: &Self) -> StillThe {
        self.dated_on_disk(None).compare(now)
    }

    /// [`Self::compare`] for a file asked by a stat after a listing had cleared it. Only a listing may
    /// give the node number (SMB), so that one counts where both have it.
    pub(crate) fn compare_with_a_stat(&self, now: &Self) -> StillThe {
        match (self, now) {
            (Self::Listed(before), Self::Listed(ListedStamp { node: None, .. })) => {
                Self::Listed(ListedStamp { node: None, ..*before }).compare(now)
            }
            _ => self.compare(now),
        }
    }

    /// Its size, where its volume said one.
    pub(crate) fn size(&self) -> Option<u64> {
        match self {
            Self::Local(LocalStamp { size, .. }) => Some(*size),
            Self::Listed(ListedStamp { size, .. }) => *size,
        }
    }

    /// Whether the date is all that's missing here: a plain file whose volume gave its size and a number
    /// of its own. Then [`StillThe::CantTell`] means that the date was missing again and everything else
    /// was the same. ❗ A file without any number isn't one: another file of its size would look alike.
    pub(crate) fn knows_all_but_its_date(&self) -> bool {
        match self {
            Self::Local(_) => false,
            Self::Listed(ListedStamp {
                size,
                is_link,
                modified_at,
                node,
                inode,
                created_at: _,
                on_disk,
            }) => {
                size.is_some()
                    && !is_link
                    && modified_at.is_none()
                    && on_disk.is_none()
                    && (node.is_some() || inode.is_some())
            }
        }
    }

    /// Whether a save made after `read_from` would show: the file needs a date,
    /// and one far enough back that the save can't land on the same clock tick.
    pub(crate) fn shows_a_save_after(&self, read_from: SystemTime) -> bool {
        match self {
            Self::Local(LocalStamp { modified, sidecar, .. }) => {
                local_date_settled(*modified, read_from)
                    && sidecar.is_none_or(|sidecar| local_date_settled(sidecar.modified, read_from))
            }
            Self::Listed(ListedStamp { modified_at, .. }) => modified_at
                .and_then(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)))
                .is_some_and(|modified| settled(modified, LISTED_SETTLE, read_from)),
        }
    }
}

fn settled(modified: SystemTime, settle: Duration, read_from: SystemTime) -> bool {
    modified.checked_add(settle).is_some_and(|settled| settled <= read_from)
}

fn local_date_settled(modified: Option<SystemTime>, read_from: SystemTime) -> bool {
    modified.is_some_and(|modified| {
        // A date before 1970 has no sub-second part to read, so it counts as coarse
        let nanos = modified.duration_since(UNIX_EPOCH).unwrap_or_default().subsec_nanos();
        let coarse = nanos.is_multiple_of(1_000_000);
        settled(modified, if coarse { COARSE_SETTLE } else { FINE_SETTLE }, read_from)
    })
}

#[cfg(test)]
#[path = "stamp_tests.rs"]
mod tests;

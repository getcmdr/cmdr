//! Whether a link made since a copy leads one of its two ends to the other, so that a stat of
//! the original answers for the copy or the other way around (`DETAILS.md` § "A link made since
//! the copy").
//!
//! **Data-safety-critical.** Copy a big folder to another drive, delete it, and link its old
//! place to the copy: "the original" is then the copy itself, at the same size and date, and
//! the undo would delete the only bytes there are.

use std::collections::HashSet;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::staging::SYNC_SET_ASIDE_ROOT;
use cmdr_fs::volume::{BackendKind, EntryKind, Volume, VolumeError};

use super::super::store::RollbackUnit;
use super::super::types::SkipReason;
use super::runner::RollbackRunner;
use super::target::removal_target;
use crate::rt::Instant;

/// How long a checked way holds. Short, since what was seen before a pause authorizes no delete,
/// and long enough that a big copy's undo asks a server once in a while, never per file.
const CHECKED_HOLDS: Duration = Duration::from_secs(5);

/// What one run remembers about the ways to a copy's two ends, and to where a move's items
/// came from.
pub(super) struct LinksSinceCopy {
    /// When the copy started, in Unix seconds.
    copied_at: i64,
    to_originals: Option<Checked>,
    to_copies: Option<Checked>,
    to_homes: Option<Checked>,
    /// The folders the operation made, so far as the undo has read their rows.
    made: HashSet<AppPathBuf>,
}

/// The folder whose whole way was checked last. An operation's rows come folder by folder, so
/// most items ask nothing.
struct Checked {
    folder: AppPathBuf,
    at: Instant,
    /// How many folders from the top weren't asked about ([`LinksSinceCopy::lead_home`]).
    unasked: usize,
    /// The newest link date that passed.
    passes: i64,
}

/// What a way is checked by, beyond the links' own dates.
// DEFAULT-OK: every folder, by its date alone.
#[derive(Clone, Copy, Default)]
struct Asking<'a> {
    /// How many folders from the top need no question.
    unasked: usize,
    /// Who says when a link was last put where it is, on this computer's disks.
    placed: Option<&'a dyn RollbackRunner>,
}

impl LinksSinceCopy {
    pub(super) fn new(copied_at: i64) -> Self {
        Self {
            copied_at,
            to_originals: None,
            to_copies: None,
            to_homes: None,
            made: HashSet::new(),
        }
    }

    /// `Ok` when there's no link at all, however old, at `path` on `volume` or on the way to it.
    ///
    /// For a file whose volume can't say which node it is: only the links tell then that the
    /// path doesn't lead to another file by now, and a link's date is a weak word for that. One
    /// moved into place keeps its old date, and a server's clock isn't this computer's.
    pub(super) async fn none_leads_to(volume: &dyn Volume, path: &AppPath) -> Result<(), SkipReason> {
        let any = Self::new(i64::MIN);
        any.made_before(volume, path, SkipReason::Drift, Asking::default())
            .await?;
        any.way_made_before(volume, path, None, SkipReason::Drift, Asking::default())
            .await
            .map(|_way| ())
    }

    /// Notes a folder the operation made: a link there now is newer than the operation, whatever
    /// its date says (one moved into place keeps its own).
    pub(super) fn note_made(&mut self, folder: &AppPath) {
        self.made.insert(folder.to_owned());
    }

    /// When the copy started, in Unix seconds.
    pub(super) fn copied_at(&self) -> i64 {
        self.copied_at
    }

    /// Drops what's known, so the next item's ways are checked whole again. ❗ Before every
    /// retry: a way seen clear before a wait says nothing about what was linked during it.
    pub(super) fn forget(&mut self) {
        self.to_originals = None;
        self.to_copies = None;
        self.to_homes = None;
    }

    /// `Ok` when `unit`'s two ends are the two files the copy left: no link made since it sits on
    /// the way to either, or at the original's place. A newer link is
    /// [`SkipReason::OriginalGone`] on the original's side and [`SkipReason::Drift`] on the
    /// copy's; one whose date can't be told is [`SkipReason::UnverifiablePrecondition`]. An older
    /// link is how the copy itself got there (a home folder on another drive, a cloud folder), so
    /// it says nothing.
    ///
    /// ❗ By the link's age, ❌ never by where it leads: a share or a second mount can show the
    /// copy under a path nothing here can tie to it.
    pub(super) async fn keep_the_ends_apart(
        &mut self,
        source: &dyn Volume,
        dest: &dyn Volume,
        unit: &RollbackUnit,
    ) -> Result<(), SkipReason> {
        if can_lead_to(source, dest) {
            let original: &AppPath = &unit.source_path;
            let gone = SkipReason::OriginalGone;
            self.made_before(source, original, gone, Asking::default()).await?;
            self.to_originals = self
                .way_made_before(source, original, self.to_originals.as_ref(), gone, Asking::default())
                .await?;
        }
        // A row that names the node it landed as was already checked against it. A link AT the
        // copy's own place is fine: a removal takes the link, never what it leads to.
        if unit.dest_identity.is_none() && can_lead_to(dest, source) {
            self.to_copies = self
                .way_made_before(
                    dest,
                    removal_target(unit).1,
                    self.to_copies.as_ref(),
                    SkipReason::Drift,
                    Asking::default(),
                )
                .await?;
        }
        Ok(())
    }

    /// `Ok` when the path at `folder` still leads to the folder the operation made there: a
    /// folder, with no link made since on the way to it. An empty folder says nothing else
    /// about itself, so without this one of the same name somewhere else would pass for it.
    pub(super) async fn reach_the_folder_made(
        &mut self,
        volume: &dyn Volume,
        folder: &AppPath,
    ) -> Result<(), SkipReason> {
        if !can_lead_to(volume, volume) {
            return Ok(());
        }
        match volume.entry_kind(folder).await {
            // The operation made a folder, so a link here is newer whatever its date says.
            Ok(EntryKind::Symlink) => return Err(SkipReason::Drift),
            Ok(_) | Err(VolumeError::NotFound(_)) => {}
            Err(_) => return Err(SkipReason::UnverifiablePrecondition),
        }
        self.to_copies = self
            .way_made_before(
                volume,
                folder,
                self.to_copies.as_ref(),
                SkipReason::Drift,
                Asking::default(),
            )
            .await?;
        Ok(())
    }

    /// `Ok` when an item put back at `home` lands in the folder it left: no link made since the
    /// operation started stands on the way. One is [`SkipReason::RestoreTargetOccupied`], since it
    /// has the name of a folder the item needs. `from` is where the item is now, where that's on
    /// the same volume.
    ///
    /// The folders tell before any date does:
    /// - **One that `from` lies in too** is no question. The item was found through it, so going
    ///   home through it stays where the item is.
    /// - **One a synchronize kept above the item it set aside** (`photos/one.jpg`, under its dated
    ///   folder) was a folder when the item left, since a walk goes through no link. So a link
    ///   there is newer, whatever its date or a server's clock says. ❌ Not for a person's own move,
    ///   which can go through a link: `Dropbox/x` moved to `backup/Dropbox/x` comes home.
    ///
    /// Any other link goes by its date, and on this computer's disks by when it was put there as
    /// well (`RollbackRunner::link_placed_at`): one moved into place keeps an older date. ❗ The very
    /// second the operation started counts as newer: a synchronize's parts share one start, and the
    /// link that replaced a folder can land within it.
    pub(super) async fn lead_home(
        &mut self,
        runner: &dyn RollbackRunner,
        volume: &dyn Volume,
        home: &AppPath,
        from: Option<&AppPath>,
    ) -> Result<(), SkipReason> {
        if !can_lead_to(volume, volume) {
            return Ok(());
        }
        let shared = from.map_or(0, |from| shared_folders(from, home));
        let passes = if from.is_some_and(|from| set_aside_whole(from, home, shared)) {
            i64::MIN
        } else {
            self.copied_at.saturating_sub(1)
        };
        let asking = Asking {
            unasked: shared,
            placed: Some(runner),
        };
        self.to_homes = Self::new(passes)
            .way_made_before(
                volume,
                home,
                self.to_homes.as_ref(),
                SkipReason::RestoreTargetOccupied,
                asking,
            )
            .await?;
        Ok(())
    }

    /// Checks every folder above `path`, up to the volume's root, to the first one `asking` leaves
    /// out, or to one under `known`, and answers what's known now.
    async fn way_made_before(
        &self,
        volume: &dyn Volume,
        path: &AppPath,
        known: Option<&Checked>,
        newer: SkipReason,
        asking: Asking<'_>,
    ) -> Result<Option<Checked>, SkipReason> {
        let Some(folder) = path.parent() else {
            return Ok(None);
        };
        let mut seen_at = crate::rt::now();
        let known = known.filter(|known| {
            seen_at.duration_since(known.at) < CHECKED_HOLDS
                && known.unasked <= asking.unasked
                && known.passes <= self.copied_at
        });
        let mut next = Some(folder);
        while let Some(above) = next.filter(|above| *above != volume.root() && above.names().count() > asking.unasked) {
            if let Some(known) = known.filter(|known| known.folder.starts_with(above)) {
                // As old as its oldest part.
                seen_at = known.at;
                break;
            }
            self.made_before(volume, above, newer, asking).await?;
            next = above.parent();
        }
        Ok(Some(Checked {
            folder: folder.to_owned(),
            at: seen_at,
            unasked: asking.unasked,
            passes: self.copied_at,
        }))
    }

    /// `Ok` unless `path` is a link made since the copy (`newer`), or one that can't be told.
    async fn made_before(
        &self,
        volume: &dyn Volume,
        path: &AppPath,
        newer: SkipReason,
        asking: Asking<'_>,
    ) -> Result<(), SkipReason> {
        match volume.entry_kind(path).await {
            Ok(EntryKind::Symlink) if self.made.contains(path) => return Err(newer),
            Ok(EntryKind::Symlink) => {}
            // What's below it answered, so a folder the volume has no row for is no link.
            Ok(_) | Err(VolumeError::NotFound(_)) => return Ok(()),
            Err(_) => return Err(SkipReason::UnverifiablePrecondition),
        }
        if let Some(runner) = asking.placed
            && volume.backend_kind() == BackendKind::Local
            && runner
                .link_placed_at(volume, path)
                .await
                .is_some_and(|placed| placed > self.copied_at)
        {
            return Err(newer);
        }
        match link_modified(volume, path).await {
            Ok(Some(made)) if made as i64 <= self.copied_at => Ok(()),
            Ok(Some(_)) => Err(newer),
            Ok(None) | Err(_) => Err(SkipReason::UnverifiablePrecondition),
        }
    }
}

/// The date of the link at `path` itself. A disk's stat says it; a server's may answer for what
/// the link leads to (SFTP, SMB, NFS), so there the folder's listing does.
async fn link_modified(volume: &dyn Volume, path: &AppPath) -> Result<Option<u64>, VolumeError> {
    if volume.backend_kind() == BackendKind::Local {
        let link: FileEntry = volume.get_metadata(path).await?;
        return Ok(link.modified_at.filter(|_| link.is_symlink));
    }
    let Some(folder) = path.parent() else {
        return Ok(None);
    };
    let listed = volume.list_directory(folder, None).await?;
    let link = listed
        .iter()
        .find(|entry| entry.is_symlink && entry.path.as_app_path() == path);
    Ok(link.and_then(|link| link.modified_at))
}

/// How many folders above `home`, from the top, `from` lies in too.
fn shared_folders(from: &AppPath, home: &AppPath) -> usize {
    let (Some(from), Some(home)) = (from.parent(), home.parent()) else {
        return 0;
    };
    if !from.same_root(home) {
        return 0;
    }
    from.names().zip(home.names()).take_while(|(a, b)| a == b).count()
}

/// Whether a synchronize set `home` aside at `from`, below the `shared` folders of both, with every
/// folder above it kept.
fn set_aside_whole(from: &AppPath, home: &AppPath, shared: usize) -> bool {
    let mut below = from.names().skip(shared);
    if !below
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(SYNC_SET_ASIDE_ROOT))
    {
        return false;
    }
    let (left, kept) = (below.count(), home.names().count() - shared);
    left > kept
        && from
            .names()
            .skip(shared + 1 + left - kept)
            .eq(home.names().skip(shared))
}

/// Whether a link on `from` could lead to something on `to` at all, so that an undo asks only
/// where it matters: a disk's link reaches anything mounted, a server's or a phone's only what's
/// on it, ❌ never this computer's disk, and the rest keep no links.
pub(super) fn can_lead_to(from: &dyn Volume, to: &dyn Volume) -> bool {
    match from.backend_kind() {
        BackendKind::Local => true,
        BackendKind::Smb | BackendKind::Sftp | BackendKind::Nfs | BackendKind::Adb => to.local_path().is_none(),
        BackendKind::Webdav
        | BackendKind::S3
        | BackendKind::Mtp
        | BackendKind::Archive
        | BackendKind::GitPortal
        | BackendKind::Restic
        | BackendKind::ShareList => false,
    }
}

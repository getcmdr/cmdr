//! The last look at a move's originals, right before their delete (#2531): a folder's listing is as
//! old as all the deletes since, and someone may have saved one of its files meanwhile. `../DETAILS.md`
//! § "Each original is asked about right before it goes".

use std::collections::HashMap;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeError;

use super::super::listed_name::listed_path;
use super::super::source_ledger::SourceLedger;
use super::super::transfer_error::{AtPath, PathedVolumeError};
use super::{FolderLeftovers, Sweep};
use crate::mounted_dates::Settled;
use crate::removal::{ListingAge, Stamp, StillThe};

/// What the volume says of an original when asked again.
enum Now {
    Row(Box<FileEntry>),
    Gone,
    /// It didn't say.
    Unanswered,
}

/// How a folder's files are asked about, and what a phone last said of them.
pub(super) struct FolderRows {
    age: ListingAge,
    /// The rows of a listing since the one that cleared the files, by path.
    since: Option<HashMap<AppPathBuf, FileEntry>>,
}

impl FolderRows {
    /// For a listing that cleared the files and is as old as `age`.
    pub(super) fn cleared_by(age: ListingAge) -> Self {
        Self { age, since: None }
    }
}

impl Sweep<'_> {
    /// The ones among `files`, of the folder `dir`, that are still what the move carried; the
    /// others are counted in `left`. The listing had cleared them all.
    ///
    /// ❗ Nothing slow between this and the delete.
    ///
    /// # Errors
    ///
    /// When the volume went away or the operation stopped, ❌ never read as an answer.
    pub(super) async fn still_as_carried(
        &self,
        ledger: &SourceLedger,
        dir: &AppPath,
        files: &[AppPathBuf],
        rows: &mut FolderRows,
        left: &mut FolderLeftovers,
    ) -> Result<LastLook, PathedVolumeError> {
        let mut look = LastLook {
            going: Vec::with_capacity(files.len()),
            stays: false,
        };
        // An object store answers for a whole batch in about one request, and its stats give
        // another date than its listings.
        let batch = match self.volume.delete_batch_size() {
            Some(_) => Some(by_path(dir, self.volume.list_files_again(dir, files).await)?),
            None => None,
        };
        // A phone has no stat of one file, so its folder is listed again once the last listing is old.
        let by_listing = batch.is_none() && self.volume.stat_lists_the_parent();
        if by_listing && rows.age.is_stale() {
            let age = ListingAge::asking_now();
            rows.since = Some(by_path(dir, self.volume.list_directory_as_source(dir).await)?);
            rows.age = age.answered();
        }
        for file in files {
            let asked_alone = batch.is_none() && !by_listing;
            let now = match (&batch, &rows.since) {
                (Some(listed), _) => in_listing(listed, file),
                (None, Some(listed)) if by_listing => in_listing(listed, file),
                // The listing that cleared it is the last look.
                (None, None) if by_listing => {
                    look.going.push(file.clone());
                    continue;
                }
                _ => self.ask_again(file).await?,
            };
            match (now, ledger.files.get(file)) {
                (Now::Row(row), Some(before)) => match self.judge(before, file, &row, asked_alone).await {
                    StillThe::Same
                        if self
                            .held
                            .is_some_and(|held| !held.holds_listed_flags(&**self.volume, &row)) =>
                    {
                        left.not_held += 1;
                        look.stays = true;
                    }
                    StillThe::Same => look.going.push(file.clone()),
                    StillThe::Changed => {
                        left.changed += 1;
                        look.stays = true;
                    }
                    StillThe::CantTell => {
                        left.unproven += 1;
                        look.stays = true;
                    }
                },
                // Somebody else took it, or a delete whose answer was lost: the destination has the
                // only copy, so the history has to know it. ❌ Not deleted by its name: a file that
                // turns up there by then is nobody's to take.
                (Now::Gone, _) => {
                    self.removals.asked_for(std::slice::from_ref(file));
                    left.read_gone = true;
                }
                (Now::Unanswered, _) | (Now::Row(_), None) => {
                    left.unproven += 1;
                    look.stays = true;
                }
            }
        }
        Ok(look)
    }

    /// Whether the carried `link`, which its folder's listing had as `listed`, still leads where it did.
    ///
    /// ❗ By the folder's listing, ❌ never a stat: on SFTP and NFS that one answers for what the link
    /// leads to. A listing that got old while a neighbor's files went is taken again.
    pub(super) async fn link_as_carried(
        &self,
        ledger: &SourceLedger,
        dir: &AppPath,
        link: &AppPath,
        listed: &FileEntry,
        rows: &mut FolderRows,
    ) -> Result<StillThe, PathedVolumeError> {
        // A link to a folder that the walk went through has no stamp: only its target was copied.
        let Some(before) = ledger.files.get(link) else {
            return Ok(StillThe::Same);
        };
        if rows.age.is_stale() {
            let age = ListingAge::asking_now();
            rows.since = Some(by_path(dir, self.volume.list_directory_as_source(dir).await)?);
            rows.age = age.answered();
        }
        let now = match &rows.since {
            // Gone by now, which its delete finds out.
            Some(since) => match since.get(link) {
                Some(row) => row,
                None => return Ok(StillThe::Same),
            },
            None => listed,
        };
        Ok(before.compare(&Stamp::of_source_since(before, &**self.volume, link, now).await))
    }

    /// Whether `file`, which `now` describes, is still what the move carried. `by_a_stat`: it's a stat's
    /// answer about a file that a listing had cleared.
    async fn judge(&self, before: &Stamp, file: &AppPath, now: &FileEntry, by_a_stat: bool) -> StillThe {
        if now.is_directory || now.is_symlink {
            return StillThe::Changed;
        }
        let now = Stamp::of_source_since(before, &**self.volume, file, now).await;
        if by_a_stat {
            before.compare_with_a_stat(&now)
        } else {
            before.compare(&now)
        }
    }

    async fn ask_again(&self, file: &AppPath) -> Result<Now, PathedVolumeError> {
        // On a mounted share a save may show only once the file is opened.
        if self.state.settle_date(&**self.volume, file).await == Settled::Refused {
            return Ok(Now::Unanswered);
        }
        match self.volume.get_metadata(file).await {
            Ok(row) => Ok(Now::Row(Box::new(row))),
            Err(VolumeError::NotFound(_)) => Ok(Now::Gone),
            Err(e) if e.transport_fault().is_some() || matches!(e, VolumeError::Cancelled(_)) => Err(e).at_source(file),
            Err(e) => {
                log::warn!(
                    target: "move",
                    "source sweep: {} stays, its volume didn't answer for it: {}",
                    LogPrivate::path(file),
                    LogError(&e)
                );
                Ok(Now::Unanswered)
            }
        }
    }
}

/// What [`Sweep::still_as_carried`] found.
pub(super) struct LastLook {
    pub(super) going: Vec<AppPathBuf>,
    /// Something of it has to stay.
    pub(super) stays: bool,
}

fn in_listing(listed: &HashMap<AppPathBuf, FileEntry>, file: &AppPath) -> Now {
    match listed.get(file) {
        Some(row) => Now::Row(Box::new(row.clone())),
        None => Now::Gone,
    }
}

/// The rows of `dir`'s listing by their paths, none when the folder is gone.
fn by_path(
    dir: &AppPath,
    listed: Result<Vec<FileEntry>, VolumeError>,
) -> Result<HashMap<AppPathBuf, FileEntry>, PathedVolumeError> {
    let rows = match listed {
        Ok(rows) => rows,
        Err(VolumeError::NotFound(_)) => Vec::new(),
        Err(e) => return Err(e).at_source(dir),
    };
    let mut by_path = HashMap::with_capacity(rows.len());
    for row in rows {
        // A row whose path climbs was never cleared (`Sweep::advance`), so nobody asks for it.
        if let Ok(path) = listed_path(&row).map(std::borrow::Cow::into_owned) {
            by_path.insert(path, row);
        }
    }
    Ok(by_path)
}

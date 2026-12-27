//! The last look at a move's originals, right before their delete (#2531): a folder's listing is as
//! old as all the deletes since, and someone may have saved one of its files meanwhile. `../DETAILS.md`
//! § "Each original is asked about right before it goes".

use std::collections::HashMap;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeError;
use futures_util::future::join_all;

use super::super::listed_name::listed_path;
use super::super::source_ledger::SourceLedger;
use super::super::transfer_error::{AtPath, PathRole, PathedVolumeError};
use super::{Cut, FolderLeftovers, Sweep, note_outcome};
use crate::mounted_dates::Settled;
use crate::removal::{
    GroupEnd, ListingAge, Stamp, StillThe, Stop, Turn, earns_a_turn_alone, ends_the_sweep, settle_group, side_by_side,
};

/// What the volume says of an original when asked again.
enum Now {
    Row(Box<FileEntry>),
    Gone,
    /// It didn't say.
    Unanswered,
}

/// What became of a carried link.
pub(super) enum LinkNow {
    There(StillThe),
    Gone,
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

/// Why a carried file stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    Changed,
    Unproven,
    NotHeld,
}

/// Where [`Sweep::take_group`] notes what stays in the folder it's in.
pub(super) struct Notes<'n> {
    pub(super) left: &'n mut FolderLeftovers,
    pub(super) remains: &'n mut bool,
    pub(super) first_failure: &'n mut Option<PathedVolumeError>,
}

impl Sweep<'_> {
    /// Takes `files`, of the folder `dir`, side by side, each only if it's still what the move
    /// carried. The listing had cleared them all.
    ///
    /// # Errors
    ///
    /// When the volume went away or the operation stopped, ❌ never read as an answer. Every file that
    /// went by then is noted. One the volume refuses to delete is no such end: `notes` has it.
    pub(super) async fn take_group(
        &self,
        ledger: &SourceLedger,
        dir: &AppPath,
        files: &[AppPathBuf],
        rows: &mut FolderRows,
        notes: &mut Notes<'_>,
    ) -> Result<(), Cut> {
        let turns = if self.volume.delete_batch_size().is_some() {
            self.take_batch(ledger, dir, files).await?
        } else {
            if !self.asks_by_itself() {
                self.refresh_listing(dir, rows).await?;
            }
            let rows = &*rows;
            side_by_side(files, |file| self.take(ledger, file, rows)).await
        };
        let alone = earns_a_turn_alone(&**self.volume, files.len());
        for (file, mut error) in settle(files, turns, notes)? {
            if alone {
                if self.halts() {
                    return Err(Cut::Halted);
                }
                let file = std::slice::from_ref(file);
                // What it wears was asked before the whole group went.
                if self.held_among(file, &[], notes.left).await?.is_empty() {
                    *notes.remains = true;
                    continue;
                }
                if !self.asks_by_itself() {
                    self.refresh_listing(dir, rows).await?;
                }
                let turn = self.take(ledger, &file[0], rows).await;
                match settle(file, vec![turn], notes)?.pop() {
                    Some((_, again)) => error = again,
                    None => continue,
                }
            }
            let refused = PathedVolumeError::new(PathRole::Source, file, error);
            note_outcome(Err(refused), notes.remains, notes.first_failure);
        }
        Ok(())
    }

    /// Asks about `file` once more, and deletes it if it's still what the move carried.
    ///
    /// ❗ Nothing slow between the two.
    async fn take(&self, ledger: &SourceLedger, file: &AppPath, rows: &FolderRows) -> Turn<Kept> {
        // First, so nothing slow comes between the file's own look and its delete.
        match self.copy_stands(file).await {
            Ok(true) => {}
            Ok(false) => return Turn::Stays(Kept::Unproven),
            Err(error) => return Turn::not_sent(error),
        }
        let kept = if self.asks_by_itself() {
            match self.ask_again(file).await {
                Ok(now) => self.judge_now(ledger, file, now, true).await,
                Err(error) => return Turn::not_sent(error),
            }
        } else {
            match &rows.since {
                Some(listed) => self.judge_now(ledger, file, in_listing(listed, file), false).await,
                // The listing that cleared it is the last look.
                None => None,
            }
        };
        // Asking takes a request of its own, so a Cancel can have come meanwhile. A stop cuts a look
        // short, so its answer says nothing then.
        if self.halts() {
            return Turn::Halted;
        }
        if let Some(kept) = kept {
            return kept;
        }
        if !self.may_still_take() {
            return Turn::Stays(Kept::Unproven);
        }
        let unlocked = self.locked.unlock_at(file);
        let answer = self.remove_files(std::slice::from_ref(&file.to_owned())).await.pop();
        let turn = Turn::of_delete(answer.unwrap_or(Err(VolumeError::NotSupported)));
        if matches!(turn, Turn::Went) {
            unlocked.gone();
        }
        turn
    }

    /// One [`Turn`] for each of `files` on an object store, which answers for a whole batch in about
    /// one request, and deletes it in one. Its stats give another date than its listings.
    async fn take_batch(
        &self,
        ledger: &SourceLedger,
        dir: &AppPath,
        files: &[AppPathBuf],
    ) -> Result<Vec<Turn<Kept>>, PathedVolumeError> {
        let standing = join_all(files.iter().map(|file| self.copy_stands(file))).await;
        let standing: Vec<bool> = standing.into_iter().collect::<Result<_, _>>().at_source(dir)?;
        let listed = by_path(dir, self.volume.list_files_again(dir, files).await)?;
        let mut kept = Vec::with_capacity(files.len());
        for (file, copy_stands) in files.iter().zip(standing) {
            if !copy_stands || !self.may_still_take() {
                kept.push(Some(Turn::Stays(Kept::Unproven)));
                continue;
            }
            kept.push(self.judge_now(ledger, file, in_listing(&listed, file), false).await);
        }
        if self.halts() {
            return Ok(files.iter().map(|_| Turn::Halted).collect());
        }
        let cleared = files.iter().zip(&kept).filter(|(_, kept)| kept.is_none());
        let going: Vec<AppPathBuf> = cleared.map(|(file, _)| file.clone()).collect();
        let mut answers = match going.is_empty() {
            true => Vec::new(),
            false => self.remove_files(&going).await,
        }
        .into_iter();
        // One answer per file is the trait's contract, so a missing one is nobody's "it went".
        let mut went = || Turn::of_delete(answers.next().unwrap_or(Err(VolumeError::NotSupported)));
        Ok(kept.into_iter().map(|kept| kept.unwrap_or_else(&mut went)).collect())
    }

    /// Whether nothing about `file`'s copy speaks against taking it: only one without a date is asked about.
    async fn copy_stands(&self, file: &AppPath) -> Result<bool, VolumeError> {
        match self.undated {
            Some(check) => check.copy_stands(file).await,
            None => Ok(true),
        }
    }

    /// Whether each file is asked about by itself. On a phone a listing speaks for a dated one, since it
    /// has no stat of one file that a listing doesn't answer. ❗ An undated one is asked by its number
    /// there too: another file of its size shows by nothing else, and the delete is for good.
    fn asks_by_itself(&self) -> bool {
        !self.volume.stat_lists_the_parent() || self.undated.is_some()
    }

    /// Lists `dir` again once `rows` are old, on a phone.
    async fn refresh_listing(&self, dir: &AppPath, rows: &mut FolderRows) -> Result<(), PathedVolumeError> {
        if self.volume.stat_lists_the_parent() && rows.age.is_stale() {
            let age = ListingAge::asking_now();
            rows.since = Some(by_path(dir, self.volume.list_directory_as_source(dir).await)?);
            rows.age = age.answered();
        }
        Ok(())
    }

    /// What `now` leaves of `file`'s turn; `None` for one that may go. `by_a_stat`: as in
    /// [`Self::judge`].
    async fn judge_now(&self, ledger: &SourceLedger, file: &AppPath, now: Now, by_a_stat: bool) -> Option<Turn<Kept>> {
        let kept = match (now, ledger.files.get(file)) {
            (Now::Row(row), Some(before)) => match self.judge(before, file, &row, by_a_stat).await {
                StillThe::Same
                    if self
                        .held
                        .is_some_and(|held| !held.holds_listed_flags(&**self.volume, &row)) =>
                {
                    Kept::NotHeld
                }
                StillThe::Same => return None,
                StillThe::Changed => Kept::Changed,
                StillThe::CantTell if self.undated.is_some() && before.knows_all_but_its_date() => return None,
                StillThe::CantTell => Kept::Unproven,
            },
            // Somebody else took it, or a delete whose answer was lost: the destination has the
            // only copy, so the history has to know it. ❌ Not deleted by its name: a file that
            // turns up there by then is nobody's to take.
            (Now::Gone, _) => {
                self.removals.asked_for(std::slice::from_ref(&file.to_owned()));
                return Some(Turn::WasGone);
            }
            (Now::Unanswered, _) | (Now::Row(_), None) => Kept::Unproven,
        };
        Some(Turn::Stays(kept))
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
    ) -> Result<LinkNow, PathedVolumeError> {
        // A link to a folder that the walk went through has no stamp: only its target was copied.
        let Some(before) = ledger.files.get(link) else {
            return Ok(LinkNow::There(StillThe::Same));
        };
        if rows.age.is_stale() {
            let age = ListingAge::asking_now();
            rows.since = Some(by_path(dir, self.volume.list_directory_as_source(dir).await)?);
            rows.age = age.answered();
        }
        let now = match &rows.since {
            Some(since) => match since.get(link) {
                Some(row) => row,
                // ❌ Not deleted by its name, as with a file that's gone.
                None => return Ok(LinkNow::Gone),
            },
            None => listed,
        };
        let now = Stamp::of_source_since(before, &**self.volume, link, now).await;
        let on_disk = self.state.date_on_disk(&**self.volume, link).await;
        Ok(LinkNow::There(before.compare(&now.dated_on_disk(on_disk))))
    }

    /// Whether `file`, which `now` describes, is still what the move carried. `by_a_stat`: it's a stat's
    /// answer about a file that a listing had cleared.
    async fn judge(&self, before: &Stamp, file: &AppPath, now: &FileEntry, by_a_stat: bool) -> StillThe {
        if now.is_directory || now.is_symlink {
            return StillThe::Changed;
        }
        let on_disk = self.state.date_on_disk(&**self.volume, file).await;
        let now = Stamp::of_source_since(before, &**self.volume, file, now)
            .await
            .dated_on_disk(on_disk);
        // A number that only the listing gave is one that nobody confirmed for an undated file.
        if by_a_stat && self.undated.is_none() {
            before.compare_with_a_stat(&now)
        } else {
            before.compare(&now)
        }
    }

    async fn ask_again(&self, file: &AppPath) -> Result<Now, VolumeError> {
        // On a mounted share a save may show only once the file is opened.
        if self.state.settle_date(&**self.volume, file).await == Settled::Refused {
            return Ok(Now::Unanswered);
        }
        match self.volume.fresh_metadata(file).await {
            Ok(row) => Ok(Now::Row(Box::new(row))),
            Err(VolumeError::NotFound(_)) => Ok(Now::Gone),
            Err(e) if ends_the_sweep(&e) => Err(e),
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

/// Notes what became of `files`, and hands back the ones the volume refused.
fn settle<'f>(
    files: &'f [AppPathBuf],
    turns: Vec<Turn<Kept>>,
    notes: &mut Notes<'_>,
) -> Result<Vec<(&'f AppPathBuf, VolumeError)>, Cut> {
    let GroupEnd { stop, refused } = settle_group(files, turns, |_, turn| match turn {
        Turn::WasGone => notes.left.read_gone = true,
        Turn::Stays(kept) => {
            *notes.remains = true;
            match kept {
                Kept::Changed => notes.left.changed += 1,
                Kept::Unproven => notes.left.unproven += 1,
                Kept::NotHeld => notes.left.not_held += 1,
            }
        }
        Turn::Went | Turn::Halted | Turn::Failed { .. } => {}
    });
    match stop {
        Some((_, Stop::Halted)) => Err(Cut::Halted),
        Some((file, Stop::Lost(error))) => Err(PathedVolumeError::new(PathRole::Source, file, error).into()),
        None => Ok(refused),
    }
}

/// How a top-level source file looks now.
pub(super) enum FileNow {
    /// As it did before its copy.
    Unchanged,
    Changed,
    /// Nothing differs, and nothing would show a save.
    Unproven,
    /// The same, and all that's missing is its date.
    Undated,
    /// The zip it went into has no place for one of its flags, or for something else it wears.
    NotHeld,
    /// Gone already, which leaves the verdict to the delete.
    Gone,
}

/// Looks at a top-level source file again. A stamp that couldn't be taken proves nothing, so the
/// file counts as changed and stays.
pub(super) async fn look_at_file(
    sweep: &Sweep<'_>,
    file: &AppPath,
    before: Option<Stamp>,
) -> Result<FileNow, PathedVolumeError> {
    if sweep.state.settle_date(&**sweep.volume, file).await == Settled::Refused {
        return Ok(FileNow::Unproven);
    }
    // ❗ ❌ Never `get_metadata`, which a phone answers from a listing up to five seconds old.
    let now = match sweep.volume.fresh_metadata(file).await {
        Ok(now) => now,
        Err(VolumeError::NotFound(_)) => return Ok(FileNow::Gone),
        Err(e) => return Err(e).at_source(file),
    };
    let Some(before) = before.filter(|_| !now.is_directory) else {
        return Ok(FileNow::Changed);
    };
    let on_disk = sweep.state.date_on_disk(&**sweep.volume, file).await;
    let now_stamp = Stamp::of_source_since(&before, &**sweep.volume, file, &now)
        .await
        .dated_on_disk(on_disk);
    Ok(match before.compare(&now_stamp) {
        StillThe::Changed => FileNow::Changed,
        StillThe::CantTell if before.knows_all_but_its_date() => FileNow::Undated,
        StillThe::CantTell => FileNow::Unproven,
        StillThe::Same => match sweep.held {
            Some(held) if !held.holds_listed_flags(&**sweep.volume, &now) => FileNow::NotHeld,
            _ => FileNow::Unchanged,
        },
    })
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

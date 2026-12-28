//! The last look at the originals on a server or a phone, right before their delete: a listing is seconds old
//! by a file's turn, and someone may have saved it since. `../DETAILS.md` § "Originals a compress
//! packed".

use std::collections::HashMap;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeError;
use futures_util::future::join_all;

use super::{Stayed, Sweep, SweepStop};
use crate::packed_originals::{Verdict, compare_with_listed};
use crate::removal::{GroupEnd, StillThe, Stop, Turn, earns_a_turn_alone, ends_the_sweep, settle_group, side_by_side};
use crate::sidecar_pairs::Rows;
use crate::transfer::volume::listed_path;

/// What a server or a phone says of a file when asked again.
enum Now {
    Row(Box<FileEntry>),
    Gone,
    /// It didn't say.
    Unanswered,
}

/// The deletes a dropped connection left open, and the folder that listed those files.
// DEFAULT-OK: nothing was cut off yet
#[derive(Default)]
pub(super) struct CutOff {
    files: Vec<AppPathBuf>,
    folder: Option<AppPathBuf>,
}

impl Sweep<'_> {
    /// Takes `files`, which `rows` had cleared, side by side, each only if the server still has it as
    /// it was packed, and counts what went and what stayed. `folder`: the one that listed them, `None`
    /// for a file picked by itself.
    pub(super) async fn take_group(
        &self,
        files: &[AppPathBuf],
        rows: &Rows,
        folder: Option<&AppPath>,
        stayed: &mut Stayed,
    ) -> Result<(), SweepStop> {
        let turns = self.take_together(files, rows, folder).await;
        let refused = self.settle(files, turns, folder, stayed)?;
        let alone = earns_a_turn_alone(&**self.volume, files.len());
        for (file, error) in refused {
            if !alone {
                return Err(SweepStop::at(file, error));
            }
            if self.state.stop_or_park_async().await {
                return Err(SweepStop::cancelled(file));
            }
            let turn = self.take(file, rows).await;
            let refused = self.settle(std::slice::from_ref(file), vec![turn], folder, stayed)?;
            if let Some((file, error)) = refused.into_iter().next() {
                return Err(SweepStop::at(file, error));
            }
        }
        Ok(())
    }

    /// Counts what became of `files`, and hands back the ones the server refused.
    fn settle<'f>(
        &self,
        files: &'f [AppPathBuf],
        turns: Vec<Turn<Verdict>>,
        folder: Option<&AppPath>,
        stayed: &mut Stayed,
    ) -> Result<Vec<(&'f AppPathBuf, VolumeError)>, SweepStop> {
        let GroupEnd { stop, refused } = settle_group(files, turns, |file, turn| match turn {
            Turn::Went => self.file_done(file),
            Turn::Stays(kept) => stayed.count(*kept),
            Turn::Failed { error, sent: true } if error.transport_fault().is_some() => {
                let mut cut_off = self.cut_off.lock_ignore_poison();
                cut_off.files.push(file.to_owned());
                cut_off.folder = folder.map(AppPath::to_owned);
            }
            Turn::WasGone | Turn::Halted | Turn::Failed { .. } => {}
        });
        match stop {
            Some((file, Stop::Halted)) => Err(SweepStop::cancelled(file)),
            Some((file, Stop::Lost(error))) => Err(SweepStop::at(file, error)),
            None => Ok(refused),
        }
    }

    /// One [`Turn`] for each of `files`, in order.
    async fn take_together(&self, files: &[AppPathBuf], rows: &Rows, folder: Option<&AppPath>) -> Vec<Turn<Verdict>> {
        match folder {
            Some(folder) if self.volume.delete_batch_size().is_some() => self.take_batch(files, rows, folder).await,
            _ => side_by_side(files, |file| self.take(file, rows)).await,
        }
    }

    /// [`Self::take_together`] for one file.
    async fn take(&self, file: &AppPath, rows: &Rows) -> Turn<Verdict> {
        // A local file was looked at a moment ago, by itself.
        if !self.volume.supports_local_fs_access() {
            match self.ask_again(&with_sidecars(file, rows), None).await {
                Ok(now) => match self.judge_by(&now, file, rows) {
                    Verdict::Unchanged => {}
                    Verdict::Gone => return Turn::WasGone,
                    kept => return Turn::Stays(kept),
                },
                Err(error) => return Turn::not_sent(error),
            }
            if self.state.intent().is_cancelled() {
                return Turn::Halted;
            }
        }
        let cancel = Some(&self.state.backend_cancel);
        Turn::of_delete(self.volume.delete_with_cancel(file, cancel).await)
    }

    /// [`Self::take_together`] on an object store, which deletes them all in one request, and says
    /// in about one how they look.
    async fn take_batch(&self, files: &[AppPathBuf], rows: &Rows, folder: &AppPath) -> Vec<Turn<Verdict>> {
        let asked: Vec<&AppPath> = files.iter().flat_map(|file| with_sidecars(file, rows)).collect();
        let now = match self.ask_again(&asked, Some(folder)).await {
            Ok(_) if self.state.intent().is_cancelled() => return files.iter().map(|_| Turn::Halted).collect(),
            Ok(now) => now,
            Err(error) => return files.iter().map(|_| Turn::not_sent(error.clone())).collect(),
        };
        let verdicts: Vec<Verdict> = files.iter().map(|file| self.judge_by(&now, file, rows)).collect();
        let going: Vec<AppPathBuf> = files
            .iter()
            .zip(&verdicts)
            .filter(|(_, verdict)| **verdict == Verdict::Unchanged)
            .map(|(file, _)| file.clone())
            .collect();
        let mut answers = match going.is_empty() {
            true => Vec::new(),
            false => self.volume.delete_files(&going).await,
        }
        .into_iter();
        verdicts
            .into_iter()
            .map(|verdict| match verdict {
                // One answer per file is the trait's contract, so a missing one is nobody's "it went".
                Verdict::Unchanged => Turn::of_delete(answers.next().unwrap_or(Err(VolumeError::NotSupported))),
                Verdict::Gone => Turn::WasGone,
                kept => Turn::Stays(kept),
            })
            .collect()
    }

    /// What `now` says of `file` and of the `._name` files its delete may take along.
    fn judge_by(&self, now: &HashMap<&AppPath, Now>, file: &AppPath, rows: &Rows) -> Verdict {
        let verdict = match now.get(file) {
            Some(Now::Row(row)) => self.packed.judge_last_look(file, row),
            Some(Now::Gone) => Verdict::Gone,
            Some(Now::Unanswered) | None => Verdict::Unproven,
        };
        let sidecars = rows
            .sidecars_of(file)
            .map(|(sidecar, listed)| match now.get(&**sidecar) {
                Some(Now::Row(row)) => match compare_with_listed(listed, row) {
                    StillThe::Same => Verdict::Unchanged,
                    StillThe::Changed => Verdict::Changed,
                    StillThe::CantTell => Verdict::Unproven,
                },
                Some(Now::Gone) => Verdict::Unchanged,
                Some(Now::Unanswered) | None => Verdict::Unproven,
            });
        std::iter::once(verdict)
            .chain(sidecars)
            .find(|verdict| *verdict != Verdict::Unchanged)
            .unwrap_or(Verdict::Unchanged)
    }

    /// Asks the server about each of `paths` again. `folder`: the one that listed them.
    ///
    /// # Errors
    ///
    /// When the server went away or the operation stopped, ❌ never read as an answer.
    async fn ask_again<'p>(
        &self,
        paths: &[&'p AppPath],
        folder: Option<&AppPath>,
    ) -> Result<HashMap<&'p AppPath, Now>, VolumeError> {
        // An object store lists a thousand files per request, and its stats give another date than
        // its listings do. ❗ So a listed file is asked by a listing, and a picked one by a stat.
        if let Some(folder) = folder
            && self.volume.delete_batch_size().is_some()
        {
            let files: Vec<AppPathBuf> = paths.iter().map(|path| (*path).to_owned()).collect();
            let rows = match self.volume.list_files_again(folder, &files).await {
                Ok(rows) => rows,
                // The folder is gone, and everything in it.
                Err(VolumeError::NotFound(_)) => Vec::new(),
                Err(error) => return Err(error),
            };
            let mut listed = HashMap::with_capacity(rows.len());
            for row in rows {
                listed.insert(listed_path(&row)?.into_owned(), row);
            }
            let now = |path: &AppPath| listed.remove(path).map_or(Now::Gone, |row| Now::Row(Box::new(row)));
            return Ok(paths.iter().copied().zip(paths.iter().copied().map(now)).collect());
        }
        // ❗ ❌ Never `get_metadata`, which a phone answers from a listing up to five seconds old.
        let answers = join_all(paths.iter().map(|path| self.volume.fresh_metadata(path))).await;
        let mut now = HashMap::with_capacity(paths.len());
        for (path, answer) in paths.iter().copied().zip(answers) {
            let answer = match answer {
                Ok(row) => Now::Row(Box::new(row)),
                Err(VolumeError::NotFound(_)) => Now::Gone,
                Err(error) if ends_the_sweep(&error) => return Err(error),
                Err(error) => {
                    log::warn!(
                        target: "delete",
                        "op={}: {} stays, its server didn't answer for it: {}",
                        self.operation_id,
                        LogPrivate::path(path),
                        LogError(&error)
                    );
                    Now::Unanswered
                }
            };
            now.insert(path, answer);
        }
        Ok(now)
    }

    /// Settles the deletes a dropped connection cut off, now that the server is back: a file that's
    /// gone counts as deleted, as in any delete (`../outage.rs`), and one that's there gets judged
    /// like the others.
    pub(super) async fn settle_cut_off(&self) -> Result<(), SweepStop> {
        let cut_off = std::mem::take(&mut *self.cut_off.lock_ignore_poison());
        let Some(first) = cut_off.files.first() else {
            return Ok(());
        };
        let paths: Vec<&AppPath> = cut_off.files.iter().map(|file| &**file).collect();
        let error = match self.ask_again(&paths, cut_off.folder.as_deref()).await {
            Ok(now) => {
                for file in &cut_off.files {
                    if matches!(now.get(&**file), Some(Now::Gone)) {
                        self.file_done(file);
                    }
                }
                return Ok(());
            }
            Err(error) => error,
        };
        let stop = SweepStop::at(first, error);
        *self.cut_off.lock_ignore_poison() = cut_off;
        Err(stop)
    }
}

/// `file`, then the `._name` files its delete may take along.
fn with_sidecars<'f>(file: &'f AppPath, rows: &'f Rows) -> Vec<&'f AppPath> {
    std::iter::once(file)
        .chain(rows.sidecars_of(file).map(|(sidecar, _)| &**sidecar))
        .collect()
}

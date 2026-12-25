//! The last look at the originals on a server, right before their delete: a listing is seconds old
//! by a file's turn, and someone may have saved it since. `../DETAILS.md` § "Originals a compress
//! packed".

use std::collections::HashMap;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeError;
use futures_util::future::join_all;

use super::{Stayed, Sweep, SweepStop};
use crate::packed_originals::{Verdict, looks_as_listed};
use crate::sidecar_pairs::Rows;

/// The most files that go together on a server that takes requests side by side: enough to hide
/// the round trips, few enough that a Cancel waits for a handful of deletes.
const GOING_TOGETHER: usize = 16;

/// What a server says of a file when asked again.
enum Now {
    Row(Box<FileEntry>),
    Gone,
    /// It didn't say.
    Unanswered,
}

impl Sweep<'_> {
    /// How many files are asked about together and then deleted together. ❗ Together, so none
    /// waits out another one's delete between its answer and its own: what the server takes in
    /// one request, or side by side, and one at a time everywhere else.
    pub(super) fn group_size(&self) -> usize {
        if self.volume.supports_local_fs_access() {
            return 1;
        }
        match self.volume.delete_batch_size() {
            Some(batch) => batch.get(),
            None => self.volume.max_concurrent_ops().clamp(1, GOING_TOGETHER),
        }
    }

    /// The ones among `files` the server still has as they were packed, asked right now; the others
    /// are counted in `stayed`, unless they're gone. `rows` had cleared them all. `folder`: the one
    /// that listed them, `None` for a file picked by itself.
    pub(super) async fn still_as_packed(
        &self,
        files: Vec<AppPathBuf>,
        rows: &Rows,
        folder: Option<&AppPath>,
        stayed: &mut Stayed,
    ) -> Result<Vec<AppPathBuf>, SweepStop> {
        // A local file was looked at a moment ago, by itself. A phone has no stat of one file, so
        // asking costs a whole listing, and `rows` is one: it stays as fresh as `Level::is_stale` says.
        if files.is_empty() || self.volume.supports_local_fs_access() || self.volume.stat_lists_the_parent() {
            return Ok(files);
        }
        // Deleting a file may take its `._name` along.
        let asked: Vec<&AppPath> = files
            .iter()
            .flat_map(|file| std::iter::once(&**file).chain(rows.sidecars_of(file).map(|(sidecar, _)| &**sidecar)))
            .collect();
        let now = self.ask_again(&asked, folder).await?;
        let mut going = Vec::with_capacity(files.len());
        for file in &files {
            let verdict = match now.get(&**file) {
                Some(Now::Row(row)) => self.packed.judge_last_look(file, row),
                Some(Now::Gone) => Verdict::Gone,
                Some(Now::Unanswered) | None => Verdict::Unproven,
            };
            let sidecars = rows
                .sidecars_of(file)
                .map(|(sidecar, listed)| match now.get(&**sidecar) {
                    Some(Now::Row(row)) if looks_as_listed(listed, row) => Verdict::Unchanged,
                    Some(Now::Row(_)) => Verdict::Changed,
                    Some(Now::Gone) => Verdict::Unchanged,
                    Some(Now::Unanswered) | None => Verdict::Unproven,
                });
            let mut verdicts = std::iter::once(verdict).chain(sidecars);
            match verdicts.find(|verdict| *verdict != Verdict::Unchanged) {
                None => going.push(file.clone()),
                Some(kept) => stayed.count(kept),
            }
        }
        Ok(going)
    }

    /// Asks the server about each of `paths` again.
    async fn ask_again<'p>(
        &self,
        paths: &[&'p AppPath],
        folder: Option<&AppPath>,
    ) -> Result<HashMap<&'p AppPath, Now>, SweepStop> {
        // An object store lists a thousand files per request, and its stats give another date than
        // its listings do. ❗ So a listed file is asked by a listing, and a picked one by a stat.
        if let Some(folder) = folder
            && self.volume.delete_batch_size().is_some()
        {
            // `None`: the folder is gone, and everything in it.
            let mut listed = self.list(folder).await?.unwrap_or_default();
            let now = |path: &AppPath| listed.remove(path).map_or(Now::Gone, |row| Now::Row(Box::new(row)));
            return Ok(paths.iter().copied().zip(paths.iter().copied().map(now)).collect());
        }
        let answers = join_all(paths.iter().map(|path| self.volume.get_metadata(path))).await;
        let mut now = HashMap::with_capacity(paths.len());
        for (path, answer) in paths.iter().copied().zip(answers) {
            let answer = match answer {
                Ok(row) => Now::Row(Box::new(row)),
                Err(VolumeError::NotFound(_)) => Now::Gone,
                Err(error) if error.transport_fault().is_some() || matches!(error, VolumeError::Cancelled(_)) => {
                    return Err(SweepStop::at(path, error));
                }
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

    /// Deletes `files` together, one answer per file.
    pub(super) async fn delete_together(&self, files: &[AppPathBuf]) -> Vec<Result<(), VolumeError>> {
        if files.len() > 1 && self.volume.delete_batch_size().is_some() {
            return self.volume.delete_files(files).await;
        }
        let cancel = Some(&self.state.backend_cancel);
        join_all(files.iter().map(|file| self.volume.delete_with_cancel(file, cancel))).await
    }
}

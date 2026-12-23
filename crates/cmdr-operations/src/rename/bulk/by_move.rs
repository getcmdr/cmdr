//! A batch of renames on a volume where some rename copies (an object store's
//! folders and big files, `Volume::rename_work`): the whole batch runs as ONE
//! background move with the new names (David's decision), so it gets the
//! transfer engine's progress, pause, cancel, and journaling.
//!
//! - **Order**: the executor's own dependency order (`plan.rs`), so a chain
//!   `a → b, b → c` moves `b` out of the way first.
//! - **Conflicts skip**: a name something outside the batch holds keeps its
//!   owner, the executor's answer too. ❗ A FOLDER never merges into one that took its
//!   new name, whoever started the batch (`FolderClash::Skip`): undo couldn't separate
//!   the two, so it stays where it is, named in the skip list.
//! - **An agent's own answers ride along** (`StartAnswers`), so its batch never waits
//!   for a person.
//! - ❗ **A cycle stays where it is**: `a ↔ b` would need a temporary name, and
//!   a move onto a FOLDER that's still there merges into it. Its rows are left
//!   out, ❌ never moved onto each other, and counted in
//!   [`RenamesStarted::swaps_left_out`] so the batch's result line says so. A row
//!   that wants one of the cycle's names still goes to the move, which finds the
//!   name held and counts it as skipped.
//! - **The sources are bound** to the fingerprints preflight captured, the way
//!   every other approved operation is (`source_binding.rs`).

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::twin_path;
use std::collections::HashMap;
use std::sync::Arc;

use super::plan::{RenamePlanStep, build_execution_plan, spelled_destinations};
use super::{BulkRenameRow, RenameStartError};
use crate::event_sinks::OperationEventSink;
use crate::routed_writes::{first_routed, routed_transfer_refusal};
use crate::source_binding::ExpectedSources;
use crate::target_names::FolderClash;
use crate::transfer::volume::label_of;
use crate::transfer::volume::{PathRole, unregistered_volume_error};
use crate::twin_names::{refuse_shared_source_names, refuse_unreachable_look_alikes};
use crate::types::{
    ConflictResolution, HomeFolderAction, ReadOnlySide, StartAnswers, VolumeCopyConfig, WriteOperationStartResult,
};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{RenameWork, Volume};
use cmdr_operation_log::types::Initiator;

/// How many entries a batch asks `Volume::rename_work` about at once.
const RENAME_WORK_CONCURRENCY: usize = 8;

/// A started batch, and what it left out.
#[derive(Debug, Clone)]
pub struct RenamesStarted {
    /// The started operation.
    pub operation: WriteOperationStartResult,
    /// Renames that swap names with each other (`a ↔ b`, or a longer cycle),
    /// kept out of a batch that runs as a move. Always `0` from the batch
    /// executor, which swaps through a temporary name.
    pub swaps_left_out: usize,
}

impl crate::Operations {
    /// Starts a reviewed batch of renames on one volume, routed by what a rename
    /// costs there. Where every row renames in one call, the batch executor
    /// ([`Self::start_bulk_rename`]) runs it; where any row's rename copies (an object
    /// store's folder or big file, `Volume::rename_work`), the whole batch runs as
    /// one background move with the new names. The production entry
    /// for Ask Cmdr's approved renames and the bulk-rename command.
    ///
    /// `answers` are the ones a start with nobody to ask carries (an agent's tool), for the
    /// move: the batch executor asks nothing, so it has no use for them. `None` is a batch a
    /// person started or approved in the app.
    pub async fn start_renames(
        &self,
        events: Arc<dyn OperationEventSink>,
        volume_id: String,
        rows: Vec<BulkRenameRow>,
        initiator: Initiator,
        answers: Option<StartAnswers>,
    ) -> Result<RenamesStarted, RenameStartError> {
        // `x/link/` names the link, ❌ never its target (`wire_paths.rs`): a typed row read
        // from text has no trailing `/`, and a row-spelled value's goes here.
        let rows: Vec<BulkRenameRow> = rows
            .into_iter()
            .map(|row| BulkRenameRow {
                source: crate::wire_paths::start_key(&row.source),
                destination: crate::wire_paths::start_key(&row.destination),
                ..row
            })
            .collect();
        // A rename inside a `.zip` or a repo's `.git/<category>/` trees would act on the
        // drive underneath, which the route serves read-only. Source and destination
        // share one folder, so the refusal names the source side.
        // Collected, ❌ not a lazy `flat_map`: a closure held across the await makes the
        // future not general enough for a Tauri command to hold.
        // Never the person's own home folder, nor a folder holding it (`home_folder.rs`).
        let sources: Vec<AppPathBuf> = rows.iter().map(|row| row.source.clone()).collect();
        if let Some(error) = self.home_folder_guard(&volume_id, &sources, HomeFolderAction::Rename) {
            return Err(RenameStartError::Engine { error });
        }
        let touched: Vec<&AppPath> = rows.iter().flat_map(|row| [&*row.source, &*row.destination]).collect();
        if let Some((routed, _)) = first_routed(self.host(), &volume_id, &touched).await {
            return Err(RenameStartError::Engine {
                error: routed_transfer_refusal(&routed, ReadOnlySide::Source),
            });
        }
        // Never the other of two files one name shows, and never a look-alike beside a file no
        // replace reaches (`twin_names.rs`).
        refuse_shared_source_names(self.host(), &volume_id, &sources)
            .await
            .map_err(|error| RenameStartError::Engine { error })?;
        if let Some(volume) = self.host().volumes().get(&volume_id) {
            for (folder, names) in names_by_folder(&rows) {
                refuse_unreachable_look_alikes(self.host(), volume.as_ref(), &folder, names, &sources)
                    .await
                    .map_err(|error| RenameStartError::Engine { error })?;
            }
        }
        if self.host().volumes().local_disk(&volume_id).is_none() {
            // Plain `get`: the route gate above refused an in-zip or `.git` row.
            let Some(volume) = self.host().volumes().get(&volume_id) else {
                // Asked before anything runs, so a phone or server nobody connected is worded the way
                // a clicked copy off it would be, ❌ never as a volume that vanished.
                let first = rows
                    .first()
                    .map(|row| row.source.wire().into_owned())
                    .unwrap_or_default();
                return Err(RenameStartError::Engine {
                    error: unregistered_volume_error(self.host(), &volume_id, &first, PathRole::Source).await,
                });
            };
            if any_rename_copies(volume.as_ref(), &rows).await {
                return self
                    .start_batch_as_move(events, volume_id, volume.as_ref(), rows, initiator, answers)
                    .await;
            }
        }
        self.start_bulk_rename(events, volume_id, rows, initiator)
            .map(|operation| RenamesStarted {
                operation,
                swaps_left_out: 0,
            })
    }
}

/// The new names by the folder they land in.
fn names_by_folder(rows: &[BulkRenameRow]) -> HashMap<AppPathBuf, Vec<String>> {
    let mut names: HashMap<AppPathBuf, Vec<String>> = HashMap::new();
    for row in rows {
        if let (Some(folder), Some(name)) = (row.destination.parent(), label_of(&row.destination)) {
            names.entry(folder.to_owned()).or_default().push(name);
        }
    }
    names
}

/// Whether any row's rename copies on `volume`. A volume that renames
/// everything in one call answers with no I/O; an entry that can't be asked
/// about is left to the executor, which refuses it on its own terms.
async fn any_rename_copies(volume: &dyn Volume, rows: &[BulkRenameRow]) -> bool {
    for chunk in rows.chunks(RENAME_WORK_CONCURRENCY) {
        let answers = futures_util::future::join_all(chunk.iter().map(|row| volume.rename_work(&row.source))).await;
        if answers
            .iter()
            .any(|work| matches!(work, Ok(RenameWork::CopyThenDelete)))
        {
            return true;
        }
    }
    false
}

impl crate::Operations {
    /// The batch as one move with new names, in the executor's dependency order,
    /// conflicts skipped, its sources bound to what preflight saw.
    async fn start_batch_as_move(
        &self,
        events: Arc<dyn OperationEventSink>,
        volume_id: String,
        volume: &dyn Volume,
        rows: Vec<BulkRenameRow>,
        initiator: Initiator,
        answers: Option<StartAnswers>,
    ) -> Result<RenamesStarted, RenameStartError> {
        if rows
            .iter()
            .any(|row| twin_path::folder_of_app(&row.source) != twin_path::folder_of_app(&row.destination))
        {
            return Err(RenameStartError::NotInOneFolder);
        }
        let rows = spelled_destinations(volume, rows);
        let Some(parent) = rows
            .first()
            .and_then(|row| twin_path::folder_of_app(&row.source))
            .map(AppPath::to_owned)
        else {
            return Err(RenameStartError::NothingToRename);
        };
        let (renames, left_out) = move_order(&rows);
        let swaps_left_out = left_out.len();
        for index in left_out {
            log::warn!(
                target: "volume",
                "bulk rename on '{volume_id}': {} is part of a swap, which a move can't do without merging; it keeps its name",
                LogPrivate::path(&rows[index].source)
            );
        }
        // Keyed by each row's typed source, the path the move's start is given.
        let expected = ExpectedSources::new(
            rows.iter()
                .map(|row| (row.source.clone(), row.expected_fingerprint.clone())),
        );
        let config = VolumeCopyConfig {
            // A name something outside the batch holds keeps its owner.
            conflict_resolution: ConflictResolution::Skip,
            answers,
            ..VolumeCopyConfig::default()
        };
        self.start_renames_by_move(
            events,
            volume_id,
            renames,
            parent.wire().into_owned(),
            config,
            // Skip covers files; a folder would merge into one that took its new name since.
            FolderClash::Skip,
            initiator,
            Some(expected),
        )
        .await
        .map(|operation| RenamesStarted {
            operation,
            swaps_left_out,
        })
        .map_err(|error| RenameStartError::Engine { error })
    }
}

/// What a batch moves, in order, as `(source, new name)`, and which rows a
/// cycle kept out. No-op rows (a name that doesn't change) move nowhere.
fn move_order(rows: &[BulkRenameRow]) -> (Vec<(AppPathBuf, String)>, Vec<usize>) {
    let active = vec![true; rows.len()];
    let mut moves = Vec::with_capacity(rows.len());
    let mut left_out = Vec::new();
    for step in build_execution_plan(rows, &active) {
        match step {
            RenamePlanStep::Direct(index) | RenamePlanStep::CaseOnly(index) | RenamePlanStep::Blocked(index) => {
                let row = &rows[index];
                // The app path's own last name: a POSIX volume's `a\b.txt` is one name on
                // every host, where Windows' `Path` read it as `b.txt`.
                let Some(name) = label_of(&row.destination) else {
                    left_out.push(index);
                    continue;
                };
                moves.push((row.source.clone(), name));
            }
            RenamePlanStep::Cycle(indices) => left_out.extend(indices),
        }
    }
    (moves, left_out)
}

#[cfg(test)]
mod tests {
    use cmdr_fs::app_path;

    use super::*;
    use crate::source_binding::{RemoteContent, SourceFingerprint};

    fn row(id: &str, from: &str, to: &str) -> BulkRenameRow {
        BulkRenameRow {
            row_id: id.to_string(),
            source: posix(from),
            destination: posix(to),
            expected_fingerprint: SourceFingerprint::Remote {
                normalized_path: from.to_string(),
                content: RemoteContent::Directory,
            },
        }
    }

    /// A POSIX volume's path, read the POSIX way on every host.
    fn posix(text: &str) -> AppPathBuf {
        AppPathBuf::parse(text, app_path::PathFlavor::Posix).expect("a fixture path is a POSIX path")
    }

    #[test]
    fn a_chain_moves_its_last_link_first() {
        let rows = vec![row("1", "/d/a", "/d/b"), row("2", "/d/b", "/d/c")];
        let (moves, left_out) = move_order(&rows);
        assert_eq!(
            moves,
            vec![
                (app_path!("/d/b").to_owned(), "c".to_string()),
                (app_path!("/d/a").to_owned(), "b".to_string()),
            ]
        );
        assert!(left_out.is_empty());
    }

    /// ❗ A swap would merge one folder into the other: it stays out.
    #[test]
    fn a_cycle_is_left_out_and_a_noop_moves_nowhere() {
        let rows = vec![
            row("1", "/d/x", "/d/y"),
            row("2", "/d/y", "/d/x"),
            row("3", "/d/same", "/d/same"),
            row("4", "/d/old", "/d/new"),
        ];
        let (moves, mut left_out) = move_order(&rows);
        assert_eq!(moves, vec![(app_path!("/d/old").to_owned(), "new".to_string())]);
        left_out.sort_unstable();
        assert_eq!(left_out, vec![0, 1]);
    }

    /// Whichever order the rows came in, the swap stays out and the row onto it goes to the
    /// move, where the name it wants is held.
    #[test]
    fn a_row_onto_a_swap_moves_while_the_swap_is_left_out() {
        let onto_a = [row("1", "/d/c", "/d/a")];
        let swap = [row("2", "/d/a", "/d/b"), row("3", "/d/b", "/d/a")];
        for (rows, swapped) in [
            ([&swap[..], &onto_a].concat(), [0, 1]),
            ([&onto_a[..], &swap].concat(), [1, 2]),
        ] {
            let (moves, left_out) = move_order(&rows);
            assert_eq!(moves, vec![(app_path!("/d/c").to_owned(), "a".to_string())]);
            assert_eq!(left_out, swapped);
        }
    }

    /// A POSIX volume's `\` is a name character on every host: the new name is the whole
    /// `x\b`, and the folder the move lands in is `/d`, where Windows' `Path` read `b` in
    /// `/d/x`.
    #[test]
    fn a_backslash_name_moves_as_one_name_in_its_own_folder() {
        for name in ["x\\b", "foo\\..", "..\\bar", "a:b", "trail.", "trail ", "C:\\x"] {
            let rows = vec![row("1", "/d/x\\a", &format!("/d/{name}"))];
            let (moves, left_out) = move_order(&rows);
            assert_eq!(
                moves,
                vec![(app_path!("/d/x\\a").to_owned(), name.to_string())],
                "{name:?}"
            );
            assert!(left_out.is_empty());
            assert_eq!(twin_path::folder_of_app(&rows[0].source), Some(app_path!("/d")));
            assert_eq!(
                twin_path::folder_of_app(&rows[0].destination),
                Some(app_path!("/d")),
                "{name:?}"
            );
        }
    }
}

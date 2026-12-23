//! The rows of a source listing that no path reaches, taken out before a walk turns each into a
//! path. Only a volume over a local path can have them: a mounted share, a USB stick
//! (`cmdr_fs::listed_once`, `../../out_of_reach.rs`). Every other backend's rows each reach their own item.

use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::listed_once::ListedOnce;
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::super::out_of_reach::{out_of_reach_on, still_repeated_on};
use super::super::super::state::WriteOperationState;
use super::transfer_error::failed_path_text;

/// The paths of the rows [`take_out_unreached`] took out, one per row.
pub(crate) struct Unreached(Vec<AppPathBuf>);

impl Unreached {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Tells the operation what stays behind, for its completion to name.
    pub(crate) fn note(&self, state: &WriteOperationState) {
        for (at, path) in self.0.iter().enumerate() {
            let rows = self.0[..=at].iter().filter(|earlier| *earlier == path).count();
            state.note_unreached(failed_path_text(path), u32::try_from(rows).unwrap_or(u32::MAX));
        }
    }
}

/// Takes the rows no path reaches out of `entries`, a listing of one folder on `volume`: a second
/// row under one name, whose path opens the first, and a row whose own lookup finds nothing. Costs
/// nothing for ASCII names, and a lookup only for a row the listing could read nothing about. A row
/// that isn't proven to be one stays, so an item that vanished meanwhile, or that didn't answer, is
/// met as it always was.
pub(crate) async fn take_out_unreached(
    state: &WriteOperationState,
    volume: &Arc<dyn Volume>,
    entries: &mut Vec<FileEntry>,
) -> Unreached {
    let mut unreached: Vec<AppPathBuf> = Vec::new();
    if volume.local_path().is_none() || entries.iter().all(|entry| entry.name.wire().is_ascii()) {
        return Unreached(unreached);
    }
    let mut rows = ListedOnce::default();
    let (mut repeated, mut unread) = (Vec::new(), Vec::new());
    entries.retain(|entry| {
        let name = entry.name.wire();
        let repeats = rows.repeats_text(&name);
        if repeats {
            repeated.push(entry.path.as_app_path().to_owned());
        } else if !name.is_ascii() && entry.size.is_none() && !entry.is_directory && !entry.is_symlink {
            unread.push(entry.path.as_app_path().to_owned());
        }
        !repeats
    });
    unreached.extend(still_repeated_on(state, volume.as_ref(), repeated).await);
    for path in unread {
        if matches!(volume.entry_kind(&path).await, Err(VolumeError::NotFound(_)))
            && matches!(out_of_reach_on(state, volume.as_ref(), &path).await, Ok(true))
        {
            entries.retain(|entry| *entry.path.as_app_path() != *path);
            unreached.push(path);
        }
    }
    Unreached(unreached)
}

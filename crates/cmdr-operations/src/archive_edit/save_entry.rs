//! Saves one file of a zip, edited in the person's own app, back into it: over the entry it was
//! made from, or beside it under a new name. For `../save_back.rs` alone.
//!
//! **Two questions, asked of two things.** Whether somebody changed THIS file is asked of the
//! entry, in the zip as it is when the save runs: its size and checksum against the ones the
//! person's copy was made from. Whether anybody changed the ZIP is the edit engine's, between the
//! read and the swap (`OriginalZip`, `OriginalLook`). So another file's change is taken along,
//! and never asked about. `DETAILS.md` § "A file of the zip, edited and saved back".

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use cmdr_archive::mutator::{
    AddEntry, AddSource, Changeset, MutationError, MutationHooks, MutationProgress, TailRewrite,
};
use cmdr_archive::{ArchiveError, ArchiveFormat, ArchiveIndex, LocalFileSource};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;

use super::edit_error::EditError;
use super::engine::run_managed_edit;
use super::opened_zip::{apply_edit, open_for_edit, still_the_same};
use super::placing::{RemoteCommitProgress, RemoteProgressObserver};
use super::remote_tail::{LandedNote, RemoteCommit, ZipLanded};
use crate::state::WriteOperationState;
use crate::transfer::original_look::OriginalLook;
use crate::types::WriteOperationError;

/// One save into a zip.
pub(crate) struct EntrySave<'a> {
    pub(crate) state: &'a Arc<WriteOperationState>,
    /// The drive or server holding the zip.
    pub(crate) parent_volume_id: &'a VolumeId,
    /// The zip itself, links followed where the parent is a server.
    pub(crate) archive: AppPathBuf,
    /// The edited file's inner path.
    pub(crate) inner: String,
    /// The local file with the new content.
    pub(crate) local: PathBuf,
    pub(crate) place: EntryPlace,
    /// The zip is on a server: the rewrite here is quick beside the upload, which reports itself.
    pub(crate) is_remote: bool,
    pub(crate) progress: Option<RemoteProgressObserver>,
}

/// Where the save goes.
#[derive(Clone)]
pub(crate) enum EntryPlace {
    /// Over the entry this describes, ❗ and no other.
    Over(OriginalLook),
    /// Under the first of these inner paths nothing in the zip has, best first.
    Beside(Vec<String>),
}

/// What a save into a zip came to.
#[derive(Debug, Clone)]
pub(crate) enum EntrySaved {
    Landed {
        look: OriginalLook,
        /// The entry's inner path.
        inner: String,
        /// What the ZIP may not have kept.
        zip: ZipLanded,
    },
    /// The entry isn't the one the save was made from. This is the one there now.
    Changed(OriginalLook),
    /// The zip has no such entry.
    Gone,
    /// Something that's no file has the name now.
    NotAFile,
    /// The entry is encrypted now, and a save would leave it open to read.
    Encrypted,
    /// Every name to try is taken.
    NoFreeName,
}

/// Runs `save` through the one door every zip edit takes.
///
/// # Errors
///
/// As every zip edit's. `ArchiveChangedMeanwhile` means that nothing landed because the zip changed
/// under the save: it can run again, on the zip that's there now.
pub(crate) async fn save_entry(save: EntrySave<'_>) -> Result<EntrySaved, EditError> {
    let EntrySave {
        state,
        parent_volume_id,
        archive,
        inner,
        local,
        place,
        is_remote,
        progress,
    } = save;
    let zip_landed = Arc::new(Mutex::new(ZipLanded::default()));
    let commit = RemoteCommit {
        progress: progress.clone(),
        zip_landed: Some(Arc::clone(&zip_landed)),
        ..RemoteCommit::default()
    };
    let hooks = SaveHooks {
        state: Arc::clone(state),
        progress: progress.filter(|_| !is_remote),
        landed: commit.landed.clone(),
        written: String::new(),
        built: Mutex::default(),
    };
    let run = move |working: &Path| write_into(working, &inner, local, place, hooks);
    let saved = Box::pin(run_managed_edit(
        parent_volume_id,
        archive,
        Arc::clone(state),
        commit,
        run,
    ))
    .await?;
    Ok(match saved {
        EntrySaved::Landed { look, inner, .. } => EntrySaved::Landed {
            look,
            inner,
            zip: *zip_landed.lock_ignore_poison(),
        },
        other => other,
    })
}

/// The save on the zip at `working`: the zip itself, or the copy pulled from its server.
fn write_into(
    working: &Path,
    inner: &str,
    local: PathBuf,
    place: EntryPlace,
    mut hooks: SaveHooks,
) -> Result<EntrySaved, EditError> {
    // ❗ Before the look at the entry, so the entry looked at is in the zip that's replaced.
    let zip = open_for_edit(working)?;
    let index = match read_index(working) {
        Ok(index) => index,
        // One saved in place reads as damaged half way through.
        Err(e) => return still_the_same(working, &zip).and(Err(e)),
    };
    let edited = index.get(inner);
    let nothing = |saved| {
        // Nothing was applied, so a server's zip needs no upload.
        hooks.landed.record_unchanged(false);
        Ok(saved)
    };
    let (name, replaced_files) = match place {
        EntryPlace::Over(look) => {
            let Some(node) = &edited else {
                return nothing(EntrySaved::Gone);
            };
            if node.is_dir || node.is_symlink {
                return nothing(EntrySaved::NotAFile);
            }
            if node.encrypted {
                return nothing(EntrySaved::Encrypted);
            }
            let now = OriginalLook::of_zipped(node, index.zip_crc32(inner));
            if now != look {
                return nothing(EntrySaved::Changed(now));
            }
            (inner.to_owned(), vec![inner.to_owned()])
        }
        EntryPlace::Beside(names) => match names.into_iter().find(|name| !index.exists(name)) {
            Some(name) => (name, Vec::new()),
            None => return nothing(EntrySaved::NoFreeName),
        },
    };
    let mode = edited
        .filter(|node| !node.is_dir && !node.is_symlink)
        .and_then(|node| node.mode);
    let changeset = Changeset {
        adds: vec![AddEntry {
            inner_path: name.clone(),
            source: AddSource::LocalPath(local),
        }],
        replaced_files,
        edited: true,
        modes: mode
            .map(|mode| HashMap::from([(name.clone(), mode)]))
            .unwrap_or_default(),
        ..Changeset::default()
    };
    hooks.written.clone_from(&name);
    apply_edit(working, zip, &changeset, &hooks)?;
    let built = hooks.built.lock_ignore_poison().take();
    // `check_built` stops an edit that has none.
    let look = built.ok_or_else(|| unreadable(working, "the new zip wasn't looked at"))?;
    Ok(EntrySaved::Landed {
        look,
        inner: name,
        zip: ZipLanded::default(),
    })
}

fn read_index(zip: &Path) -> Result<ArchiveIndex, EditError> {
    let source = LocalFileSource::open(zip).map_err(|e| {
        EditError::Op(crate::error_classification::classify_io_error(
            &e,
            crate::wire_paths::engine_text(zip),
        ))
    })?;
    ArchiveIndex::parse(Arc::new(source), ArchiveFormat::Zip, None)
        .map_err(|e: ArchiveError| unreadable(zip, &e.to_string()))
}

fn unreadable(zip: &Path, why: &str) -> EditError {
    EditError::Op(WriteOperationError::WriteError {
        path: crate::wire_paths::engine_text(zip),
        message: why.to_owned().into(),
    })
}

/// The mutator's hooks for a save: its cancel and pause, how far it is, and what it's about to land.
/// ❌ Not `MutatorHooks`, whose progress goes out as events (`../save_back.rs`, "No events").
struct SaveHooks {
    state: Arc<WriteOperationState>,
    progress: Option<RemoteProgressObserver>,
    landed: LandedNote,
    /// The inner path the save writes.
    written: String,
    /// The saved entry in the new zip, read before that takes the old one's name: read afterwards,
    /// somebody else's quick save would pass for ours.
    built: Mutex<Option<OriginalLook>>,
}

impl MutationHooks for SaveHooks {
    fn is_cancelled(&self) -> bool {
        self.state.intent().is_cancelled()
    }

    fn wait_if_paused(&self) {
        self.state.pause_gate.wait_while_paused_sync(self.state.intent());
    }

    fn on_progress(&self, progress: MutationProgress) {
        let Some(tell) = &self.progress else { return };
        tell(match progress.entries_done >= progress.entries_total {
            true => RemoteCommitProgress::Finishing,
            false => RemoteCommitProgress::Transferring {
                bytes_done: progress.bytes_done,
                bytes_total: progress.bytes_total,
            },
        });
    }

    fn note_pending(&self, path: &Path) {
        self.state.scope().host().announce(path);
    }

    /// The new zip has to show the save, or the person's next one would find nothing to go over.
    fn check_built(&self, new_archive: &Path) -> Result<(), MutationError> {
        let not_there = || MutationError::Io(std::io::ErrorKind::InvalidData.into());
        let index = read_index(new_archive).map_err(|_| not_there())?;
        let node = index.get(&self.written).ok_or_else(not_there)?;
        let checksum = index.zip_crc32(&self.written).ok_or_else(not_there)?;
        *self.built.lock_ignore_poison() = Some(OriginalLook::of_zipped(&node, Some(checksum)));
        Ok(())
    }

    fn on_landed(&self, rewrite: Option<TailRewrite>) {
        self.landed.record(rewrite);
    }
}

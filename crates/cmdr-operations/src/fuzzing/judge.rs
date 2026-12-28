//! Judges a program step by step through the step oracle
//! (`transfer/volume/safety_oracle/step.rs`): a snapshot of both stores before
//! and after every step, what the step asked for, and its terminal event; then
//! the end-of-program check. Also the hand-breaking a characterization cell
//! does between a step's settle and its after-snapshot ([`Tamper`]).

use cmdr_fs::staging::temp_sibling_name_with_uuid;
use cmdr_fs::volume::Volume;

use super::personality::Pair;
use super::program::World;
use super::scripted_volume::Side;
use super::world::{Sides, app};
use crate::transfer::volume::{Leniency, Outcome, Snapshot};
#[cfg(test)]
use crate::types::{RecoveredOriginal, WriteOperationError};
use crate::types::{WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent};

/// Both stores as they are now, read under every wrapper (nothing traced).
pub(crate) async fn snapshot(sides: &Sides) -> Snapshot {
    let mut snapshot = Snapshot::new();
    for (_, stack) in sides.all() {
        snapshot.add_store(&stack.store, sides.host()).await;
    }
    snapshot
}

/// The volumes whose personality refuses every delete.
pub(crate) fn leniency(world: &World, sides: &Sides) -> Leniency {
    let personalities = match world.pair {
        Pair::Two(a, b) => vec![(Side::A, a), (Side::B, b)],
        Pair::Same(a) => vec![(Side::A, a)],
    };
    Leniency {
        deletes_refused: personalities
            .into_iter()
            .filter(|(_, personality)| personality.deletes_fail())
            .map(|(side, _)| sides.id(side).to_owned())
            .collect(),
        sessions_gone: Vec::new(),
        deletes_refused_at: Vec::new(),
        looks_refused_at: Vec::new(),
        asides_out_of_reach: Vec::new(),
    }
}

/// The terminal event a step's operation emitted.
#[derive(Clone, Debug)]
pub(crate) enum Terminal {
    Complete(Box<WriteCompleteEvent>),
    Cancelled(WriteCancelledEvent),
    Failed(WriteErrorEvent),
}

impl Terminal {
    /// As the oracle reads it: the terminal event an operation emitted before
    /// it settled, or, for one that `settled` with none, `Silent`.
    pub(crate) fn outcome(terminal: Option<&Self>, settled: bool) -> Outcome<'_> {
        match terminal {
            Some(Self::Complete(event)) => Outcome::Complete(event),
            Some(Self::Cancelled(event)) => Outcome::Cancelled(event),
            Some(Self::Failed(event)) => Outcome::Failed(event),
            None if settled => Outcome::Silent,
            None => Outcome::NoOperation,
        }
    }

    /// How many files it lists as not transferred.
    #[cfg(test)]
    pub(crate) fn files_listed(&self) -> usize {
        self.list().map_or(0, |list| list.files)
    }

    #[cfg(test)]
    fn list(&self) -> Option<&crate::types::NotTransferred> {
        match self {
            Self::Complete(event) => event.not_transferred.as_ref(),
            Self::Failed(event) => event.not_transferred.as_ref(),
            Self::Cancelled(event) => event.not_transferred.as_ref(),
        }
    }

    /// How many items it isn't sure of.
    #[cfg(test)]
    pub(crate) fn not_sure(&self) -> usize {
        self.list().map_or(0, |list| list.not_sure.len())
    }

    /// With each item it lists as not transferred spelled as `spelled` answers.
    pub(crate) fn listing_as(mut self, spelled: &dyn Fn(&str) -> String) -> Self {
        let list = match &mut self {
            Self::Complete(event) => event.not_transferred.as_mut(),
            Self::Failed(event) => event.not_transferred.as_mut(),
            Self::Cancelled(event) => event.not_transferred.as_mut(),
        };
        if let Some(list) = list {
            for item in &mut list.items {
                item.path = spelled(&item.path);
            }
            for item in &mut list.not_sure {
                item.path = spelled(&item.path);
                item.place = spelled(&item.place);
            }
        }
        self
    }

    /// With every path the oracle reads spelled from `folder` (`/left/x` for
    /// `<folder>/left/x`), as the local harness's snapshots spell theirs.
    #[cfg(test)]
    pub(crate) fn spelled_from(mut self, folder: &str) -> Self {
        match &mut self {
            Self::Complete(_) => {}
            Self::Cancelled(event) => respell_kept(&mut event.rollback.recovered, folder),
            Self::Failed(event) => respell_error(&mut event.error, folder),
        }
        self.listing_as(&|path| path.strip_prefix(folder).unwrap_or(path).to_owned())
    }
}

#[cfg(test)]
fn respell(path: &mut String, folder: &str) {
    if let Some(under) = path.strip_prefix(folder) {
        *path = under.to_owned();
    }
}

#[cfg(test)]
fn respell_kept(kept: &mut [RecoveredOriginal], folder: &str) {
    for original in kept {
        respell(&mut original.path, folder);
        respell(&mut original.kept_at, folder);
    }
}

/// The paths `safety_oracle/accounts.rs` reads off an error.
#[cfg(test)]
fn respell_error(error: &mut WriteOperationError, folder: &str) {
    match error {
        WriteOperationError::NewDataKeptAt { kept_at, .. } => respell(kept_at, folder),
        WriteOperationError::OriginalsKeptAside { cause, recovered } => {
            respell_kept(recovered, folder);
            respell_error(cause, folder);
        }
        WriteOperationError::NewFilesKept { cause, .. } | WriteOperationError::SourceNotRemoved { cause, .. } => {
            respell_error(cause, folder);
        }
        _ => {}
    }
}

/// A hand-made break of the world after one step settles and before the
/// oracle looks: proof that a clause fires on a real run, not only on a
/// hand-built snapshot.
#[derive(Clone, Debug)]
pub(crate) struct Tamper {
    /// The step it follows.
    pub(crate) after_step: usize,
    pub(crate) side: Side,
    pub(crate) change: Change,
}

/// What a [`Tamper`] does to one side's store.
#[derive(Clone, Debug)]
pub(crate) enum Change {
    /// Deletes the file at the path.
    Remove(String),
    /// Replaces the file's bytes with bytes nothing else holds.
    Replace(String),
    /// Leaves a temp no event reports in the folder.
    PlantTemp(String),
    /// Leaves a user-named file with bytes nothing else holds at the path.
    PlantFile(String),
    /// Rewrites the archive file `archive` with its entry `inner` holding
    /// bytes nothing else holds, every other entry copied as it was: a
    /// landing inside an archive that went wrong while the archive stays whole.
    ReplaceEntry {
        /// The archive file's path.
        archive: String,
        /// The entry's name inside it.
        inner: String,
    },
}

impl Tamper {
    pub(crate) async fn apply(&self, sides: &Sides) {
        let store = &sides.get(self.side).store;
        match &self.change {
            Change::Remove(path) => store.delete(app(path)).await.expect("the tampered file deletes"),
            Change::Replace(path) => store.replace_file_from_outside(app(path), b"tampered|".to_vec(), 0),
            Change::PlantTemp(folder) => {
                let name = temp_sibling_name_with_uuid("planted.txt", uuid::Uuid::nil());
                let path = if folder.as_str() == "/" {
                    format!("/{name}")
                } else {
                    format!("{folder}/{name}")
                };
                store
                    .import_file_at(app(&path), b"planted|".to_vec(), None)
                    .await
                    .expect("the planted temp imports");
            }
            Change::PlantFile(path) => store
                .import_file_at(app(path), b"planted-file|".to_vec(), None)
                .await
                .expect("the planted file imports"),
            Change::ReplaceEntry { archive, inner } => {
                let mut raw = Vec::new();
                let mut stream = store.open_read_stream(app(archive)).await.expect("the archive reads");
                while let Some(chunk) = stream.next_chunk().await {
                    raw.extend_from_slice(&chunk.expect("the archive reads"));
                }
                let rewritten = with_entry_replaced(&raw, inner);
                store.replace_file_from_outside(app(archive), rewritten, 0);
            }
        }
    }
}

/// `raw`'s zip with the entry `inner` holding `tampered|`, every other entry
/// copied raw.
fn with_entry_replaced(raw: &[u8], inner: &str) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(raw)).expect("the archive parses");
    let mut out = std::io::Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(&mut out);
    let mut found = false;
    for at in 0..zip.len() {
        let entry = zip.by_index_raw(at).expect("the entry reads");
        if entry.name().is_ok_and(|name| name == inner) {
            found = true;
            let options = cmdr_archive::mutator::with_entry_mtime(
                zip::write::SimpleFileOptions::default(),
                std::time::UNIX_EPOCH,
            );
            drop(entry);
            writer.start_file(inner, options).expect("the entry starts");
            std::io::Write::write_all(&mut writer, b"tampered|").expect("the entry writes");
        } else {
            writer.raw_copy_file(entry).expect("the entry copies");
        }
    }
    assert!(found, "the archive holds no entry {inner}");
    writer.finish().expect("the archive finishes");
    out.into_inner()
}

#[cfg(test)]
#[path = "judge_tests.rs"]
mod tests;

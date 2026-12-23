//! `Volume`'s "Change attributes" methods on the store: the reference answer to what
//! `conformance::attributes` asks, plus the knobs that make it answer like a filesystem that
//! keeps less, or a write that's refused (the engine's skip paths).
//!
//! The mode is the listing's `permissions` (every entry has one here, so `0` is mode `000`),
//! the user flags are the store's own `extra.flags`, and the DOS attributes are the entry's
//! `dos`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::RwLock;

use super::{FixturePath, InMemoryEntry, InMemoryVolume, app_of, shown};
use crate::app_path::{AppPath, AppPathBuf, PathArithmetic as _};
use crate::file_identity::FileId;
use crate::ignore_poison::RwLockIgnorePoison;
use crate::metadata::{
    AttributeModel, AttributeModelAnswer, AttributeRefusal, AttributeState, AttributeWriteError, DosAttributes,
    ListedFlags, MODE_BITS, UserFlags,
};
use crate::volume::{EntryKind, VolumeError};

/// A write the store is told to answer the way a real filesystem sometimes does
/// ([`InMemoryVolume::set_attribute_write_lie`]).
#[derive(Debug, Clone)]
pub enum AttributeWriteLie {
    /// Refuses every write at the path with this error, leaving the item untouched: a file
    /// someone else owns (`PermissionDenied` with `EPERM`), a read-only mount.
    Refuse(VolumeError),
    /// Lands the mode, then refuses the rest with this error and can't put the mode back: the
    /// write reports `resulted: Some`, the state the caller must journal.
    RefuseAfterTheMode(VolumeError),
    /// Lands the write but drops these mode bits from it, the way a kernel drops setgid on a
    /// group the owner isn't in: the answer differs from the target.
    DropsModeBits(u32),
}

/// The store's attribute knobs. All off by default: every path answers the reference model
/// and every write lands.
// DEFAULT-OK: no subtree with its own model and no lie is the plain store's true answer.
#[derive(Default)]
pub(super) struct AttributeAnswers {
    /// [`InMemoryVolume::with_attribute_model_under`]'s answers; the deepest holding a
    /// path wins.
    models_under: Vec<(AppPathBuf, AttributeModelAnswer)>,
    /// [`InMemoryVolume::with_another_drive_at`]'s folders.
    other_drives: Vec<AppPathBuf>,
    /// [`InMemoryVolume::set_attribute_write_lie`]'s lies, by exact path.
    lies: RwLock<HashMap<AppPathBuf, AttributeWriteLie>>,
}

impl InMemoryVolume {
    /// What every path offers unless told otherwise: every class, so the reference covers
    /// each one a real backend may.
    pub const REFERENCE_ATTRIBUTE_MODEL: AttributeModel = AttributeModel {
        mode: true,
        flags: UserFlags::LOCKED.union(UserFlags::HIDDEN),
        dos: DosAttributes::ALL,
    };

    /// Makes [`Volume::attribute_model_at`](crate::volume::Volume::attribute_model_at) answer
    /// `answer` for `under` and everything below it: an exFAT stick under a disk
    /// (`Unavailable`), or a POSIX-only filesystem. A write there refuses what the answer
    /// doesn't cover, as a real one does.
    pub fn with_attribute_model_under(mut self, under: impl Into<PathBuf>, answer: AttributeModelAnswer) -> Self {
        self.attributes
            .models_under
            .push((app_of(&under.into()).into_owned(), answer));
        self
    }

    /// Makes [`Volume::leads_to_another_drive`](crate::volume::Volume::leads_to_another_drive)
    /// answer `true` for the folder `at`: another share an SMB DFS link reaches through it.
    pub fn with_another_drive_at(mut self, at: impl Into<PathBuf>) -> Self {
        self.attributes.other_drives.push(app_of(&at.into()).into_owned());
        self
    }

    /// Makes every attribute write at `path` answer the way `lie` says.
    pub fn set_attribute_write_lie(&self, path: &(impl FixturePath + ?Sized), lie: AttributeWriteLie) {
        let normalized = self.normalize(&path.fixture_path()).into_owned();
        self.attributes.lies.write_ignore_poison().insert(normalized, lie);
    }

    pub(super) fn attribute_model_at_impl(&self, path: &AppPath) -> AttributeModelAnswer {
        let normalized = self.normalize(path).into_owned();
        self.attributes
            .models_under
            .iter()
            .filter(|(under, _)| normalized.starts_with(&self.normalize(under)))
            .max_by_key(|(under, _)| self.normalize(under).names().count())
            .map_or(
                AttributeModelAnswer::Available(Self::REFERENCE_ATTRIBUTE_MODEL),
                |(_, answer)| *answer,
            )
    }

    pub(super) fn leads_to_another_drive_impl(&self, path: &AppPath) -> bool {
        let normalized = self.normalize(path).into_owned();
        self.attributes
            .other_drives
            .iter()
            .any(|at| *self.normalize(at) == *normalized)
    }

    pub(super) fn read_attributes_impl(&self, path: &AppPath) -> Result<AttributeState, VolumeError> {
        self.stat_entry_with(path, attributes_of)
    }

    pub(super) fn write_attributes_impl(
        &self,
        path: &AppPath,
        target: &AttributeState,
    ) -> Result<AttributeState, AttributeWriteError> {
        let refused = |error: VolumeError| AttributeWriteError::untouched(AttributeRefusal::Volume(error));
        let current = self.read_attributes_impl(path).map_err(refused)?;
        let model = match self.attribute_model_at_impl(path) {
            AttributeModelAnswer::Available(model) => model,
            AttributeModelAnswer::Unavailable(_) => AttributeModel::NONE,
        };
        if let Some(refusal) = current.refusal_before_writing(target, &model) {
            return Err(AttributeWriteError::untouched(refusal));
        }
        let normalized = self.normalize(path).into_owned();
        let lie = self.attributes.lies.read_ignore_poison().get(&normalized).cloned();
        let mut entries = self.entries.write_ignore_poison();
        let entry = entries
            .get_mut(&normalized)
            .ok_or_else(|| refused(VolumeError::NotFound(shown(path))))?;
        match lie {
            None => land(entry, target, 0),
            Some(AttributeWriteLie::DropsModeBits(bits)) => land(entry, target, bits),
            Some(AttributeWriteLie::Refuse(error)) => Err(refused(error)),
            Some(AttributeWriteLie::RefuseAfterTheMode(error)) => {
                if let Some(mode) = target.mode {
                    entry.metadata.permissions = mode;
                }
                let left = attributes_of(entry);
                Err(AttributeWriteError {
                    refusal: AttributeRefusal::Volume(error),
                    resulted: (!left.same_attributes(&current)).then(|| Box::new(left)),
                })
            }
        }
    }
}

fn land(
    entry: &mut InMemoryEntry,
    target: &AttributeState,
    dropped: u32,
) -> Result<AttributeState, AttributeWriteError> {
    if let Some(mode) = target.mode {
        entry.metadata.permissions = mode & MODE_BITS & !dropped;
    }
    entry.extra.flags = target.flags;
    entry.dos = target.dos;
    if !target.dos.is_empty() || entry.metadata.listed_flags.is_some() {
        entry.metadata.listed_flags = ListedFlags::from_dos(target.dos);
    }
    Ok(attributes_of(entry))
}

fn attributes_of(entry: &InMemoryEntry) -> AttributeState {
    AttributeState {
        mode: Some(entry.metadata.permissions & MODE_BITS),
        flags: entry.extra.flags,
        dos: entry.dos,
        kind: EntryKind::of(&entry.metadata),
        has_acl: false,
        system_locked: false,
        identity: Some(FileId::from_stored(0, u128::from(entry.node))),
    }
}

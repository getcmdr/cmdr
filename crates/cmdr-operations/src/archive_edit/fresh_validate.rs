//! Structural validation of a staged fresh ZIP before it may be published:
//! the three byte counts agree, and the archive reads back as exactly the
//! planned tree, or holds as many entries when it's too big to list.

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use cmdr_archive::read::{QuarantineReason, SanitizedName, sanitize_entry_name};
use cmdr_archive::{ArchiveError, ArchiveFormat, ArchiveIndex, ArchiveVolume};
use cmdr_fs::volume::host::VolumeHost;
use tokio_util::sync::CancellationToken;

use super::super::refused_destination::refuse_unholdable_destination_on;
use super::super::state::WriteOperationState;
use super::super::types::{ArchiveNameRefusal, ArchiveReadLimit, CompressFormat, ReadLimits, WriteOperationError};
use super::edit_error::EditError;
use super::fresh_7z;
use super::fresh_plan::FreshPlan;
use super::outage_wait::StepError;
use crate::transfer::volume::failed_path_text;
use cmdr_fs::volume::{Volume, VolumeError};

/// How a stage is read back: its format, and the password a header-encrypted
/// 7z needs to list at all (every other archive lists without one). Its `Debug`
/// never prints the password.
#[derive(Clone, Copy)]
pub(super) struct ReadBack<'a> {
    pub(super) format: CompressFormat,
    pub(super) password: Option<&'a str>,
}

impl std::fmt::Debug for ReadBack<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadBack")
            .field("format", &self.format)
            .field("password", &self.password.map(|_| "<redacted>"))
            .finish()
    }
}

impl ReadBack<'static> {
    /// A zip: its central directory lists without a password.
    #[cfg(test)]
    pub(super) const ZIP: Self = Self {
        format: CompressFormat::Zip,
        password: None,
    };
}

/// What a staged ZIP must read back as: every planned entry at the path the
/// archive reader gives it, plus the ancestor directories the reader
/// synthesizes. Comparing raw entry counts misfires, because the reader treats
/// `\` as a separator: a file named `a\b.txt` reads back as `a/` + `b.txt`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ExpectedIndex {
    /// `(path, is_dir)` for every node, root excluded.
    pub(super) nodes: BTreeSet<(String, bool)>,
    /// Planned names the reader would quarantine. Any is a validation failure:
    /// Cmdr never publishes an archive it can't show in full.
    pub(super) quarantined: usize,
}

impl ExpectedIndex {
    /// What `plan` reads back as, or anything at all once `cancel` fires.
    pub(super) fn of_plan(plan: &FreshPlan, cancel: &CancellationToken) -> Self {
        Self::of_names(names_until(plan, cancel))
    }

    pub(super) fn of_names<'a>(names: impl IntoIterator<Item = (&'a str, bool)>) -> Self {
        let mut expected = Self {
            nodes: BTreeSet::new(),
            quarantined: 0,
        };
        for (name, is_dir) in names {
            let SanitizedName::Accepted(path) = sanitize_entry_name(name) else {
                expected.quarantined += 1;
                continue;
            };
            let mut ancestor = path.as_str();
            while let Some((parent, _)) = ancestor.rsplit_once('/') {
                expected.nodes.insert((parent.to_string(), true));
                ancestor = parent;
            }
            expected.nodes.insert((path, is_dir));
        }
        expected
    }

    fn of_index(index: &ArchiveIndex) -> Self {
        let mut nodes = BTreeSet::new();
        let mut stack = vec![String::new()];
        while let Some(dir) = stack.pop() {
            for node in index.list(&dir).unwrap_or_default() {
                if node.is_dir {
                    stack.push(node.path.clone());
                }
                nodes.insert((node.path, node.is_dir));
            }
        }
        Self {
            nodes,
            quarantined: index.quarantined().len(),
        }
    }
}

/// The plan's entry names, each with whether it's a folder, up to the moment `cancel` fires:
/// what lets a pass over millions of them stop on the way.
fn names_until<'a>(
    plan: &'a FreshPlan,
    cancel: &'a CancellationToken,
) -> impl Iterator<Item = (&'a str, bool)> + Clone {
    plan.entries
        .iter()
        .take_while(|_| !cancel.is_cancelled())
        .map(|entry| (entry.name.as_str(), entry.is_directory))
}

/// Refuses a plan whose archive Cmdr's reader wouldn't open, before the producer
/// spawns: otherwise the whole compress (and any upload) runs only for
/// [`validate_stage`] to reject it.
///
/// ❗ Never stricter than the reader: a refusal here is of an archive it would have
/// turned down. The names go through the reader's own pass (`ArchiveIndex::check_names`),
/// and a 7z's header is added up the way its parser charges it
/// (`fresh_7z::header_bytes`). What the plan can't know, the AppleDouble sidecars a
/// Mac's xattrs add to a zip, is left to the read-back: they're no items, only names.
///
/// Its answer means nothing once `cancel` fires.
pub(super) fn check_readable_size(
    plan: &FreshPlan,
    format: CompressFormat,
    limits: ReadLimits,
    cancel: &CancellationToken,
) -> Result<(), WriteOperationError> {
    let refused = |limit, max: usize| WriteOperationError::ArchiveTooBigToOpen { limit, max: max as u64 };
    // As each writer spells them: only a zip marks a folder with a trailing slash.
    let checked = match format {
        CompressFormat::Zip => ArchiveIndex::check_names(
            names_until(plan, cancel),
            ArchiveFormat::Zip,
            limits.items,
            limits.path_bytes,
        ),
        CompressFormat::SevenZ => ArchiveIndex::check_names(
            names_until(plan, cancel).map(|(name, is_directory)| (fresh_7z::entry_name(name), is_directory)),
            ArchiveFormat::SevenZ,
            limits.items,
            limits.path_bytes,
        ),
    };
    match checked {
        Err(ArchiveError::TooManyItems { max }) => return Err(refused(ArchiveReadLimit::Items, max)),
        // Millions of files are over both limits, and the pass meets the paths first. A person
        // can count their items and not their paths' bytes, so that's the one to say. The
        // root is an item too, so a plan of `items` entries is already one over.
        Err(ArchiveError::PathsTooLong { .. }) if plan.entries.len() >= limits.items => {
            return Err(refused(ArchiveReadLimit::Items, limits.items));
        }
        Err(ArchiveError::PathsTooLong { max }) => return Err(refused(ArchiveReadLimit::PathBytes, max)),
        // The pass has no other answer; a new one is the read-back's to give.
        Err(_) | Ok(()) => {}
    }
    if format == CompressFormat::SevenZ && fresh_7z::header_bytes(&plan.entries) > limits.sevenz_header_bytes {
        return Err(refused(ArchiveReadLimit::ListMemory, limits.sevenz_header_bytes));
    }
    Ok(())
}

/// What a finished archive has to turn out to be before it's published.
#[derive(Clone, Copy)]
pub(super) enum ReadsBackAs<'a> {
    /// This tree, as Cmdr's reader lists it.
    Tree(&'a ExpectedIndex),
    /// This many entries, for an archive Cmdr's reader won't list for its size, which the person
    /// wanted all the same. Less thorough: another name in the right number goes unnoticed. An
    /// archive that was cut short doesn't.
    EntryCount {
        entries: u64,
        /// What reading a 7z's header may take.
        sevenz_memory_kib: usize,
    },
}

/// Refuses `archive` when its drive would open the folder it goes into under another name, which
/// puts the archive in the wrong one (`refused_destination.rs`).
pub(super) async fn refuse_unholdable_folder_of(
    archive: &AppPath,
    volume: &Arc<dyn Volume>,
    state: &WriteOperationState,
) -> Result<(), EditError> {
    match archive.parent() {
        Some(folder) => refuse_unholdable_destination_on(state, volume, folder)
            .await
            .map_err(EditError::Op),
        None => Ok(()),
    }
}

/// Refuses a plan whose entry names the archive reader would quarantine or
/// merge, before the producer spawns: otherwise the whole compress (and any
/// upload) runs only for [`validate_stage`] to reject it, and the message could
/// name no file.
///
/// Two entries collide when they read back as one path (a file `a\b.txt` next to
/// a real `a/b.txt`), or when one is a FILE at a path another needs as a folder
/// (`a` next to `a\b.txt`). Two folders at one path merge harmlessly and pass.
/// ❗ [`validate_stage`]'s set comparison can't catch either: one entry shadows
/// the other and both read back as a single node.
///
/// Its answer means nothing once `cancel` fires.
pub(super) fn check_entry_names(plan: &FreshPlan, cancel: &CancellationToken) -> Result<(), WriteOperationError> {
    // Archive path → (the entry that claimed it, is it a folder).
    let mut claimed: HashMap<String, (&str, bool)> = HashMap::new();
    let mut accepted = Vec::with_capacity(plan.entries.len());
    for (name, is_directory) in names_until(plan, cancel) {
        let raw = name.trim_end_matches('/');
        let path = match sanitize_entry_name(name) {
            SanitizedName::Accepted(path) => path,
            SanitizedName::Quarantined(reason) => {
                return Err(WriteOperationError::ArchiveEntryNameRefused {
                    entry: raw.to_string(),
                    reason: match reason {
                        QuarantineReason::ParentTraversal => ArchiveNameRefusal::ParentTraversal,
                        QuarantineReason::TooDeep => ArchiveNameRefusal::TooDeep,
                        QuarantineReason::TooLong => ArchiveNameRefusal::TooLong,
                        QuarantineReason::Empty => ArchiveNameRefusal::Empty,
                    },
                });
            }
        };
        match claimed.get(&path) {
            // Two folders at one path merge.
            Some(&(_, true)) if is_directory => {}
            Some(&(other, _)) => return Err(collision(raw, other, &path)),
            None => {
                claimed.insert(path.clone(), (raw, is_directory));
            }
        }
        accepted.push((raw, path));
    }
    for (raw, path) in accepted.iter().take_while(|_| !cancel.is_cancelled()) {
        let mut ancestor = path.as_str();
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            if let Some(&(file, false)) = claimed.get(parent) {
                return Err(collision(raw, file, parent));
            }
            ancestor = parent;
        }
    }
    Ok(())
}

fn collision(entry: &str, other: &str, archive_path: &str) -> WriteOperationError {
    WriteOperationError::ArchiveEntryNamesCollide {
        entry: entry.to_string(),
        other: other.to_string(),
        archive_path: archive_path.to_string(),
    }
}

/// Checks a staged zip or 7z before it may be published. A read the volume refused
/// comes back as the volume's own error (`StepError::Fault`), so the caller
/// can wait out a dropped share and check again; a mismatch ends the compress.
pub(super) async fn validate_stage(
    volume: &Arc<dyn Volume>,
    path: &AppPath,
    writer_bytes: u64,
    producer_bytes: u64,
    expected: ReadsBackAs<'_>,
    read_back: ReadBack<'_>,
) -> Result<(), StepError> {
    let meta = volume
        .get_metadata(path)
        .await
        .map_err(|error| unreadable(path, error))?;
    let stat_bytes = meta.size.unwrap_or(u64::MAX);
    if writer_bytes != producer_bytes || stat_bytes != producer_bytes {
        return Err(StepError::Ended(EditError::Op(WriteOperationError::WriteError {
            path: failed_path_text(path),
            message: format!(
                "archive byte counts disagree (producer {producer_bytes}, writer {writer_bytes}, destination {stat_bytes})"
            )
            .into(),
        })));
    }
    let format = match read_back.format {
        CompressFormat::Zip => ArchiveFormat::Zip,
        CompressFormat::SevenZ => ArchiveFormat::SevenZ,
    };
    // Read back as the archive it is on its volume: a local parent's file opens at its
    // native path (`ArchiveVolume::new_at`).
    let archive = ArchiveVolume::new_at(Arc::clone(volume), path.to_owned(), format, VolumeHost::detached());
    // A header-encrypted 7z lists only with its password; every other archive
    // lists without one (a zip's central directory and a 7z's plain header).
    if let Some(password) = read_back.password {
        archive.set_password(password.to_string());
    }
    let as_planned = match expected {
        ReadsBackAs::Tree(expected) => {
            let index = archive.index().await.map_err(|error| unreadable(path, error))?;
            expected.quarantined == 0 && ExpectedIndex::of_index(&index) == *expected
        }
        ReadsBackAs::EntryCount {
            entries,
            sevenz_memory_kib,
        } => {
            let counted = archive
                .count_entries(sevenz_memory_kib)
                .await
                .map_err(|error| unreadable(path, error))?;
            counted == entries
        }
    };
    if !as_planned {
        return Err(StepError::Ended(EditError::Op(WriteOperationError::WriteError {
            path: failed_path_text(path),
            message: "the staged archive did not read back as the planned entries".into(),
        })));
    }
    Ok(())
}

/// A read of the stage the volume refused: a fault an outage wait judges,
/// reported as a read failure of the stage otherwise.
fn unreadable(path: &AppPath, error: VolumeError) -> StepError {
    let otherwise = EditError::Op(WriteOperationError::ReadError {
        path: failed_path_text(path),
        message: cmdr_fs::error_detail::ErrorDetail::of(error.clone()),
    });
    StepError::fault(error, otherwise)
}

//! The steps with one end inside the world's archive: a copy or move into it,
//! a copy or move out of it, and an edit inside it, each through the start a
//! click reaches (`start_volume_copy` / `start_volume_move` over a routed
//! `/box.zip`, the in-archive delete route, the archive-edit driver). Before
//! each one the archive gets a fresh `ArchiveVolume` and route, since the
//! test registry forgets no index and a stale one reads entries that are gone.

use std::sync::Arc;

use cmdr_archive::mutator::Changeset;
use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::{AppPathBuf, PathArithmetic, PathFlavor};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{RoutedKind, Volume, VolumeId};
use cmdr_operation_log::types::Initiator;

use super::{StepContext, StepOutcome, StepRecord, pick_from, ran, record, seed_preview, settle};
use crate::archive_edit::ArchiveEditRequest;
use crate::fuzzing::program::{Step, StepKind, ZipEditKind};
use crate::fuzzing::scripted_volume::Side;
use crate::fuzzing::world::{ZIP, app};
use crate::host::OperationEventSink;
use crate::manager::OperationSummaryText;
use crate::transfer::volume::{StepAct, Transfer, ZipChange, entry_path};
use crate::types::VolumeCopyConfig;

/// An inner path of the archive as the snapshot names it: `/box.zip/a/b` is
/// `/box.zip!/a/b`.
fn snapshot_path(path: &str) -> String {
    entry_path(ZIP, path.strip_prefix(ZIP).unwrap_or(path).trim_start_matches('/'))
}

/// [`snapshot_path`] for a path in the archive, and any other as it is.
fn snapshot_path_of_any(path: &str) -> String {
    match path.strip_prefix(ZIP) {
        Some(inside) if inside.starts_with('/') => snapshot_path(path),
        _ => path.to_owned(),
    }
}

/// An app path inside the archive as its inner path (`album/one.bin`).
fn inner(path: &str) -> String {
    path.strip_prefix(ZIP).unwrap_or(path).trim_matches('/').to_owned()
}

impl StepContext<'_> {
    /// The side holding the archive when it's there and reads whole, else
    /// `None` (the world has none, or a step moved, removed, or replaced it).
    fn zip_side(&self) -> Option<Side> {
        let side = self.sides.zip_side()?;
        self.before.is_expanded(self.sides.id(side), ZIP).then_some(side)
    }

    /// Routes `/box.zip` on the archive's side to a fresh `ArchiveVolume` over
    /// the side's stack, so the engine's reads of it are traced and an
    /// interrupt can land in them.
    fn route_zip(&self, side: Side) {
        let parent = Arc::clone(&self.sides.get(side).volume) as Arc<dyn Volume>;
        let root = AppPathBuf::parse(ZIP, PathFlavor::Posix).expect("the archive's path");
        let archive = ArchiveVolume::new_at(parent, root, ArchiveFormat::Zip, self.sides.host().clone());
        self.engine
            .volumes()
            .route(app(ZIP), RoutedKind::Archive, Arc::new(archive) as Arc<dyn Volume>);
    }

    /// Every entry the archive shows, as the engine's paths (`/box.zip/…`),
    /// read through an archive volume over the store, so nothing is traced.
    async fn zip_entries(&self, side: Side) -> Vec<FileEntry> {
        let parent = Arc::clone(&self.sides.get(side).store) as Arc<dyn Volume>;
        let root = AppPathBuf::parse(ZIP, PathFlavor::Posix).expect("the archive's path");
        let archive = ArchiveVolume::new_at(parent, root, ArchiveFormat::Zip, self.sides.host().clone());
        let mut entries = Vec::new();
        let mut folders = vec![ZIP.to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in archive.list_directory(app(&folder), None).await.unwrap_or_default() {
                if entry.is_directory {
                    folders.push(entry.path.wire().into_owned());
                }
                entries.push(entry);
            }
        }
        entries.sort_by(|a, b| a.path.wire().cmp(&b.path.wire()));
        entries
    }

    /// A copy or move from the step's side into a folder of the archive.
    pub(super) async fn transfer_into_zip(&mut self, step: &Step, at: usize) -> StepRecord {
        let Some(zip_side) = self.zip_side() else {
            return record(format!("{:?} (no archive)", step.kind), StepOutcome::NothingToDo);
        };
        let from = step.side;
        let same_side = self.sides.id(from) == self.sides.id(zip_side);
        // The archive itself is never one of its own sources.
        let candidates: Vec<(AppPathBuf, bool)> = super::user_entries(self.sides.get(from))
            .into_iter()
            .filter(|(path, _)| !(same_side && &*path.wire() == ZIP))
            .collect();
        let sources = pick_from(&candidates, step.sources);
        let mut folders = vec![ZIP.to_owned()];
        folders.extend(
            self.zip_entries(zip_side)
                .await
                .into_iter()
                .filter(|entry| entry.is_directory)
                .map(|entry| entry.path.wire().into_owned()),
        );
        let dest = folders[usize::from(step.to) % folders.len()].clone();
        let is_move = step.kind == StepKind::MoveIntoZip;
        let resolved = format!(
            "{:?} {} {sources:?} -> {} {dest}, {:?}",
            step.kind,
            self.sides.id(from),
            self.sides.id(zip_side),
            step.policy
        );
        if sources.is_empty() {
            return record(resolved, StepOutcome::NothingToDo);
        }
        self.route_zip(zip_side);
        let held = self.sides.get(from).store.held_entries();
        let preview_id = seed_preview(self.engine, &held, &sources, step.preview, at);
        let act = StepAct::Transfer(Transfer {
            is_move,
            source_volume: self.sides.id(from).to_owned(),
            sources: sources.iter().map(|path| path.wire().into_owned()).collect(),
            dest_volume: self.sides.id(zip_side).to_owned(),
            dest_folder: snapshot_path(&dest),
            policy: step.policy,
            answer: step.answer,
            rewrites: Some(ZIP.to_owned()),
            skips_folder_merges: false,
            // An archive edit stops at its first failure.
            carries_on: false,
        });
        let (source_id, dest_id) = (self.sides.id(from), self.sides.id(zip_side));
        self.start_transfer(
            step,
            is_move,
            (source_id, dest_id),
            sources,
            dest,
            preview_id,
            resolved,
            act,
        )
        .await
    }

    /// A copy or move of entries of the archive to a folder on the step's side.
    pub(super) async fn transfer_out_of_zip(&mut self, step: &Step, at: usize) -> StepRecord {
        let Some(zip_side) = self.zip_side() else {
            return record(format!("{:?} (no archive)", step.kind), StepOutcome::NothingToDo);
        };
        let to = step.side;
        let entries = self.zip_entries(zip_side).await;
        let sources = pick_from(&depth_two(&entries), step.sources);
        let folders = super::folders(self.sides.get(to));
        let dest = folders[usize::from(step.to) % folders.len()].clone();
        let is_move = step.kind == StepKind::MoveOutOfZip;
        let resolved = format!(
            "{:?} {} {sources:?} -> {} {dest}, {:?}",
            step.kind,
            self.sides.id(zip_side),
            self.sides.id(to),
            step.policy
        );
        if sources.is_empty() {
            return record(resolved, StepOutcome::NothingToDo);
        }
        self.route_zip(zip_side);
        let preview_id = seed_preview(self.engine, &entries, &sources, step.preview, at);
        let act = StepAct::Transfer(Transfer {
            is_move,
            source_volume: self.sides.id(zip_side).to_owned(),
            sources: sources.iter().map(|path| snapshot_path(&path.wire())).collect(),
            dest_volume: self.sides.id(to).to_owned(),
            dest_folder: dest.clone(),
            policy: step.policy,
            answer: step.answer,
            rewrites: is_move.then(|| ZIP.to_owned()),
            skips_folder_merges: false,
            carries_on: self.carries_on,
        });
        let (source_id, dest_id) = (self.sides.id(zip_side), self.sides.id(to));
        self.start_transfer(
            step,
            is_move,
            (source_id, dest_id),
            sources,
            dest,
            preview_id,
            resolved,
            act,
        )
        .await
    }

    /// Starts a copy or move from `ids.0` to `ids.1`, waits for it, and
    /// records what it asked for.
    #[allow(
        clippy::too_many_arguments,
        reason = "both zip directions hand the same request through; a struct would only rename its fields"
    )]
    async fn start_transfer(
        &mut self,
        step: &Step,
        is_move: bool,
        (source_id, dest_id): (&str, &str),
        sources: Vec<AppPathBuf>,
        dest: String,
        preview_id: Option<String>,
        resolved: String,
        act: StepAct,
    ) -> StepRecord {
        let sink = self.sink(step);
        let config = VolumeCopyConfig {
            progress_interval_ms: 0,
            conflict_resolution: step.policy,
            preview_id,
            ..VolumeCopyConfig::default()
        };
        let events = Arc::clone(&sink) as Arc<dyn OperationEventSink>;
        let (source_id, dest_id) = (source_id.to_owned(), dest_id.to_owned());
        let started = if is_move {
            self.engine
                .start_volume_move(
                    events,
                    VolumeId::from_wire(source_id),
                    sources,
                    VolumeId::from_wire(dest_id),
                    dest,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        } else {
            self.engine
                .start_volume_copy(
                    events,
                    VolumeId::from_wire(source_id),
                    sources,
                    VolumeId::from_wire(dest_id),
                    dest,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        };
        let outcome = settle(self.engine, &sink, started).await;
        let mut record = ran(record(resolved, outcome), act, &sink);
        record.terminal = record
            .terminal
            .map(|terminal| terminal.listing_as(&snapshot_path_of_any));
        record
    }

    /// A delete, rename, or new folder inside the archive.
    pub(super) async fn zip_edit(&mut self, step: &Step) -> StepRecord {
        let Some(zip_side) = self.zip_side() else {
            return record("ZipEdit (no archive)".to_owned(), StepOutcome::NothingToDo);
        };
        let volume = self.sides.id(zip_side);
        let entries = self.zip_entries(zip_side).await;
        let picked = pick_from(&depth_two(&entries), step.sources);
        let taken = |path: &str| entries.iter().any(|entry| entry.path == path);
        let (change, changeset) = match step.zip_edit {
            ZipEditKind::Delete => {
                let deletes = picked.iter().map(|path| inner(&path.wire())).collect();
                let targets = picked.iter().map(|path| snapshot_path(&path.wire())).collect();
                (
                    ZipChange::Delete(targets),
                    Changeset {
                        deletes,
                        ..Changeset::default()
                    },
                )
            }
            ZipEditKind::Rename => {
                let Some(from) = picked.first() else {
                    return record("ZipEdit rename (empty archive)".to_owned(), StepOutcome::NothingToDo);
                };
                let to = free_name(&from.wire(), "renamed", &taken);
                let change = ZipChange::Rename {
                    from: snapshot_path(&from.wire()),
                    to: snapshot_path(&to),
                };
                let renames = vec![(inner(&from.wire()), inner(&to))];
                (
                    change,
                    Changeset {
                        renames,
                        ..Changeset::default()
                    },
                )
            }
            ZipEditKind::Mkdir => {
                let mut folders = vec![ZIP.to_owned()];
                folders.extend(
                    entries
                        .iter()
                        .filter(|entry| entry.is_directory)
                        .map(|entry| entry.path.wire().into_owned()),
                );
                let parent = &folders[usize::from(step.to) % folders.len()];
                let path = free_name(&format!("{parent}/new folder"), "", &taken);
                let mkdirs = vec![inner(&path)];
                (
                    ZipChange::Mkdir(snapshot_path(&path)),
                    Changeset {
                        mkdirs,
                        ..Changeset::default()
                    },
                )
            }
        };
        let resolved = format!("ZipEdit {volume} {change:?}");
        if matches!(&change, ZipChange::Delete(targets) if targets.is_empty()) {
            return record(resolved, StepOutcome::NothingToDo);
        }
        self.route_zip(zip_side);
        let sink = self.sink(step);
        let events = Arc::clone(&sink) as Arc<dyn OperationEventSink>;
        let started = if let ZipEditKind::Delete = step.zip_edit {
            crate::testing::route_archive_delete(self.engine, events, &picked, &VolumeId::from_wire(volume), 0, None)
                .await
        } else {
            let request = ArchiveEditRequest {
                archive_path: app(ZIP).to_owned(),
                parent_volume_id: VolumeId::from_wire(volume),
                changeset,
                summary: OperationSummaryText::default(),
                preview_id: None,
                packed_by: None,
                initiator: Initiator::User,
            };
            crate::testing::archive_edit_start(self.engine, events, request, 0).await
        };
        let outcome = settle(self.engine, &sink, started).await;
        let act = StepAct::ZipEdit {
            volume: volume.to_owned(),
            archive: ZIP.to_owned(),
            change,
        };
        ran(record(resolved, outcome), act, &sink)
    }
}

/// The archive's entries at depth one and two inside it, each with whether
/// it's a folder: what a mask picks from, as on a side.
fn depth_two(entries: &[FileEntry]) -> Vec<(AppPathBuf, bool)> {
    entries
        .iter()
        .filter(|entry| inner(&entry.path.wire()).split('/').count() <= 2)
        .filter_map(|entry| {
            Some((
                AppPathBuf::parse(&entry.path.wire(), PathFlavor::Posix).ok()?,
                entry.is_directory,
            ))
        })
        .collect()
}

/// `path` with `tag` worked into its leaf (`a (renamed).txt`; an empty tag
/// keeps the leaf), numbered on until no entry holds the name.
fn free_name(path: &str, tag: &str, taken: &impl Fn(&str) -> bool) -> String {
    let app = AppPathBuf::parse(path, PathFlavor::Posix).expect("an archive path");
    let parent = app
        .parent()
        .map_or_else(|| "/".to_owned(), |parent| parent.wire().into_owned());
    let leaf = app.file_name().map(|name| name.wire().into_owned()).unwrap_or_default();
    let (stem, ext) = match leaf.rfind('.') {
        Some(dot) if dot > 0 => (&leaf[..dot], &leaf[dot..]),
        _ => (leaf.as_str(), ""),
    };
    let base = if tag.is_empty() {
        stem.to_owned()
    } else {
        format!("{stem} ({tag})")
    };
    (1..)
        .map(|n| {
            if n == 1 {
                format!("{base}{ext}")
            } else {
                format!("{base} {n}{ext}")
            }
        })
        .map(|name| format!("{}/{name}", parent.trim_end_matches('/')))
        .find(|candidate| !taken(candidate))
        .expect("a free name")
}

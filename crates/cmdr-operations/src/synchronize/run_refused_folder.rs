//! A batch whose destination FOLDER has a name the destination can't store.
//!
//! A new folder copies whole when it can, and the copy engine asks about its name like any
//! item's. When its rows land one by one (one entry the comparison left out is enough), the
//! folder is a batch's `dest_parent`, which the engine makes before it looks at a single item,
//! so its refusal ends that call with nobody asked. The run asks here, about the FOLDER, and a
//! Skip leaves out every batch under it. DETAILS § "A name the destination refuses".
//!
//! Two ways to know: the drive's rules say so up front ([`Runner::folder_refused_by_name`]), or
//! the server says so when the engine makes the folder ([`refused_folder`]). ❗ The rules go
//! first: finding the refused level by making the ones above it would itself make `dir` for
//! `dir./sub` on Linux's FAT drivers, which report no refusal at all (#2296).

use std::ffi::OsStr;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

use super::super::super::event_sinks::OperationEventSink;
use super::super::super::local_disk::HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES;
use super::super::super::name_rules::DestinationNames;
use super::super::super::refused_destination::{refused_by_the_rules, refused_folder_on};
use super::super::super::refused_name::{RefusedItem, RefusedNameAnswer, ask_async, refusal_reason};
use super::super::super::state::WriteOperationState;
use super::super::super::transfer::volume::{PathRole, failed_path_text, map_volume_error};
use super::super::super::types::{RefusedNameReason, SourceItemOutcome, WriteOperationError, WriteOperationPhase};
use super::super::part_sink::PartSink;
use super::{CopyBatch, CopyItem, Ending, Runner, SyncSide};

/// The folder a destination refused the name of, at or above a batch's `dest_parent`.
pub(super) struct RefusedFolder {
    path: AppPathBuf,
    reason: RefusedNameReason,
    /// What a Stop ends the run with.
    error: WriteOperationError,
}

/// The folder `error` is about, when it's the destination refusing to make `dest_parent` for a
/// name on the way there. `None` for any other failure, an item's own refused name included:
/// the engine asked about that one already.
pub(super) async fn refused_folder(
    volume: &dyn Volume,
    dest_parent: &AppPath,
    error: &WriteOperationError,
) -> Option<RefusedFolder> {
    let (WriteOperationError::InvalidName { path, .. } | WriteOperationError::NameTooLong { path }) = error else {
        return None;
    };
    if *path != failed_path_text(dest_parent) {
        return None;
    }
    let mut refused = RefusedFolder {
        path: dest_parent.to_owned(),
        reason: refusal_reason(error)?,
        error: error.clone(),
    };
    // The refusal names the whole path, so the deepest folder that CAN be made says whose name
    // it was: the one below it. The engine was making these anyway.
    while let Some(parent) = refused.path.parent() {
        match volume.create_directory_all(parent).await {
            Err(e @ VolumeError::InvalidName(_)) => {
                let error = map_volume_error(&failed_path_text(parent), PathRole::Destination, e);
                refused = RefusedFolder {
                    path: parent.to_owned(),
                    reason: refusal_reason(&error)?,
                    error,
                };
            }
            Ok(_) => break,
            // Can't tell which one: the failure stands.
            Err(_) => return None,
        }
    }
    Some(refused)
}

impl Runner {
    /// Which names `side` refuses, resolved by the first [`Self::folder_refused_by_name`] there.
    fn names(&self, side: SyncSide) -> &DestinationNames {
        match side {
            SyncSide::Left => &self.left_names,
            SyncSide::Right => &self.right_names,
        }
    }

    /// The folder at or above `batch`'s that its side's rules refuse. ❌ Never told by making it
    /// or by looking whether it's there (`refused_destination.rs`).
    pub(super) async fn folder_refused_by_name(&self, batch: &CopyBatch) -> Option<RefusedFolder> {
        let (to, host) = (batch.from.other(), self.state.scope().host());
        let (names, volume) = (self.names(to), self.volume(to));
        names.resolve_on(host, volume, &batch.dest_parent).await;
        let path = refused_folder_on(names, host, volume, &batch.dest_parent).await?;
        Some(RefusedFolder {
            reason: RefusedNameReason::NotAllowed,
            error: refused_by_the_rules(failed_path_text(&path)),
            path,
        })
    }

    /// Whether `side`'s rules refuse the last name of `landing`: whatever a lookup there finds has
    /// another name, so the copy engine gets the item and asks about it.
    pub(super) fn refuses_the_name_of(&self, side: SyncSide, landing: &AppPath) -> bool {
        let name = landing.file_name().and_then(|name| name.native_text());
        HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES && name.is_some_and(|name| self.names(side).refuses(OsStr::new(&*name)))
    }

    /// Skips `batch` when the person already left out a folder it lands in or under, and says
    /// whether it did.
    pub(super) fn left_out_with_its_folder(&mut self, batch: &CopyBatch) -> bool {
        let left_out = self
            .left_out_folders
            .iter()
            .any(|(to, folder)| *to == batch.from.other() && batch.dest_parent.starts_with(folder));
        if left_out {
            self.leave_out(&batch.items);
        }
        left_out
    }

    /// Settles items no part ever ran, left out with their folder.
    fn leave_out<'i>(&mut self, items: impl IntoIterator<Item = &'i CopyItem>) {
        for item in items {
            self.settle_unrun(
                &item.source,
                SourceItemOutcome::Skipped,
                false,
                Some(SkipReason::NameRefused),
                item.size,
                WriteOperationPhase::Copying,
            );
        }
    }

    /// Asks about `folder`, which the rules refuse, before any of `kept` reaches the copy engine.
    /// A Skip leaves them out, and every later batch under the folder.
    pub(super) async fn ask_before_the_copy(
        &mut self,
        batch: &CopyBatch,
        kept: &[&CopyItem],
        folder: RefusedFolder,
    ) -> Option<Ending> {
        match self.ask(&self.state, &*self.events, batch, kept, &folder).await {
            RefusedNameAnswer::Skip => {
                self.leave_out(kept.iter().copied());
                self.left_out_folders.push((batch.from.other(), folder.path));
                None
            }
            RefusedNameAnswer::Stop => Some(Ending::Failed(folder.error)),
            RefusedNameAnswer::Cancelled => Some(Ending::Cancelled),
        }
    }

    /// The question about `folder`, asked on `state` through `events`.
    async fn ask(
        &self,
        state: &Arc<WriteOperationState>,
        events: &dyn OperationEventSink,
        batch: &CopyBatch,
        kept: &[&CopyItem],
        folder: &RefusedFolder,
    ) -> RefusedNameAnswer {
        let item = RefusedItem {
            operation_id: &self.id,
            source_path: source_folder(batch, kept, &folder.path),
            dest_path: failed_path_text(&folder.path),
            source_size: None,
            source_is_directory: true,
            reason: folder.reason,
        };
        ask_async(state, events, &item).await
    }

    /// Asks about `folder`, whose refusal ended `batch` before any of `kept` was reached. A Skip
    /// leaves them out, and every later batch under the folder.
    pub(super) async fn ask_about_refused_folder(
        &mut self,
        part: &Arc<WriteOperationState>,
        sink: &PartSink,
        batch: &CopyBatch,
        kept: &[&CopyItem],
        folder: RefusedFolder,
    ) -> Option<Ending> {
        match self.ask(part, sink, batch, kept, &folder).await {
            RefusedNameAnswer::Skip => {
                // The rate never counts a skip as work done (`note_skipped`).
                self.state.note_skipped(kept.len(), kept.iter().map(|i| i.size).sum());
                for item in kept {
                    self.report(
                        &item.source,
                        SourceItemOutcome::Skipped,
                        false,
                        Some(SkipReason::NameRefused),
                    );
                }
                self.left_out_folders.push((batch.from.other(), folder.path));
                self.tick(WriteOperationPhase::Copying);
                None
            }
            RefusedNameAnswer::Stop => Some(Ending::Failed(folder.error)),
            RefusedNameAnswer::Cancelled => Some(Ending::Cancelled),
        }
    }
}

/// The source folder that lands as `folder`: as far above an item as `folder` is above its
/// landing (a landing names the same place as its source, `start.rs::landing_of`).
fn source_folder(batch: &CopyBatch, kept: &[&CopyItem], folder: &AppPath) -> String {
    let above = batch.dest_parent.names().count() - folder.names().count();
    let source = kept.first().and_then(|item| {
        let mut at = item.source.parent()?;
        for _ in 0..above {
            at = at.parent()?;
        }
        Some(at)
    });
    failed_path_text(source.unwrap_or(folder))
}

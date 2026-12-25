//! A tag rename's two phases. **Finding** (Scanning): list the reach and read every item's
//! tags, a folder's worth per call (`Volume::read_xattr_many`), keeping the items that carry
//! the old name, so the total is honest before the first write and a Cancel lands before it.
//! **Writing** (ChangingAttributes): a chunk of items recorded in the history before the first of
//! its writes, then each read AGAIN (`Verified`) right before its write, and the new set computed
//! from what it holds NOW.
//!
//! ❌ Never write from the finding read: another app can retag a file in between, and the
//! write would replace that. ❌ Never write a file whose tags can't be read or fully decoded:
//! that's a counted skip, never "untagged" (#541). `DETAILS.md` here.

use std::collections::VecDeque;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::dir_read::hidden_loops::{Entering, Place};
use cmdr_fs::entry::{FileEntry, TagsChange};
use cmdr_fs::finder_tags::{FINDER_TAGS_XATTR, TagRename, carries, decode, decode_strict, encode, renamed, tag_key};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError, VolumeId, XattrReadMode};

use cmdr_operation_log::types::EntryType;
use cmdr_operation_log::writer::JournalItem;

use super::TagRenameReach;
use crate::endings::{ItemEnding, LeftOut, OwnReason, Stayed, TagSkip};
use crate::event_sinks::OperationEventSink;
use crate::journal::{INTENDED_CHUNK, InPlaceChange, IntendedWrites, in_place_row};
use crate::metadata_walk::emit_changing_attributes_progress;
use crate::mounted_walk;
use crate::rt::Instant;
use crate::state::WriteOperationState;
use crate::transfer::volume::{PathRole, failed_path_text, listed_path, map_volume_error};
use tokio_util::sync::CancellationToken;

use crate::types::{WriteOperationPhase, WriteOperationType, WriteProgressEvent};

pub(super) use crate::metadata_walk::Stop;

/// What a volume's refusal means here: skip the item, or stop the whole walk.
enum Verdict {
    Skip,
    Stop(Stop),
}

fn verdict_for(error: VolumeError, path: &AppPath) -> Verdict {
    if error.transport_fault().is_some() {
        return Verdict::Stop(Stop::Failed(map_volume_error(
            &failed_path_text(path),
            PathRole::Source,
            error,
        )));
    }
    match error {
        VolumeError::Cancelled(_) => Verdict::Stop(Stop::Cancelled),
        // Gone, no access, nothing stored here, or anything else about this one item.
        _ => Verdict::Skip,
    }
}

/// What one finding read says about an item.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Finding {
    /// It carries the old name; `target` is the new name's color when it carries that too (a merge).
    Carries { target: Option<u8> },
    /// It doesn't carry the old name; `target` is the new name's color when it carries it.
    Lacks { target: Option<u8> },
    /// Its tags couldn't be read or decoded: a counted skip, never "untagged" (#541).
    Unknown,
}

/// Classifies one finding read. A transport fault or a cancel stops the walk.
pub(super) fn finding(
    answer: Result<Option<Vec<u8>>, VolumeError>,
    path: &AppPath,
    rename: &TagRename,
) -> Result<Finding, Stop> {
    let bytes = match answer {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(Finding::Lacks { target: None }),
        Err(error) => {
            return match verdict_for(error, path) {
                Verdict::Skip => Ok(Finding::Unknown),
                Verdict::Stop(stop) => Err(stop),
            };
        }
    };
    let tags = decode(&bytes);
    let target = if rename.respells() {
        None
    } else {
        let key = tag_key(rename.to());
        tags.iter().find(|tag| tag_key(&tag.name) == key).map(|tag| tag.color)
    };
    if carries(&tags, rename.from()) {
        return Ok(Finding::Carries { target });
    }
    // Lenient decode dropped something: the old name may be in what it couldn't read.
    if decode_strict(&bytes).is_err() {
        return Ok(Finding::Unknown);
    }
    Ok(Finding::Lacks { target })
}

/// What one found item needs, `W` saying what to write.
enum Decision<W> {
    /// It stays as it is, and counts as skipped.
    Skip(TagSkip),
    /// It holds what the rename would leave.
    AlreadyRight,
    Write(W),
}

/// A folder's items, and the folders a walk inside enters next, each with where it sits
/// (`crate::mounted_walk`).
type Listed = (Vec<AppPathBuf>, Vec<(AppPathBuf, Option<Place>)>);

/// One tag rename's walk: its context and its counts.
pub(super) struct Walker<'a> {
    volume: &'a Arc<dyn Volume>,
    volume_id: &'a str,
    /// Where progress goes; `None` for the dialog's count, which shows none.
    events: Option<&'a dyn OperationEventSink>,
    operation_id: &'a str,
    state: &'a Arc<WriteOperationState>,
    rename: &'a TagRename,
    /// The dialog's count stops on this (the dialog closed, or the scope changed).
    cancel: Option<CancellationToken>,
    /// Items found carrying the tag: the progress total.
    total: usize,
    /// Found items handled (renamed, already right, or skipped).
    pub(super) done: usize,
    /// Items found already carrying the NEW name (a merge's other side; none for a respell).
    pub(super) carrying_target: usize,
    /// The new name's color on the first item found carrying it: what a merge's warning names
    /// when Finder's registry doesn't know the tag.
    pub(super) target_color: Option<u8>,
    /// Folders listed so far, for the scan's progress line.
    folders_listed: usize,
    last_emit: Instant,
}

impl<'a> Walker<'a> {
    pub(super) fn new(
        volume: &'a Arc<dyn Volume>,
        volume_id: &'a str,
        events: Option<&'a dyn OperationEventSink>,
        operation_id: &'a str,
        state: &'a Arc<WriteOperationState>,
        rename: &'a TagRename,
        cancel: Option<CancellationToken>,
    ) -> Self {
        Self {
            volume,
            volume_id,
            events,
            operation_id,
            state,
            rename,
            cancel,
            total: 0,
            done: 0,
            carrying_target: 0,
            target_color: None,
            folders_listed: 0,
            last_emit: crate::rt::now(),
        }
    }

    /// The items within `reach` that carry the old name, in the order they were found.
    pub(super) async fn find(&mut self, reach: &TagRenameReach) -> Result<Vec<AppPathBuf>, Stop> {
        let mut tagged = Vec::new();
        match reach {
            TagRenameReach::Items(items) => {
                let items = crate::wire_paths::distinct_sources(items.clone());
                for chunk in items.chunks(FIND_CHUNK) {
                    self.stop_or_park().await?;
                    self.keep_tagged(chunk, &mut tagged).await?;
                }
            }
            TagRenameReach::Folder(folder) => {
                let (items, _) = self.list(folder, None).await?;
                self.keep_tagged(&items, &mut tagged).await?;
            }
            TagRenameReach::FolderAndInside(folder) => {
                let runtime = self.state.scope().host().runtime();
                let place = match mounted_walk::at_the_root(self.volume.as_ref(), folder, &runtime).await {
                    Ok(place) => place,
                    Err(error) => match verdict_for(error, folder) {
                        // The listing below meets the same refusal, and answers for it.
                        Verdict::Skip => None,
                        Verdict::Stop(stop) => return Err(stop),
                    },
                };
                let mut folders = VecDeque::from([(folder.clone(), place)]);
                while let Some((next, place)) = folders.pop_front() {
                    self.stop_or_park().await?;
                    let (items, inside) = self.list(&next, place.as_ref()).await?;
                    self.keep_tagged(&items, &mut tagged).await?;
                    folders.extend(inside);
                }
            }
        }
        self.emit_scan(None);
        Ok(tagged)
    }

    /// Reads `items`' tags in one call and keeps the ones carrying the old name. An item whose
    /// tags can't be read or decoded is a counted skip: it may carry the tag, so nothing is
    /// written and the outcome says so. A dead share stops the walk, so it never ends as a
    /// rename that found nothing.
    async fn keep_tagged(&mut self, items: &[AppPathBuf], tagged: &mut Vec<AppPathBuf>) -> Result<(), Stop> {
        if items.is_empty() {
            return Ok(());
        }
        let answers = self
            .volume
            .read_xattr_many(items, FINDER_TAGS_XATTR, XattrReadMode::AssumePathsExist)
            .await;
        for (path, answer) in items.iter().zip(answers) {
            let target = match finding(answer, path, self.rename)? {
                Finding::Carries { target } => {
                    tagged.push(path.clone());
                    self.total += 1;
                    target
                }
                Finding::Lacks { target } => target,
                Finding::Unknown => {
                    self.skip(TagSkip::Unreadable)?;
                    None
                }
            };
            if let Some(color) = target {
                self.carrying_target += 1;
                self.target_color.get_or_insert(color);
            }
        }
        Ok(())
    }

    /// Lists `folder`: its items (files and folders, a tag can sit on either), and the folders
    /// a walk inside enters. A link is never followed, and a folder where another drive is
    /// mounted (or one the volume reaches through it, an SMB DFS link) is never entered. A
    /// folder that can't be listed is skipped. `place` is where `folder` sits on a share whose
    /// rows may hide links: there, a link back up its own path is left out like any link (#2224).
    async fn list(&mut self, folder: &AppPath, place: Option<&Place>) -> Result<Listed, Stop> {
        let entries = match self.read_folder(folder).await {
            Ok(entries) => entries,
            Err(error) => {
                return match verdict_for(error, folder) {
                    Verdict::Skip => Ok((Vec::new(), Vec::new())),
                    Verdict::Stop(stop) => Err(stop),
                };
            }
        };
        let marks_links = self.volume.backend_kind().listings_mark_links();
        let mut items = Vec::with_capacity(entries.len());
        let mut inside = Vec::new();
        for entry in &entries {
            // A row holding a `..` name (a hostile `../x`) stops the operation: walked, it
            // would rewrite something outside the reach.
            let path = listed_path(entry)
                .map_err(|e| Stop::Failed(map_volume_error(&failed_path_text(folder), PathRole::Source, e)))?
                .into_owned();
            let kind = match EntryKind::of(entry) {
                EntryKind::Directory if !marks_links => match self.volume.entry_kind(&path).await {
                    Ok(kind) => kind,
                    Err(error) => match verdict_for(error, &path) {
                        Verdict::Skip => continue,
                        Verdict::Stop(stop) => return Err(stop),
                    },
                },
                kind => kind,
            };
            if kind == EntryKind::Symlink {
                continue;
            }
            if kind == EntryKind::Directory {
                let runtime = self.state.scope().host().runtime();
                let below = match mounted_walk::enter(self.volume.as_ref(), &path, place, &runtime).await {
                    Ok(Entering::Into(below)) => below,
                    Ok(Entering::LoopsBack | Entering::TooDeep) => continue,
                    Err(error) => match verdict_for(error, &path) {
                        Verdict::Skip => continue,
                        Verdict::Stop(stop) => return Err(stop),
                    },
                };
                if !self.is_another_drive(&path).await? {
                    inside.push((path.clone(), below));
                }
            }
            items.push(path);
        }
        self.folders_listed += 1;
        if self.throttle_passed() {
            self.emit_scan(Some(folder));
        }
        Ok((items, inside))
    }

    /// Whether the folder at `path` is another drive. A refused ask answers `true`: entering
    /// on no evidence could rewrite another drive's tags.
    async fn is_another_drive(&self, path: &AppPath) -> Result<bool, Stop> {
        if crate::mount_boundary::is_a_volume_mount_point(&**self.volume, path, self.state)
            .await
            .map_err(Stop::Failed)?
        {
            return Ok(true);
        }
        match self.volume.leads_to_another_drive(path).await {
            Ok(leads) => Ok(leads),
            Err(error) => match verdict_for(error, path) {
                Verdict::Skip => Ok(true),
                Verdict::Stop(stop) => Err(stop),
            },
        }
    }

    /// The folder's rows: a pane's watcher-backed listing when one is open, else the volume's.
    async fn read_folder(&self, path: &AppPath) -> Result<Vec<FileEntry>, VolumeError> {
        if let Some(cached) = self
            .state
            .scope()
            .host()
            .listings()
            .authoritative_listing(&VolumeId::from_wire(self.volume_id), path)
        {
            return Ok(cached);
        }
        self.volume
            .list_directory_with_cancel(path, None, Some(&self.state.backend_cancel))
            .await
    }

    /// Renames the tag on every found item, a chunk recorded in the history at a time.
    pub(super) async fn write(&mut self, tagged: Vec<AppPathBuf>) -> Result<(), Stop> {
        self.state.endings.plan(self.total, 0);
        self.emit_progress(None, true);
        for items in tagged.chunks(INTENDED_CHUNK) {
            self.write_chunk(items).await?;
        }
        self.emit_progress(None, true);
        Ok(())
    }

    /// Records what `items` are about to hold, then writes them. However the walk ends in it, each
    /// row then says what became of its file.
    async fn write_chunk(&mut self, items: &[AppPathBuf]) -> Result<(), Stop> {
        self.stop_or_park().await?;
        let mut rows = Vec::with_capacity(items.len());
        let mut decided = Vec::with_capacity(items.len());
        let answers = self
            .volume
            .read_xattr_many(items, FINDER_TAGS_XATTR, XattrReadMode::Verified)
            .await;
        for (path, answer) in items.iter().zip(answers) {
            decided.push(match self.decide(answer, path)? {
                Decision::Write(change) => {
                    rows.push(self.row(path, change));
                    Decision::Write(rows.len() - 1)
                }
                Decision::Skip(why) => Decision::Skip(why),
                Decision::AlreadyRight => Decision::AlreadyRight,
            });
        }
        let mut chunk = IntendedWrites::record(self.state.scope(), rows).await;
        let mut walked = Ok(());
        for (path, decision) in items.iter().zip(decided) {
            walked = self.write_item(path, decision, &mut chunk).await;
            if walked.is_err() {
                break;
            }
            self.done += 1;
            self.emit_progress(Some(path), false);
        }
        chunk.settle();
        walked
    }

    /// What an item that reads `answer` needs.
    fn decide(
        &self,
        answer: Result<Option<Vec<u8>>, VolumeError>,
        path: &AppPath,
    ) -> Result<Decision<TagsChange>, Stop> {
        let before = match answer {
            Ok(Some(bytes)) => bytes,
            // No tags at all now: the old name went since it was found.
            Ok(None) => return Ok(Decision::Skip(TagSkip::TagGone)),
            Err(error) => {
                return match verdict_for(error, path) {
                    Verdict::Skip => Ok(Decision::Skip(TagSkip::Unreadable)),
                    Verdict::Stop(stop) => Err(stop),
                };
            }
        };
        let Ok(tags) = decode_strict(&before) else {
            return Ok(Decision::Skip(TagSkip::Unreadable));
        };
        let Some(new_tags) = renamed(&tags, self.rename) else {
            return Ok(Decision::Skip(TagSkip::TagGone));
        };
        if new_tags == tags {
            return Ok(Decision::AlreadyRight);
        }
        Ok(match encode(&new_tags) {
            Ok(after) => Decision::Write(TagsChange { before, after }),
            Err(_) => Decision::Skip(TagSkip::NotWritten),
        })
    }

    fn row(&self, path: &AppPath, change: TagsChange) -> JournalItem {
        in_place_row(EntryType::File, self.volume_id, path, InPlaceChange::Tags(change))
    }

    /// One item of a chunk, whose row says it needs a write: read again, rename what it holds NOW,
    /// write. A skip leaves it as it was.
    async fn write_item(
        &mut self,
        path: &AppPath,
        decided: Decision<usize>,
        chunk: &mut IntendedWrites,
    ) -> Result<(), Stop> {
        self.stop_or_park().await?;
        let at = match decided {
            Decision::Write(at) => at,
            Decision::Skip(why) => return self.skip(why),
            Decision::AlreadyRight => return self.holds_the_new_name(),
        };
        let answer = self
            .volume
            .read_xattr_many(&[path.to_owned()], FINDER_TAGS_XATTR, XattrReadMode::Verified)
            .await
            .pop()
            .unwrap_or(Err(VolumeError::NotSupported));
        let change = match self.decide(answer, path)? {
            Decision::Write(change) => change,
            Decision::Skip(why) => return self.skip(why),
            Decision::AlreadyRight => return self.holds_the_new_name(),
        };
        if let Err(error) = self.volume.write_xattr(path, FINDER_TAGS_XATTR, &change.after).await {
            return match verdict_for(error, path) {
                Verdict::Skip => self.skip(TagSkip::NotWritten),
                Verdict::Stop(stop) => {
                    // The volume left, or was told to stop: the write may have landed all the same.
                    chunk.in_doubt(at);
                    Err(stop)
                }
            };
        }
        chunk.wrote(at, self.row(path, change));
        self.holds_the_new_name()?;
        // A tag lands with no new size (and on a QNAP no new date), so a re-stat can't show
        // it: ask the panes showing the file to read its tags again.
        if let Some(parent) = path.parent() {
            self.state.scope().host().listings().row_xattrs_may_have_changed(
                &VolumeId::from_wire(self.volume_id),
                parent,
                vec![path.to_owned()],
            );
        }
        Ok(())
    }

    /// An item stays as it was.
    fn skip(&self, why: TagSkip) -> Result<(), Stop> {
        let why = LeftOut::InOwnWords(OwnReason::Tag(why));
        self.state.settle(ItemEnding::LeftOut { why, bytes: 0 }, 1);
        Ok(())
    }

    /// An item holds what the rename leaves, written now or before.
    fn holds_the_new_name(&self) -> Result<(), Stop> {
        let ending = ItemEnding::Landed {
            bytes: 0,
            stayed: Stayed::Nothing,
        };
        self.state.settle(ending, 1);
        Ok(())
    }

    /// The cooperative boundary, where the walk checks cancel: parks while paused.
    async fn stop_or_park(&self) -> Result<(), Stop> {
        if self.cancel.as_ref().is_some_and(CancellationToken::is_cancelled) || self.state.stop_or_park_async().await {
            return Err(Stop::Cancelled);
        }
        Ok(())
    }

    fn emit_scan(&mut self, current: Option<&AppPath>) {
        let Some(events) = self.events else { return };
        let event = WriteProgressEvent::new(
            self.operation_id.to_string(),
            WriteOperationType::Tag,
            WriteOperationPhase::Scanning,
            None,
            self.total,
            0,
            0,
            0,
        )
        .with_scan_meta(current.map(failed_path_text), self.folders_listed, None);
        self.state.emit_progress_via_sink(events, event);
        self.state.scope().status().update(
            self.operation_id,
            WriteOperationPhase::Scanning,
            None,
            self.total,
            0,
            0,
            0,
        );
        self.last_emit = crate::rt::now();
    }

    /// A ChangingAttributes frame: items done of items found, no bytes. Throttled unless `force`.
    fn emit_progress(&mut self, current: Option<&AppPath>, force: bool) {
        let Some(events) = self.events else { return };
        if !force && !self.throttle_passed() {
            return;
        }
        emit_changing_attributes_progress(
            self.state,
            events,
            self.operation_id,
            WriteOperationType::Tag,
            current,
            self.done,
            self.total,
        );
        self.last_emit = crate::rt::now();
    }

    fn throttle_passed(&self) -> bool {
        crate::rt::since(self.last_emit) >= self.state.progress_interval
    }
}

/// How many Spotlight hits one finding read asks about: the size of a listing sweep's chunk.
const FIND_CHUNK: usize = 500;

#[cfg(test)]
#[path = "walk_find_tests.rs"]
mod find_tests;

//! The ChangingAttributes phase: each item read, its exact target computed from its own
//! state, and written, in ACCESS order, a chunk of them in the history before the first is.
//!
//! ❗ A folder its owner can't enter (no `r` or no `x`) is written BEFORE its contents (and
//! only then listed, if the scan couldn't), every other folder AFTER them. So a change that
//! revokes access never strands the folder's contents, and one that grants it opens the
//! folder first. The rows go to the history in write order, so the undo, which streams them
//! `seq DESC`, is access-safe both ways. ❌ Never collect rows and journal them at the end.
//! `DETAILS.md` § "Access order" and § "Recorded a chunk ahead".

use std::collections::HashSet;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::dir_read::hidden_loops::Place;
use cmdr_fs::file_identity::FileId;
use cmdr_fs::metadata::{AttributeChange, AttributeModel, AttributeState, AttributesChange};
use cmdr_fs::volume::{EntryKind, Volume};
use cmdr_operation_log::types::EntryType;
use cmdr_operation_log::writer::JournalItem;

use super::AttributesInside;
use super::skips::{Skip, Verdict, verdict_for, write_verdict};
use crate::endings::{ItemEnding, LeftOut, OwnReason};
use crate::event_sinks::OperationEventSink;
use crate::journal::{INTENDED_CHUNK, InPlaceChange, IntendedWrites, in_place_row};
use crate::metadata_walk::emit_changing_attributes_progress;
use crate::rt::Instant;
use crate::state::WriteOperationState;
use crate::transfer::volume::{PathRole, failed_path_text, map_volume_error};
use crate::types::{AttributeSkips, WriteOperationPhase, WriteOperationType, WriteProgressEvent};

/// The owner's read and execute bits: what it takes to list a folder and reach inside it.
const OWNER_ENTERS: u32 = 0o500;

pub(super) use crate::metadata_walk::Stop;

/// What the walk knows of a folder's contents.
#[derive(Debug)]
pub(super) enum Listing {
    /// Not listed yet: a folder found inside one listed late.
    NotYet,
    /// Listed: its children's nodes.
    Listed(Vec<usize>),
    /// The listing was refused (no access): tried again once the folder's own change lands.
    Refused,
    /// On a filesystem where nothing can change (a FAT stick mounted inside, say).
    Unavailable,
}

/// One item the walk reached.
#[derive(Debug)]
pub(super) struct Node {
    pub(super) path: AppPathBuf,
    /// File or folder, never a link (a link is counted, not kept).
    pub(super) kind: EntryKind,
    /// The node number the scan saw, so the write can tell the same item from one swapped
    /// in under its name. `None` where the backend has none.
    pub(super) scanned_node: Option<u64>,
    /// Whether the change applies to it (a selected item, or one `inside` takes).
    pub(super) target: bool,
    /// What the filesystem it's on lets a change touch.
    pub(super) model: AttributeModel,
    pub(super) listing: Listing,
    /// Whether the walk goes inside (a folder, in a walk that reaches inside).
    pub(super) enters: bool,
    /// Where the folder sits on a share whose rows may hide links; `None` elsewhere, and for a
    /// file (`crate::mounted_walk`).
    pub(super) place: Option<Place>,
}

/// One step of the depth-first write.
enum Step {
    Enter(usize),
    /// A folder written after its contents, as it read when the walk went in.
    Leave(usize, AttributeState),
}

/// One Change attributes operation's walk: its context, the tree it reached, and its counts.
pub(super) struct Walker<'a> {
    pub(super) volume: &'a Arc<dyn Volume>,
    pub(super) volume_id: &'a str,
    pub(super) events: &'a dyn OperationEventSink,
    pub(super) operation_id: &'a str,
    pub(super) state: &'a Arc<WriteOperationState>,
    pub(super) change: AttributeChange,
    pub(super) inside: Option<AttributesInside>,
    pub(super) nodes: Vec<Node>,
    pub(super) skips: AttributeSkips,
    /// Target items found so far: the progress total.
    total: usize,
    /// Target items handled (changed, already right, or skipped).
    pub(super) done: usize,
    /// Folders listed so far, for the scan's progress line.
    folders_listed: usize,
    /// The nodes this walk wrote: a hard link's other name is the same node, written once.
    written: HashSet<FileId>,
    /// The next chunk's writes, in the order they'll happen: each item, with its row.
    intended: Vec<(usize, JournalItem)>,
    last_emit: Instant,
}

impl<'a> Walker<'a> {
    pub(super) fn new(
        volume: &'a Arc<dyn Volume>,
        volume_id: &'a str,
        events: &'a dyn OperationEventSink,
        operation_id: &'a str,
        state: &'a Arc<WriteOperationState>,
        change: AttributeChange,
        inside: Option<AttributesInside>,
    ) -> Self {
        Self {
            volume,
            volume_id,
            events,
            operation_id,
            state,
            change,
            inside,
            nodes: Vec::new(),
            skips: AttributeSkips::default(),
            total: 0,
            done: 0,
            folders_listed: 0,
            written: HashSet::new(),
            intended: Vec::new(),
            last_emit: crate::rt::now(),
        }
    }

    pub(super) fn push_node(&mut self, node: Node) -> usize {
        if node.target {
            self.total += 1;
        }
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    /// Writes every root's tree, depth first, each folder before or after its contents by
    /// what the folder lets its owner do ([`OWNER_ENTERS`]).
    pub(super) async fn write(&mut self, roots: &[usize]) -> Result<(), Stop> {
        self.state.endings.plan(self.total, 0);
        self.emit_progress(None, true);
        let mut steps: Vec<Step> = roots.iter().rev().map(|&root| Step::Enter(root)).collect();
        while let Some(step) = steps.pop() {
            match step {
                // A file inside that the change doesn't take (a folders-only change).
                Step::Enter(i) if self.nodes[i].kind != EntryKind::Directory && !self.nodes[i].target => {}
                Step::Enter(i) if self.nodes[i].kind != EntryKind::Directory => {
                    if let Ok(before) = self.read_item(i).await? {
                        self.intend(i, &before).await?;
                    }
                }
                Step::Enter(i) => {
                    let mut written_first = false;
                    if self.nodes[i].target {
                        let before = match self.read_item(i).await? {
                            Ok(before) => before,
                            // Gone, swapped, or unreachable: what the scan listed inside
                            // it isn't this folder's any more, and stays as it was.
                            Err(skip) => {
                                self.skip_listed_inside(i, skip);
                                continue;
                            }
                        };
                        if before.mode.is_some_and(|mode| mode & OWNER_ENTERS != OWNER_ENTERS) {
                            self.intend(i, &before).await?;
                            // Its contents can't be read before its change lands.
                            self.write_intended().await?;
                            written_first = true;
                        } else {
                            steps.push(Step::Leave(i, before));
                        }
                    }
                    if self.nodes[i].enters {
                        self.open(i, written_first).await?;
                        if let Listing::Listed(children) = &self.nodes[i].listing {
                            steps.extend(children.iter().rev().map(|&child| Step::Enter(child)));
                        }
                    }
                }
                Step::Leave(i, before) => self.intend(i, &before).await?,
            }
        }
        self.write_intended().await?;
        self.emit_progress(None, true);
        Ok(())
    }

    /// Makes sure folder `i`'s contents are listed before the walk goes inside: a folder
    /// found late is listed now, one the scan couldn't list is tried again only after its
    /// own change landed (nothing else changed), and what stays unlisted is counted.
    async fn open(&mut self, i: usize, written_first: bool) -> Result<(), Stop> {
        let retry = match self.nodes[i].listing {
            Listing::NotYet => true,
            Listing::Refused => written_first,
            Listing::Listed(_) | Listing::Unavailable => false,
        };
        if retry {
            self.list(i).await?;
            // What it found late joins the plan.
            self.state.endings.plan(self.total, 0);
        }
        match self.nodes[i].listing {
            Listing::Refused => self.count_skip(Skip::Unreadable),
            Listing::Unavailable => self.count_skip(Skip::Unavailable),
            Listing::NotYet | Listing::Listed(_) => {}
        }
        Ok(())
    }

    /// Reads node `i` right before its write. `Err(skip)` (counted, the item done) when it's
    /// gone, unreachable, or no longer the item the scan listed (another node, another kind,
    /// a link).
    async fn read_item(&mut self, i: usize) -> Result<Result<AttributeState, Skip>, Stop> {
        self.stop_or_park().await?;
        let node = &self.nodes[i];
        let verdict = match self.volume.read_attributes(&node.path).await {
            Err(error) => verdict_for(error, None),
            Ok(state) if state.kind == EntryKind::Symlink => Verdict::Skip(Skip::Link),
            Ok(state) if state.kind != node.kind => Verdict::Skip(Skip::Vanished),
            Ok(state) => match (node.scanned_node, state.identity.and_then(|id| id.node_u64())) {
                (Some(scanned), Some(now)) if scanned != now => Verdict::Skip(Skip::Vanished),
                _ => return Ok(Ok(state)),
            },
        };
        let skip = match &verdict {
            Verdict::Skip(skip) => *skip,
            Verdict::Cancelled | Verdict::Fatal(_) => Skip::Other,
        };
        self.item_done(i, Some(verdict))?;
        Ok(Err(skip))
    }

    /// Folder `i` was skipped before the walk went inside: every target item the scan listed
    /// under it stays as it was, for the same reason.
    fn skip_listed_inside(&mut self, i: usize, skip: Skip) {
        let mut pending = vec![i];
        let mut targets = 0;
        while let Some(folder) = pending.pop() {
            let Listing::Listed(children) = &self.nodes[folder].listing else {
                continue;
            };
            pending.extend(children);
            targets += children.iter().filter(|&&child| self.nodes[child].target).count();
        }
        self.done += targets;
        self.skips.add(skip, targets);
        self.left_as_it_was(skip, targets);
    }

    /// Puts node `i` in the next chunk of writes, and makes the chunk once it's full. An item the
    /// change leaves as it is, or a node this walk already wrote (a hard link's other name), is done
    /// with no write.
    async fn intend(&mut self, i: usize, before: &AttributeState) -> Result<(), Stop> {
        let Some(target) = self.target_of(i, before) else {
            return self.item_was_right(i);
        };
        self.intended.push((i, self.row(i, before, &target)));
        if self.intended.len() == INTENDED_CHUNK {
            self.write_intended().await?;
        }
        Ok(())
    }

    /// Records the chunk, then writes it. However the walk ends in it, each row then says what
    /// became of its item.
    async fn write_intended(&mut self) -> Result<(), Stop> {
        let (items, rows): (Vec<usize>, Vec<JournalItem>) = std::mem::take(&mut self.intended).into_iter().unzip();
        let mut chunk = IntendedWrites::record(self.state.scope(), rows).await;
        let mut walked = Ok(());
        for (at, i) in items.into_iter().enumerate() {
            walked = self.write_item(i, at, &mut chunk).await;
            if walked.is_err() {
                break;
            }
        }
        chunk.settle();
        walked
    }

    /// Node `i`'s exact target from the state it's in, `None` when there's nothing to write.
    fn target_of(&self, i: usize, before: &AttributeState) -> Option<AttributeState> {
        let target = self.change.restricted_to(&self.nodes[i].model).target(before);
        let already_written = before.identity.is_some_and(|id| self.written.contains(&id));
        (!already_written && !target.same_attributes(before)).then_some(target)
    }

    /// The journal's row for node `i` going from `before` to `after`.
    fn row(&self, i: usize, before: &AttributeState, after: &AttributeState) -> JournalItem {
        let node = &self.nodes[i];
        let entry_type = match node.kind {
            EntryKind::Directory => EntryType::Dir,
            EntryKind::File | EntryKind::Symlink => EntryType::File,
        };
        let change = InPlaceChange::Attributes(AttributesChange {
            before: before.values(),
            after: after.values(),
        });
        in_place_row(entry_type, self.volume_id, &node.path, change)
    }

    /// Lands node `i`'s exact target, row `at` of `chunk`, and tells the chunk what RESULTED. ❗ The
    /// target comes from the item read AGAIN: the rest of the chunk, or a pause, may sit between
    /// this write and the read that intended it.
    async fn write_item(&mut self, i: usize, at: usize, chunk: &mut IntendedWrites) -> Result<(), Stop> {
        let Ok(before) = self.read_item(i).await? else {
            return Ok(());
        };
        let Some(target) = self.target_of(i, &before) else {
            return self.item_was_right(i);
        };
        let path = self.nodes[i].path.clone();
        let verdict = match self.volume.write_attributes(&path, &target).await {
            Ok(resulted) => {
                chunk.wrote(at, self.row(i, &before, &resulted));
                self.landed(&path, &before).await;
                (!resulted.same_attributes(&target)).then_some(Verdict::Skip(Skip::NotFullyApplied))
            }
            Err(refused) => {
                let resulted = refused.resulted;
                let verdict = write_verdict(refused.refusal, &before, &target);
                match (&resulted, &verdict) {
                    (Some(resulted), _) => {
                        chunk.wrote(at, self.row(i, &before, resulted));
                        self.landed(&path, &before).await;
                    }
                    // The volume left, or was told to stop: the write may have landed all the same.
                    (None, Verdict::Fatal(_) | Verdict::Cancelled) => chunk.in_doubt(at),
                    (None, Verdict::Skip(_)) => {}
                }
                Some(verdict)
            }
        };
        self.item_done(i, verdict)
    }

    /// A write changed the item at `path`: tell the panes showing its folder, since the volume's
    /// write doesn't.
    async fn landed(&mut self, path: &AppPath, before: &AttributeState) {
        if let Some(id) = before.identity {
            self.written.insert(id);
        }
        crate::rollback::notify_modified(&**self.volume, self.volume_id, path).await;
    }

    /// Target item `i` needed no change: it holds what was asked for already.
    fn item_was_right(&mut self, i: usize) -> Result<(), Stop> {
        self.state.settle(ItemEnding::InPlace, 1);
        self.handled(i);
        Ok(())
    }

    /// Target item `i` handled: `verdict` says why it stayed as it was, `None` when it changed.
    fn item_done(&mut self, i: usize, verdict: Option<Verdict>) -> Result<(), Stop> {
        let path = self.nodes[i].path.clone();
        if let Some(verdict) = verdict {
            let skip = match verdict {
                // It changed, if not exactly as asked.
                Verdict::Skip(Skip::NotFullyApplied) => None,
                Verdict::Skip(skip) => Some(skip),
                Verdict::Cancelled | Verdict::Fatal(_) => None,
            };
            self.skip_or_stop(verdict, &path)?;
            match skip {
                Some(skip) => self.left_as_it_was(skip, 1),
                None => self.changed(),
            }
        } else {
            self.changed();
        }
        self.handled(i);
        Ok(())
    }

    fn handled(&mut self, i: usize) {
        self.done += 1;
        let path = self.nodes[i].path.clone();
        self.emit_progress(Some(&path), false);
    }

    /// One target item was changed.
    fn changed(&self) {
        let ending = ItemEnding::landed(0);
        self.state.settle(ending, 1);
    }

    /// `items` target items weren't changed.
    fn left_as_it_was(&self, skip: Skip, items: usize) {
        let why = LeftOut::InOwnWords(OwnReason::Attributes(skip));
        self.state.settle(ItemEnding::LeftOut { why, bytes: 0 }, items);
    }

    /// Counts `verdict`'s skip, or ends the walk for a cancel or a volume that left (the
    /// error naming `path`, the item it was asked about).
    pub(super) fn skip_or_stop(&mut self, verdict: Verdict, path: &AppPath) -> Result<(), Stop> {
        match verdict {
            Verdict::Skip(skip) => {
                self.count_skip(skip);
                Ok(())
            }
            Verdict::Cancelled => Err(Stop::Cancelled),
            Verdict::Fatal(error) => Err(Stop::Failed(map_volume_error(
                &failed_path_text(path),
                PathRole::Source,
                error,
            ))),
        }
    }

    pub(super) fn count_skip(&mut self, skip: Skip) {
        self.skips.add(skip, 1);
    }

    /// The cooperative boundary, where the walk checks cancel: parks while paused.
    pub(super) async fn stop_or_park(&self) -> Result<(), Stop> {
        if self.state.stop_or_park_async().await {
            return Err(Stop::Cancelled);
        }
        Ok(())
    }

    /// A folder was listed: the scan's progress line climbs.
    pub(super) fn note_listed(&mut self, path: &AppPath) {
        self.folders_listed += 1;
        if self.done > 0 {
            // Listed late, mid-write: the write frame carries the raised total.
            return;
        }
        if !self.throttle_passed() {
            return;
        }
        self.emit_scan(Some(path));
    }

    /// The scan's last frame: what it found, final.
    pub(super) fn emit_scan_done(&mut self) {
        self.emit_scan(None);
    }

    fn emit_scan(&mut self, current: Option<&AppPath>) {
        let event = WriteProgressEvent::new(
            self.operation_id.to_string(),
            WriteOperationType::Attributes,
            WriteOperationPhase::Scanning,
            None,
            self.total,
            0,
            0,
            0,
        )
        .with_scan_meta(current.map(failed_path_text), self.folders_listed, None);
        self.state.emit_progress_via_sink(self.events, event);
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

    /// A ChangingAttributes frame: items done of items found (folders included), no bytes.
    /// Throttled unless `force`.
    fn emit_progress(&mut self, current: Option<&AppPath>, force: bool) {
        if !force && !self.throttle_passed() {
            return;
        }
        emit_changing_attributes_progress(
            self.state,
            self.events,
            self.operation_id,
            WriteOperationType::Attributes,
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

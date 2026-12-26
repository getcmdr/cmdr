//! The trash of a compress's originals ("Move into the archive"): only what the archive holds as it
//! is now goes.
//!
//! The same rule the permanent delete follows (`packed_sweep.rs`), and its question too: each item is
//! asked right before its own turn. The trash moves an item whole, so a folder that holds just what the
//! compress packed goes in one piece. One that holds anything else (a file that changed, one that turned
//! up since) stays with that, and what's still as packed in it goes piece by piece.
//!
//! Undo brings an item back with all it wears, so unlike the delete it lets tags go that the archive
//! doesn't hold, and OS junk files that turned up. `DETAILS.md` § "Originals a compress packed".

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_operation_log::types::SkipReason;

use super::super::endings::ORIGINAL_KEPT;
use super::super::event_sinks::{OperationEventSink, SinkDecorator};
use super::super::packed_originals::{PackedOriginals, Verdict};
use super::super::state::WriteOperationState;
use super::super::transfer::left_in_source::LeftInSource;
use super::super::types::{SourceItemOutcome, WriteCompleteEvent, WriteOperationError, WriteSourceItemDoneEvent};
use super::super::wire_paths::{engine_text, start_native_io};
use super::packed_sweep::archive_in_place;
use super::trash::{BatchPersonWait, FinderFallback, ToTrash, TrashQueue, move_to_trash_with, trash_files_through};

/// Trashes `sources`, the originals of compress `packed_by`, as far as its archive holds them.
/// Blocking.
pub(crate) fn trash_originals(
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &Arc<WriteOperationState>,
    sources: Vec<PathBuf>,
    packed_by: &str,
    finder: FinderFallback,
) -> Result<(), WriteOperationError> {
    let to_trash = |source: &Path| move_to_trash_with(source, finder, &BatchPersonWait { state, events });
    trash_originals_through(&to_trash, events, operation_id, state, sources, packed_by, finder)
}

/// [`trash_originals`] with the OS's trash as a seam.
pub(super) fn trash_originals_through(
    to_trash: &ToTrash<'_>,
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &Arc<WriteOperationState>,
    sources: Vec<PathBuf>,
    packed_by: &str,
    finder: FinderFallback,
) -> Result<(), WriteOperationError> {
    let kept = Kept::default();
    let packed = state.scope().stores().packed_originals().of(packed_by);
    // Nothing goes while the only other copy isn't where it was put.
    let archive_there = packed.as_ref().is_some_and(|packed| {
        let asked = state.scope().host().runtime().block_on(archive_in_place(state, packed));
        // Stopped while its drive was away: the batch meets that before its first item.
        asked.unwrap_or_else(|_| state.work_stopped())
    });
    let picked = sources.len();
    let mut queue: Box<dyn TrashQueue> = match &packed {
        Some(packed) if archive_there => Box::new(Originals::new(state, packed, sources, &kept)),
        _ => {
            log::warn!(
                target: "delete",
                "op={operation_id}: nothing of what compress {packed_by} packed goes (picked={picked}): {}",
                if packed.is_some() { "its archive isn't there as it was made" } else { "no record of what it packed" }
            );
            for source in sources {
                kept.note(source, Some(Verdict::Unproven));
                state.settle(ORIGINAL_KEPT, 1);
            }
            kept.archive_unconfirmed.store(packed.is_some(), Ordering::Relaxed);
            Box::new([].iter())
        }
    };
    let events = PackedTrashSink {
        inner: events,
        operation_id,
        kept: &kept,
    };
    trash_files_through(to_trash, &events, operation_id, state, &mut *queue, None, finder)?;
    // "Ask Finder" sends what the OS refused through here again.
    if !kept.refused.load(Ordering::Relaxed) {
        state.scope().stores().packed_originals().release(packed_by);
    }
    Ok(())
}

/// The originals still to go, judged one at a time.
struct Originals<'a> {
    state: &'a WriteOperationState,
    packed: &'a PackedOriginals,
    /// Everything the compress packed, by where it is on the disk.
    known: HashMap<PathBuf, AppPathBuf>,
    picked: HashSet<PathBuf>,
    upcoming: VecDeque<PathBuf>,
    kept: &'a Kept,
}

/// What one item's turn comes to.
enum Turn {
    Goes,
    Stays(Verdict),
    /// A `._name` whose item stays, which is what counts.
    StaysWithItsItem,
    /// A folder that stays, and what's to be asked by itself in it.
    ComesApart(Vec<PathBuf>),
    /// The operation is stopping or paused, so nothing found so far counts.
    NotNow,
}

impl<'a> Originals<'a> {
    fn new(state: &'a WriteOperationState, packed: &'a PackedOriginals, sources: Vec<PathBuf>, kept: &'a Kept) -> Self {
        let known: HashMap<PathBuf, AppPathBuf> = packed
            .everything()
            .filter_map(|path| Some((start_native_io(path).ok()?, path.clone())))
            .collect();
        let mut this = Self {
            state,
            packed,
            known,
            picked: sources.iter().cloned().collect(),
            upcoming: VecDeque::new(),
            kept,
        };
        this.upcoming = this.items_before_their_tags(sources).into();
        this
    }

    /// `paths` in their order, each `._name` of a packed item after the others: it holds that item's
    /// tags, so it stays with one that stays.
    fn items_before_their_tags(&self, paths: Vec<PathBuf>) -> Vec<PathBuf> {
        let (tags, mut items): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .partition(|path| self.item_with_tags_in(path).is_some());
        items.extend(tags);
        items
    }

    /// The packed item whose tags the `._name` at `native` holds.
    fn item_with_tags_in(&self, native: &Path) -> Option<PathBuf> {
        let item = native.file_name()?.to_str()?.strip_prefix("._")?;
        // allowed-std-join: the local disk's own path, beside a file the record names
        let item = native.with_file_name(item);
        self.known.contains_key(&item).then_some(item)
    }

    fn turn_of(&self, native: &Path) -> Turn {
        // One the compress never packed is in no archive.
        let Some(path) = self.known.get(native) else {
            return Turn::Stays(Verdict::Unproven);
        };
        if self.packed.walked(path) {
            return match cmdr_fs::disk::symlink_metadata(native) {
                Ok(now) if now.is_dir() => self.turn_of_folder(native),
                // Something else took its name.
                Ok(_) => Turn::Stays(Verdict::Changed),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Turn::Stays(Verdict::Gone),
                Err(_) => Turn::Stays(Verdict::Unproven),
            };
        }
        if self
            .item_with_tags_in(native)
            .is_some_and(|item| cmdr_fs::disk::symlink_metadata(item).is_ok())
        {
            return Turn::StaysWithItsItem;
        }
        match self.packed.judge_contents(path, native) {
            Verdict::Unchanged => Turn::Goes,
            verdict => Turn::Stays(verdict),
        }
    }

    /// Looks at everything in `folder` as it is on the disk now.
    fn turn_of_folder(&self, folder: &Path) -> Turn {
        // The folders holding something that stays, `folder` first.
        let mut stay: HashSet<PathBuf> = HashSet::new();
        let mut unread = vec![folder.to_path_buf()];
        while let Some(dir) = unread.pop() {
            let mut stays = false;
            match cmdr_fs::dir_read::read_dir(&dir) {
                Ok(rows) => {
                    for row in rows {
                        if self.state.is_stopping_or_paused() {
                            return Turn::NotNow;
                        }
                        let Ok(row) = row else {
                            stays = true;
                            continue;
                        };
                        match self.look_at_row(&row) {
                            Found::AsPacked => {}
                            Found::Folder(path) => unread.push(path),
                            Found::Other => stays = true,
                        }
                    }
                }
                Err(error) => stays = error.kind() != std::io::ErrorKind::NotFound,
            }
            if stays {
                for above in dir.ancestors() {
                    if !stay.insert(above.to_path_buf()) || above == folder {
                        break;
                    }
                }
            }
        }
        if stay.is_empty() {
            return Turn::Goes;
        }
        let mut parts: Vec<PathBuf> = Vec::new();
        for dir in &stay {
            // One that doesn't list keeps all it holds.
            let rows = cmdr_fs::dir_read::read_dir(dir).into_iter().flatten().flatten();
            parts.extend(
                rows.map(|row| row.path())
                    .filter(|path| self.known.contains_key(path) && !stay.contains(path)),
            );
        }
        parts.sort();
        Turn::ComesApart(self.items_before_their_tags(parts))
    }

    fn look_at_row(&self, row: &cmdr_fs::dir_read::DirEntry) -> Found {
        let native = row.path();
        let Ok(kind) = row.file_type() else {
            return Found::Other;
        };
        match self.known.get(&native) {
            Some(path) if self.packed.walked(path) => match kind.is_dir() {
                true => Found::Folder(native),
                false => Found::Other,
            },
            Some(path) => match self.packed.judge_contents(path, &native) {
                Verdict::Unchanged | Verdict::Gone => Found::AsPacked,
                _ => Found::Other,
            },
            // The OS writes these into any folder someone looks at.
            None if kind.is_file() && OsJunkFiles::Skip.leaves_out(&row.file_name(), false) => Found::AsPacked,
            None => Found::Other,
        }
    }

    /// The picked source `native` is, or is in.
    fn picked_over(&self, native: &Path) -> Option<PathBuf> {
        native
            .ancestors()
            .find(|above| self.picked.contains(*above))
            .map(Path::to_path_buf)
    }
}

/// What a folder's row says about moving that folder whole.
enum Found {
    AsPacked,
    /// A packed folder, to look into.
    Folder(PathBuf),
    /// Something the archive doesn't hold, or that couldn't be asked.
    Other,
}

impl TrashQueue for Originals<'_> {
    fn left(&self) -> usize {
        self.upcoming.len()
    }

    fn take_next(&mut self) -> Option<PathBuf> {
        while let Some(native) = self.upcoming.pop_front() {
            match self.turn_of(&native) {
                Turn::Goes => return Some(native),
                Turn::NotNow => {
                    self.upcoming.push_front(native);
                    return None;
                }
                // The batch says what became of a picked one, as any trash does.
                Turn::Stays(Verdict::Gone) if self.picked.contains(&native) => return Some(native),
                Turn::Stays(Verdict::Gone) => {}
                Turn::Stays(verdict) => {
                    if let Some(source) = self.picked_over(&native) {
                        self.kept.note(source, Some(verdict));
                    }
                    self.state.settle(ORIGINAL_KEPT, 1);
                }
                Turn::StaysWithItsItem => {
                    if let Some(source) = self.picked_over(&native) {
                        self.kept.note(source, Some(Verdict::NotHeld));
                    }
                }
                Turn::ComesApart(parts) => {
                    if let Some(source) = self.picked_over(&native) {
                        self.kept.note(source, None);
                    }
                    for part in parts.into_iter().rev() {
                        self.upcoming.push_front(part);
                    }
                }
            }
        }
        None
    }
}

/// What stays, noted as the trash meets it.
// DEFAULT-OK: a trash that hasn't looked at anything has kept nothing
#[derive(Default)]
struct Kept {
    /// The picked sources that stay, whole or in part, in the order they were met.
    sources: Mutex<Vec<Staying>>,
    archive_unconfirmed: AtomicBool,
    /// The OS wouldn't take some of what could go.
    refused: AtomicBool,
}

/// A picked source that stays, all of it or in part.
struct Staying {
    source: PathBuf,
    is_folder: bool,
    /// The folder came apart, so parts of it may be gone.
    in_part: bool,
    /// How many of its items nothing could vouch for.
    unproven: u32,
}

impl Kept {
    /// Something of the picked `source` stays, for `why`. `None`: it's a folder that came apart, whose
    /// parts have their own turns.
    fn note(&self, source: PathBuf, why: Option<Verdict>) {
        let mut sources = self.sources.lock_ignore_poison();
        // One source's parts have their turns in a row.
        if sources.last().is_none_or(|last| last.source != source) {
            sources.push(Staying {
                is_folder: cmdr_fs::disk::symlink_metadata(&source).is_ok_and(|now| now.is_dir()),
                source,
                in_part: false,
                unproven: 0,
            });
        }
        if let Some(staying) = sources.last_mut() {
            staying.in_part |= why.is_none();
            staying.unproven += u32::from(why == Some(Verdict::Unproven));
        }
    }
}

/// Reports each source that stayed, then completes the trash.
///
/// ❗ A file that changed is no news to a person (#2330): only the counts of the completion know.
/// Originals nothing could vouch for are.
struct PackedTrashSink<'a> {
    inner: &'a dyn OperationEventSink,
    operation_id: &'a str,
    kept: &'a Kept,
}

impl SinkDecorator for PackedTrashSink<'_> {
    fn inner(&self) -> &dyn OperationEventSink {
        self.inner
    }

    fn emit_complete(&self, mut event: WriteCompleteEvent) {
        self.kept.refused.store(event.refused.is_some(), Ordering::Relaxed);
        let mut left = LeftInSource::default();
        let mut skipped = event.top_level_skipped.unwrap_or_default();
        let sources = self.kept.sources.lock_ignore_poison();
        for staying in &*sources {
            self.inner.emit_source_item_done(WriteSourceItemDoneEvent {
                operation_id: self.operation_id.to_string(),
                source_path: engine_text(&staying.source),
                source_removed: false,
                outcome: if staying.in_part {
                    SourceItemOutcome::Done
                } else {
                    SourceItemOutcome::Skipped
                },
                skip_reason: (!staying.in_part).then_some(if staying.unproven > 0 {
                    SkipReason::UnverifiablePrecondition
                } else {
                    SkipReason::Drift
                }),
            });
            if staying.is_folder {
                skipped.folders += 1;
            } else {
                skipped.files += 1;
            }
            left.note_unproven(&staying.source, staying.is_folder, staying.unproven);
        }
        if !sources.is_empty() {
            log::info!(
                target: "delete",
                "op={}: {} picked originals stay in place, whole or in part",
                self.operation_id,
                sources.len()
            );
            if self.kept.archive_unconfirmed.load(Ordering::Relaxed) {
                left.note_archive_unconfirmed();
            }
            event.top_level_skipped = Some(skipped);
            event.appeared_during_move = left.appeared_during_move();
        }
        self.inner.emit_complete(event);
    }
}

//! What the rollback engine needs from whoever runs it: the volumes an operation
//! touched, hands that perform a decided act, answers that pace, stop, or park
//! the loop, and a voice that says where it stands.
//!
//! The engine here is a **planner**: it pages the journal, verifies each item
//! against its snapshot, decides the inverse act, and keeps the journal's books.
//! PERFORMING an act needs the cross-volume primitives (staged writes, mid-file
//! cancel, retry, stall detection), and those live in `cmdr-operations`, which
//! `operation_log` must never import. So the whole executor arrives injected —
//! the same move the `spawn` hook in
//! [`rollback_operation_with_selection`](super::rollback_operation_with_selection)
//! already makes, for the same reason.
//!
//! The implementation lives in `cmdr_operations::rollback`.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::super::store::{FileLook, RollbackUnit};
use super::super::tree::{UnitRole, unit_role};
use super::super::types::{EntryType, OpKind, RowRole};
use super::is_created_in_place;
use super::target::{StoredPath, removal_target, stored_leaf};
use super::wait_notice::ItemsInUse;
use cmdr_fs::app_path::{AppPath, Namer};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::file_identity::{Follow, Sameness};
use cmdr_fs::metadata::AttributeState;
use cmdr_fs::volume::app_paths::RootMove;
use cmdr_fs::volume::{Volume, VolumeError, VolumeId};

/// What [`RollbackRunner::holds_the_same`] answers.
type HoldsTheSame<'a> = Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>>;

/// What [`VolumeLookup::serving`] answers.
pub(super) type ServingVolume<'a> = Pin<Box<dyn Future<Output = Option<Arc<dyn Volume>>> + Send + 'a>>;

/// Which volume serves an id, asked when the gate checks that every volume an
/// operation touched is connected, and once per item for the volumes it acts on.
pub trait VolumeLookup: Send + Sync {
    /// The volume registered under `volume_id`, or `None` when it isn't connected.
    fn get(&self, volume_id: &VolumeId) -> Option<Arc<dyn Volume>>;

    /// The volume that serves `path` on `volume_id`: where a route takes over (a path inside an
    /// archive), the route's read-only volume, else the registered volume. What a check of an
    /// ORIGINAL reads through, since a copy's source may sit inside an archive that the plain
    /// volume can't stat. Defaults to [`get`](Self::get): a host with no routes.
    fn serving<'a>(&'a self, volume_id: &'a VolumeId, _path: &'a AppPath) -> ServingVolume<'a> {
        Box::pin(async move { self.get(volume_id) })
    }

    /// Where `volume_id`'s recorded paths move now, when its root moved since the operation
    /// ran (a Windows drive back on another letter, a disk back at another mount point);
    /// `None` keeps every recorded path. A volume's id is its identity and its root only an
    /// address, so an undo follows the DISK, ❌ never whatever now sits at the old root. ❗
    /// A host answers only for an id that is provably one tree (never seen at two roots at
    /// once): a cloned disk shares its twin's id. Asked once per volume per run
    /// ([`super::live_roots::LiveRoots`]). Defaults to `None`: a host that can't tell keeps
    /// every recorded path, and the planner's snapshot checks still guard each act.
    fn root_move(&self, _volume_id: &VolumeId) -> Option<RootMove> {
        None
    }

    /// How `volume_id` spells names natively, for reading a row written before escapes went
    /// live: its literal escape-range code points spell through it
    /// (`AppPathBuf::from_literal_store`). `None` for a volume the host can't name, which the
    /// planner reads as "can't tell" and never guesses; it asks only for a path holding such
    /// a code point. Defaults to the registered volume's own (`Volume::namer`: its backend's,
    /// or a 7z archive's UTF-16).
    fn namer(&self, volume_id: &VolumeId) -> Option<Namer> {
        self.get(volume_id).map(|volume| volume.namer())
    }
}

/// One decided inverse act. The planner has already resolved both volumes,
/// verified the item against its recorded snapshot, and established that the
/// target is clear; the executor only acts, and reports the raw
/// [`VolumeError`] back (inside an [`ActRefusal`]) so the planner keeps owning
/// the typed skip reasons.
pub enum InverseAct<'a> {
    /// Delete the file the operation created at `path` — verified unchanged
    /// since it was written.
    RemoveFile {
        /// The volume the file is on.
        volume: &'a Arc<dyn Volume>,
        /// The file.
        path: &'a AppPath,
    },
    /// Delete the directory the operation created at `path` — verified still
    /// empty, so this never needs to recurse.
    RemoveDir {
        /// The volume the directory is on.
        volume: &'a Arc<dyn Volume>,
        /// The directory.
        path: &'a AppPath,
    },
    /// Move one entry back where it started (move / trash / rename undo). The
    /// target was verified clear, so this never overwrites.
    Restore {
        /// Where the item sits now.
        from: &'a Arc<dyn Volume>,
        /// Its path there.
        from_path: &'a AppPath,
        /// Where it belongs.
        to: &'a Arc<dyn Volume>,
        /// Its path there.
        to_path: &'a AppPath,
        /// One volume ⇒ a rename; two ⇒ a staged per-file transfer, which is what
        /// buys mid-file cancel and byte progress.
        same_volume: bool,
        /// Land the rename even though the target "exists": it IS this entry,
        /// folded onto one name by a case-insensitive volume. Only ever set for a
        /// same-volume restore (a cross-volume target can never be self).
        force: bool,
        /// It's a folder. Where no rename can carry it, only an empty one goes home: made
        /// there, then removed here if it's still empty.
        is_directory: bool,
        /// A runner that has to copy the file may leave the moved copy where it is and answer
        /// [`ActRefusal::MovedCopyWaits`], so that many files share one flush.
        moved_copy_may_wait: bool,
    },
    /// Delete the moved copy at `from_path` that waited ([`ActRefusal::MovedCopyWaits`]).
    /// ❗ Only after a [`RollbackRunner::flush_home`] that started once its file was home
    /// succeeded. The runner looks at both right before the delete, and keeps both
    /// ([`ActRefusal::MovedCopyStays`]) unless the file at home is there to see and the moved
    /// copy is provably the one that was read.
    RemoveWaitingCopy {
        /// The volume the moved copy is on.
        from: &'a Arc<dyn Volume>,
        /// The moved copy.
        from_path: &'a AppPath,
        /// The volume its file came home to.
        home: &'a Arc<dyn Volume>,
        /// The file there.
        home_path: &'a AppPath,
        /// What came home.
        half: &'a HalfMoved,
    },
    /// Delete the moved copy at `path`, whose file an earlier try brought home: verified
    /// unchanged, and the file at home verified as the one that came back. ❌ Never clears a
    /// lock: nothing here says who locked it.
    RemoveMovedCopy {
        /// The volume the copy is on.
        volume: &'a Arc<dyn Volume>,
        /// The copy.
        path: &'a AppPath,
    },
    /// Replace extended attribute `name` on `path` with `value` (a tag write's undo,
    /// verified to still carry what the write left). Never creates the file.
    WriteXattr {
        /// The id `volume` is registered under, so the panes showing the file can
        /// read its tags again.
        volume_id: &'a VolumeId,
        /// The volume the file is on.
        volume: &'a Arc<dyn Volume>,
        /// The file.
        path: &'a AppPath,
        /// The attribute.
        name: &'a str,
        /// The value to put back.
        value: &'a [u8],
    },
    /// Land `target`'s mode, flags, and DOS attributes on the item at `path` (an
    /// attributes change's undo, verified to still read what the change left). `target`
    /// is the live read with the prior values in it, so it carries the item's identity and
    /// the volume refuses a node swapped in since. Never follows a link.
    WriteAttributes {
        /// The id `volume` is registered under, so the panes showing the item refresh it.
        volume_id: &'a VolumeId,
        /// The volume the item is on.
        volume: &'a Arc<dyn Volume>,
        /// The item.
        path: &'a AppPath,
        /// The exact state to land.
        target: &'a AttributeState,
    },
    /// Put the version kept from before an edit back over the file at `path` (an edit's undo),
    /// ❗ landing only while the file there is still the one `over` describes: the planner's look
    /// was a round trip ago. The runner gets the version from the host, and answers
    /// [`ActRefusal::NoOriginal`] when it isn't kept any more.
    RestoreOriginal {
        /// The id `volume` is registered under.
        volume_id: &'a VolumeId,
        /// The volume the file is on.
        volume: &'a Arc<dyn Volume>,
        /// The file, as the person opened it: it may be a link to the one that was edited.
        path: &'a AppPath,
        /// The file as the planner just found it, and decided it may go.
        over: &'a FileEntry,
    },
}

/// A move that copied its file whole and then couldn't remove what it copied from, or ❌ mustn't.
#[derive(Debug)]
pub struct HalfMoved {
    /// What it copied from, read before its bytes were.
    pub source: FileLook,
    /// Where it leads, when that's a link.
    pub link: Option<PathBuf>,
    /// What landed, read before the removal was tried. Blank while nothing proves it's on the
    /// drive.
    pub landed: FileLook,
    /// Why its removal was refused; `None` when none was tried, since the source changed while
    /// it was copied.
    pub refused: Option<VolumeError>,
    /// The drive at home refused its bytes as they landed, or fewer of them came than the source
    /// holds. ❗ No flush that comes later vouches
    /// for them: a drive tells of a lost write once, and another operation may have asked first.
    pub unsynced: bool,
    /// What landed, as it stood right then, when the moved copy waits: all that the flush covers.
    pub arrived: Option<FileLook>,
    /// Its removal wasn't tried since it holds data that didn't come home: another program's, beside
    /// the file's own (Windows' alternate data streams).
    pub holds_more: bool,
}

impl HalfMoved {
    /// What's at `path` at home right now: a link when one came home, a plain file otherwise.
    pub async fn look_at_home(&self, home: &dyn Volume, path: &AppPath) -> FileLook {
        match self.link {
            Some(_) => FileLook::at_link(home, path).await,
            None => FileLook::at(home, path).await,
        }
    }

    /// Whether `now` is still what came home, as far as a look tells. ❗ Whoever saved over it, or
    /// put something else there while the moved copy waited, left that copy the only one there is.
    /// Nothing to compare where nothing waited.
    pub fn is_still_home(&self, now: &FileLook) -> bool {
        self.arrived
            .is_none_or(|arrived| arrived != FileLook::default() && arrived == *now)
    }
}

/// The item an undo is about to put on a batch rename's private name for a moment
/// (`rotation.rs`), and the two names it can have instead.
pub struct HiddenItem<'a> {
    /// The id `volume` is registered under.
    pub volume_id: &'a VolumeId,
    /// The volume it's on.
    pub volume: &'a Arc<dyn Volume>,
    /// The private name.
    pub private: &'a AppPath,
    /// The name the batch gave it, which it has until now.
    pub before: &'a AppPath,
    /// Its old name, where the undo wants it.
    pub home: &'a AppPath,
}

/// Why a decided act didn't happen.
#[derive(Debug)]
pub enum ActRefusal {
    /// The volume refused it; the planner turns the error into a typed skip.
    Volume(VolumeError),
    /// The item is the operation's own, verified, but it wears a lock this
    /// process can't clear (`schg`), so it can't be removed.
    Locked,
    /// A [`InverseAct::Restore`] that copies: the file is home, but the copy it was read from
    /// couldn't be removed. Boxed, since it's by far the largest and the rarest.
    MovedCopyStays(Box<HalfMoved>),
    /// A [`InverseAct::Restore`] whose moved copy may wait: the file is home, ❗ and nothing says
    /// yet that it's on the drive.
    MovedCopyWaits(Box<HalfMoved>),
    /// The path no longer holds the item the planner checked: a link, or another node,
    /// took its name between the check and the act. Nothing was written.
    NotTheCheckedItem,
    /// A [`InverseAct::RestoreOriginal`] with no original: it isn't kept any more. Nothing was
    /// written.
    NoOriginal,
}

impl From<VolumeError> for ActRefusal {
    fn from(e: VolumeError) -> Self {
        ActRefusal::Volume(e)
    }
}

/// Where a reversal stands, reported once per item so the bar moves without a
/// scanning phase: the totals come off the journal before the first act.
///
/// Undoing a compress first checks everything it packed, which can take minutes, so that
/// check reports positions of its own ([`checking_originals`](Self::checking_originals)).
pub struct RollbackProgress<'a> {
    /// `true` while looking at the originals a compress packed, before its archive may go:
    /// the counts are then originals checked, of all of them, with no bytes, and nothing has
    /// been reversed yet. `false`: the counts are the operation's items, as below.
    pub checking_originals: bool,
    /// Items the reversal has finished considering — reversed AND skipped, since
    /// both are done being decided.
    pub files_done: u64,
    /// Items the reversal will consider, from the journal.
    pub files_total: u64,
    /// Bytes of the items finished so far.
    pub bytes_done: u64,
    /// Bytes of every item it will consider, from the journal.
    pub bytes_total: u64,
    /// The name of the item about to be reversed, for the queue row's readout.
    pub current_name: Option<&'a str>,
}

/// The engine's executor, injected by whoever runs the reversal.
///
/// Every method is called from the planner's item loop, so an implementation is
/// shared across `.await` points: `Sync` rather than `&mut self`.
pub trait RollbackRunner: Sync {
    /// Perform one decided act.
    fn perform<'a>(&'a self, act: InverseAct<'a>) -> Pin<Box<dyn Future<Output = Result<(), ActRefusal>> + Send + 'a>>;

    /// Has `home` make everything that landed there so far durable. `Ok` too for a drive that has
    /// no flush to offer. An `Err` proves nothing about any of it.
    fn flush_home<'a>(
        &'a self,
        home: &'a Arc<dyn Volume>,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move { home.flush_writes().await.map(|_| ()) })
    }

    /// Whether the file at `copy` holds byte for byte what the one at `kept` does, both listed
    /// at `size` bytes, before the planner has `copy` removed because `kept` is there. Reads
    /// both whole, so a stop has to end it (`Cancelled`). `Ok(false)` too when `kept` couldn't
    /// be read; a refusal to read `copy` (something holds it) comes back as it is. Defaults to
    /// `Ok(false)`, which keeps both, for a runner that reads no files.
    fn holds_the_same<'a>(
        &'a self,
        _copy: (&'a Arc<dyn Volume>, &'a AppPath),
        _kept: (&'a Arc<dyn Volume>, &'a AppPath),
        _size: u64,
    ) -> HoldsTheSame<'a> {
        Box::pin(std::future::ready(Ok(false)))
    }

    /// Whether the file or link at `copy` holds data beside its own that the one at `kept` lacks
    /// ([`HalfMoved::holds_more`]). It may open both, so the planner looks at them again after it.
    /// Any doubt is a yes, and so is the default, for a runner that can't look.
    fn holds_more<'a>(
        &'a self,
        _copy: (&'a Arc<dyn Volume>, &'a AppPath),
        _kept: (&'a Arc<dyn Volume>, &'a AppPath),
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(std::future::ready(true))
    }

    /// Whether one rename carries a folder between `a` and `b`, both on `volume`. A volume can
    /// hold several disks (`root` has every drive under it), and an object store renames by
    /// copying: there, a move made the folder it landed, and brings only an empty one home by
    /// making it again. Defaults to `true`, for a runner that knows of one disk.
    fn one_rename_carries<'a>(
        &'a self,
        _volume: &'a Arc<dyn Volume>,
        _a: &'a AppPath,
        _b: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(std::future::ready(true))
    }

    /// Whether the paths `a` and `b` lead to one file, by which file it is, ❌ never by any date.
    /// Asked right before a copy goes because its original stands. ❗ `Different` lets it go, so it
    /// takes proof. Defaults to `Unknown`, which keeps both, for a runner that can't look.
    fn one_file<'a>(
        &'a self,
        _a: (&'a dyn Volume, &'a AppPath),
        _b: (&'a dyn Volume, &'a AppPath),
        _follow: Follow,
    ) -> Pin<Box<dyn Future<Output = Sameness> + Send + 'a>> {
        Box::pin(std::future::ready(Sameness::Unknown))
    }

    /// When the link at `path` was last put there, in Unix seconds: made, renamed, or moved in,
    /// which its own date doesn't say. Asked only on this computer's disks. Defaults to `None`,
    /// nobody can say, which leaves the link's date.
    fn link_placed_at<'a>(
        &'a self,
        _volume: &'a dyn Volume,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Option<i64>> + Send + 'a>> {
        Box::pin(std::future::ready(None))
    }

    /// `item` is about to go onto its private name: write down where it belongs, so an app that
    /// dies before it's off again can give it a name at the next launch. ❗ `false` when that
    /// couldn't be written down, and then the item must stay where it is. A runner that performs
    /// the act taking it off the private name can forget it again. Defaults to `true`, for a
    /// runner nothing can die under.
    fn about_to_hide<'a>(&'a self, _item: HiddenItem<'a>) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(std::future::ready(true))
    }

    /// Should the reversal stop where it is?
    ///
    /// **Not the same question as "is this operation cancelled?"**, and the
    /// difference is a data-safety one. the engine's cancelled reading (`IntentCell`)
    /// answers "intent isn't `Running`", and `RollingBack` is one of the values it
    /// calls cancelled — right for a forward transfer that must stop and undo
    /// itself, wrong for a reversal running UNDER an operation whose intent is
    /// already `RollingBack`, where that value is the instruction to reverse
    /// rather than an order to stop. An implementation that conflated the two
    /// would bail on its first item and report a clean stop having reversed
    /// nothing. So the reversal's owner names which reading it means
    /// (`StopMeans`, in `cmdr-operations`' `operation_intent.rs`) instead of inheriting the
    /// transfer's.
    fn should_stop(&self) -> bool;

    /// Park while the reversal is paused, returning the moment it resumes OR
    /// [`should_stop`](Self::should_stop) turns true — a stop always wins over a
    /// pause. Called at the item boundary, BEFORE the item's snapshot is
    /// verified: parking between "verified unchanged" and "delete" would let a
    /// ten-minute-stale verification authorize a destructive act.
    fn wait_while_paused(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;

    /// Whether the reversal is paused right now, asked inside an item whose own check is
    /// long (a compress's originals): a pause there parks through
    /// [`wait_while_paused`](Self::wait_while_paused), and the check then starts over.
    /// Defaults to never, for a runner that can't pause.
    fn is_paused(&self) -> bool {
        false
    }

    /// Whether the file an edit's undo found changed since its last save may be replaced all the
    /// same: the person was shown exactly `live`, and said so. Defaults to never.
    fn may_replace_changed(&self, _live: &FileEntry) -> bool {
        false
    }

    /// How long to wait before each file item, for an E2E spec that has to act
    /// inside a running reversal. `None`, the default, waits not at all.
    fn pace_between_items(&self) -> Option<Duration> {
        None
    }

    /// Report where the reversal stands. Called once per item, and once per original a
    /// compress packed while those are checked; throttling to the
    /// operation's progress interval is the implementation's business, as is
    /// making sure the frame that reaches the total goes out.
    fn report_progress(&self, progress: RollbackProgress<'_>);

    /// The reversal has waited a while for something that's in use: say what, until it
    /// says `None`. Defaults to saying nothing, for a runner nobody watches.
    fn report_waiting(&self, _in_use: Option<ItemsInUse>) {}
}

/// Whether reversing `unit` moves the bar: every [`UnitRole::Selectable`] row, file
/// or folder unit. A folder a copy or move made around its files is a leftover the
/// sweep removes, not something a person is waiting on. The totals count the same
/// rows (`store::read_rollback_progress_totals`, and a selection's
/// `units_selectable` off the tree summary).
pub(super) fn credits_progress<P: PartialEq>(kind: OpKind, unit: &RollbackUnit<P>) -> bool {
    let role = unit_role(
        kind,
        RowRole::RollbackUnit,
        unit.entry_type,
        is_created_in_place(unit),
        unit.outcome,
        unit.rollback_skip_reason,
    );
    role == UnitRole::Selectable
}

/// Where the reversal stands, and the one place a progress frame is built from
/// it. The totals arrive from the journal before the first act, so the bar is
/// honest from the first frame and there's nothing to scan.
///
/// An item counts as done once it has been DECIDED — reversed or skipped — since
/// both are equally over, and a bar that stalled on skips would misreport a run
/// that legitimately left files alone.
pub(super) struct ProgressStand {
    files_done: u64,
    files_total: u64,
    bytes_done: u64,
    bytes_total: u64,
    /// The items that are home while their moved copies wait for a flush, and their bytes. On the
    /// bar already, but not decided: one may still be put off to the end.
    waiting: (u64, u64),
}

impl ProgressStand {
    pub(super) fn over((files_total, bytes_total): (u64, u64)) -> Self {
        ProgressStand {
            files_done: 0,
            files_total,
            bytes_done: 0,
            bytes_total,
            waiting: (0, 0),
        }
    }

    /// Tell the runner where things stand. `next` is the item about to be
    /// reversed (`None` for the closing frame, which reports the position the run
    /// finished at).
    pub(super) fn announce<P: StoredPath>(&self, runner: &dyn RollbackRunner, next: Option<&RollbackUnit<P>>) {
        let current_name = next.and_then(|unit| stored_leaf(removal_target(unit).1));
        runner.report_progress(RollbackProgress {
            checking_originals: false,
            files_done: self.files_done + self.waiting.0,
            files_total: self.files_total,
            bytes_done: self.bytes_done + self.waiting.1,
            bytes_total: self.bytes_total,
            current_name: current_name.as_deref(),
        });
    }

    /// One item done.
    pub(super) fn credit<P>(&mut self, unit: &RollbackUnit<P>) {
        self.files_done += 1;
        self.bytes_done += bytes_of(unit);
    }

    /// One item is home, and its moved copy waits.
    pub(super) fn wait<P>(&mut self, unit: &RollbackUnit<P>) {
        self.waiting.0 += 1;
        self.waiting.1 += bytes_of(unit);
    }

    /// Every waiting item is about to be decided, and counted then.
    pub(super) fn none_waits(&mut self) {
        self.waiting = (0, 0);
    }
}

/// What `unit` adds to the bar's bytes. Only a file adds any: a folder's recorded `size` is an
/// inode length, never bytes, so the totals carry none for it either.
pub(super) fn bytes_of<P>(unit: &RollbackUnit<P>) -> u64 {
    match unit.entry_type {
        EntryType::File => unit.size.unwrap_or(0).max(0) as u64,
        EntryType::Dir => 0,
    }
}

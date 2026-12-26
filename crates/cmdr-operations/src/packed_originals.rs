//! What a compress that MOVES its sources read, so the permanent delete or the trash
//! that follows it ("Move into the archive") leaves originals that are no longer what
//! went into the archive.
//!
//! The compress's planning walk captures each original once, BEFORE its bytes are
//! read ([`PackedOriginal`]). The journal keeps its place, size, and date for the
//! undo (`journal_originals.rs`), and a moving compress keeps how each file looked
//! too ([`PackedOriginals`]), on the engine under the compress's operation id
//! ([`PackedOriginalsStore`]), until the delete names it
//! (`WriteOperationConfig::packed_by`, `delete/packed_sweep.rs`), or the trash does
//! (`delete/packed_trash.rs`).
//!
//! ❗ The undo removes the archive and the delete removes the originals, in either
//! order: the undo looks for the originals first, the delete for the archive
//! ([`MadeArchive`]). ❌ Neither may go without looking.
//!
//! ❗ Stricter than a move's sweep (`transfer/volume/source_sweep.rs`), which takes
//! a file saved moments before it was read: here one so young that a later save
//! could land on the same step of the clock is [`Verdict::Unproven`] and stays. The
//! delete is permanent, may come hours after the read, and the archive holds the
//! only other copy. `delete/DETAILS.md` § "Originals a compress packed".

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
#[cfg(test)]
use std::time::{Duration, UNIX_EPOCH};

use cmdr_archive::mutator::{AttributesPrint, FINDER_INFO_XATTR};
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
#[cfg(test)]
use cmdr_fs::entry::ListedNode;
use cmdr_fs::extra_streams::try_holds_extra_stream_at;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::{CarriedMetadata, DosAttributes, ListedFlags, UserFlags, XattrValue, read_xattr_at};
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::volume::{LaneKey, Volume, VolumeError};

use super::mounted_dates::{MountedDates, Settled};
#[cfg(test)]
use super::removal::SidecarStamp;
pub(crate) use super::removal::Stamp as Look;
use super::removal::{LocalStamp, StillThe};
use super::state::WriteOperationState;
pub(crate) use super::wire_paths::local_file;

/// One thing a compress packs, as its planning walk saw it. The one capture both the
/// undo's journal and the delete's [`PackedOriginals`] are made from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PackedOriginal<'a> {
    pub path: &'a AppPath,
    pub is_directory: bool,
    pub size: u64,
    /// Whole seconds, off the listing.
    pub modified: Option<SystemTime>,
    /// A file's exact look, when the compress will move its sources and it could be read.
    pub look: Option<&'a Look>,
}

/// The archive a compress made, as it was once published.
#[derive(Debug, Clone)]
pub(crate) struct MadeArchive {
    volume_id: String,
    pub(crate) path: AppPathBuf,
    /// Its size and date (whole seconds); `None` when it couldn't be read back, so
    /// nothing can say it's still there.
    snapshot: Option<(u64, Option<u64>)>,
}

impl MadeArchive {
    pub(crate) fn new(volume_id: &str, path: &AppPath, entry: Option<&FileEntry>) -> Self {
        Self {
            volume_id: volume_id.to_string(),
            path: path.to_owned(),
            snapshot: entry.and_then(|entry| Some((entry.size?, entry.modified_at))),
        }
    }

    /// Whether it's there now, as it was made. An `Err` is a volume that couldn't say.
    pub(crate) async fn is_in_place_on(&self, volume: &dyn Volume) -> Result<bool, VolumeError> {
        match volume.get_metadata(&self.path).await {
            Ok(now) => Ok(!now.is_directory
                && self
                    .snapshot
                    .is_some_and(|(size, modified_at)| now.size == Some(size) && now.modified_at == modified_at)),
            Err(VolumeError::NotFound(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// How one file looked when the compress planned it.
#[derive(Debug, Clone, Copy)]
struct Stamp {
    look: Look,
    /// Whether a save after the stamp would show in it.
    shows_saves: bool,
}

impl Stamp {
    fn new(look: Look, read_from: SystemTime) -> Self {
        Self {
            look,
            shows_saves: look.shows_a_save_after(read_from),
        }
    }

    fn judge(&self, now: &Look) -> Verdict {
        match self.look.compare(now) {
            StillThe::Same if self.shows_saves => Verdict::Unchanged,
            StillThe::Same | StillThe::CantTell => Verdict::Unproven,
            StillThe::Changed => Verdict::Changed,
        }
    }
}

/// Whether an original is still what went into the archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// It is: the delete may take it.
    Unchanged,
    /// It isn't, or it never went in as this file.
    Changed,
    /// Nothing shows a change, and nothing could have.
    Unproven,
    /// It is, but it wears something a person would miss that the archive doesn't hold: tags, a
    /// comment, a resource fork, a flag, an extra data stream.
    NotHeld,
    /// Nothing is there any more.
    Gone,
}

/// Everything one compress packed, as it looked before its bytes were read, and the
/// archive it went into.
pub(crate) struct PackedOriginals {
    /// The device it read from: a delete on another one that happens to use the
    /// same paths (two phones) is vouched for by nothing here.
    lane: LaneKey,
    /// This computer's clock when the compress began to read.
    read_from: SystemTime,
    /// Keyed by app path, as the plan's walk named each file.
    files: HashMap<AppPathBuf, (Option<Stamp>, u64)>,
    folders: HashSet<AppPathBuf>,
    /// The files that held more than went into the archive when they were read.
    cut_short: HashSet<AppPathBuf>,
    /// The xattrs the archive holds, for each file and folder it holds any of.
    held: HashMap<AppPathBuf, AttributesPrint>,
    /// For sources INSIDE a zip: that zip, as it was before the walk. Its entries
    /// change only when the zip does, so it answers for all of them.
    source_archive: Option<(AppPathBuf, Option<Stamp>)>,
    /// What the compress left out: a folder holding nothing else goes with it.
    os_junk: OsJunkFiles,
    /// Settles each file's date before the last look at it, as before the first.
    mounted_dates: Arc<MountedDates>,
    /// Where the packed copies are: the originals go only while it's still there. `None`
    /// until it's published.
    made: Option<MadeArchive>,
}

impl PackedOriginals {
    /// `originals` as the plan captured them from `source`. `read_from`: this computer's
    /// clock when the walk began, before every look.
    pub(crate) fn of<'a>(
        source: &dyn Volume,
        os_junk: OsJunkFiles,
        read_from: SystemTime,
        source_archive: Option<(AppPathBuf, Option<Look>)>,
        originals: impl Iterator<Item = (PackedOriginal<'a>, Option<AttributesPrint>)>,
    ) -> Self {
        let stamp = |look: Look| Stamp::new(look, read_from);
        let mut files = HashMap::new();
        let mut folders = HashSet::new();
        let mut held_xattrs = HashMap::new();
        for (original, held) in originals {
            if let Some(held) = held {
                held_xattrs.insert(original.path.to_owned(), held);
            }
            if original.is_directory {
                folders.insert(original.path.to_owned());
            } else {
                files.insert(
                    original.path.to_owned(),
                    (original.look.copied().map(stamp), original.size),
                );
            }
        }
        Self {
            lane: source.lane_key(),
            read_from,
            files,
            folders,
            cut_short: HashSet::new(),
            held: held_xattrs,
            source_archive: source_archive.map(|(archive, look)| (archive, look.map(stamp))),
            os_junk,
            mounted_dates: Arc::default(),
            made: None,
        }
    }

    /// ❗ Records that `file` grew before it was read, so the archive has the start of it. Nothing
    /// asked later is sure to show that: a server can list a file that's being written at its old size
    /// and date.
    pub(crate) fn holds_only_the_start_of(&mut self, file: &AppPath) {
        self.cut_short.insert(file.to_owned());
    }

    /// Judges the contents of the local file `file`, at `native`, right now, whatever else it wears.
    /// Blocking.
    pub(crate) fn judge_contents(&self, file: &AppPath, native: &Path) -> Verdict {
        if self.cut_short.contains(file) {
            return Verdict::Changed;
        }
        match self.files.get(file) {
            Some((Some(stamp), _)) => look_and_judge(stamp, native, &self.mounted_dates).0,
            _ => Verdict::Unproven,
        }
    }

    /// Judges the contents of `file`, on a server, by `now`: what the server said right before the
    /// file's delete, after [`judge_file`] had cleared it.
    pub(crate) fn judge_last_look(&self, file: &AppPath, now: &FileEntry) -> Verdict {
        let Some((Some(stamp), _)) = self.files.get(file) else {
            return Verdict::Unproven;
        };
        let still = stamp.look.compare_with_a_stat(&Look::of_listed(now));
        if now.is_directory || now.is_symlink || still == StillThe::Changed {
            Verdict::Changed
        } else if still == StillThe::CantTell || !stamp.shows_saves {
            Verdict::Unproven
        } else if !missed_listed_flags(now).is_empty() {
            Verdict::NotHeld
        } else {
            Verdict::Unchanged
        }
    }

    /// Records the archive all of it went into, once published.
    pub(crate) fn went_into(&mut self, made: MadeArchive) {
        self.made = Some(made);
    }

    /// The archive it all went into, and the volume that's on: `None` when nothing can say
    /// it's still there, so nothing may go.
    pub(crate) fn made_on(&self, state: &WriteOperationState) -> Option<(&MadeArchive, Arc<dyn Volume>)> {
        let made = self.made.as_ref()?;
        // Plain `get`: an archive is a plain file on its drive.
        let volume = state.scope().host().volumes().get(&made.volume_id)?;
        Some((made, volume))
    }

    pub(crate) fn was_read_from(&self, volume: &dyn Volume) -> bool {
        self.lane == volume.lane_key()
    }

    pub(crate) fn walked(&self, folder: &AppPath) -> bool {
        self.folders.contains(folder)
    }

    pub(crate) fn packed(&self, file: &AppPath) -> bool {
        self.files.contains_key(file)
    }

    /// Everything it packed, folders included.
    pub(crate) fn everything(&self) -> impl Iterator<Item = &AppPathBuf> {
        self.files.keys().chain(&self.folders)
    }

    pub(crate) fn size_of(&self, file: &AppPath) -> u64 {
        // A file nothing recorded adds nothing to the progress total
        self.files.get(file).map_or(0, |(_, size)| *size)
    }

    /// Whether the compress was asked to leave this listed file out.
    pub(crate) fn left_out_as_junk(&self, entry: &FileEntry) -> bool {
        self.os_junk.leaves_out_str(&entry.name.wire(), false)
    }

    /// Whether deleting an item may take along the `._name` beside it, which `listed` describes
    /// and this compress didn't pack. In a folder it walked, that one is new, whatever its date.
    /// One it wasn't asked for (left out as junk, or beside a source picked by itself) has to be
    /// older than the read.
    pub(crate) fn judge_unpacked_sidecar(&self, sidecar: &AppPath, listed: &FileEntry) -> Verdict {
        let walked = sidecar.parent().is_some_and(|folder| self.walked(folder));
        if walked && !self.left_out_as_junk(listed) {
            Verdict::Changed
        } else if Look::of_listed(listed).shows_a_save_after(self.read_from) {
            Verdict::Unchanged
        } else {
            Verdict::Unproven
        }
    }

    /// The files and bytes the delete's progress counts up to.
    pub(crate) fn totals(&self) -> (usize, u64) {
        (self.files.len(), self.files.values().map(|(_, size)| *size).sum())
    }

    /// Whether the zip at `archive` is still the one the sources were read from.
    /// Blocking when `volume` is local.
    fn judge_archive(&self, archive: &AppPath, now: &Look) -> Verdict {
        match &self.source_archive {
            Some((packed, Some(stamp))) if &**packed == archive => stamp.judge(now),
            _ => Verdict::Unproven,
        }
    }
}

/// Whether the file a listing described as `listed` still looks that way, by a later stat's `now`.
pub(crate) fn compare_with_listed(listed: &FileEntry, now: &FileEntry) -> StillThe {
    Look::of_listed(listed).compare_with_a_stat(&Look::of_listed(now))
}

/// How `path` looks on `volume` now: an `lstat` where the volume is a local disk
/// (off the runtime, on its blocking pool), else what `listed` says.
async fn look_at(state: &WriteOperationState, volume: &dyn Volume, path: &AppPath, listed: &FileEntry) -> Option<Look> {
    match local_file(volume, path) {
        Some(file) => {
            let dates = Arc::clone(&state.mounted_dates);
            state
                .scope()
                .host()
                .runtime()
                .spawn_blocking(move || {
                    // One that won't open is looked at all the same: packing it needs to read it, too.
                    dates.settle(&file);
                    Look::of_local(&file).ok()
                })
                .await
                .ok()
                .flatten()
        }
        None => Some(Look::of_listed(listed)),
    }
}

/// How `file` looks as the plan is about to pack it, `None` when this compress won't move
/// its sources (or nothing could be read).
pub(crate) async fn look_at_planned_file(
    state: &WriteOperationState,
    volume: &dyn Volume,
    file: &AppPath,
    listed: &FileEntry,
) -> Option<Box<Look>> {
    if !state.remembers_originals {
        return None;
    }
    look_at(state, volume, file, listed).await.map(Box::new)
}

/// Sources INSIDE a zip change only when that zip does, so a compress that
/// remembers its originals looks at the zip too, before its walk reads anything.
pub(crate) async fn look_at_archive_holding_the_sources(
    state: &WriteOperationState,
    source_volume_id: Option<&str>,
    source_paths: &[AppPathBuf],
) -> Option<(AppPathBuf, Option<Look>)> {
    let (volume_id, first) = (source_volume_id?, source_paths.first()?);
    let volumes = state.scope().host().volumes();
    if !volumes.path_is_inside_archive(volume_id, first).await {
        return None;
    }
    let (archive, _) = crate::archive_edit::archive_and_inner(first)?;
    // Plain `get`: the `.zip` file itself is a plain file on its parent drive.
    let parent = state.volume(volume_id)?;
    let look = look_at_source_archive(state, &*parent, &archive).await;
    Some((archive, look))
}

/// How the zip at `archive` on `parent` looks, for sources inside it, before the walk.
async fn look_at_source_archive(state: &WriteOperationState, parent: &dyn Volume, archive: &AppPath) -> Option<Look> {
    let entry = parent.get_metadata(archive).await.ok()?;
    look_at(state, parent, archive, &entry).await
}

/// Judges the file at `path`, which `listed` describes: on a local disk by its
/// own `lstat` right now, and by the attributes it wears. Elsewhere those are
/// `packed_attributes.rs`'s to ask, many files at once.
pub(crate) async fn judge_file(
    state: &WriteOperationState,
    volume: &dyn Volume,
    packed: &PackedOriginals,
    path: &AppPath,
    listed: &FileEntry,
) -> Verdict {
    if packed.cut_short.contains(path) {
        return Verdict::Changed;
    }
    let Some((Some(stamp), _)) = packed.files.get(path) else {
        return Verdict::Unproven;
    };
    let (stamp, held) = (*stamp, packed.held.get(path).copied());
    let dates = Arc::clone(&packed.mounted_dates);
    let Some(file) = local_file(volume, path) else {
        return match stamp.judge(&Look::of_listed(listed)) {
            Verdict::Unchanged if !missed_listed_flags(listed).is_empty() => Verdict::NotHeld,
            verdict => verdict,
        };
    };
    state
        .scope()
        .host()
        .runtime()
        .spawn_blocking(move || judge_local(&stamp, held.as_ref(), &file, &dates))
        .await
        .unwrap_or(Verdict::Unproven)
}

fn judge_local(stamp: &Stamp, held: Option<&AttributesPrint>, file: &Path, dates: &MountedDates) -> Verdict {
    match look_and_judge(stamp, file, dates) {
        (Verdict::Unchanged, Some(Look::Local(LocalStamp { flags, .. }))) if !archive_holds(file, flags, held) => {
            Verdict::NotHeld
        }
        (verdict, _) => verdict,
    }
}

/// How the local file at `file` looks right now, and what that says about its contents.
fn look_and_judge(stamp: &Stamp, file: &Path, dates: &MountedDates) -> (Verdict, Option<Look>) {
    if dates.settle(file) == Settled::Refused {
        return (Verdict::Unproven, None);
    }
    match Look::of_local(file) {
        Ok(now) => (stamp.judge(&now), Some(now)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Verdict::Gone, None),
        Err(_) => (Verdict::Unproven, None),
    }
}

/// Whether the archive, which holds `held` of the xattrs of the local item at `path`, holds
/// everything a person would miss of what it wears. ❗ The one rule for both ways of moving into an
/// archive: a compress's originals, and a move into a zip (`held_by_archive.rs`).
fn archive_holds(path: &Path, flags: UserFlags, held: Option<&AttributesPrint>) -> bool {
    let name = path.file_name().unwrap_or_default();
    let mut flags = missed_flags(&name.to_string_lossy(), flags);
    // Its Finder Info goes into a sidecar like any xattr, so the comparison below answers for it.
    if flags.contains(UserFlags::HIDDEN) && is_hidden_by_finder_info(path) {
        flags = flags.without(UserFlags::HIDDEN);
    }
    flags.is_empty()
        && holds_no_extra_stream(try_holds_extra_stream_at(path))
        && cmdr_archive::mutator::archive_holds_xattrs_at(path, held)
}

/// Whether the item that answered `asked` is without an extra data stream (Windows). No archive has
/// a place for one, so there's nothing to compare, and an item that couldn't say isn't without.
fn holds_no_extra_stream(asked: std::io::Result<bool>) -> bool {
    match asked {
        Ok(holds) => !holds,
        Err(error) => {
            log::debug!(target: "delete", "an original's data streams didn't list: {error}");
            false
        }
    }
}

/// The `flags` of an item named `name` that a person would miss. Not Hidden on a dot file: its
/// name hides it already, and Samba marks every one of them. ❌ Nor on a file the OS made for itself:
/// Explorer hides every `Thumbs.db`, and one of those would keep a whole folder of photos.
fn missed_flags(name: &str, flags: UserFlags) -> UserFlags {
    if name.starts_with('.') || OsJunkFiles::Skip.leaves_out_str(name, false) {
        flags.without(UserFlags::HIDDEN)
    } else {
        flags
    }
}

/// [`missed_flags`] of a row that isn't on a local disk, as its listing says. No archive has a
/// place for any of them. Read-only counts on a file alone: on a folder it's Explorer's
/// customization marker, never a lock.
pub(crate) fn missed_listed_flags(row: &FileEntry) -> UserFlags {
    let flags = match row.listed_flags {
        None => UserFlags::NONE,
        Some(ListedFlags::User(flags)) => flags,
        Some(ListedFlags::Dos(dos)) => {
            let mut flags = UserFlags::NONE;
            if dos.contains(DosAttributes::HIDDEN) {
                flags = flags | UserFlags::HIDDEN;
            }
            if dos.contains(DosAttributes::READ_ONLY) && !row.is_directory {
                flags = flags | UserFlags::LOCKED;
            }
            flags
        }
    };
    missed_flags(&row.name.wire(), flags)
}

/// Whether the local item at `path` is hidden because its Finder Info says so, as the `Icon\r` of
/// a folder with a custom icon is: macOS then reports the Hidden flag too, and brings it back
/// along with the Finder Info (verified on macOS 27.0 APFS, `xattr` + `ditto`, 2026-12-23).
fn is_hidden_by_finder_info(path: &Path) -> bool {
    /// `kIsInvisible`, in the high byte of the Finder flags of a file and a folder alike.
    const INVISIBLE: (usize, u8) = (8, 0x40);
    matches!(
        read_xattr_at(path, FINDER_INFO_XATTR.as_ref(), 32),
        Ok(XattrValue::Whole(info)) if info.get(INVISIBLE.0).is_some_and(|byte| byte & INVISIBLE.1 != 0)
    )
}

/// Whether the archive holds everything a person would miss of what the local folder at `folder` wears,
/// asked right now: nothing else shows that a folder got new tags. `false` for any doubt.
pub(crate) async fn holds_local_folder(
    state: &WriteOperationState,
    packed: &PackedOriginals,
    folder: &AppPath,
    native: PathBuf,
) -> bool {
    holds_local_item(state, packed.held.get(folder).copied(), native).await
}

/// Whether the archive, which holds `held` of its xattrs, holds everything a person would miss of
/// what the local item at `native` wears, asked right now. `false` for any doubt; an item that's gone
/// has nothing left to lose, which its delete finds out.
pub(crate) async fn holds_local_item(
    state: &WriteOperationState,
    held: Option<AttributesPrint>,
    native: PathBuf,
) -> bool {
    state
        .scope()
        .host()
        .runtime()
        .spawn_blocking(move || match cmdr_fs::disk::symlink_metadata(&native) {
            Ok(metadata) => archive_holds(&native, CarriedMetadata::of_local_stat(&metadata).flags, held.as_ref()),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        })
        .await
        .unwrap_or(false)
}

/// Judges the zip the sources sit in, right before the edit that drops them from it.
pub(crate) async fn judge_source_archive(
    state: &WriteOperationState,
    parent: &dyn Volume,
    packed: &PackedOriginals,
    archive: &AppPath,
) -> Verdict {
    let Ok(entry) = parent.get_metadata(archive).await else {
        return Verdict::Unproven;
    };
    match look_at(state, parent, archive, &entry).await {
        Some(now) => packed.judge_archive(archive, &now),
        None => Verdict::Unproven,
    }
}

/// The records of finished compresses whose originals haven't gone yet. In
/// memory: a delete that finds none keeps every original.
// DEFAULT-OK: empty is the store of an engine that has compressed nothing yet
#[derive(Default)]
pub(crate) struct PackedOriginalsStore {
    /// Oldest first.
    records: Mutex<Vec<(String, Arc<PackedOriginals>)>>,
}

/// How many files the waiting records may hold together, a few dozen MB. The
/// newest record always stays, whatever its size.
const MAX_WAITING_FILES: usize = 200_000;

impl PackedOriginalsStore {
    /// Keeps the record of compress `operation_id`, dropping the oldest ones
    /// past [`MAX_WAITING_FILES`].
    pub(crate) fn keep(&self, operation_id: &str, record: PackedOriginals) {
        self.keep_within(operation_id, record, MAX_WAITING_FILES);
    }

    fn keep_within(&self, operation_id: &str, record: PackedOriginals, max_files: usize) {
        let mut records = self.records.lock_ignore_poison();
        records.push((operation_id.to_string(), Arc::new(record)));
        while records.len() > 1 && records.iter().map(|(_, r)| r.files.len()).sum::<usize>() > max_files {
            records.remove(0);
        }
    }

    /// The record of compress `operation_id`. It stays, so a delete that failed
    /// half way can be tried again.
    pub(crate) fn of(&self, operation_id: &str) -> Option<Arc<PackedOriginals>> {
        let records = self.records.lock_ignore_poison();
        records
            .iter()
            .find(|(id, _)| id == operation_id)
            .map(|(_, record)| Arc::clone(record))
    }

    /// Lets go of a record whose delete finished.
    pub(crate) fn release(&self, operation_id: &str) {
        self.records.lock_ignore_poison().retain(|(id, _)| id != operation_id);
    }
}

#[cfg(test)]
#[path = "packed_originals_tests.rs"]
mod tests;

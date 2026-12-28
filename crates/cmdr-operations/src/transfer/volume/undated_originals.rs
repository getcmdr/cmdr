//! The originals a move between two volumes left standing only because their device gives no dates,
//! so Cmdr couldn't tell whether one changed since it was copied. Once the move is done the person
//! is asked whether they go (`delete/undated_originals.rs`), and [`UndatedOriginals`] is what that
//! delete goes by: each original as it looked before its bytes were read, and its copy.
//!
//! ❗ The delete is for good, so in doubt a file stays. In here are only plain files whose device gave
//! a size and a number of their own ([`Stamp::knows_all_but_its_date`]), ❌ never one that changed, that
//! turned up, that a server didn't answer for, or whose copy isn't plainly there. `DETAILS.md` §
//! "Originals without a date".

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError, VolumeId};
use cmdr_operation_log::types::OperationId;
use futures_util::future::join_all;

use super::super::super::journal::TransferRoots;
use super::super::super::mounted_dates::Settled;
use super::super::super::removal::{Stamp, StillThe};
use super::super::super::state::WriteOperationState;
use super::super::super::wire_paths::local_file;
use super::held_source::HeldSource;
use super::source_ledger::{CarriedSource, SourceLedger};

/// How many copies are looked at together.
pub(super) const LOOKED_AT_TOGETHER: usize = 16;

/// How many files the waiting records may hold together. The newest one always stays.
const MAX_WAITING_FILES: usize = 200_000;

/// One volume, on the connection the move had to it. A phone numbers its files anew each time it
/// connects, and another device can take the same volume id, so a new connection vouches for nothing.
struct SameConnection {
    volume_id: VolumeId,
    volume: Weak<dyn Volume>,
    generation: Option<u64>,
}

impl SameConnection {
    /// `None` when `volume` isn't what serves `volume_id`: nothing could tell later that it still is.
    fn of(state: &WriteOperationState, volume_id: &VolumeId, volume: &Arc<dyn Volume>) -> Option<Self> {
        let connection = Self {
            volume_id: volume_id.clone(),
            volume: Arc::downgrade(volume),
            generation: volume.connection_generation(),
        };
        connection.still_serves(state).then_some(connection)
    }

    fn still_serves(&self, state: &WriteOperationState) -> bool {
        state.scope().host().volumes().get(&self.volume_id).is_some_and(|now| {
            std::ptr::addr_eq(Arc::as_ptr(&now), self.volume.as_ptr()) && now.connection_generation() == self.generation
        })
    }
}

/// Where one original's copy landed, and how it looked there.
struct LandedCopy {
    path: AppPathBuf,
    look: Stamp,
}

/// What one move left standing for want of a date.
pub(crate) struct UndatedOriginals {
    from: SameConnection,
    to: SameConnection,
    /// The top-level items holding them, in the order the move took them, each with only the files that
    /// may go and the folders above those.
    sources: Vec<(AppPathBuf, CarriedSource)>,
    /// By original.
    copies: HashMap<AppPathBuf, LandedCopy>,
    /// A person started the move, ❌ not an agent, nor one that brought its answers along.
    started_by_a_person: bool,
}

impl UndatedOriginals {
    pub(crate) fn file_count(&self) -> usize {
        self.copies.len()
    }

    pub(crate) fn started_by_a_person(&self) -> bool {
        self.started_by_a_person
    }

    pub(crate) fn source_volume_id(&self) -> &VolumeId {
        &self.from.volume_id
    }

    pub(crate) fn destination_volume_id(&self) -> &VolumeId {
        &self.to.volume_id
    }

    pub(crate) fn sources(&self) -> &[(AppPathBuf, CarriedSource)] {
        &self.sources
    }

    pub(crate) fn files(&self) -> impl Iterator<Item = &AppPath> {
        self.copies.keys().map(|original| original.as_app_path())
    }

    pub(crate) fn landed_at(&self) -> impl Iterator<Item = &AppPath> {
        self.copies.values().map(|copy| copy.path.as_app_path())
    }

    /// The size of `original`, `None` for one that isn't in here.
    pub(crate) fn size_of(&self, original: &AppPath) -> Option<u64> {
        self.copies.get(original)?.look.size()
    }
}

/// What the sweep asks before each of [`UndatedOriginals`] goes. A sweep without one takes no file it
/// can't vouch for.
pub(crate) struct UndatedCheck<'a> {
    pub(crate) originals: &'a UndatedOriginals,
    pub(crate) state: &'a WriteOperationState,
    /// The volume the copies are on.
    pub(crate) copies_on: &'a Arc<dyn Volume>,
}

impl UndatedCheck<'_> {
    /// Whether the originals are still read over the very connection the move had. Costs no request, so
    /// it's asked right before each delete.
    pub(crate) fn is_on_the_same_connection(&self) -> bool {
        self.originals.from.still_serves(self.state)
    }

    /// Whether the copy of `original` is there now, still the plain file the move wrote. `Ok(false)` for
    /// any doubt.
    ///
    /// # Errors
    ///
    /// When the connection went, or the operation stopped: that's an answer about no file.
    pub(super) async fn copy_stands(&self, original: &AppPath) -> Result<bool, VolumeError> {
        let Some(copy) = self.originals.copies.get(original) else {
            return Ok(false);
        };
        let now = match look_at_copy(self.state, self.copies_on, &copy.path).await {
            Ok(Some(now)) => now,
            Ok(None) => return Ok(false),
            Err(error) if crate::removal::ends_the_sweep(&error) => return Err(error),
            Err(error) => {
                log::warn!(
                    target: "delete",
                    "{} stays, its copy didn't answer: {}",
                    LogPrivate::path(original),
                    LogError(&error)
                );
                return Ok(false);
            }
        };
        Ok(match copy.look.compare(&now) {
            StillThe::Same => true,
            StillThe::Changed => false,
            // The copy's own volume gives no dates either.
            StillThe::CantTell => copy.look.knows_all_but_its_date() && self.originals.to.still_serves(self.state),
        })
    }
}

/// How the file at `path` looks, `None` for anything but a plain file.
async fn look_at_copy(
    state: &WriteOperationState,
    volume: &Arc<dyn Volume>,
    path: &AppPath,
) -> Result<Option<Stamp>, VolumeError> {
    if state.settle_date(&**volume, path).await == Settled::Refused {
        return Ok(None);
    }
    if let Some(file) = local_file(&**volume, path) {
        let look = state.unless_stopped(move || {
            let metadata = cmdr_fs::disk::symlink_metadata(&file).ok()?;
            metadata.is_file().then(|| Stamp::of_stat(&file, &metadata))
        });
        return Ok(look.await.flatten());
    }
    // ❗ ❌ Never `get_metadata`, which a phone answers from a listing up to five seconds old.
    match volume.fresh_metadata(path).await {
        Ok(row) if row.is_directory || row.is_symlink => Ok(None),
        Ok(row) => Ok(Some(Stamp::of_source(&**volume, &row))),
        Err(VolumeError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Gathers a move's [`UndatedOriginals`] while its sweeps run.
pub(super) struct UndatedNotes {
    from: SameConnection,
    to: SameConnection,
    noted: Mutex<Noted>,
}

// DEFAULT-OK: nothing noted yet.
#[derive(Default)]
struct Noted {
    sources: Vec<(AppPathBuf, CarriedSource)>,
    copies: HashMap<AppPathBuf, LandedCopy>,
}

impl UndatedNotes {
    /// `None` for a move whose originals are never asked about: one inside a volume, one that isn't
    /// journaled under its volumes' ids, and one whose volumes nothing serves by them.
    pub(super) fn of(
        state: &WriteOperationState,
        ids: Option<&(VolumeId, VolumeId)>,
        from: &Arc<dyn Volume>,
        to: &Arc<dyn Volume>,
    ) -> Option<Self> {
        let (from_id, to_id) = ids?;
        if from_id == to_id || Arc::ptr_eq(from, to) {
            return None;
        }
        Some(Self {
            from: SameConnection::of(state, from_id, from)?,
            to: SameConnection::of(state, to_id, to)?,
            noted: Mutex::default(),
        })
    }

    /// Notes the ones of `undated`, originals that `held`'s sweep kept for the missing date alone, whose
    /// copy is plainly there now. Call it before `held` is journaled, whose rows it reads the copies off.
    pub(super) async fn note(
        &self,
        state: &WriteOperationState,
        copies_on: &Arc<dyn Volume>,
        held: &HeldSource,
        roots: TransferRoots<'_>,
        undated: &[AppPathBuf],
    ) -> Vec<(AppPathBuf, u64)> {
        let landings = landings(held, roots, undated);
        let mut found: Vec<(AppPathBuf, Stamp, LandedCopy)> = Vec::new();
        for group in landings.chunks(LOOKED_AT_TOGETHER) {
            if state.work_stopped() {
                break;
            }
            let looks = join_all(group.iter().map(|landing| look_at_copy(state, copies_on, &landing.at))).await;
            for (landing, look) in group.iter().zip(looks) {
                if let Ok(Some(look)) = look
                    && look.size().is_some()
                    && look.size() == landing.before.size()
                {
                    let copy = LandedCopy {
                        path: landing.at.clone(),
                        look,
                    };
                    found.push((landing.original.clone(), landing.before, copy));
                }
            }
        }
        if found.is_empty() {
            return Vec::new();
        }
        let carried = match &held.carried {
            CarriedSource::File(stamp) => CarriedSource::File(*stamp),
            CarriedSource::Folder(walked) => CarriedSource::Folder(ledger_of(
                &held.source,
                walked,
                found.iter().map(|(file, before, _)| (file, *before)),
            )),
        };
        let sizes = found
            .iter()
            .filter_map(|(file, before, _)| Some((file.clone(), before.size()?)));
        let sizes = sizes.collect();
        let mut noted = self.noted.lock_ignore_poison();
        noted.sources.push((held.source.clone(), carried));
        noted
            .copies
            .extend(found.into_iter().map(|(file, _, copy)| (file, copy)));
        sizes
    }

    /// What the move leaves the person to decide, once all of it is done. `None` for nothing, and
    /// when a volume was connected anew meanwhile.
    pub(super) fn take_originals(&self, state: &WriteOperationState) -> Option<UndatedOriginals> {
        let Noted { sources, copies } = std::mem::take(&mut *self.noted.lock_ignore_poison());
        // The original's tags or streams may be nowhere but on it, and which file's they are nobody kept.
        if copies.is_empty() || state.metadata_losses.lost_attributes() {
            return None;
        }
        let again = |connection: &SameConnection| SameConnection {
            volume_id: connection.volume_id.clone(),
            volume: connection.volume.clone(),
            generation: connection.generation,
        };
        let same = self.from.still_serves(state) && self.to.still_serves(state);
        same.then(|| UndatedOriginals {
            from: again(&self.from),
            to: again(&self.to),
            sources,
            copies,
            started_by_a_person: state.started_by_a_person(),
        })
    }
}

/// One original of a source, as the move read it, and where it landed.
struct Landing {
    original: AppPathBuf,
    before: Stamp,
    at: AppPathBuf,
}

/// Where each of `undated` landed whole. One that landed nowhere, in two places, or at a size other than
/// its own is left out, and so is one that nothing places.
fn landings(held: &HeldSource, roots: TransferRoots<'_>, undated: &[AppPathBuf]) -> Vec<Landing> {
    let asked: HashSet<&AppPathBuf> = undated.iter().collect();
    let before = |original: &AppPathBuf| match &held.carried {
        CarriedSource::File(stamp) => *stamp,
        CarriedSource::Folder(ledger) => ledger.files.get(original).copied(),
    };
    if !held.is_dir {
        // A file picked by itself is its source's one landing.
        let before = before(&held.source).filter(|before| before.size() == Some(held.bytes));
        return match before.filter(|_| asked.contains(&held.source)) {
            Some(before) => vec![Landing {
                original: held.source.clone(),
                before,
                at: held.landed.clone(),
            }],
            None => Vec::new(),
        };
    }
    let mut places: HashMap<AppPathBuf, Vec<&AppPathBuf>> = HashMap::new();
    let mut taken: HashMap<&AppPathBuf, usize> = HashMap::new();
    for file in &held.created_files {
        let original = held.landed_from.original_of(roots, &file.path);
        let Some(original) = original.filter(|original| asked.contains(original)) else {
            continue;
        };
        *taken.entry(&file.path).or_default() += 1;
        let whole = file.identity.recorded_size();
        if whole.is_some() && whole == before(&original).and_then(|stamp| stamp.size()) {
            places.entry(original).or_default().push(&file.path);
        } else {
            // Kept as a second place, so the original stays.
            places.entry(original).or_default().extend([&file.path, &file.path]);
        }
    }
    let mut landings = Vec::new();
    for (original, at) in places {
        if let ([at], Some(before)) = (at.as_slice(), before(&original))
            && taken.get(at) == Some(&1)
        {
            landings.push(Landing {
                original,
                before,
                at: (*at).clone(),
            });
        }
    }
    landings.sort_unstable_by(|a, b| a.original.cmp(&b.original));
    landings
}

/// The ledger the delete goes by: `files` alone, and the folders the move walked that hold them. No OS
/// junk, so a folder with any in it stays.
fn ledger_of<'f>(
    source: &AppPath,
    walked: &SourceLedger,
    files: impl Iterator<Item = (&'f AppPathBuf, Stamp)>,
) -> SourceLedger {
    let mut ledger = SourceLedger::default();
    for (file, before) in files {
        let mut above = file.parent();
        while let Some(folder) = above {
            if !walked.walked_dirs.contains(folder) || ledger.walked_dirs.contains(folder) {
                break;
            }
            ledger.record_walked_dir(folder.to_owned());
            above = if folder == source { None } else { folder.parent() };
        }
        ledger.record_carried_file(file.clone(), before);
    }
    ledger
}

/// The finished moves whose undated originals nobody decided about yet. In memory: after a restart
/// they all stay.
// DEFAULT-OK: empty is the store of an engine that has moved nothing yet.
#[derive(Default)]
pub(crate) struct UndatedOriginalsStore {
    /// Oldest first.
    waiting: Mutex<Vec<(OperationId, UndatedOriginals)>>,
}

impl UndatedOriginalsStore {
    /// Keeps `originals` until they're asked for, letting go of the oldest ones past [`MAX_WAITING_FILES`].
    pub(crate) fn keep(&self, moved_by: &OperationId, originals: UndatedOriginals) {
        let mut waiting = self.waiting.lock_ignore_poison();
        waiting.push((moved_by.clone(), originals));
        while waiting.len() > 1 && waiting.iter().map(|(_, one)| one.file_count()).sum::<usize>() > MAX_WAITING_FILES {
            waiting.remove(0);
        }
    }

    /// What `moved_by` left, handed out once ever. With `may_go` answering no they keep waiting, and the
    /// answer is `Err`.
    pub(crate) fn take_if(
        &self,
        moved_by: &OperationId,
        may_go: impl FnOnce(&UndatedOriginals) -> bool,
    ) -> Result<Option<UndatedOriginals>, StillWaiting> {
        let mut waiting = self.waiting.lock_ignore_poison();
        let Some(at) = waiting.iter().position(|(id, _)| id == moved_by) else {
            return Ok(None);
        };
        if !may_go(&waiting[at].1) {
            return Err(StillWaiting);
        }
        Ok(Some(waiting.remove(at).1))
    }

    /// Nobody may delete what `moved_by` left any more: it's being taken back, so soon its originals are
    /// all there is of those files.
    pub(crate) fn forget(&self, moved_by: &OperationId) {
        self.waiting.lock_ignore_poison().retain(|(id, _)| id != moved_by);
    }
}

/// [`UndatedOriginalsStore::take_if`] left them waiting.
#[derive(Debug)]
pub(crate) struct StillWaiting;

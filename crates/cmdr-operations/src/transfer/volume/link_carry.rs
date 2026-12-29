//! Whether, and which, symlinks a COPY lands as symlinks on the destination.
//!
//! One value per copy, built before the scan: it answers for the sources the
//! person selected (their targets are read here, so the scan can count each as
//! the one leaf it is) and for the links a merge walk meets later. `DETAILS.md`
//! § "A copy carries a link as the link".
//!
//! A destination proves it can hold a link once per operation, on a tracked
//! temp, and only when a link actually turned up: the backend's
//! `Volume::can_hold_links` can't speak for the filesystem under it (exFAT on a
//! local volume), and that has to be known BEFORE a conflict is resolved, because
//! a link and what it points at clash differently.
//!
//! A destination that proves it holds none (FAT, exFAT) gets everything but the
//! links: each is a counted skip that stays where it is (`SkipReason::LinkNotHeld`,
//! #1843), as in the local engine (`../links_left_out.rs`).
//!
//! A move never builds one (`MergeCtx::links` stays `None`): it follows a link
//! on purpose (`../DETAILS.md` § "Symlinks are opaque to a move").

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::RealPath;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use futures_util::stream;
use tokio::sync::OnceCell;

use super::super::super::removal::{Replacing, reads_as_around_itself};
use super::super::super::state::{ScanResult, WriteOperationState};
use super::super::super::types::WriteOperationError;
use super::super::staged_write::{StagedWrite, WriteStaging, announce_app_on};
use super::super::volume_outage::through_outages;
use super::cleanup::clean_abandoned_staged_writes;
use super::listed_name::{ListedName, listed_path};
use super::replaced_by_link::{clearing_for, share_one_namespace, where_it_lands};
use super::transfer_error::{AtPath, FailureCause, PathRole, PathedVolumeError, failed_path_text};
use super::unreached_rows::take_out_unreached;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::link_walk::{Descending, RootLinks, descend_into, walk_root};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

/// How many selected sources the preflight reads a link target from at once.
const SELECTED_READS_AT_ONCE: usize = 16;

/// What one copy does with the symlinks it meets.
// DEFAULT-OK: the default carries nothing, which is what every link did before
// this existed and what a move still does.
#[derive(Default)]
pub(super) struct LinkCarry {
    /// `false` when nothing can come of asking: a destination backend with no
    /// links, or a copy no agent may make links in ([`Self::for_copy`]).
    possible: bool,
    /// Where the destination proves itself, once a link turns up. `None` for the default
    /// carry, which never asks.
    dest_root: Option<AppPathBuf>,
    /// The destination's answer, asked at most once per operation.
    holds_links: OnceCell<HoldsLinks>,
    /// The selected sources that are links this copy lands, with their targets.
    selected: HashMap<AppPathBuf, PathBuf>,
    /// The selected sources that are links this copy leaves out.
    selected_left_out: HashSet<AppPathBuf>,
    /// The selected sources that are links this copy follows, where a link could lead to a folder
    /// around the destination (`preflight::refuse_destination_behind_a_link`).
    selected_followed: Vec<AppPathBuf>,
    /// The selected links whose own name "Only some files" leaves out (#707): in none of the
    /// lists above, so nothing here lands, follows, or counts one.
    filtered_out: HashSet<AppPathBuf>,
}

/// The links among `paths`, items the person selected, with their targets. One whose target can't
/// be read isn't among them: the scan and the copy report a real failure in their own words.
///
/// Each read is a round trip on a server, so none starts once `stopped` says yes. ❗ The answer is
/// short then: the caller's next step has to be one that ends on the same stop.
pub(crate) async fn links_among(
    volume: &dyn Volume,
    paths: Vec<AppPathBuf>,
    stopped: &(dyn Fn() -> bool + Sync),
) -> HashMap<AppPathBuf, PathBuf> {
    let read: Vec<Option<(AppPathBuf, PathBuf)>> = stream::iter(paths)
        .map(|path| async move {
            if stopped() {
                return None;
            }
            let target = volume.read_link_target(&path).await.ok().flatten();
            target.map(|target| (path, target))
        })
        .buffer_unordered(SELECTED_READS_AT_ONCE.min(volume.max_concurrent_ops().max(1)))
        .collect()
        .await;
    read.into_iter().flatten().collect()
}

/// What a destination answered when a link was tried on it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HoldsLinks {
    Yes,
    /// Its file system has no links: the typed `VolumeError::NotSupported`.
    No,
    /// It refused for another reason (no permission in that folder, a dropped connection),
    /// which says nothing about links.
    CantTell,
}

/// What a copy does with one link its walk LISTED.
pub(super) enum ListedLink {
    /// Lands it as a link to this target.
    Lands(PathBuf),
    /// Leaves it out: the destination's file system can't hold one.
    LeftOut,
    /// Copies what it points at: a source that can't read its target, or a destination
    /// whose backend has no links at all.
    Followed,
}

impl LinkCarry {
    /// What this copy carries, reading the link target of each selected source.
    ///
    /// A source whose target can't be read is left out: it takes the ordinary
    /// route, whose scan and copy report a real failure with its own wording.
    pub(super) async fn for_copy(
        state: &Arc<WriteOperationState>,
        source_volume: &Arc<dyn Volume>,
        source_paths: &[AppPathBuf],
        dest_volume: &Arc<dyn Volume>,
        dest_root: &AppPath,
    ) -> Self {
        // An agent never makes a link out of a stranger's archive: it can't follow
        // one either, so the person would get a door nobody agreed to. Inside one
        // volume it makes none either: a link in a folder stays, counted.
        let not_an_agents_to_make =
            state.is_an_agents() && (source_volume.links_land_last() || Arc::ptr_eq(source_volume, dest_volume));
        let mut carry = Self {
            possible: dest_volume.can_hold_links() && !not_an_agents_to_make,
            dest_root: Some(dest_root.to_owned()),
            ..Self::default()
        };
        // Asked wherever the copy goes: a destination without links would have the scan follow one,
        // and take the folder behind it along.
        let (left_out, goes) = source_paths
            .iter()
            .cloned()
            .partition(|path| state.copy_filter.leaves_out_item(path));
        // The scan right after this ends a stopped copy.
        let stopped = || state.intent().is_cancelled();
        carry.filtered_out = links_among(source_volume.as_ref(), left_out, &stopped)
            .await
            .into_keys()
            .collect();
        // A selected link of an archive isn't asked about here: the driver sets it aside
        // whole, for the pass at the end (`links_last.rs`).
        if source_volume.links_land_last() || !(carry.possible || share_one_namespace(source_volume, dest_volume)) {
            return carry;
        }
        let selected = links_among(source_volume.as_ref(), goes, &stopped).await;
        if !carry.possible {
            carry.selected_followed = selected.into_keys().collect();
        } else if !selected.is_empty() {
            match carry.destination_holds_links(state, dest_volume).await {
                HoldsLinks::Yes => carry.selected = selected,
                HoldsLinks::No => carry.selected_left_out = selected.into_keys().collect(),
                HoldsLinks::CantTell => carry.selected_followed = selected.into_keys().collect(),
            }
        }
        carry
    }

    /// The selected links the person's filter leaves out, wherever they lead: a link is judged by
    /// its own name, as Synchronize folders does, ❌ never by the folder behind it.
    pub(super) fn filtered_out(&self) -> &HashSet<AppPathBuf> {
        &self.filtered_out
    }

    /// The target of a SELECTED source this copy lands as a link.
    pub(super) fn selected_target(&self, source: &AppPath) -> Option<&Path> {
        self.selected.get(source).map(PathBuf::as_path)
    }

    /// Whether `source` is a SELECTED link this copy leaves out.
    pub(super) fn leaves_out_selected(&self, source: &AppPath) -> bool {
        self.selected_left_out.contains(source)
    }

    /// Whether `source` is a SELECTED link this copy never follows: one leaf with no bytes,
    /// landed or left out.
    pub(super) fn is_selected(&self, source: &AppPath) -> bool {
        self.selected.contains_key(source) || self.selected_left_out.contains(source)
    }

    /// The selected links this copy follows, where one could lead around the destination.
    pub(super) fn selected_followed(&self) -> &[AppPathBuf] {
        &self.selected_followed
    }

    /// The selected links this copy never follows, landed or left out.
    pub(super) fn selected(&self) -> impl Iterator<Item = &AppPathBuf> {
        self.selected.keys().chain(&self.selected_left_out)
    }

    /// What this copy does with a link a walk LISTED. `Err` is the source failing to
    /// answer about this item.
    pub(super) async fn listed(
        &self,
        state: &Arc<WriteOperationState>,
        source_volume: &Arc<dyn Volume>,
        dest_volume: &Arc<dyn Volume>,
        link: &AppPath,
    ) -> Result<ListedLink, VolumeError> {
        if !self.possible {
            return Ok(ListedLink::Followed);
        }
        // The source first, so a backend with no answer costs the destination
        // no probe.
        let target = match source_volume.read_link_target(link).await {
            Ok(target) => target,
            Err(VolumeError::NotSupported) => None,
            Err(e) => return Err(e),
        };
        let Some(target) = target else {
            return Ok(ListedLink::Followed);
        };
        Ok(match self.destination_holds_links(state, dest_volume).await {
            HoldsLinks::Yes => ListedLink::Lands(target),
            HoldsLinks::No => ListedLink::LeftOut,
            HoldsLinks::CantTell => ListedLink::Followed,
        })
    }

    /// Whether a cached preview describes a different transfer from this one:
    /// a selected link counted as one leaf that this copy follows, or one this
    /// copy lands as a link counted as what it points at. Either way the source
    /// is scanned afresh (`preflight.rs`).
    ///
    /// The preview's file list is a local walk's, so it's read in the native space: each
    /// selected source and carried link meets it at its native spelling
    /// (`AppPath::native_if_any`). A carried link with none (a remote source) is counted by
    /// no file list, so it disagrees, and the source is scanned afresh.
    pub(super) fn disagrees_with_preview(&self, cached: &ScanResult<AppPathBuf>, source_paths: &[AppPathBuf]) -> bool {
        let selected: HashSet<PathBuf> = source_paths
            .iter()
            .filter_map(|path| crate::wire_paths::os_key(path))
            .collect();
        let counted_as_links: HashSet<&Path> = cached
            .files
            .iter()
            .filter(|file| file.is_symlink && selected.contains(file.path.as_path()))
            .map(|file| file.path.as_path())
            .collect();
        let carried: Vec<Option<PathBuf>> = self.selected().map(|link| crate::wire_paths::os_key(link)).collect();
        counted_as_links
            .iter()
            .any(|link| !carried.iter().flatten().any(|carried| carried == link))
            || carried
                .iter()
                .any(|link| link.as_deref().is_none_or(|link| !counted_as_links.contains(link)))
            // One the preview took for the folder behind it counts what this copy leaves out.
            || !self
                .filtered_out
                .iter()
                .all(|link| cached.left_out_by_filter.selected.contains(link))
    }

    /// What `link` would come to. `Err` when that can't be told: the copy would stop on it.
    async fn lands_as(
        &self,
        state: &Arc<WriteOperationState>,
        source_volume: &Arc<dyn Volume>,
        dest_volume: &Arc<dyn Volume>,
        link: &AppPath,
    ) -> Result<LandsAs, PathedVolumeError> {
        // Asked first: a link left out lands nothing, however well it opens.
        let carried = self.listed(state, source_volume, dest_volume, link).await;
        if matches!(carried, Ok(ListedLink::LeftOut)) {
            return Ok(LandsAs::Nothing(SkipReason::LinkNotHeld));
        }
        let leads = where_it_leads(state, source_volume, link, PathRole::Source).await;
        if let Ok(ListedLink::Lands(target)) = carried {
            return Ok(match leads.nowhere(source_volume, link).await? {
                Some(why) => LandsAs::Nothing(why),
                None => LandsAs::Link(target),
            });
        }
        match leads {
            LeadsTo::File => Ok(LandsAs::File),
            LeadsTo::Folder => Ok(LandsAs::Folder),
            LeadsTo::NoContents => Ok(LandsAs::Nothing(SkipReason::NoContent)),
            LeadsTo::Gone => Ok(LandsAs::Nothing(SkipReason::BrokenLink)),
            LeadsTo::CantTell(failure) => Err(failure),
        }
    }

    async fn destination_holds_links(
        &self,
        state: &Arc<WriteOperationState>,
        dest_volume: &Arc<dyn Volume>,
    ) -> HoldsLinks {
        let Some(dest_root) = &self.dest_root else {
            return HoldsLinks::CantTell;
        };
        *self
            .holds_links
            .get_or_init(|| prove_it_holds_links(state, dest_volume, dest_root))
            .await
    }
}

/// What a link comes to in a copy ([`LinkCarry::lands_as`]).
enum LandsAs {
    /// The link itself, holding this target. It leads somewhere from where it is now.
    Link(PathBuf),
    /// The file it leads to.
    File,
    /// The folder it leads to, with whatever of that lands.
    Folder,
    /// Nothing worth an entry that's there: the copy leaves it out for this reason, or lands a
    /// link that leads nowhere.
    Nothing(SkipReason),
}

/// What's at the other end of a link ([`where_it_leads`]).
enum LeadsTo {
    File,
    Folder,
    /// Something with no contents to copy: a device, a socket.
    NoContents,
    Gone,
    /// Something kept it from opening, which isn't the same as gone.
    CantTell(PathedVolumeError),
}

/// Follows the link at `link` on `volume`, by opening what it leads to.
async fn where_it_leads(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    link: &AppPath,
    side: PathRole,
) -> LeadsTo {
    let Err(failure) = opens(state, volume, link, side).await else {
        return LeadsTo::File;
    };
    match failure.error {
        VolumeError::NotFound(_) => LeadsTo::Gone,
        VolumeError::NoContent(_) => LeadsTo::NoContents,
        // A link to a folder opens as no file on any backend.
        _ if volume.list_directory(link, None).await.is_ok() => LeadsTo::Folder,
        _ => LeadsTo::CantTell(failure),
    }
}

impl LeadsTo {
    /// Why a link at `link` on `volume` that would be stored as itself leads nowhere, or `None`
    /// when something is there. A link that leads to itself or back up its own path does lead
    /// nowhere, and a target nobody may read is still there, if the volume can say where it is.
    /// `Err` is a volume that's out.
    async fn nowhere(self, volume: &Arc<dyn Volume>, link: &AppPath) -> Result<Option<SkipReason>, PathedVolumeError> {
        match self {
            Self::File | Self::NoContents => Ok(None),
            Self::Folder => Ok(leads_back_up(&**volume, link).await.then_some(SkipReason::NoContent)),
            Self::Gone => Ok(Some(SkipReason::BrokenLink)),
            Self::CantTell(failure) if failure.error.os_class() == Some(OsErrorClass::LinkLoop) => {
                Ok(Some(SkipReason::BrokenLink))
            }
            Self::CantTell(failure) if failure.error.transport_fault().is_some() => Err(failure),
            Self::CantTell(_) if matches!(volume.resolved_path(link).await, RealPath::At(_)) => Ok(None),
            Self::CantTell(_) => Ok(Some(SkipReason::UnverifiablePrecondition)),
        }
    }
}

/// Whether the rest of what a run copies is at its place, so that a link can be followed from the
/// place it would be stored at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OtherCopies {
    /// A link may lead to something this run has yet to copy, so only its source is asked.
    StillToCome,
    /// Everything planned before this entry landed.
    Landed,
}

/// The skip for a source `link` whose target is gone, which `refused_item.rs::no_content_reason`
/// reads as `BrokenLink`; `text` names it.
pub(super) fn leads_nowhere(link: &AppPath, text: String) -> PathedVolumeError {
    let mut skip = PathedVolumeError::new(PathRole::Source, link, VolumeError::NoContent(text));
    skip.cause = Some(Box::new(FailureCause::LeadsNowhere));
    skip
}

/// The skip for a source `link` the destination's file system can't hold, which
/// `refused_item.rs::no_content_reason` reads as `LinkNotHeld`.
pub(super) fn not_held(link: &AppPath) -> PathedVolumeError {
    let mut skip = PathedVolumeError::new(PathRole::Source, link, VolumeError::NoContent(failed_path_text(link)));
    skip.cause = Some(Box::new(FailureCause::LinkNotHeld));
    skip
}

/// Why a copy of `source` to `landing`, once what stands at `place` is gone, would land nothing
/// worth it (`landing` is `place`, or inside the folder that takes it), or `None` when something
/// would arrive: `source` is a link the destination can't hold or one that leads nowhere, or a
/// folder holding at least one item the copy leaves out (such a link, or one no path reaches) and
/// no file. An empty folder is something to land.
///
/// **What leads nowhere** (#2388), whether the destination could store the link or not: a target
/// that's gone; a link back up its own path (it would land everything around it once more, or
/// nothing new); one into `place` itself ([`goes_with`]), or through it to somewhere else
/// ([`clearing_for`], which asks what every Overwrite asks and tells the place by its node too), since
/// clearing the place takes what the link leads to, often the only copy (`photos` moved to a backup
/// drive, with a link left where it was); and, once `others` have landed, a link that works where it is and wouldn't from the
/// place it'd be stored at ([`leads_nowhere_from`]).
///
/// It goes where the copy's walk goes, by the same rule (`cmdr_fs::volume::link_walk`): into
/// a folder a link leads to where links are followed, and ❌ never into a link back up its own
/// path, which the copy leaves out. A walk that went there would find a file the copy won't land,
/// and the old entry would go for nothing.
///
/// For a caller about to clear the destination FOR that copy (a synchronize run's
/// type replacement), before anything goes. So a file, link, or folder that can't be
/// READ is the `Err` the copy would stop on, met while the old entry still stands. A
/// walk ends at the first file or link that lands (nothing after it is opened), and a stopped operation answers `None`: its
/// caller checks for that before it clears anything.
///
/// `state` is the caller's for this question alone, and names both volumes: a scratch link it made
/// is recorded under it, so one the destination wouldn't let go of is asked about again here, then
/// in the background, and after a crash by the sweep.
pub(crate) async fn copy_would_land_nothing(
    state: &Arc<WriteOperationState>,
    source_volume: &Arc<dyn Volume>,
    source: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    place: &AppPath,
    landing: &AppPath,
    others: OtherCopies,
) -> Result<Option<SkipReason>, WriteOperationError> {
    let below_place = landing.names().count().saturating_sub(place.names().count());
    // On the heap: a synchronize run holds this in every step up to its start (`run.rs::copy`).
    let nothing = Box::pin(nothing_to_land(
        state,
        source_volume,
        source,
        dest_volume,
        (place, below_place),
        others,
    ))
    .await;
    clean_abandoned_staged_writes(dest_volume, state, None).await;
    nothing.map_err(PathedVolumeError::into_write_error)
}

/// Whether the link at `link` leads to a folder it sits in, by the rule a walk that met it would
/// leave it out by.
async fn leads_back_up(volume: &dyn Volume, link: &AppPath) -> bool {
    let Some(folder) = link.parent() else {
        return false;
    };
    let here = walk_root(volume, folder).await;
    let mut root_links = RootLinks::default();
    if matches!(
        descend_into(volume, link, true, None, &here, folder, &mut root_links).await,
        Ok(Descending::LoopsBack)
    ) {
        return true;
    }
    // A server that names no nodes and won't say where a path leads still reads its links out.
    volume.reached_node(link).await.is_none()
        && volume.resolved_path(link).await.known().is_none()
        && reads_as_around_itself(volume, link).await
}

/// Where the entry at `place` really is, for a link on `source_volume` to be held to: `None` where
/// a path on one volume says nothing about the other. The entry itself isn't followed, since a
/// link there is all that goes.
async fn real_place(
    source_volume: &Arc<dyn Volume>,
    dest_volume: &Arc<dyn Volume>,
    place: &AppPath,
) -> Option<AppPathBuf> {
    if !share_one_namespace(source_volume, dest_volume) {
        return None;
    }
    let (folder, name) = (place.parent()?, place.file_name()?);
    // A share's direct connection can't say, and its paths are the mount's own.
    let folder = dest_volume
        .resolved_path(folder)
        .await
        .known()
        .unwrap_or_else(|| folder.to_owned());
    folder.join(name).ok()
}

/// Whether clearing `place` ([`real_place`]) takes what the link at `link` leads to, or, for a link
/// the copy follows (`followed`), whether that's a folder `place` sits in, which would land
/// everything around the place inside it. Names compare folded, as the run's own roots do: a
/// look-alike held back costs a skip, one missed costs the file.
async fn goes_with(source_volume: &dyn Volume, link: &AppPath, followed: bool, place: &AppPath) -> bool {
    let RealPath::At(to) = source_volume.resolved_path(link).await else {
        return false;
    };
    let either_holds_the_other =
        to.same_root(place) && to.names().zip(place.names()).all(|(a, b)| fold_name(a) == fold_name(b));
    either_holds_the_other && (followed || to.names().count() >= place.names().count())
}

/// Why a link holding `target` would lead nowhere from `place`, or from `levels` folders below it,
/// `None` when it leads somewhere or nothing can say. Answered by the volume itself: a link holding
/// that target is made beside `place` for the length of the question, so a relative target, a full
/// path on a server, and the drive's own rules about names all read as they will.
///
/// One that leads into `place`, or through it, leads to what's about to go. In a folder that takes the place, the
/// item it leads to has its own say about whether anything lands, so the link has none.
async fn leads_nowhere_from(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    place: &AppPath,
    levels: usize,
    target: &Path,
) -> Result<Option<SkipReason>, PathedVolumeError> {
    let Some(folder) = place.parent() else {
        return Ok(None);
    };
    let Some(target) = as_read_from_above(target, levels) else {
        return Ok(Some(SkipReason::NoContent));
    };
    let Some((staged, made)) = make_a_link(state, dest_volume, folder, &target).await else {
        return Ok(None);
    };
    let why = match made {
        Ok(()) => {
            let link = staged.target_app();
            let entry = real_place(dest_volume, dest_volume, place).await;
            match entry {
                Some(entry) if goes_with(&**dest_volume, link, false, &entry).await => {
                    Ok(Some(SkipReason::LinkToDestination))
                }
                // The scratch link works, since what it goes through still stands.
                _ if where_it_lands(state, &target, (dest_volume, place)).await? == Replacing::WouldLoseIt => {
                    Ok(Some(SkipReason::LinkToDestination))
                }
                _ => {
                    let leads = where_it_leads(state, dest_volume, link, PathRole::Destination).await;
                    leads.nowhere(dest_volume, link).await
                }
            }
        }
        // It holds links, and not this one: the copy would leave it out (`stream_pipe::land_link`).
        Err(VolumeError::NotSupported | VolumeError::InvalidName(_)) => Ok(Some(SkipReason::NoContent)),
        // The copy would stop on this too, and here the entry still stands.
        Err(error) => Err(PathedVolumeError::new(PathRole::Destination, place, error)),
    };
    staged.abandon(dest_volume).await;
    why
}

/// The `target` of a link `levels` folders down, as a link beside the topmost of them would spell
/// it. `None` when it never leaves that folder.
fn as_read_from_above(target: &Path, levels: usize) -> Option<PathBuf> {
    let mut names = target.components();
    if levels == 0 || matches!(names.clone().next(), Some(Component::Prefix(_) | Component::RootDir)) {
        return Some(target.to_path_buf());
    }
    let mut climbed = 0;
    while climbed < levels {
        match names.next()? {
            Component::ParentDir => climbed += 1,
            Component::CurDir => {}
            _ => return None,
        }
    }
    let rest = names.as_path();
    Some(if rest.as_os_str().is_empty() {
        ".".into()
    } else {
        rest.to_path_buf()
    })
}

/// Opens `file` for reading and lets it go again: whether a copy could start on it.
async fn opens(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    file: &AppPath,
    side: PathRole,
) -> Result<(), PathedVolumeError> {
    through_outages(state, &[volume], || async {
        let opened = volume.open_read_stream(file).await.map(drop);
        opened.map_err(|error| PathedVolumeError::new(side, file, error))
    })
    .await
}

/// [`copy_would_land_nothing`], naming what couldn't be read. The copy lands as many folders below
/// the place as `below_place` says.
async fn nothing_to_land(
    state: &Arc<WriteOperationState>,
    source_volume: &Arc<dyn Volume>,
    source: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    (place, below_place): (&AppPath, usize),
    others: OtherCopies,
) -> Result<Option<SkipReason>, PathedVolumeError> {
    // The folder the entry sits in is there as long as the entry is.
    let Some(dest_folder) = place.parent() else {
        return Ok(None);
    };
    // Selects nothing: each link is asked about where the walk meets it.
    let links = LinkCarry::for_copy(state, source_volume, &[], dest_volume, dest_folder).await;
    let cleared = real_place(source_volume, dest_volume, place).await;
    let lands_as = async |link: &AppPath| -> Result<LandsAs, PathedVolumeError> {
        let lands = links.lands_as(state, source_volume, dest_volume, link).await?;
        let followed = matches!(lands, LandsAs::Folder);
        if let Some(place) = &cleared
            && goes_with(&**source_volume, link, followed, place).await
        {
            return Ok(LandsAs::Nothing(SkipReason::LinkToDestination));
        }
        if !matches!(lands, LandsAs::Nothing(_)) {
            match clearing_for(state, (source_volume, link), (dest_volume, place)).await? {
                Replacing::WouldLoseIt => return Ok(LandsAs::Nothing(SkipReason::LinkToDestination)),
                // One that's followed is opened with the old entry out of the way, not gone, and a
                // volume that says where the link ends has answered above.
                Replacing::CantTell
                    if matches!(lands, LandsAs::Link(_))
                        && source_volume.resolved_path(link).await.known().is_none() =>
                {
                    return Ok(LandsAs::Nothing(SkipReason::UnverifiablePrecondition));
                }
                Replacing::CantTell | Replacing::Unrelated => {}
            }
        }
        if let (LandsAs::Link(target), OtherCopies::Landed) = (&lands, others) {
            let levels = below_place + link.names().count().saturating_sub(source.names().count());
            if let Some(why) = leads_nowhere_from(state, dest_volume, place, levels, target).await? {
                return Ok(LandsAs::Nothing(why));
            }
        }
        Ok(lands)
    };
    let kind = through_outages(state, &[source_volume], || async {
        source_volume.entry_kind(source).await.at_source(source)
    })
    .await?;
    let mut pending = match kind {
        EntryKind::File => {
            return opens(state, source_volume, source, PathRole::Source)
                .await
                .map(|()| None);
        }
        EntryKind::Symlink => match lands_as(source).await? {
            LandsAs::Link(_) | LandsAs::File => return Ok(None),
            LandsAs::Nothing(reason) => return Ok(Some(reason)),
            LandsAs::Folder if leads_back_up(&**source_volume, source).await => {
                return Ok(Some(SkipReason::NoContent));
            }
            LandsAs::Folder => vec![(source.to_owned(), walk_root(&**source_volume, source).await)],
        },
        EntryKind::Directory => vec![(source.to_owned(), walk_root(&**source_volume, source).await)],
    };
    let mut root_links = RootLinks::default();
    let mut why = None;
    while let Some((folder, here)) = pending.pop() {
        if state.stop_or_park_async().await {
            return Ok(None);
        }
        let mut entries = through_outages(state, &[source_volume], || async {
            source_volume
                .list_directory_as_source(&folder)
                .await
                .at_source(&*folder)
        })
        .await?;
        // The copy leaves these out too, ❌ so one is never something that lands, nor the end of
        // the run: nothing opens it (`out_of_reach.rs`).
        if !take_out_unreached(state, source_volume, &mut entries).await.is_empty() {
            why = why.or(Some(SkipReason::UnverifiablePrecondition));
        }
        for entry in &entries {
            let path = listed_path(entry).at_source(&*folder)?;
            let is_folder = if entry.is_symlink {
                match lands_as(&path).await? {
                    LandsAs::Link(_) | LandsAs::File => return Ok(None),
                    LandsAs::Nothing(reason) => {
                        why = why.or(Some(reason));
                        continue;
                    }
                    LandsAs::Folder => true,
                }
            } else {
                entry.is_directory
            };
            if is_folder {
                let volume = &**source_volume;
                match descend_into(
                    volume,
                    &path,
                    entry.is_symlink,
                    entry.node_id,
                    &here,
                    source,
                    &mut root_links,
                )
                .await
                .at_source(&*path)?
                {
                    Descending::Into(at) => pending.push((path.into_owned(), at)),
                    Descending::LoopsBack => why = why.or(Some(SkipReason::NoContent)),
                }
            } else if !state.leaves_out().leaves_out_str(&entry.name.wire(), false) {
                return opens(state, source_volume, &path, PathRole::Source)
                    .await
                    .map(|()| None);
            }
        }
    }
    Ok(why)
}

/// Makes one link in `folder` and takes it away again. Only the typed "not supported" is a "no":
/// a refusal that's about the folder rather than links meets the real writes too, with the item's
/// own name on it.
async fn prove_it_holds_links(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    folder: &AppPath,
) -> HoldsLinks {
    let Some((staged, made)) = make_a_link(state, dest_volume, folder, Path::new(".")).await else {
        return HoldsLinks::CantTell;
    };
    staged.abandon(dest_volume).await;
    // Windows without Developer Mode refuses every symlink, but the drive holds
    // them: each link then fails as `LinksNeedDeveloperMode`, which says what to
    // turn on, ❌ never silently copying what it points at instead (#1376).
    let answer = match &made {
        Ok(()) => HoldsLinks::Yes,
        Err(e) if crate::error_classification::volume_link_needs_privilege(e) => HoldsLinks::Yes,
        Err(VolumeError::NotSupported) => HoldsLinks::No,
        Err(_) => HoldsLinks::CantTell,
    };
    if answer != HoldsLinks::Yes
        && let Err(e) = &made
    {
        log::debug!(
            target: "copy",
            "link_carry: {} made no link here, so none lands: {}",
            LogPrivate::volume(dest_volume.name()),
            LogError(e),
        );
    }
    answer
}

/// Makes a link holding `target` in `folder` on a tracked temp, which the caller abandons, so a
/// crash in between leaves what any staged write leaves: a `.cmdr-tmp-*` name the sweep clears.
/// `None` when the folder's text takes no name.
async fn make_a_link(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    folder: &AppPath,
    target: &Path,
) -> Option<(StagedWrite, Result<(), VolumeError>)> {
    // The probe's name joins the folder as any listed name does, typed, so a
    // remote folder's text keeps its `/`.
    let final_name = ListedName::new("link-probe").ok()?.under(folder).ok()?;
    let announced = announce_app_on(state.scope().host(), &**dest_volume, &final_name);
    let staged = StagedWrite::begin(state, &**dest_volume, announced, WriteStaging::Stage);
    let made = dest_volume.create_symlink(staged.target_app(), target).await;
    Some((staged, made))
}

#[cfg(test)]
#[path = "link_carry_tests.rs"]
mod tests;

// Windows only: `ERROR_PRIVILEGE_NOT_HELD` is a Win32 code, meaningless elsewhere.
#[cfg(all(test, windows))]
#[path = "link_carry_windows_tests.rs"]
mod windows_tests;

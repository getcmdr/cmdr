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

use cmdr_fs::app_path::{AppNameBuf, AppPath, AppPathBuf, Namer, PathArithmetic};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use futures_util::stream;
use tokio::sync::OnceCell;

use super::super::super::state::{ScanResult, WriteOperationState};
use super::super::super::types::WriteOperationError;
use super::super::staged_write::{StagedWrite, WriteStaging, announce_app_on};
use super::super::volume_outage::through_outages;
use super::listed_name::{ListedName, listed_path};
use super::transfer_error::{AtPath, FailureCause, PathRole, PathedVolumeError, failed_path_text};
use super::unreached_rows::take_out_unreached;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::name_fold::fold_name;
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
    /// links, or a copy inside one volume, whose behavior this leaves alone.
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
        let mut carry = Self {
            // An agent never makes a link out of a stranger's archive: it can't follow
            // one either, so the person would get a door nobody agreed to.
            possible: !Arc::ptr_eq(source_volume, dest_volume)
                && dest_volume.can_hold_links()
                && !(state.is_an_agents() && source_volume.links_land_last()),
            dest_root: Some(dest_root.to_owned()),
            ..Self::default()
        };
        // A selected link of an archive isn't asked about here: the driver sets it aside
        // whole, for the pass at the end (`links_last.rs`).
        if !carry.possible || source_volume.links_land_last() {
            return carry;
        }
        let read: Vec<Option<(AppPathBuf, PathBuf)>> = stream::iter(source_paths.to_vec())
            .map(|path| {
                let source_volume = Arc::clone(source_volume);
                async move {
                    let target = source_volume.read_link_target(&path).await.ok().flatten();
                    target.map(|target| (path, target))
                }
            })
            .buffer_unordered(SELECTED_READS_AT_ONCE.min(source_volume.max_concurrent_ops().max(1)))
            .collect()
            .await;
        let selected: HashMap<AppPathBuf, PathBuf> = read.into_iter().flatten().collect();
        if !selected.is_empty() {
            match carry.destination_holds_links(state, dest_volume).await {
                HoldsLinks::Yes => carry.selected = selected,
                HoldsLinks::No => carry.selected_left_out = selected.into_keys().collect(),
                HoldsLinks::CantTell => {}
            }
        }
        carry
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
    pub(super) fn disagrees_with_preview<K>(&self, cached: &ScanResult<K>, source_paths: &[AppPathBuf]) -> bool {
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
        let Err(failure) = opens(state, source_volume, link).await else {
            return Ok(LandsAs::Something);
        };
        if matches!(carried, Ok(ListedLink::Lands(_))) {
            return Ok(LandsAs::Something);
        }
        match failure.error {
            VolumeError::NotFound(_) => Ok(LandsAs::Nothing(SkipReason::BrokenLink)),
            VolumeError::NoContent(_) => Ok(LandsAs::Nothing(SkipReason::NoContent)),
            // A link to a folder opens as no file on any backend: it lands as the folder.
            _ if source_volume.list_directory(link, None).await.is_ok() => Ok(LandsAs::Folder),
            _ => Err(failure),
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
    /// The link itself, or the file it leads to.
    Something,
    /// The folder it leads to, with whatever of that lands.
    Folder,
    /// Nothing: the copy leaves it out for this reason.
    Nothing(SkipReason),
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

/// Why a copy of `source` into `place`, once what stands there is gone, would land nothing at
/// all, or `None` when something would arrive: `source` is a link the destination can't hold, or
/// one whose target is gone (and that can't land as the link), or a folder holding at least one
/// item the copy leaves out (such a link, or one no path reaches) and no file. An empty folder is
/// something to land.
///
/// It goes where the copy's walk goes, by the same rule (`cmdr_fs::volume::link_walk`): into
/// a folder a link leads to, and ❌ never into a link back up its own path, which the copy
/// leaves out. A walk that went there would find a file the copy won't land, and the old entry
/// would go for nothing. A `source` that is itself such a link counts as landing nothing too,
/// though a copy that selects one follows it: that lands everything around it once more, which is
/// no replacement for what stands there. **So does a link into `place` itself** ([`leads_to`]),
/// even where the link could be stored: clearing the place takes what the link leads to, often
/// the only copy (`photos` moved to a backup drive, with a link left where it was).
///
/// For a caller about to clear the destination FOR that copy (a synchronize run's
/// type replacement), before anything goes. So a file, link, or folder that can't be
/// READ is the `Err` the copy would stop on, met while the old entry still stands. A
/// walk ends at the first file or link that lands (nothing after it is opened), and a stopped operation answers `None`: its
/// caller checks for that before it clears anything.
pub(crate) async fn copy_would_land_nothing(
    state: &Arc<WriteOperationState>,
    source_volume: &Arc<dyn Volume>,
    source: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    place: &AppPath,
) -> Result<Option<SkipReason>, WriteOperationError> {
    nothing_to_land(state, source_volume, source, dest_volume, place)
        .await
        .map_err(PathedVolumeError::into_write_error)
}

/// Whether the link at `link` leads to a folder it sits in, by the rule a walk that met it would
/// leave it out by.
async fn leads_back_up(volume: &dyn Volume, link: &AppPath) -> bool {
    let Some(folder) = link.parent() else {
        return false;
    };
    let here = walk_root(volume, folder).await;
    let mut root_links = RootLinks::default();
    matches!(
        descend_into(volume, link, true, None, &here, folder, &mut root_links).await,
        Ok(Descending::LoopsBack)
    )
}

/// Whether a path on `a` and one on `b` can be compared: one volume, or two whose paths are both
/// this machine's own (a disk, and a share mounted here even while Cmdr talks to it directly).
pub(crate) fn share_one_namespace(a: &Arc<dyn Volume>, b: &Arc<dyn Volume>) -> bool {
    Arc::ptr_eq(a, b) || (on_this_machine(&**a) && on_this_machine(&**b))
}

/// Whether `volume`'s paths are this machine's own.
fn on_this_machine(volume: &dyn Volume) -> bool {
    volume.local_path().is_some() || volume.paths_are_os_visible()
}

/// Where the entry at `place` really is, for a link on `source_volume` to be held to: `None` where
/// a path on one volume says nothing about the other. A route's links are read from where they land
/// ([`leads_to`]), so those always can be. The entry itself isn't followed, since a
/// link there is all that goes.
async fn real_place(
    source_volume: &Arc<dyn Volume>,
    dest_volume: &Arc<dyn Volume>,
    place: &AppPath,
) -> Option<AppPathBuf> {
    if !source_volume.routes_over_a_parent() && !share_one_namespace(source_volume, dest_volume) {
        return None;
    }
    let (folder, name) = (place.parent()?, place.file_name()?);
    // A share's direct connection can't say, and its paths are the mount's own.
    let folder = dest_volume
        .resolved_path(folder)
        .await
        .unwrap_or_else(|| folder.to_owned());
    folder.join(name).ok()
}

/// Whether clearing `place` ([`real_place`]) takes what a link leads to (`to`), or, for a link
/// the copy follows (`followed`), whether that's a folder `place` sits in, which would land
/// everything around the place inside it. Names compare folded, as the run's own roots do: a
/// look-alike held back costs a skip, one missed costs the file.
fn goes_with(to: &AppPath, followed: bool, place: &AppPath) -> bool {
    let either_holds_the_other =
        to.same_root(place) && to.names().zip(place.names()).all(|(a, b)| fold_name(a) == fold_name(b));
    either_holds_the_other && (followed || to.names().count() >= place.names().count())
}

/// Where the link at `link` leads, `None` when its volume can't say.
///
/// ❗ A link in an archive, a repo's trees, or a snapshot doesn't lead anywhere from there: its
/// target counts from where the copy of `source` into `place` puts it. A zip of a folder whose
/// `photos` moved to the backup drive, mirrored onto that drive, holds a link to the very photos it
/// would replace.
async fn leads_to(
    state: &WriteOperationState,
    source_volume: &dyn Volume,
    link: &AppPath,
    source: &AppPath,
    dest_volume: &dyn Volume,
    place: &AppPath,
) -> Option<AppPathBuf> {
    if !source_volume.routes_over_a_parent() {
        return source_volume.resolved_path(link).await;
    }
    let target = source_volume.read_link_target(link).await.ok()??;
    let to = if !target.has_root() && link != source {
        // From inside the folder that takes the place, it leads to what comes, ❌ not to what goes.
        return None;
    } else {
        read_from(place.parent()?, &target, dest_volume.namer())?
    };
    let volumes = state.scope().host().volumes();
    let real = if to.starts_with(dest_volume.root()) {
        dest_volume.resolved_path(&to).await
    } else if on_this_machine(dest_volume)
        && let Some(disk) = volumes.local_disk_id().and_then(|id| volumes.get(id))
    {
        disk.resolved_path(&to).await
    } else {
        None
    };
    Some(real.unwrap_or(to))
}

/// `target`, a link's own words, as a path when the link is in `folder`.
fn read_from(folder: &AppPath, target: &Path, namer: Namer) -> Option<AppPathBuf> {
    let text = target.to_str()?;
    let mut at = if text.starts_with('/') {
        folder.root().to_owned()
    } else if target.has_root() {
        // A Windows drive's.
        return crate::wire_paths::engine_app(target).ok();
    } else {
        folder.to_owned()
    };
    for name in text.split(std::path::is_separator) {
        match name {
            "" | "." => {}
            ".." => at = at.parent().unwrap_or(&at).to_owned(),
            name => at = at.join(&AppNameBuf::from_native_text(name, namer).ok()?).ok()?,
        }
    }
    Some(at)
}

/// Opens `file` for reading and lets it go again: whether a copy could start on it.
async fn opens(
    state: &Arc<WriteOperationState>,
    source_volume: &Arc<dyn Volume>,
    file: &AppPath,
) -> Result<(), PathedVolumeError> {
    through_outages(state, &[source_volume], || async {
        source_volume.open_read_stream(file).await.map(drop).at_source(file)
    })
    .await
}

/// [`copy_would_land_nothing`], naming what couldn't be read.
async fn nothing_to_land(
    state: &Arc<WriteOperationState>,
    source_volume: &Arc<dyn Volume>,
    source: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    place: &AppPath,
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
        let Some(cleared) = &cleared else {
            return Ok(lands);
        };
        match leads_to(state, &**source_volume, link, source, &**dest_volume, cleared).await {
            Some(to) if goes_with(&to, followed, cleared) => Ok(LandsAs::Nothing(SkipReason::NoContent)),
            _ => Ok(lands),
        }
    };
    let kind = through_outages(state, &[source_volume], || async {
        source_volume.entry_kind(source).await.at_source(source)
    })
    .await?;
    let mut pending = match kind {
        EntryKind::File => return opens(state, source_volume, source).await.map(|()| None),
        EntryKind::Symlink => match lands_as(source).await? {
            LandsAs::Something => return Ok(None),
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
                    LandsAs::Something => return Ok(None),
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
            } else if !state.os_junk.leaves_out_str(&entry.name.wire(), false) {
                return opens(state, source_volume, &path).await.map(|()| None);
            }
        }
    }
    Ok(why)
}

/// Makes one link in `folder` on a tracked temp and takes it away again, so a
/// crash in between leaves what any staged write leaves: a `.cmdr-tmp-*` name
/// the sweep clears. Only the typed "not supported" is a "no": a refusal that's about the
/// folder rather than links meets the real writes too, with the item's own name on it.
async fn prove_it_holds_links(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    folder: &AppPath,
) -> HoldsLinks {
    // The probe's name joins the folder as any listed name does, typed, so a
    // remote folder's text keeps its `/`.
    let Ok(final_name) = ListedName::new("link-probe").and_then(|name| {
        name.under(folder)
            .map_err(|_| cmdr_fs::volume::NotAChildName("link-probe".into()))
    }) else {
        return HoldsLinks::CantTell;
    };
    let announced = announce_app_on(state.scope().host(), &**dest_volume, &final_name);
    let staged = StagedWrite::begin(state, &**dest_volume, announced, WriteStaging::Stage);
    let made = dest_volume.create_symlink(staged.target_app(), Path::new(".")).await;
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

#[cfg(test)]
#[path = "link_carry_tests.rs"]
mod tests;

// Windows only: `ERROR_PRIVILEGE_NOT_HELD` is a Win32 code, meaningless elsewhere.
#[cfg(all(test, windows))]
#[path = "link_carry_windows_tests.rs"]
mod windows_tests;

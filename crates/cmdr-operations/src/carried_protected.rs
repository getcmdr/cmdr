//! What an agent's move that RENAMES would carry along whole (#1993 M8b1).
//!
//! A copy, and a move that copies (across volumes or filesystems), leave a protected entry out
//! and count it (`host::ProtectedEntries`). A rename moves a folder in one call and can't leave a
//! child behind, so a folder holding `.env`, `.ssh`, a key, or a browser profile would arrive
//! whole in a synced or shared place, and one merging into a repo would land its hooks. So before
//! an agent's rename (the native same-filesystem engine, `transfer/move_op/same_fs.rs`, and the
//! same-volume engine, `transfer/volume/move_same.rs`) the engine walks every folder source with
//! the hook, both questions per entry (protected where it sits, protected or autostart where it
//! would land), and refuses (`HoldsProtected`, `LandsProtected`) on the first hit the person's yes
//! didn't cover, after admission and before anything moved (`StartAnswers::agreed`: place by place
//! and kind by kind; Cmdr's data never). The agent tools ask the same walk at plan time
//! ([`crate::Operations::protected_a_move_carries`]), collecting every hit, so the question names
//! them and the yes covers exactly them. A repository's hooks count only where they merge into a
//! folder that was already there (a repo moved to a fresh place brings hooks that were hooks where
//! they sat); every other landing counts wherever it lands.
//!
//! A rename that runs as a move by copy (`Volume::rename_work`, an object store) is walked too
//! (`transfer/volume/rename_carries.rs`): the copy could leave a protected entry out, but then
//! half the folder has the new name and half the old one.
//!
//! A link inside the tree is a leaf, judged by its name and never entered: a rename carries it as
//! the link. A folder that can't be read fails closed (the walk's error), since a rename would
//! carry whatever it holds.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::dir_read::hidden_loops::{Entering, FolderFacts, LoopGuard, Place, too_deep_error};
use cmdr_fs::file_identity::{NodeStat, device_of};
use cmdr_fs::volume::{RenameWork, Volume, VolumeError, VolumeId};

use crate::host::{Grounds, ProtectedEntries};
use crate::protected_check::{self, Unchecked};
use crate::target_names::TargetNames;
use crate::transfer::volume::{ListedName, PathRole, listed_path, map_volume_error};
use crate::types::{AgreedGround, WriteOperationError};

/// A protected entry a renaming move would carry, its path in app text (`AppPath::wire`), the
/// spelling the agent tools place paths in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CarriedProtected {
    /// An entry under a source that's protected where it sits (credentials, a profile, Cmdr's
    /// data): its source path.
    Holds {
        /// The entry.
        path: String,
        /// What it is.
        grounds: Grounds,
    },
    /// An entry that would land in protected or autostart ground (a repository's hooks) that's
    /// already there: its landing path.
    LandsIn {
        /// Where it would land.
        path: String,
        /// What that ground is.
        grounds: Grounds,
    },
}

impl CarriedProtected {
    /// The path the refusal names.
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::Holds { path, .. } | Self::LandsIn { path, .. } => path,
        }
    }

    /// The kinds of ground it is.
    #[must_use]
    pub fn grounds(&self) -> Grounds {
        match self {
            Self::Holds { grounds, .. } | Self::LandsIn { grounds, .. } => *grounds,
        }
    }

    /// The engine's refusal for it.
    pub(crate) fn refusal(self) -> WriteOperationError {
        match self {
            Self::Holds { path, .. } => WriteOperationError::HoldsProtected { path },
            Self::LandsIn { path, .. } => WriteOperationError::LandsProtected { path },
        }
    }
}

/// How a walk reports: every entry (a plan, so the question can name them all and the yes can
/// cover exactly them), or the first one outside what was agreed (the engine, which refuses).
#[derive(Clone, Copy)]
pub(crate) enum Walking<'a> {
    /// Collect every protected entry.
    ForThePlan,
    /// Stop at the first entry `agreed` doesn't cover.
    Against(&'a AgreedGround),
}

impl Walking<'_> {
    /// Whether this hit counts: always for a plan, and for the engine only outside the agreed set.
    fn counts(self, hit: &CarriedProtected, at: &AppPath) -> bool {
        match (self, hit) {
            (Self::ForThePlan, _) => true,
            (Self::Against(agreed), CarriedProtected::Holds { grounds, .. }) => !agreed.covers_carry(at, *grounds),
            (Self::Against(agreed), CarriedProtected::LandsIn { grounds, .. }) => !agreed.covers_landing(at, *grounds),
        }
    }

    fn done(self, found: &[CarriedProtected]) -> bool {
        matches!(self, Self::Against(_)) && !found.is_empty()
    }
}

/// Whether a landing counts: any protected ground does, wherever it lands, with two exceptions
/// that hold only in a folder that wasn't there before the move: a repository's hooks (a repo
/// moved to a fresh place brings its own, which were hooks where they sat too), and a private
/// entry landing as private ground (`sits` private: the same data relocating, already a carry the
/// person is asked about). Into a folder that was there, both count: `.ssh` merging into a real
/// `~/.ssh` plants keys.
fn landing_matters(grounds: Grounds, sits: Grounds, folder_existed: impl FnOnce() -> bool) -> bool {
    let relocates_itself = sits.private && grounds.private && !grounds.autostart && !grounds.cmdr_data;
    grounds.any() && (!(grounds.merges_only_into_what_was_there() || relocates_itself) || folder_existed())
}

/// Fails closed on an entry nobody could look at: a rename would take it along unjudged, and
/// calling it protected would be a guess (`crate::protected_check`). What its name says alone is
/// an answer.
fn looked_at(grounds: Grounds, at: Option<&AppPath>) -> Result<Grounds, VolumeError> {
    match (Unchecked::of(grounds), at) {
        (Some(why), Some(at)) if !grounds.known().any() => Err(protected_check::no_answer(at, why)),
        _ => Ok(grounds.known()),
    }
}

/// The protected entries under any of `sources` (native paths, each landing at
/// `destination/<its name>`; a `None` destination is a trash, which lands nowhere a rule names, so
/// only where an entry sits is asked), walking folders only and never entering a link: all of them
/// for a plan, or the first one `walking` doesn't cover. `Err` is a folder that couldn't be
/// listed, an entry nobody could look at, or a cancel.
pub(crate) fn carried_local(
    protected: &dyn ProtectedEntries,
    walking: Walking<'_>,
    sources: &[PathBuf],
    destination: Option<&Path>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<CarriedProtected>, WriteOperationError> {
    let mut stack: Vec<(PathBuf, Option<PathBuf>, Option<Place>)> = sources
        .iter()
        .filter(|source| cmdr_fs::disk::symlink_metadata(source).is_ok_and(|meta| meta.is_dir()))
        .filter_map(|source| {
            let name = source.file_name()?;
            // allowed-std-join: the local move's native destination and a source's own name
            let landing = destination.map(|destination| destination.join(name));
            Some((source.clone(), landing, None))
        })
        .collect();
    let mut found = Vec::new();
    let mut guard = LoopGuard::default();
    while let Some((dir, lands, above)) = stack.pop() {
        if is_cancelled() {
            return Err(WriteOperationError::cancelled());
        }
        let unreadable = |e: std::io::Error| WriteOperationError::IoError {
            path: crate::wire_paths::engine_text(&dir),
            message: cmdr_fs::error_detail::ErrorDetail::from_io(&e),
        };
        // A link back up its own path that a mounted share calls a folder is a link here too
        // (#2224): what it leads to is no part of the move.
        let stat = NodeStat::lstat(&dir).map_err(unreadable)?;
        let place = match guard.enter(
            above.as_ref(),
            &dir,
            device_of(stat.metadata()),
            &FolderFacts::from(&stat),
        ) {
            Entering::Into(place) => place,
            Entering::LoopsBack => continue,
            Entering::TooDeep => return Err(unreadable(too_deep_error())),
        };
        // Whether the folder this level lands in was there before: asked once, on a hit.
        let lands_existed = std::cell::OnceCell::new();
        for entry in cmdr_fs::dir_read::read_dir(&dir).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            let is_folder = entry.file_type().map_err(unreadable)?.is_dir();
            // allowed-std-join: the walk's native folders and a name their listing gave
            let child = dir.join(entry.file_name());
            // allowed-std-join: the same name under the landing folder
            let landing = lands.as_ref().map(|lands| lands.join(entry.file_name()));
            // A path with no app spelling can't be judged: it counts as protected (fail closed).
            let child_app = crate::wire_paths::engine_app(&child).ok();
            let landing_app = landing
                .as_ref()
                .map(|landing| crate::wire_paths::engine_app(landing).ok());
            let unjudged = Grounds {
                private: true,
                ..Grounds::NONE
            };
            let patiently = |ask: &dyn Fn() -> Grounds| {
                protected_check::ask_patiently(
                    is_cancelled,
                    |grounds: &Grounds| grounds.no_answer && !grounds.known().any(),
                    ask,
                )
            };
            let sits = child_app
                .as_deref()
                .map_or(unjudged, |app| patiently(&|| protected.sits_in(app, is_folder)));
            let lands_grounds = match &landing_app {
                None => Grounds::NONE,
                Some(app) => app
                    .as_deref()
                    .map_or(unjudged, |app| patiently(&|| protected.lands_in(app, is_folder))),
            };
            let unanswered = |path: &Path, role| {
                let path = crate::wire_paths::engine_text(path);
                move |e| map_volume_error(&path, role, e)
            };
            let sits = looked_at(sits, child_app.as_deref()).map_err(unanswered(&child, PathRole::Source))?;
            let lands_grounds = looked_at(lands_grounds, landing_app.as_ref().and_then(Option::as_deref))
                .map_err(unanswered(landing.as_deref().unwrap_or(&child), PathRole::Destination))?;
            let mut held = false;
            if sits.any() {
                let hit = CarriedProtected::Holds {
                    path: crate::wire_paths::engine_text(&child),
                    grounds: sits,
                };
                if child_app.as_deref().is_none_or(|at| walking.counts(&hit, at)) {
                    found.push(hit);
                }
                held = true;
            }
            if let (Some(landing), Some(lands)) = (&landing, &lands)
                && landing_matters(lands_grounds, sits, || {
                    *lands_existed.get_or_init(|| cmdr_fs::disk::symlink_metadata(lands).is_ok())
                })
            {
                let hit = CarriedProtected::LandsIn {
                    path: crate::wire_paths::engine_text(landing),
                    grounds: lands_grounds,
                };
                if landing_app
                    .as_ref()
                    .and_then(Option::as_deref)
                    .is_none_or(|at| walking.counts(&hit, at))
                {
                    found.push(hit);
                }
                held = true;
            }
            if walking.done(&found) {
                return Ok(found);
            }
            if is_folder && !held {
                stack.push((child, landing, place.clone()));
            }
        }
    }
    Ok(found)
}

/// [`carried_local`] on a volume: `sources` and `destination` in its own spelling. A folder the
/// listing may hide a link as (a Samba share) is asked by its own stat
/// (`hidden_links::list_marking_hidden_links`), so the walk never enters one. A source `names`
/// gives a new name lands under that one.
pub(crate) async fn carried_on(
    volume: &dyn Volume,
    protected: &dyn ProtectedEntries,
    walking: Walking<'_>,
    sources: &[AppPathBuf],
    destination: &AppPath,
    names: &TargetNames,
) -> Result<Vec<CarriedProtected>, (AppPathBuf, VolumeError)> {
    let under = |dir: &AppPath, name: &str| {
        ListedName::new(name)
            .map_err(VolumeError::from)
            .and_then(|name| name.under(dir))
    };
    let mut stack: Vec<(AppPathBuf, AppPathBuf)> = Vec::new();
    for source in sources {
        let kind = volume.entry_kind(source).await.map_err(|e| (source.clone(), e))?;
        if kind != cmdr_fs::volume::EntryKind::Directory {
            continue;
        }
        let Some(own_name) = source.file_name() else { continue };
        let own_name = own_name.wire();
        let name = names.chosen_for(source).unwrap_or(&own_name);
        let lands = under(destination, name).map_err(|e| (source.clone(), e))?;
        stack.push((source.clone(), lands));
    }
    let mut found = Vec::new();
    while let Some((dir, lands)) = stack.pop() {
        let entries = crate::hidden_links::list_marking_hidden_links(volume, &dir)
            .await
            .map_err(|e| (dir.clone(), e))?;
        let mut lands_existed: Option<bool> = None;
        for entry in &entries {
            let is_folder = entry.is_directory && !entry.is_symlink;
            let child = listed_path(entry).map_err(|e| (dir.clone(), e))?.into_owned();
            // A name the destination can't hold under the landing folder can't be judged there: it
            // counts as landing in protected ground (fail closed).
            let landing = under(&lands, &entry.name.wire()).ok();
            let sits = protected.sits_in(&child, is_folder);
            let lands_grounds = landing.as_deref().map_or(
                Grounds {
                    private: true,
                    ..Grounds::NONE
                },
                |landing| protected.lands_in(landing, is_folder),
            );
            let sits = looked_at(sits, Some(&child)).map_err(|e| (child.clone(), e))?;
            let lands_grounds = looked_at(lands_grounds, landing.as_deref()).map_err(|e| (child.clone(), e))?;
            let mut held = false;
            if sits.any() {
                let hit = CarriedProtected::Holds {
                    path: child.wire().into_owned(),
                    grounds: sits,
                };
                if walking.counts(&hit, &child) {
                    found.push(hit);
                }
                held = true;
            }
            let existed = if lands_grounds.any() && lands_existed.is_none() {
                Some(!leaves_first(&lands, sources, names) && volume.exists(&lands).await)
            } else {
                lands_existed
            };
            lands_existed = existed;
            if landing_matters(lands_grounds, sits, || existed.unwrap_or(true)) {
                let shown = landing.as_deref().unwrap_or(&child);
                let hit = CarriedProtected::LandsIn {
                    path: shown.wire().into_owned(),
                    grounds: lands_grounds,
                };
                if walking.counts(&hit, shown) {
                    found.push(hit);
                }
                held = true;
            }
            if walking.done(&found) {
                return Ok(found);
            }
            if is_folder
                && !held
                && let Some(landing) = landing
            {
                stack.push((child, landing));
            }
        }
        // A mount that went away with its share reads as a folder nobody made yet, so what the
        // check said of this level is no answer.
        if volume.connection_state().is_some_and(|state| !state.is_live()) {
            return Err((dir.clone(), protected_check::no_answer(&dir, Unchecked::NoAnswer)));
        }
    }
    Ok(found)
}

/// Whether what's at `lands` now belongs to another source, renamed away before anything lands
/// there: in a chain (`a → b, b → c`) `b` moves first, and a `b` that stayed keeps `a` out.
fn leaves_first(lands: &AppPath, sources: &[AppPathBuf], names: &TargetNames) -> bool {
    !names.is_empty()
        && std::iter::successors(Some(lands), |path| path.parent())
            .any(|path| sources.iter().any(|source| source.as_app_path() == path))
}

/// Why [`crate::Operations::protected_a_move_carries`] couldn't answer: nothing places an end,
/// or a folder couldn't be listed (`path`, as the engine spells it). Either way, the caller fails
/// closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarryUnchecked {
    /// The folder or source that couldn't be read, or the destination that couldn't be placed.
    pub path: String,
}

impl crate::Operations {
    /// Whether an agent's move of `sources` into `dest_path` would merge a folder into a
    /// same-named folder already there. An agent's move skips that clash wherever it renames or
    /// stages (`StartAnswers::skips_folder_merges`); only the per-file move between two volumes
    /// that aren't both local disks still merges its folders. A place that can't be resolved
    /// answers `true`, the stricter reading for the question.
    pub async fn move_merges_folders(
        &self,
        source_volume_id: &VolumeId,
        sources: &[AppPathBuf],
        dest_volume_id: &VolumeId,
        dest_path: &str,
    ) -> bool {
        let (Ok((source_volume, _)), Ok(destination)) = (
            self.one_source_volume(source_volume_id, sources).await,
            self.resolve_destination(dest_volume_id, dest_path.to_string()).await,
        ) else {
            return true;
        };
        self.move_shape(&source_volume, &destination.volume, sources, &destination.path)
            .await
            == crate::reversibility::TransferShape::MoveCrossVolume
    }

    /// The protected entries a move of `sources` into `destination` (volume id and path) would
    /// carry along whole: the first one protected where it sits and the first one that would land
    /// in protected or autostart ground, at most one of each. With no destination it's a TRASH,
    /// which takes a folder whole too and lands nowhere a rule names: every entry protected where
    /// it sits (only a local volume trashes; one that can't be walked natively fails closed).
    /// A cancelled `cancel` ends the walk, which then fails closed like a folder it couldn't read.
    /// Empty when a move doesn't rename (it copies, on one volume too where renames copy, and leaves
    /// such entries out), when nothing is protected under it, or when the host protects nothing.
    /// Asked by an agent's plan, so the question can name them; the engine walks again after
    /// admission and refuses what the person's yes didn't cover.
    pub async fn protected_a_move_carries(
        &self,
        source_volume_id: &VolumeId,
        sources: &[AppPathBuf],
        destination: Option<(&VolumeId, &str)>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Vec<CarriedProtected>, CarryUnchecked> {
        let Some(protected) = self.host().protected_entries().cloned() else {
            return Ok(Vec::new());
        };
        let unplaced = |path: &str| CarryUnchecked { path: path.to_string() };
        let first = || {
            sources
                .first()
                .map_or_else(String::new, |source| source.wire().into_owned())
        };
        let (source_volume, _) = self
            .one_source_volume(source_volume_id, sources)
            .await
            .map_err(|_| unplaced(&first()))?;
        let Some((dest_volume_id, dest_path)) = destination else {
            return self.carried_by_a_trash(protected, source_volume, sources, cancel).await;
        };
        let destination = self
            .resolve_destination(dest_volume_id, dest_path.to_string())
            .await
            .map_err(|_| unplaced(dest_path))?;
        let shape = self
            .move_shape(&source_volume, &destination.volume, sources, &destination.path)
            .await;
        if shape != crate::reversibility::TransferShape::MoveRenaming {
            return Ok(Vec::new());
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some((src_root, _)) =
            crate::transfer::volume::native_roots(source_volume.as_ref(), destination.volume.as_ref())
        {
            let (natives, dest) = (
                crate::wire_paths::start_natives(sources).map_err(|_| unplaced(dest_path))?,
                crate::wire_paths::start_native_on(destination.volume.as_ref(), &destination.path)
                    .map_err(|_| unplaced(dest_path))?,
            );
            let natives: Vec<PathBuf> = natives
                .iter()
                .map(|path| crate::transfer::volume::on_local_root(&src_root, path))
                .collect();
            let cancel = cancel.clone();
            return self
                .host()
                .runtime()
                .spawn_blocking(move || {
                    carried_local(&*protected, Walking::ForThePlan, &natives, Some(&dest), &|| {
                        cancel.is_cancelled()
                    })
                })
                .await
                .map_err(|_| unplaced(dest_path))?
                .map_err(|error| match error {
                    WriteOperationError::IoError { path, .. } => CarryUnchecked { path },
                    _ => unplaced(dest_path),
                });
        }
        let keys: Vec<AppPathBuf> = sources.iter().map(|path| crate::wire_paths::start_key(path)).collect();
        // One source whose rename copies sends the whole move through the per-file engine
        // (`transfer/volume/move_same.rs::moves_by_copy`), which carries nothing protected.
        for source in &keys {
            match source_volume.rename_work(source).await {
                Ok(RenameWork::CopyThenDelete) => return Ok(Vec::new()),
                Ok(RenameWork::OneCall) => {}
                Err(_) => return Err(unplaced(&source.wire())),
            }
        }
        carried_on(
            source_volume.as_ref(),
            &*protected,
            Walking::ForThePlan,
            &keys,
            &crate::wire_paths::start_key(&destination.path),
            &TargetNames::default(),
        )
        .await
        .map_err(|(path, _)| unplaced(&path.wire()))
    }
}

impl crate::Operations {
    /// The plan's walk for a trash: every entry under the folder sources that's protected where it
    /// sits, no landing asked.
    async fn carried_by_a_trash(
        &self,
        protected: std::sync::Arc<dyn ProtectedEntries>,
        volume: std::sync::Arc<dyn Volume>,
        sources: &[AppPathBuf],
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Vec<CarriedProtected>, CarryUnchecked> {
        #[cfg(target_family = "wasm")]
        let _ = cancel;
        let first = sources
            .first()
            .map_or_else(String::new, |source| source.wire().into_owned());
        let unplaced = || CarryUnchecked { path: first.clone() };
        #[cfg(not(target_family = "wasm"))]
        if let Some((root, _)) = crate::transfer::volume::native_roots(volume.as_ref(), volume.as_ref()) {
            let natives = crate::wire_paths::start_natives(sources).map_err(|_| unplaced())?;
            let natives: Vec<PathBuf> = natives
                .iter()
                .map(|path| crate::transfer::volume::on_local_root(&root, path))
                .collect();
            let cancel = cancel.clone();
            return self
                .host()
                .runtime()
                .spawn_blocking(move || {
                    carried_local(&*protected, Walking::ForThePlan, &natives, None, &|| {
                        cancel.is_cancelled()
                    })
                })
                .await
                .map_err(|_| unplaced())?
                .map_err(|error| match error {
                    WriteOperationError::IoError { path, .. } => CarryUnchecked { path },
                    _ => unplaced(),
                });
        }
        let _ = (protected, volume);
        Err(unplaced())
    }
}

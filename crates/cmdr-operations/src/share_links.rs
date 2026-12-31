//! What an operation that removes things does about links a network share hides.
//!
//! Samba lists a link to a folder as that folder, and the OS's mount passes it on, so through the
//! mount a delete or a move goes into the link and takes files nobody picked (#2298). Only the
//! server can tell the two apart, over Cmdr's own connection. So every start that removes a folder
//! asks [`way_into`] first, and every landing that replaces one asks [`FolderRemoval::of`].
//!
//! - The server can say: the operation runs over the direct connection, whose engines ask it about
//!   each folder right before they go in (`hidden_links.rs`, #613).
//! - The person switched that connection off: refused before anything is removed. ❌ Never connect
//!   behind their back.
//! - Nobody can say: refused until the person agreed to go on (`accept_hidden_links`).
//!
//! A picked or replaced item that is a link itself is asked about on its own
//! ([`refuse_links_given_away`]), where the mount gives one away.
//!
//! ❗ "Couldn't ask" is never "it's a folder". `DETAILS.md` § "Links a share hides".

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic as _};
use cmdr_fs::volume::{EntryKind, FoldersGo, Volume, VolumeError, VolumeId, root_volume_id, root_volume_id_ref};

use crate::held_volumes::is_switched_off;
use crate::host::EngineHost;
use crate::state::WriteOperationState;
use crate::transfer::volume::failed_path_text;
use crate::types::{LinkDoubt, WriteOperationError};
use crate::wire_paths::{engine_app, os_key_under};

/// How many of a selection's items are asked "are you a folder?" at once.
const KIND_QUESTIONS_AT_ONCE: usize = 16;

/// How an operation reaches the folders it's about to remove.
pub(crate) enum WayIn {
    /// As it would have without this check: no share is involved, nothing in the selection is a
    /// folder, or there's no connection to ask over and the person agreed to go on.
    AsAsked,
    /// Over the share's direct connection, which now serves this volume id. Also where its server is
    /// too old to tell every link and the person agreed to go on.
    Direct {
        volume_id: VolumeId,
        volume: Arc<dyn Volume>,
    },
}

/// Whether `volume` could call a link a folder: a mount of the OS's, or a server whose listings
/// do. Any other shows its links, and [`way_into`] has nothing to ask there. Nor on a connection
/// that was switched off since: every call on it ends with that as the reason.
pub(crate) fn may_hide_links(volume: &dyn Volume) -> bool {
    !is_switched_off(volume) && (volume.local_path().is_some() || !volume.backend_kind().listings_mark_links())
}

/// Settles how an operation may go into the folders among `paths`, connecting to their share
/// directly where that's allowed and isn't up yet.
///
/// `accepted` is the person's "go on" to a share nobody can tell about.
///
/// # Errors
///
/// [`WriteOperationError::FoldersMayBeLinks`] where the direct connection is switched off, or
/// nobody can tell and `accepted` is `false`. Nothing was removed.
pub(crate) async fn way_into(
    host: &EngineHost,
    volume_id: &VolumeId,
    paths: &[AppPathBuf],
    accepted: bool,
) -> Result<WayIn, WriteOperationError> {
    way_among(host, volume_id, paths, accepted, FoldersGo::Whole).await
}

/// [`way_into`] for folders an operation takes only some items from, by path (a synchronize).
///
/// # Errors
///
/// As [`way_into`].
pub(crate) async fn way_into_parts_of(
    host: &EngineHost,
    volume_id: &VolumeId,
    paths: &[AppPathBuf],
    accepted: bool,
) -> Result<WayIn, WriteOperationError> {
    way_among(host, volume_id, paths, accepted, FoldersGo::InPart).await
}

async fn way_among(
    host: &EngineHost,
    volume_id: &VolumeId,
    paths: &[AppPathBuf],
    accepted: bool,
    go: FoldersGo,
) -> Result<WayIn, WriteOperationError> {
    let volumes = host.volumes();
    let Some(OnShare {
        share,
        by_its_name,
        label,
    }) = one_share(host, volume_id, paths).await?
    else {
        return Ok(WayIn::AsAsked);
    };
    // Where a link on this computer leads to the share, only the volume that was asked reads `paths`.
    let reads = if by_its_name { &share } else { volume_id };
    let Some(volume) = volumes.get(reads).or_else(|| volumes.get(volume_id)) else {
        return Ok(WayIn::AsAsked);
    };
    // The folder in doubt, why, and the direct connection where there is one all the same.
    let mut twin = None;
    let doubt = if volume.backend_kind().listings_mark_links() {
        // The OS's mount. A selection of files holds no folder to go into, so nothing is dialed.
        let Some(folder) = first_folder(&volume, paths).await else {
            return Ok(WayIn::AsAsked);
        };
        match volumes.connect_share(&share).await {
            Err(why) => Some((folder, why, None)),
            Ok(()) => match volumes.get(&share).filter(|_| by_its_name) {
                Some(direct) if !direct.backend_kind().listings_mark_links() => {
                    match tells(host, &share, &direct, paths, go).await {
                        Ok(()) => {
                            return Ok(WayIn::Direct {
                                volume_id: share,
                                volume: direct,
                            });
                        }
                        Err(told) => {
                            let folder = told.folder_among(paths).unwrap_or(folder);
                            twin = told.same_as;
                            Some((folder, told.why, Some(direct)))
                        }
                    }
                }
                // Handed back to the mount since: the answer went with the connection. Or it
                // can't read `paths` as they're spelled.
                _ => Some((folder, LinkDoubt::NotReachable, None)),
            },
        }
    } else {
        match tells(host, &share, &volume, paths, go).await {
            Ok(()) => None,
            Err(told) => {
                let folder = match told.folder_among(paths) {
                    Some(folder) => Some(folder),
                    None => first_folder(&volume, paths).await,
                };
                twin = told.same_as;
                folder.map(|folder| (folder, told.why, Some(Arc::clone(&volume))))
            }
        }
    };
    match doubt {
        Some((folder, why, _)) if why.is_switched_off() || !accepted => Err(WriteOperationError::FoldersMayBeLinks {
            path: failed_path_text(folder),
            share: label.unwrap_or_else(|| volumes.get(&share).unwrap_or(volume).name().to_string()),
            volume_id: share,
            why,
            same_as: twin,
        }),
        Some((_, why, direct)) => {
            log::info!(
                target: "share_links",
                "nobody can tell links from folders on share={:?}; the person chose to go on",
                cmdr_fs::log_private::LogPrivate::volume(share.as_str())
            );
            Ok(match direct.filter(|_| why.is_the_servers_word()) {
                // A server that can't tell every link gives most of them away, through the mount none.
                Some(volume) => WayIn::Direct {
                    volume_id: share,
                    volume,
                },
                None => WayIn::AsAsked,
            })
        }
        None => Ok(WayIn::Direct {
            volume_id: share,
            volume,
        }),
    }
}

/// `sources` as their share's own volume names them, with its id, where a link on this computer
/// leads onto a share (`~/nas -> /Volumes/photos`): only then can they go over its direct
/// connection. `None` where they already are, or sit on no share.
pub(crate) async fn by_the_shares_name(
    host: &EngineHost,
    volume_id: &VolumeId,
    sources: &[AppPathBuf],
) -> Option<(VolumeId, Vec<AppPathBuf>)> {
    let on_a_share = |source: &AppPathBuf| host.volumes().share_at(volume_id, source).is_some();
    if sources.first().is_none_or(on_a_share) {
        return None;
    }
    let homes = homes_by_link(host, volume_id, folders_of(sources)).await;
    let share = homes.first()?.share.clone()?;
    host.volumes().get(&share)?;
    let renamed = sources.iter().map(|source| {
        let home = homes.iter().find(|home| Some(&*home.folder) == source.parent())?;
        let under = cmdr_fs::app_path::ListedFolder::new(home.real.as_deref()?);
        (home.share.as_ref() == Some(&share))
            .then(|| under.join(source.file_name()?).ok())
            .flatten()
    });
    Some((share.clone(), renamed.collect::<Option<_>>()?))
}

/// The share `folder` sits on or is the top of, by its own name or through a link on this computer.
pub(crate) async fn share_of(host: &EngineHost, volume_id: &VolumeId, folder: &AppPath) -> Option<VolumeId> {
    if let Some(share) = host.volumes().share_at(volume_id, folder) {
        return Some(share);
    }
    let homes = homes_by_link(host, volume_id, vec![folder.to_owned()]).await;
    homes.into_iter().find_map(|home| home.share)
}

/// For an operation already set to read `paths` through the disk, right before it does: what it
/// takes must still be what its start settled on. A file picked back then may be a link by now.
///
/// # Errors
///
/// As [`way_into`] and [`refuse_links_given_away`], and for a folder that needs the direct
/// connection the operation didn't start on: starting again gets it.
pub(crate) async fn still_as_asked(
    state: &Arc<WriteOperationState>,
    volume_id: &VolumeId,
    paths: &[AppPathBuf],
    accepted: bool,
) -> Result<(), WriteOperationError> {
    let host = state.scope().host();
    match way_into(host, volume_id, paths, accepted).await? {
        WayIn::AsAsked => match host.volumes().get(volume_id) {
            Some(volume) => refuse_picked_links(state, volume_id, &*volume, paths).await,
            None => Ok(()),
        },
        WayIn::Direct { volume_id, volume } => Err(WriteOperationError::FoldersMayBeLinks {
            path: paths.first().map(|path| failed_path_text(path)).unwrap_or_default(),
            share: volume.name().to_string(),
            volume_id,
            why: LinkDoubt::NotReachable,
            same_as: None,
        }),
    }
}

/// [`still_as_asked`] for a local operation, on the blocking thread it runs on.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn still_as_asked_on_disk(
    state: &Arc<WriteOperationState>,
    sources: &[std::path::PathBuf],
) -> Result<(), WriteOperationError> {
    let host = state.scope().host();
    let local = root_volume_id_ref();
    let sources: Vec<AppPathBuf> = sources.iter().filter_map(|source| engine_app(source).ok()).collect();
    // A local disk costs one `statfs` per folder, and no trip to the runtime.
    if !may_sit_on_a_share(host, &sources) {
        return Ok(());
    }
    host.runtime()
        .block_on(still_as_asked(state, local, &sources, state.accepts_hidden_links()))
}

/// Whether any of `paths`, local ones, could sit on a network share: a mount Cmdr knows, or any
/// other that isn't a known local disk. Blocks, for as long as a share that left holds a `statfs`.
#[cfg(not(target_family = "wasm"))]
fn may_sit_on_a_share(host: &EngineHost, paths: &[AppPathBuf]) -> bool {
    let known = |path: &AppPathBuf| host.volumes().share_at(&root_volume_id(), path).is_some();
    let mounted = |folder: &AppPathBuf| {
        crate::wire_paths::os_key(folder).is_some_and(|at| cmdr_fs::dir_read::hidden_loops::may_hide_links(&at))
    };
    paths.first().is_some_and(known) || folders_of(paths).iter().any(mounted)
}

/// Why the server doesn't settle which of the picked items are links.
struct Untold {
    why: LinkDoubt,
    /// The picked folder that's the same as another, by its place, for [`LinkDoubt::SameFolder`].
    picked: Option<usize>,
    /// That other one's name.
    same_as: Option<String>,
}

impl Untold {
    fn folder_among<'p>(&self, paths: &'p [AppPathBuf]) -> Option<&'p AppPath> {
        self.picked.and_then(|index| paths.get(index)).map(|path| &**path)
    }
}

impl From<LinkDoubt> for Untold {
    fn from(why: LinkDoubt) -> Self {
        Self {
            why,
            picked: None,
            same_as: None,
        }
    }
}

/// Whether the server behind `share`'s direct connection says which of `paths` are links, and
/// which of the folders in them.
async fn tells(
    host: &EngineHost,
    share: &VolumeId,
    volume: &Arc<dyn Volume>,
    paths: &[AppPathBuf],
    go: FoldersGo,
) -> Result<(), Untold> {
    let asked = async {
        Ok(match volume.tells_links_apart().await? {
            true => volume.undecided_folder(paths, go).await?.map(|twins| Untold {
                why: LinkDoubt::SameFolder,
                picked: Some(twins.picked),
                same_as: Some(twins.beside),
            }),
            false => Some(LinkDoubt::ServerTooOld.into()),
        })
    };
    match asked.await {
        Ok(None) => Ok(()),
        Ok(Some(untold)) => Err(untold),
        // ❗ Switched off a moment ago, ❌ never "not reachable", which a person can go on from.
        Err(VolumeError::DirectConnectionOff(_)) => Err(match host.volumes().connect_share(share).await {
            Err(which) if which.is_switched_off() => which.into(),
            _ => LinkDoubt::SwitchedOffForShare.into(),
        }),
        Err(_) => Err(LinkDoubt::NotReachable.into()),
    }
}

/// Refuses `paths` while one of them is a link its mount gives away: whatever is done to it there
/// lands on what it leads to. Asked right before an operation acts on them through `volume`, one
/// small read per item and one item after the other. Free where `volume` is no local folder, and one
/// `statfs` per item off a share. A cancel ends the asking, and the operation stops at its own check.
///
/// ❗ A link the mount keeps to itself goes as ever: most servers never give one away.
///
/// # Errors
///
/// [`WriteOperationError::LinkOnMount`], naming the first one. Nothing was done to any of them.
pub(crate) async fn refuse_links_given_away(
    host: &EngineHost,
    volume_id: &VolumeId,
    volume: &dyn Volume,
    paths: &[AppPathBuf],
    cancelled: impl Fn() -> bool + Send + 'static,
) -> Result<(), WriteOperationError> {
    let Some(root) = volume.local_path() else {
        return Ok(());
    };
    let on_disk: Vec<_> = paths.iter().map(|path| os_key_under(&root, path)).collect();
    let link = host.runtime().spawn_blocking(move || {
        let mut asked = on_disk.iter().take_while(|_| !cancelled());
        asked.position(|at| {
            at.as_deref()
                .is_some_and(cmdr_fs::dir_read::hidden_loops::gives_away_a_link)
        })
    });
    match link.await.ok().flatten() {
        Some(index) => Err(link_on_mount(host, volume_id, volume, &paths[index]).await),
        None => Ok(()),
    }
}

/// Whether `volume` is a mount that gives `path` away as a link: for an item an operation reaches by
/// itself, below what the person picked. One small read, and nothing where `volume` is no local folder.
pub(crate) async fn is_given_away(runtime: &cmdr_fs::rt::Runtime, volume: &dyn Volume, path: &AppPath) -> bool {
    let Some(at) = volume.local_path().and_then(|root| os_key_under(&root, path)) else {
        return false;
    };
    let asked = runtime.spawn_blocking(move || cmdr_fs::dir_read::hidden_loops::gives_away_a_link(&at));
    asked.await.unwrap_or(false)
}

/// `error` with the share and the way out in it, where it's about a link that the mount serving
/// `volume` acts through: a direct connection may do better there. Any other error as it is.
pub(crate) async fn name_the_way_out(
    host: &EngineHost,
    volume_id: &VolumeId,
    volume: &dyn Volume,
    error: WriteOperationError,
) -> WriteOperationError {
    let WriteOperationError::LinkActsOnTarget { path } = &error else {
        return error;
    };
    match AppPathBuf::from_wire(path) {
        Ok(link) if volume.local_path().is_some() => link_on_mount(host, volume_id, volume, &link).await,
        _ => error,
    }
}

/// [`refuse_links_given_away`] for what a running operation is about to act on.
pub(crate) async fn refuse_picked_links(
    state: &Arc<WriteOperationState>,
    volume_id: &VolumeId,
    volume: &dyn Volume,
    paths: &[AppPathBuf],
) -> Result<(), WriteOperationError> {
    let asking_for = Arc::clone(state);
    let cancelled = move || asking_for.intent().is_cancelled();
    refuse_links_given_away(state.scope().host(), volume_id, volume, paths, cancelled).await
}

/// [`refuse_links_given_away`] for a local operation's own paths, on the blocking thread it runs on.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn refuse_links_given_away_on_disk<'p>(
    state: &Arc<WriteOperationState>,
    paths: impl IntoIterator<Item = &'p Path>,
) -> Result<(), WriteOperationError> {
    let link = paths
        .into_iter()
        .take_while(|_| !state.intent().is_cancelled())
        .find(|path| cmdr_fs::dir_read::hidden_loops::gives_away_a_link(path));
    let Some(app) = link.and_then(|link| engine_app(link).ok()) else {
        return Ok(());
    };
    let host = state.scope().host();
    let local = root_volume_id_ref();
    let Some(volume) = host.volumes().get(local) else {
        return Ok(());
    };
    Err(host.runtime().block_on(link_on_mount(host, local, &*volume, &app)))
}

/// [`name_the_way_out`] for a local operation, on the blocking thread it runs on.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn name_the_way_out_on_disk(
    state: &Arc<WriteOperationState>,
    error: WriteOperationError,
) -> WriteOperationError {
    if !matches!(error, WriteOperationError::LinkActsOnTarget { .. }) {
        return error;
    }
    let host = state.scope().host();
    let local = root_volume_id_ref();
    match host.volumes().get(local) {
        Some(volume) => host.runtime().block_on(name_the_way_out(host, local, &*volume, error)),
        None => error,
    }
}

/// The refusal for `link`, with what keeps its share off the direct connection. Connecting is tried
/// where the switches allow it, so another try may find it up.
async fn link_on_mount(
    host: &EngineHost,
    volume_id: &VolumeId,
    volume: &dyn Volume,
    link: &AppPath,
) -> WriteOperationError {
    let volumes = host.volumes();
    let on = one_share(host, volume_id, &[link.to_owned()]).await.ok().flatten();
    let (share, label) = on.map_or_else(|| (volume_id.clone(), None), |on| (on.share, on.label));
    let label = label.or_else(|| volumes.get(&share).map(|volume| volume.name().to_string()));
    let why = volumes.connect_share(&share).await.err();
    WriteOperationError::LinkOnMount {
        path: failed_path_text(link),
        share: label.unwrap_or_else(|| volume.name().to_string()),
        volume_id: share,
        why: why.unwrap_or(LinkDoubt::NotReachable),
    }
}

/// The share a selection sits on.
struct OnShare {
    share: VolumeId,
    /// The paths name it by its own mount, so its volume reads them. `false` where a link on this
    /// computer leads there, or no volume serves the share yet.
    by_its_name: bool,
    /// What the mount calls the share, where no volume serves it.
    label: Option<String>,
}

/// The share all of `paths` sit on, `None` when none of them sits on one.
///
/// # Errors
///
/// [`WriteOperationError::SourcesSpanVolumes`] for a selection that reaches onto a share from
/// somewhere else: it can't run over that share's connection.
async fn one_share(
    host: &EngineHost,
    volume_id: &VolumeId,
    paths: &[AppPathBuf],
) -> Result<Option<OnShare>, WriteOperationError> {
    let mut found: Option<Option<VolumeId>> = None;
    let mut last_parent = None;
    for path in paths {
        // One folder's items sit on one volume, so each folder is asked about once in a row.
        let parent = path.parent();
        if found.is_some() && last_parent == parent {
            continue;
        }
        last_parent = parent;
        let share = host.volumes().share_at(volume_id, path);
        if *found.get_or_insert_with(|| share.clone()) != share {
            return Err(WriteOperationError::SourcesSpanVolumes {
                path: failed_path_text(path),
            });
        }
    }
    if let Some(share) = found.flatten() {
        return Ok(Some(OnShare {
            share,
            by_its_name: true,
            label: None,
        }));
    }
    let homes = homes_by_link(host, volume_id, folders_of(paths)).await;
    let Some(share) = homes.iter().find_map(|home| home.share.clone()) else {
        return Ok(None);
    };
    match homes.iter().find(|home| home.share.as_ref() != Some(&share)) {
        Some(elsewhere) => Err(WriteOperationError::SourcesSpanVolumes {
            path: failed_path_text(&elsewhere.folder),
        }),
        None => Ok(Some(OnShare {
            share,
            by_its_name: false,
            label: homes.into_iter().find_map(|home| home.label),
        })),
    }
}

/// Where a folder that no share is known at really is.
struct Home {
    folder: AppPathBuf,
    /// `folder` with every link on the way resolved, on a mount that isn't a local disk.
    real: Option<AppPathBuf>,
    share: Option<VolumeId>,
    /// The share's name, where no volume serves it.
    label: Option<String>,
}

/// The folders holding `paths`, each once.
fn folders_of(paths: &[AppPathBuf]) -> Vec<AppPathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut folders: Vec<AppPathBuf> = Vec::new();
    for folder in paths.iter().filter_map(|path| path.parent()) {
        if folders.last().is_none_or(|last| **last != *folder) && seen.insert(folder.to_owned()) {
            folders.push(folder.to_owned());
        }
    }
    folders
}

/// Where each of `folders` really is, on a local volume: a link on this computer can lead onto a
/// share, and a share can be mounted that no volume serves yet. One `statfs` per folder, and
/// nothing more on a local disk. Empty for any other volume.
async fn homes_by_link(host: &EngineHost, volume_id: &VolumeId, folders: Vec<AppPathBuf>) -> Vec<Home> {
    let volumes = host.volumes();
    let Some(root) = volumes.get(volume_id).and_then(|volume| volume.local_path()) else {
        return Vec::new();
    };
    let on_disk: Vec<_> = folders.iter().map(|folder| os_key_under(&root, folder)).collect();
    // On the blocking pool: a share that left can hold either call for long.
    let real = host
        .runtime()
        .spawn_blocking(move || {
            on_disk
                .into_iter()
                .map(|at| at.and_then(real_place))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
    folders
        .into_iter()
        .zip(real.into_iter().chain(std::iter::repeat(None)))
        .map(|(folder, real)| {
            let known = real
                .as_ref()
                .and_then(|real| volumes.share_at(root_volume_id_ref(), real));
            let (share, label) = match (known, &real) {
                (Some(known), _) => (Some(known), None),
                (None, Some(real)) => volumes.mounted_share_at(real).unzip(),
                (None, None) => (None, None),
            };
            Home {
                folder,
                real,
                share,
                label,
            }
        })
        .collect()
}

#[cfg(not(target_family = "wasm"))]
fn real_place(folder: std::path::PathBuf) -> Option<AppPathBuf> {
    if !cmdr_fs::dir_read::hidden_loops::may_hide_links(&folder) {
        return None;
    }
    crate::wire_paths::os_reported(&cmdr_fs::disk::canonicalize(folder).ok()?)
}

#[cfg(target_family = "wasm")]
fn real_place(_folder: std::path::PathBuf) -> Option<AppPathBuf> {
    None
}

/// The first of `paths` that is a folder, or won't say. One that's gone isn't.
async fn first_folder<'p>(volume: &Arc<dyn Volume>, paths: &'p [AppPathBuf]) -> Option<&'p AppPath> {
    for some in paths.chunks(KIND_QUESTIONS_AT_ONCE) {
        let kinds = futures_util::future::join_all(some.iter().map(|path| volume.entry_kind(path))).await;
        for (path, kind) in some.iter().zip(kinds) {
            match kind {
                Ok(EntryKind::File | EntryKind::Symlink) | Err(VolumeError::NotFound(_)) => {}
                Ok(EntryKind::Directory) | Err(_) => return Some(path),
            }
        }
    }
    None
}

/// How a landing on the local engine's paths takes down the folder it replaces. Decided before
/// the folder is set aside, so a refusal leaves it where it is.
#[cfg(not(target_family = "wasm"))]
pub(crate) enum FolderRemoval {
    /// Through the disk: it shows its links, or the person agreed to go on without knowing.
    OnDisk,
    /// Over the share's direct connection, which takes a link as a link.
    Direct {
        volume: Arc<dyn Volume>,
        runtime: cmdr_fs::rt::Runtime,
    },
}

#[cfg(not(target_family = "wasm"))]
impl FolderRemoval {
    /// How `folder` may go, when it is one: a file or a link needs no question. Called on the
    /// blocking thread a local operation runs on.
    ///
    /// # Errors
    ///
    /// As [`way_into`]. The folder is still in place.
    pub(crate) fn of(state: &Arc<WriteOperationState>, folder: &Path) -> Result<Self, WriteOperationError> {
        if !cmdr_fs::dir_read::shows_a_folder(folder) {
            return Ok(Self::OnDisk);
        }
        let host = state.scope().host();
        let Ok(app) = engine_app(folder) else {
            return Ok(Self::OnDisk);
        };
        let local = root_volume_id_ref();
        if !may_sit_on_a_share(host, std::slice::from_ref(&app)) {
            return Ok(Self::OnDisk);
        }
        let runtime = host.runtime();
        let accepted = state.accepts_hidden_links();
        match runtime.block_on(way_into(host, local, std::slice::from_ref(&app), accepted))? {
            WayIn::AsAsked => Ok(Self::OnDisk),
            WayIn::Direct { volume, .. } => Ok(Self::Direct { volume, runtime }),
        }
    }

    /// How the folders below `source` and `dest`, about to merge, are told from links.
    ///
    /// # Errors
    ///
    /// As [`Self::of`], and [`WriteOperationError::DestinationExists`] where the server calls either
    /// of the two a link: a link never merges, and starting again asks what to do with it.
    pub(crate) fn for_a_merge(
        state: &Arc<WriteOperationState>,
        source: &Path,
        dest: &Path,
    ) -> Result<Self, WriteOperationError> {
        let told = Self::of(state, source)?;
        for end in [source, dest] {
            let is_folder = told.is_folder(end).map_err(|error| {
                crate::error_classification::classify_io_error(&error, crate::wire_paths::engine_text(end))
            })?;
            if !is_folder {
                return Err(WriteOperationError::DestinationExists {
                    path: crate::wire_paths::engine_text(dest),
                });
            }
        }
        Ok(told)
    }

    /// Takes down the folder at `aside`, where the one this was decided for sits now.
    pub(crate) fn remove(&self, aside: &Path) -> std::io::Result<()> {
        match self {
            Self::OnDisk => cmdr_fs::dir_read::remove_dir_all(aside),
            Self::Direct { volume, runtime } => {
                let app = engine_app(aside).map_err(|_| std::io::ErrorKind::InvalidInput)?;
                runtime
                    .block_on(crate::transfer::volume::remove_replaced_tree(volume, &app))
                    .map_err(|e| std::io::Error::other(e.to_string()))
            }
        }
    }

    /// Whether the folder the disk shows at `path` is one, asking the server where it can say.
    ///
    /// # Errors
    ///
    /// What the server answered instead: ❌ never read as "a folder".
    pub(crate) fn is_folder(&self, path: &Path) -> std::io::Result<bool> {
        match self {
            Self::OnDisk => Ok(true),
            Self::Direct { volume, runtime } => {
                let app = engine_app(path).map_err(|_| std::io::ErrorKind::InvalidInput)?;
                runtime
                    .block_on(volume.entry_kind(&app))
                    .map(|kind| kind == EntryKind::Directory)
                    .map_err(|e| std::io::Error::other(e.to_string()))
            }
        }
    }
}

/// Takes down the folder at `aside`, set aside by an operation that's done with it, and leaves
/// what a link below it leads to.
///
/// # Errors
///
/// What the disk or the server answered, or why Cmdr can't tell: the folder stays then.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn remove_folder_set_aside(state: &Arc<WriteOperationState>, aside: &Path) -> std::io::Result<()> {
    FolderRemoval::of(state, aside)
        .map_err(|refusal| std::io::Error::other(format!("{refusal:?}")))
        .and_then(|removal| removal.remove(aside))
}

/// The browser's build has no mounted shares.
#[cfg(target_family = "wasm")]
pub(crate) fn remove_folder_set_aside(
    _state: &Arc<WriteOperationState>,
    aside: &std::path::Path,
) -> std::io::Result<()> {
    cmdr_fs::dir_read::remove_dir_all(aside)
}

impl crate::Operations {
    /// Whether the folders among `paths` may be links to other folders nobody can see, for a
    /// dialog to say before it asks its question. Connects to the share directly where that's
    /// allowed and isn't up yet. `None` when the operation may start as asked.
    ///
    /// The start asks again, so an answer that's out of date by then costs nothing.
    pub async fn hidden_links_guard(&self, volume_id: &VolumeId, paths: &[AppPathBuf]) -> Option<WriteOperationError> {
        way_into(self.host(), volume_id, paths, false).await.err()
    }
}

#[cfg(test)]
#[path = "share_links_tests.rs"]
mod tests;

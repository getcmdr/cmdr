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
//! ❗ "Couldn't ask" is never "it's a folder". `DETAILS.md` § "Links a share hides".

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic as _};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use crate::host::EngineHost;
use crate::state::WriteOperationState;
use crate::transfer::volume::failed_path_text;
use crate::types::{LinkDoubt, WriteOperationError};
use crate::wire_paths::engine_app;

/// How many of a selection's items are asked "are you a folder?" at once.
const KIND_QUESTIONS_AT_ONCE: usize = 16;

/// How an operation reaches the folders it's about to remove.
pub(crate) enum WayIn {
    /// As it would have without this check: no share is involved, nothing in the selection is a
    /// folder, or nobody can tell and the person agreed to go on.
    AsAsked,
    /// Over the share's direct connection, which now serves this volume id.
    Direct { volume_id: String, volume: Arc<dyn Volume> },
}

impl WayIn {
    /// The volume id to run on, given the one the caller was asked for.
    pub(crate) fn volume_id_or(self, asked: String) -> String {
        match self {
            Self::AsAsked => asked,
            Self::Direct { volume_id, .. } => volume_id,
        }
    }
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
    volume_id: &str,
    paths: &[AppPathBuf],
    accepted: bool,
) -> Result<WayIn, WriteOperationError> {
    let volumes = host.volumes();
    let Some(share) = one_share(host, volume_id, paths)? else {
        return Ok(WayIn::AsAsked);
    };
    let Some(volume) = volumes.get(&share) else {
        return Ok(WayIn::AsAsked);
    };
    let doubt = if volume.backend_kind().listings_mark_links() {
        // The OS's mount. A selection of files holds no link to go into, so nothing is dialed.
        let Some(folder) = first_folder(&volume, paths).await else {
            return Ok(WayIn::AsAsked);
        };
        match volumes.connect_share(&share).await {
            Err(why) => Some((folder, why)),
            Ok(()) => match volumes.get(&share) {
                Some(direct) if !direct.backend_kind().listings_mark_links() => match tells(&direct).await {
                    Ok(()) => {
                        return Ok(WayIn::Direct {
                            volume_id: share,
                            volume: direct,
                        });
                    }
                    Err(why) => Some((folder, why)),
                },
                // Handed back to the mount since: the answer went with the connection.
                _ => Some((folder, LinkDoubt::NotReachable)),
            },
        }
    } else {
        match tells(&volume).await {
            Ok(()) => None,
            Err(why) => first_folder(&volume, paths).await.map(|folder| (folder, why)),
        }
    };
    match doubt {
        Some((folder, why)) if why.is_switched_off() || !accepted => Err(WriteOperationError::FoldersMayBeLinks {
            path: failed_path_text(folder),
            share: volume.name().to_string(),
            volume_id: share,
            why,
        }),
        Some(_) => {
            log::info!(
                target: "share_links",
                "nobody can tell links from folders on share={:?}; the person chose to go on",
                cmdr_fs::log_private::LogPrivate::volume(&share)
            );
            Ok(WayIn::AsAsked)
        }
        None => Ok(WayIn::Direct {
            volume_id: share,
            volume,
        }),
    }
}

/// For an operation already set to read `paths` through the disk, right before it does: what it
/// takes must still be what its start settled on. A file picked back then may be a link by now.
///
/// # Errors
///
/// As [`way_into`], and for a folder that needs the direct connection the operation didn't start
/// on: starting again gets it.
pub(crate) async fn still_as_asked(
    host: &EngineHost,
    volume_id: &str,
    paths: &[AppPathBuf],
    accepted: bool,
) -> Result<(), WriteOperationError> {
    match way_into(host, volume_id, paths, accepted).await? {
        WayIn::AsAsked => Ok(()),
        WayIn::Direct { volume_id, volume } => Err(WriteOperationError::FoldersMayBeLinks {
            path: paths.first().map(|path| failed_path_text(path)).unwrap_or_default(),
            share: volume.name().to_string(),
            volume_id,
            why: LinkDoubt::NotReachable,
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
    let local = cmdr_fs::volume::DEFAULT_VOLUME_ID;
    let sources: Vec<AppPathBuf> = sources.iter().filter_map(|source| engine_app(source).ok()).collect();
    // From memory, so a local disk costs no trip to the runtime.
    if one_share(host, local, &sources)?.is_none() {
        return Ok(());
    }
    host.runtime()
        .block_on(still_as_asked(host, local, &sources, state.accepts_hidden_links()))
}

/// Whether the server behind a direct connection says which folders are links.
async fn tells(volume: &Arc<dyn Volume>) -> Result<(), LinkDoubt> {
    match volume.tells_links_apart().await {
        Ok(true) => Ok(()),
        Ok(false) => Err(LinkDoubt::ServerTooOld),
        Err(_) => Err(LinkDoubt::NotReachable),
    }
}

/// The share all of `paths` sit on, `None` when none of them sits on one.
///
/// # Errors
///
/// [`WriteOperationError::SourcesSpanVolumes`] for a selection that reaches onto a share from
/// somewhere else: it can't run over that share's connection.
fn one_share(host: &EngineHost, volume_id: &str, paths: &[AppPathBuf]) -> Result<Option<String>, WriteOperationError> {
    let volumes = host.volumes();
    let mut found: Option<(Option<&AppPath>, Option<String>)> = None;
    for path in paths {
        let parent = path.parent();
        if let Some((asked, share)) = &found {
            // One folder's items sit on one volume, so each folder is asked about once in a row.
            if *asked == parent {
                continue;
            }
            if volumes.share_at(volume_id, path) != *share {
                return Err(WriteOperationError::SourcesSpanVolumes {
                    path: failed_path_text(path),
                });
            }
        } else {
            let share = volumes.share_at(volume_id, path);
            found = Some((parent, share));
        }
    }
    Ok(found.and_then(|(_, share)| share))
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
        if !crate::validation::is_real_directory(folder) {
            return Ok(Self::OnDisk);
        }
        let host = state.scope().host();
        let Ok(app) = engine_app(folder) else {
            return Ok(Self::OnDisk);
        };
        let local = cmdr_fs::volume::DEFAULT_VOLUME_ID;
        // From memory, so a folder on a local disk costs no trip to the runtime.
        if host.volumes().share_at(local, &app).is_none() {
            return Ok(Self::OnDisk);
        }
        let runtime = host.runtime();
        let accepted = state.accepts_hidden_links();
        match runtime.block_on(way_into(host, local, std::slice::from_ref(&app), accepted))? {
            WayIn::AsAsked => Ok(Self::OnDisk),
            WayIn::Direct { volume, .. } => Ok(Self::Direct { volume, runtime }),
        }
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

impl crate::Operations {
    /// Whether the folders among `paths` may be links to other folders nobody can see, for a
    /// dialog to say before it asks its question. Connects to the share directly where that's
    /// allowed and isn't up yet. `None` when the operation may start as asked.
    ///
    /// The start asks again, so an answer that's out of date by then costs nothing.
    pub async fn hidden_links_guard(&self, volume_id: &str, paths: &[AppPathBuf]) -> Option<WriteOperationError> {
        way_into(self.host(), volume_id, paths, false).await.err()
    }
}

#[cfg(test)]
#[path = "share_links_tests.rs"]
mod tests;

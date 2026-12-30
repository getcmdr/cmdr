//! Tauri commands that ask about a path before anything lists or writes it:
//! the platform's name and path limits, which names a folder's filesystem takes, and
//! whether a path exists on its volume.

use std::path::PathBuf;

use tokio::time::Duration;

use crate::volume_registry::get_volume_manager;
use cmdr_fs::deadline::{Deadline, SESSION_IO_TIMEOUT, TimedOut, blocking_with_timeout, timeout_detached_typed};
use cmdr_fs::numbered_names::numbered_file_names;
use cmdr_fs::validation::{HOST_NAME_LIMIT, HOST_PATH_LIMIT, LengthLimit, NameRules};
use cmdr_fs::volume::{Presence, VolumeId, root_volume_id_ref};
use cmdr_operations::held_in_another_spelling;

use super::expand_tilde;

const PATH_EXISTS_TIMEOUT: Duration = Duration::from_secs(2);

/// The host's own limits, each in its unit, for a path typed before any
/// destination answers (`cmdr_fs::validation::HOST_NAME_LIMIT`, `HOST_PATH_LIMIT`).
/// A folder's own limits come with its rules (`get_name_rules`).
#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PathLimits {
    pub name: LengthLimit,
    pub path: LengthLimit,
}

#[tauri::command]
#[specta::specta]
pub fn get_path_limits() -> PathLimits {
    PathLimits {
        name: HOST_NAME_LIMIT,
        path: HOST_PATH_LIMIT,
    }
}

/// The user's home folder as an app path (`/Users/test_user_1`, `C:/Users/test_user_1`), no
/// trailing `/`, or `None` when the OS names none. What the frontend expands a typed or pane
/// `~` against; the OS's own `C:\Users\…` is no app path there (#1292).
#[tauri::command]
#[specta::specta]
pub fn get_home_folder() -> Option<String> {
    cmdr_fs::tilde::home_folder()
}

/// Which names the filesystem holding `dir` on `volume_id` takes
/// (`cmdr_operations::Operations::naming_in_folder`), for the rename editor's and the
/// New folder dialog's keystroke checks (asked once per editor), and the transfer
/// dialog's destination (asked as the typed path settles). The create, rename, or
/// transfer itself meets the destination's refusals again, so a slow answer (2 s, a
/// hung mount's `statfs`) or an engine that isn't up yet reads as `POSIX` and costs
/// only early feedback. A transfer dialog's path is volume-relative on a mounted
/// drive, so it's anchored on its volume first (`resolve_dest_path`, idempotent for
/// a path already under the root).
#[tauri::command]
#[specta::specta]
pub async fn get_name_rules(volume_id: Option<String>, dir: String) -> NameRules {
    let Ok(engine) = crate::operations_host::operations() else {
        return NameRules::POSIX;
    };
    let volume_id = volume_id.map_or_else(|| crate::volumes::local_volume_id_for_path(&dir), VolumeId::from_wire);
    let dir = destination_folder(&volume_id, &dir).await;
    let engine = engine.clone();
    // The engine probes a local folder at its native spelling (`to_native`).
    blocking_with_timeout(NAME_RULES_TIMEOUT, NameRules::POSIX, move || {
        engine.naming_in_folder(&volume_id, dir.as_deref()).0
    })
    .await
}

const NAME_RULES_TIMEOUT: Duration = Duration::from_secs(2);

/// A destination a dialog shows as `dir` on `volume_id`, anchored on its volume's root like the
/// transfer's own (`resolve_dest_path`), the boot volume's too: on Windows its root is `C:/`, and
/// the dialog's `/Users/x` is `C:/Users/x` there. `None` for text that names no folder.
async fn destination_folder(volume_id: &VolumeId, dir: &str) -> Option<cmdr_fs::app_path::AppPathBuf> {
    match get_volume_manager().get(volume_id) {
        // A local volume's folder, anchored on its root; a `..` in typed text resolves on the
        // volume, as the transfer's own destination does (`wire_path::destination`).
        Some(volume) if volume.local_path().is_some() => match cmdr_operations::resolve_dest_path(&volume, dir) {
            Ok(anchored) => Some(anchored),
            Err(_) => crate::commands::wire_path::destination(&volume, dir).await.ok(),
        },
        _ if volume_id == root_volume_id_ref() => crate::commands::wire_path::read_on_volume(&expand_tilde(dir)).ok(),
        // A volume serving its own I/O answers by its backend, whatever the folder.
        _ => crate::commands::wire_path::read_on_volume(dir).ok(),
    }
}

/// The name of one scanned item whose extra data (Windows' alternate data streams) won't go along to
/// `dir` on `volume_id`, for the transfer dialog's line before anything is
/// copied or moved (`cmdr_operations::Operations::find_stream_left_behind`). `None` when nothing
/// would stay behind, and whenever nobody can say. Only Windows ever finds one.
///
/// No deadline: it may open every item of the finished scan `preview_id`, and it stops by itself
/// once that scan goes, taken by the transfer or dropped with its dialog.
#[tauri::command]
#[specta::specta]
pub async fn find_stream_left_behind(preview_id: String, volume_id: String, dir: String) -> Option<String> {
    let volume_id = VolumeId::from_wire(volume_id);
    let engine = crate::operations_host::operations().ok()?.clone();
    let dir = destination_folder(&volume_id, &dir).await?;
    tokio::task::spawn_blocking(move || engine.find_stream_left_behind(&preview_id, &volume_id, &dir))
        .await
        .ok()
        .flatten()
}

/// Returns `TimedOut<bool>` so the frontend can distinguish a real "doesn't exist"
/// from "we couldn't tell" (timeout, an SMB volume in `Disconnected` state, or a
/// listed device nobody has dialed, like an ADB phone before its pane connects). Without this
/// distinction, the directory-eviction poll in `FilePane.svelte` evicts users from a
/// network folder on any transient connection blip.
#[tauri::command]
#[specta::specta]
pub async fn path_exists(volume_id: Option<String>, path: String) -> TimedOut<bool> {
    let volume_id = volume_id.map(VolumeId::from_wire);
    exists_on_volume(volume_id, path, Spelling::Exact, None).await
}

/// [`path_exists`] for a write's DESTINATION, asked by the transfer and compress
/// dialogs: a name the volume holds in another Unicode spelling counts as there
/// (`cmdr_operations::held_in_another_spelling`), because the write that follows
/// lands on that entry or refuses it. So copy/move don't promise to create a
/// folder they'll merge into, and compress warns before it overwrites.
///
/// Costs one listing of the parent, only after the exact probe missed a non-ASCII
/// name on a volume that matches names byte for byte. A listing that fails reads
/// as "couldn't tell", ❌ never "not there".
///
/// On a mounted share or a USB stick it also counts a name the folder lists while no
/// lookup finds it: the write refuses that one (`cmdr_local::TwinNames`).
#[tauri::command]
#[specta::specta]
pub async fn destination_exists(volume_id: Option<String>, path: String) -> TimedOut<bool> {
    let volume_id = volume_id.map(VolumeId::from_wire);
    exists_on_volume(volume_id, path, Spelling::AnyForm, None).await
}

/// How many numbered names [`free_archive_path`] asks about before it gives up.
const FREE_NAME_ATTEMPTS: usize = 100;

/// `path`, the archive the Compress dialog suggests, or the same name numbered (`w (1).zip`)
/// when it's taken, in the write engine's own numbering ([`numbered_file_names`]). `None` when nothing
/// can be said, so the dialog keeps its suggestion and warns as it does for a typed name: a
/// probe that couldn't tell (a hung mount, a server nobody connected), or no free name in the
/// first [`FREE_NAME_ATTEMPTS`].
///
/// Only a suggestion: it claims nothing, and an archive still being made isn't there yet.
/// Each candidate costs what [`destination_exists`] costs, all of them within one deadline.
#[tauri::command]
#[specta::specta]
pub async fn free_archive_path(volume_id: Option<String>, path: String) -> Option<String> {
    let volume_id = volume_id.map(VolumeId::from_wire);
    let deadline = Deadline::new(SESSION_IO_TIMEOUT);
    let (folder, leaf) = path.rsplit_once('/')?;
    let numbered = numbered_file_names(leaf).take(FREE_NAME_ATTEMPTS);
    for name in std::iter::once(leaf.to_string()).chain(numbered) {
        let candidate = format!("{folder}/{name}");
        let taken = exists_on_volume(volume_id.clone(), candidate.clone(), Spelling::AnyForm, Some(&deadline)).await;
        if taken.timed_out {
            return None;
        }
        if !taken.data {
            return Some(candidate);
        }
    }
    None
}

/// Whether a local `stat` error means "not there": only `ENOENT` and `ENOTDIR` do.
/// Anything else (EIO, ETIMEDOUT, EACCES, ENXIO from a struggling FUSE daemon or a
/// dying disk) says nothing about the path, so the caller answers "couldn't tell".
fn local_miss_is_definite(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

/// Existence on a volume `std::fs` can reach: `Err(())` is "couldn't tell".
///
/// ❗ Not `Volume::exists`, which folds every `stat` error into `false`: that's the
/// right answer for the copy/move conflict checks that call it, and the wrong one
/// here, where a `false` walks a pane off a slow FUSE mount (pCloud's `pcloudfs`,
/// cmdr-reports#4) as if the drive were gone. Same `symlink_metadata`, so a broken
/// symlink still counts as there.
async fn local_exists(path: PathBuf) -> Result<bool, ()> {
    match tokio::task::spawn_blocking(move || std::fs::symlink_metadata(path)).await {
        Ok(Ok(_)) => Ok(true),
        Ok(Err(e)) if local_miss_is_definite(&e) => Ok(false),
        _ => Err(()),
    }
}

/// Whether the folder holding `path`, which a lookup just missed, lists that name all the same:
/// `Err(())` is "couldn't tell".
async fn listed_out_of_reach(path: PathBuf) -> Result<bool, ()> {
    let asked = tokio::task::spawn_blocking(move || {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) else {
            return Ok(false);
        };
        cmdr_local::TwinNames::first_out_of_reach(folder, &[name], &[]).map(|found| found.is_some())
    });
    asked.await.map_err(|_| ())?.map_err(|_| ())
}

/// Which spellings of a path's name an existence check counts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// These bytes only. [`path_exists`]: a pane's remembered path and the
    /// directory-eviction poll ask about a path they then list, and a "yes" for a
    /// look-alike would send them to a path that misses.
    Exact,
    /// These bytes, or the name in another Unicode form. [`destination_exists`].
    AnyForm,
}

/// The volume serving a path probe's or the transfer box's text: routed through
/// the registry (`resolve`, so an archive-inner path reaches the archive) when
/// the text reads as an app path, else the volume registered under `volume_id`.
/// Text that doesn't read as one (a `..`, a relative path) has no typed anchor
/// either, so its probe answers "couldn't tell" whichever volume this names.
pub(crate) async fn box_volume(
    volume_id: &VolumeId,
    text: &str,
) -> Option<std::sync::Arc<dyn cmdr_fs::volume::Volume>> {
    match crate::commands::wire_path::read_on_volume(text) {
        Ok(path) => get_volume_manager().resolve(volume_id, &path).await.volume,
        Err(_) => get_volume_manager().get(volume_id),
    }
}

/// `within`: the deadline this probe shares with others, on top of its own budget.
async fn exists_on_volume(
    volume_id: Option<VolumeId>,
    path: String,
    spelling: Spelling,
    within: Option<&Deadline>,
) -> TimedOut<bool> {
    let at_most = |budget: Duration| within.map_or(budget, |deadline| budget.min(deadline.remaining()));
    let volume_id = volume_id.unwrap_or_else(|| crate::volumes::local_volume_id_for_path(&path));

    // For local volumes, expand tilde
    let expanded_path = if volume_id == *root_volume_id_ref() {
        expand_tilde(&path)
    } else {
        path
    };

    // Resolve so an archive-inner path checks existence inside the `.zip`.
    if let Some(volume) = box_volume(&volume_id, &expanded_path).await {
        // On a remote volume an immediate `Absent` may be the session
        // dying (`clone_session` returns `Err`) rather than the path actually missing.
        // Snapshot whether this volume HAS a session, so the answer can be re-checked
        // against it below.
        let has_session = volume.connection_state().is_some();
        // A live session waits out a busy server's stall (`deadline::io_budget`):
        // a "couldn't tell" here lands a volume switch on the share root and walks
        // a pane past a parent that's still there.
        let budget = at_most(cmdr_fs::deadline::io_budget(
            volume.connection_state(),
            PATH_EXISTS_TIMEOUT,
        ));

        // The transfer dialog asks about its VOLUME-RELATIVE destination box
        // (`/photos`), the panes about absolute paths. Anchoring folds both into
        // what the volume accepts; without it a share answers "doesn't exist"
        // for every subfolder, and the dialog promises to create one that's
        // already there.
        // Detached, so a deadline never abandons an MTP transaction mid-flight
        // (`crates/cmdr-fs/src/deadline/CLAUDE.md`). `Err(())` is "couldn't tell": the deadline,
        // a look-alike listing that failed, or a destination with no place on this volume.
        let probe = {
            let volume = std::sync::Arc::clone(&volume);
            let volume_id = volume_id.clone();
            async move {
                // The typed anchor drops a trailing `/`, and a `..` (only a person types one
                // into the box) resolves the way the write's will, inside this probe's budget,
                // its place asked of the volume serving it (`wire_path::probed_destination`).
                let (volume, target) =
                    crate::commands::wire_path::probed_destination(&volume_id, volume, &expanded_path)
                        .await
                        .map_err(|_| ())?;
                // The local `lstat` crosses to the native file; the look-alike check below is
                // the write engine's, over the volume path itself.
                let native = match volume.local_path() {
                    Some(_) => Some(target.to_native().map_err(|_| ())?),
                    None => None,
                };
                let exists = if let Some(native) = &native {
                    local_exists(native.clone()).await?
                } else {
                    // `presence`, ❌ never `exists`: a refusal (a share folder this
                    // account may not read) is "couldn't tell", and `exists` folds
                    // it into a "no" the pane reads as "deleted" (#1018).
                    match volume.presence(&target).await {
                        Presence::Present => true,
                        Presence::Absent => false,
                        Presence::Unknown => return Err(()),
                    }
                };
                if exists || spelling == Spelling::Exact {
                    return Ok(exists);
                }
                if held_in_another_spelling(volume.as_ref(), &target)
                    .await
                    .map_err(|_| ())?
                {
                    return Ok(true);
                }
                match native {
                    Some(native) => listed_out_of_reach(native).await,
                    None => Ok(false),
                }
            }
        };
        match timeout_detached_typed(budget, || (), |_| (), probe).await {
            Ok(exists) => {
                // The session dropped while we asked? Then the `false` we got back is
                // meaningless. Surface it as a timeout-equivalent so callers know.
                if !exists && has_session && !volume.connection_state().is_some_and(|s| s.is_live()) {
                    return TimedOut {
                        data: false,
                        timed_out: true,
                    };
                }
                TimedOut {
                    data: exists,
                    timed_out: false,
                }
            }
            Err(_) => TimedOut {
                data: false,
                timed_out: true,
            },
        }
    } else if crate::device_volumes::provider_for_volume_id(&volume_id)
        .await
        .is_some()
        || cmdr_network::server_places::place_root(crate::network_host::network().live.registry, &volume_id).is_some()
    {
        // A device its provider lists but nobody has dialed (an ADB phone before its
        // pane's connect lands, or after an eject), or a saved SFTP / WebDAV server
        // nobody has connected. Nothing has looked, so the honest answer is "couldn't
        // tell", ❌ never a `false` that every caller reads as "gone".
        TimedOut {
            data: false,
            timed_out: true,
        }
    } else {
        // Fallback for unknown volumes (shouldn't happen in practice): a path with no
        // native form isn't on this machine's disk, so it's not there.
        let Ok(path_buf) = crate::commands::wire_path::native(&expanded_path) else {
            return TimedOut {
                data: false,
                timed_out: false,
            };
        };
        let result = tokio::time::timeout(
            at_most(PATH_EXISTS_TIMEOUT),
            tokio::task::spawn_blocking(move || path_buf.exists()),
        )
        .await;
        match result {
            Ok(Ok(exists)) => TimedOut {
                data: exists,
                timed_out: false,
            },
            _ => TimedOut {
                data: false,
                timed_out: true,
            },
        }
    }
}

#[cfg(test)]
#[path = "destination_exists_test.rs"]
mod destination_exists_test;

#[cfg(test)]
#[path = "free_archive_path_test.rs"]
mod free_archive_path_test;

#[cfg(test)]
#[path = "path_exists_budget_test.rs"]
mod path_exists_budget_test;

#[cfg(test)]
#[path = "path_exists_errors_test.rs"]
mod path_exists_errors_test;

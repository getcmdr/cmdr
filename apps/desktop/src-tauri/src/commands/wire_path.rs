//! The command edge's door for a path the frontend sends. What only turns sent text into a path
//! is `crate::wire_path`, re-exported here; the readings that ask a volume are this file's own.
//!
//! - **A person-typed destination** (the transfer dialog's box) anchors on its volume's root
//!   ([`anchored`]), and a `..` in it is no sender bug: [`destination`] resolves it through the
//!   typed-path resolver on the volume doing the write, so the probes, the conflict scan, and
//!   the start ([`transfer_destination`]) all name the place `ls` names, and the engine never
//!   sees a `..`. Text with no `..` crosses as it always did.

use std::borrow::Cow;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, NotAnAppPath, PathFlavor};
use cmdr_fs::typed_destination::{self, TypedDestinationRefusal, resolve_destination};
use cmdr_fs::typed_path::TypedPathRefusal;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operations::{VolumeScanError, WriteOperationError};

use crate::file_system::volume::manager::get_volume_manager;
use crate::go_to_path::AppHost;
pub(crate) use crate::wire_path::{
    WirePathRefused, app_path, has_dot_dot_name, local, native, on_volume, pre_check_path, pre_check_paths,
    read_on_volume, refused, start_path, start_paths,
};

/// Whether a ROUTE serves the wire path `text` (inside an archive, a repo's `.git` trees, a
/// snapshot), asked of its app path. Text that's no app path, or holds a `..`, routes nowhere:
/// no route serves a place no app path names.
pub(crate) fn routes_over_its_parent(text: &str) -> bool {
    matches!(app_path(text), Ok(Some(path)) if crate::file_system::volume::manager::app_path_routes_over_its_parent(&path))
}

/// A destination box's text (VOLUME-RELATIVE or absolute, typed by a person) anchored on the
/// volume rooted at `root`, through the typed `anchor_at_root`: `/photos` on a share is
/// `<root>/photos`, and on Windows the root volume's `C:/` takes a POSIX `/Users/x` as
/// `C:/Users/x`. A trailing `/` goes.
///
/// `None`, with no bug report, for text holding a `..`, text that names another volume, and
/// text that's no app path: a person typed it, and the typed-path resolver is what answers a
/// `..` ([`destination`], `crates/cmdr-fs/DETAILS.md` § "Typed `..`: the volume answers it").
pub(crate) fn anchored(root: &AppPath, text: &str) -> Option<AppPathBuf> {
    typed_destination::anchored(root, text, PathFlavor::HOST)
}

/// A write start's destination box text, already resolved ([`transfer_destination`]),
/// anchored on the volume rooted at `root` ([`anchored`]) as the start takes it. A `..`
/// left in it, or text on another volume, is refused as a sender bug: the resolve ran first.
pub(crate) fn start_destination(root: &AppPath, text: &str) -> Result<AppPathBuf, WirePathRefused> {
    anchored(root, text).ok_or_else(|| {
        let why = if has_dot_dot_name(text) {
            NotAnAppPath::DotName
        } else {
            NotAnAppPath::WrongFlavor
        };
        refused(text, why)
    })
}

/// Why a destination box's text names no place on its volume ([`destination`]).
#[derive(Debug)]
pub(crate) enum DestinationRefusal {
    /// No path on this volume: another volume's, or no app path at all.
    NoAnchor,
    /// The volume couldn't say what a `..` means there (a hung mount, a link loop).
    Unresolved(TypedPathRefusal),
    /// A `..` led off the volume: through a link to another disk, or above a share's root.
    OffVolume,
}

impl From<TypedDestinationRefusal> for DestinationRefusal {
    fn from(refusal: TypedDestinationRefusal) -> Self {
        match refusal {
            TypedDestinationRefusal::NoAnchor => Self::NoAnchor,
            TypedDestinationRefusal::Unresolved(why) => Self::Unresolved(why),
            TypedDestinationRefusal::OffVolume => Self::OffVolume,
        }
    }
}

impl DestinationRefusal {
    /// A transfer start's refusal of the box text `path`: a volume that didn't answer is
    /// the interrupted connection it was; anything else names no folder to write into.
    pub(crate) fn into_write_error(self, path: String) -> WriteOperationError {
        match self {
            Self::Unresolved(TypedPathRefusal::Unanswered(
                VolumeError::ConnectionTimeout(_)
                | VolumeError::NotConnected(_)
                | VolumeError::DeviceDisconnected(_)
                | VolumeError::DeviceSessionReset(_),
            )) => WriteOperationError::ConnectionInterrupted { path },
            _ => WriteOperationError::DestinationNotFound { path },
        }
    }

    /// The conflict scan's refusal of the box text `path`, in the volume's own vocabulary.
    pub(crate) fn into_scan_error(self, path: String) -> VolumeScanError {
        match self {
            Self::Unresolved(TypedPathRefusal::Unanswered(error)) => VolumeScanError::Volume { error },
            _ => VolumeScanError::Volume {
                error: VolumeError::NotFound(path),
            },
        }
    }
}

/// The destination box's text (person-typed, VOLUME-RELATIVE or absolute, a local `~`
/// already expanded by the caller) as the app path on `volume` a write lands on: text with
/// no `..` is [`anchored`], byte for byte as before. A `..` is the person's, so it's answered
/// the way `ls` would answer it, by the rule the browser demo shares
/// (`cmdr_fs::typed_destination`): the part before it anchors on the volume's root, and the
/// typed-path resolver asks THIS volume, the one doing the write, so `x/link/../dst` lands on
/// the link target's sibling and the probes, the scan, and the write all name that one place.
/// Bounded by the resolver's 2 s deadline.
///
/// `AppHost::on_volume`, ❌ not `AppHost::registry()`: the volume is already picked, and the
/// registry's longest-root pick ties between volumes sharing a root (every `InMemoryVolume`
/// sits at `/`) and would hand a mounted share's `..` to the share's volume when the write
/// goes through the boot volume's OS calls.
///
/// # Errors
///
/// [`DestinationRefusal`]: no anchor on this volume, a volume that couldn't answer a `..`,
/// or a `..` that led off the volume.
pub(crate) async fn destination(volume: &Arc<dyn Volume>, text: &str) -> Result<AppPathBuf, DestinationRefusal> {
    destination_over(volume.as_ref(), text, &AppHost::on_volume(Arc::clone(volume))).await
}

/// [`destination`] for a probe, with the volume that answers for the place it names: text with
/// no `..` keeps `volume` (the caller routed it already, `path_checks::box_volume`), and a
/// resolved `..` routes its place again, so `x/a.zip/sub/../y` is asked of the archive, as
/// `x/a.zip/y` typed plainly is. `volume_id` is `volume`'s registry id.
///
/// # Errors
///
/// [`DestinationRefusal`], as [`destination`].
pub(crate) async fn probed_destination(
    volume_id: &str,
    volume: Arc<dyn Volume>,
    text: &str,
) -> Result<(Arc<dyn Volume>, AppPathBuf), DestinationRefusal> {
    let target = destination(&volume, text).await?;
    if !has_dot_dot_name(text) {
        return Ok((volume, target));
    }
    let routed = get_volume_manager().resolve(volume_id, &target).await.volume;
    Ok((routed.unwrap_or(volume), target))
}

/// [`destination`] with each `..` answered by `host`.
async fn destination_over(volume: &dyn Volume, text: &str, host: &AppHost) -> Result<AppPathBuf, DestinationRefusal> {
    Ok(resolve_destination(volume.root(), text, host).await?)
}

/// The destination box text an engine start (or its conflict scan) takes on `volume_id`,
/// `..`-free: `None` when the text holds no `..` (the engine anchors it,
/// `cmdr_operations::resolve_dest_path`, as it always did) or names a volume nothing has
/// registered (the engine refuses that volume itself), else the place [`destination`]
/// resolves it to, spelled as the engine takes it.
///
/// # Errors
///
/// [`DestinationRefusal`].
pub(crate) async fn box_destination(volume_id: &str, text: &str) -> Result<Option<String>, DestinationRefusal> {
    if !has_dot_dot_name(text) {
        return Ok(None);
    }
    let Some(volume) = get_volume_manager().get(volume_id) else {
        return Ok(None);
    };
    // `~` expands for a local volume only, as `resolve_dest_path` expands it.
    let expanded = if volume.local_path().is_some() {
        Cow::Owned(cmdr_fs::tilde::expand_tilde(text))
    } else {
        Cow::Borrowed(text)
    };
    let path = destination(&volume, &expanded).await?;
    Ok(Some(path.wire().into_owned()))
}

/// [`box_destination`] for a write start: the text as sent, or the resolved place.
///
/// # Errors
///
/// [`DestinationRefusal::into_write_error`].
pub(crate) async fn transfer_destination(volume_id: &str, text: String) -> Result<String, WriteOperationError> {
    match box_destination(volume_id, &text).await {
        Ok(resolved) => Ok(resolved.unwrap_or(text)),
        Err(refusal) => Err(refusal.into_write_error(text)),
    }
}

#[cfg(test)]
#[path = "wire_path_test.rs"]
mod wire_path_test;

#[cfg(test)]
#[path = "wire_path_destination_test.rs"]
mod wire_path_destination_test;

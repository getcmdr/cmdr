//! Where a copy or move lands, resolved once for the routes: anchored on its volume,
//! then routed (a `.zip`, a snapshot) or the drive itself.

use std::borrow::Cow;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, Namer, NotAnAppPath, PathFlavor, PathKind};
use cmdr_fs::volume::AnchorRefusal;
use std::path::Path;

use cmdr_fs::volume::{RoutedKind, Volume};

use super::{dest_volume_missing, destination_takes_no_writes, host};
use crate::types::WriteOperationError;

/// Turns the destination a caller sent into the path the destination volume
/// accepts: home shortcut expanded (local only), then anchored at the volume's
/// root, as a typed app path.
///
/// The transfer dialog's destination box is VOLUME-RELATIVE (`/photos`) because
/// the volume is a separate dropdown next to it, while a pane sends the absolute
/// path it displays. `cmdr_fs::volume::anchor_at_root` folds both into the
/// absolute form by the app path's own arithmetic (❌ never `Path::join`, which on
/// Windows puts a `\` into a POSIX volume's path), and it's idempotent, so neither
/// caller has to know which one it holds.
/// Skipping it is what made a move into an SMB subfolder fail instantly
/// (ERR-XCP5Q): `SmbVolume` reads `/photos` as an absolute path outside its mount
/// and answers `NotFound` rather than guessing.
///
/// `~` expands for local volumes only, per the "never tilde-expand MTP/network
/// paths" rule: on a share, `~` is an ordinary folder name.
///
/// The text is app spelling, escapes live (the transfer dialog sends the prefill's own
/// address back), so the anchor reads it as the app's own spelling.
///
/// # Errors
///
/// [`AnchorRefusal`]: text naming a place on another volume (its own scheme, drive,
/// or UNC root), or holding a `..`, which the app resolves on its volume before a
/// start sends the box (`commands/wire_path.rs::transfer_destination`).
pub fn resolve_dest_path(dest_volume: &Arc<dyn Volume>, dest_path: &str) -> Result<AppPathBuf, AnchorRefusal> {
    resolve_dest_path_as(dest_volume, dest_path, PathFlavor::HOST)
}

/// [`resolve_dest_path`] reading native text as `flavor`'s host does, so the Windows
/// readings are testable on every OS.
pub(super) fn resolve_dest_path_as(
    dest_volume: &Arc<dyn Volume>,
    dest_path: &str,
    flavor: PathFlavor,
) -> Result<AppPathBuf, AnchorRefusal> {
    let expanded: Cow<'_, str> = if dest_volume.local_path().is_some() {
        Cow::Owned(cmdr_fs::tilde::expand_tilde(dest_path))
    } else {
        Cow::Borrowed(dest_path)
    };
    let root = dest_volume.root();
    // A local volume's destination the OS spells as a drive or UNC path (`C:\x\dst`, from an
    // agent or a suite; Windows only, as no POSIX reading yields one) is outside text a
    // machine handed over (`from_external_text`: `\` separates too). Off the volume it's
    // still that place, as `Path::join`'s absolute-wins took it (a suite's `/`-rooted local
    // volume on Windows).
    let native = if dest_volume.local_path().is_some() {
        AppPathBuf::from_external_text(&expanded, flavor, Namer::HOST)
            .ok()
            .filter(|path| matches!(path.kind(), PathKind::Drive | PathKind::Unc))
    } else {
        None
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "own-spelling round trip: `anchor_at_root` reads its text as the app's own spelling (`from_wire`), so it gets `native`'s"
    )]
    let typed = match native {
        Some(native) => match cmdr_fs::volume::anchor_at_root(root, native.as_str()) {
            Err(AnchorRefusal::OffVolume) => Ok(native),
            // A POSIX root hung the drive path under itself as names (`/C:/x`): off it too.
            Ok(anchored) if anchored.kind() != native.kind() => Ok(native),
            anchored => anchored,
        },
        None => cmdr_fs::volume::anchor_at_root(root, &expanded),
    };
    match typed {
        // A root or text the typed anchor has no reading for (a volume rooted at a native
        // `C:\x` on Windows, which no backend but a suite's in-memory one is): the
        // `std::path` anchor's place, as it always was, under the root as the OS spelled it
        // (`native_root`). ❌ Never for a `..` or another volume's path: those refuse.
        Err(AnchorRefusal::NotAppPath(why))
            if why != NotAnAppPath::DotName && !expanded.split(['/', std::path::MAIN_SEPARATOR]).any(|n| n == "..") =>
        {
            let native_root = crate::wire_paths::native_root(root).ok_or(AnchorRefusal::NotAppPath(why))?;
            let anchored = cmdr_fs::volume::root_anchored(&native_root, Path::new(expanded.as_ref()));
            crate::wire_paths::engine_app(&anchored).map_err(AnchorRefusal::NotAppPath)
        }
        typed => typed,
    }
}

/// A destination the anchor refused, as a write start reports it: the place the
/// box named isn't one on this volume, as the app's own resolve words it
/// (`commands/wire_path.rs::DestinationRefusal::into_write_error`).
pub(super) fn no_such_destination(dest_path: &str) -> WriteOperationError {
    WriteOperationError::DestinationNotFound {
        path: dest_path.to_string(),
    }
}

/// A transfer's destination, resolved: the volume that serves it, the route it took
/// (`None` for the drive itself), and the path as the routes read it.
pub(crate) struct ResolvedDestination {
    pub(crate) volume: Arc<dyn Volume>,
    pub(crate) routed: Option<RoutedKind>,
    pub(crate) path: AppPathBuf,
}

/// The refusal for a destination in what may be a `kind` route's place, which the route couldn't
/// decide (its question failed or outran its deadline). It reads as the drive, but a write there
/// could put a real folder inside someone's repo, or files meant for an archive outside it, so it
/// refuses (`ResolvedVolume::unconfirmed`'s contract).
pub(super) fn destination_undecided(kind: RoutedKind, path: &AppPath) -> WriteOperationError {
    let path = crate::transfer::volume::failed_path_text(path);
    match kind {
        // The question went unanswered, and asking again is what helps: the connection is why.
        kind if kind.is_archive() => WriteOperationError::ConnectionInterrupted { path },
        // Worded for the place the person typed, with no device name: the drive underneath
        // is fine, so "your drive is read-only" would be wrong (the dialog says "that folder").
        _ => WriteOperationError::ReadOnlyDevice {
            path,
            device_name: None,
            side: crate::types::ReadOnlySide::Destination,
        },
    }
}

impl crate::Operations {
    /// A copy's or move's destination, anchored on its volume ([`resolve_dest_path`]) and
    /// then resolved: a `.zip`-crossing one routes to the managed archive-edit driver.
    /// Refuses a volume nothing registers, a route that takes no writes (a snapshot), and a
    /// place whose route couldn't be decided ([`destination_undecided`]).
    ///
    /// ❗ Anchored BEFORE the resolve: the transfer dialog's box is volume-relative, and a
    /// `.zip` boundary is confirmed by the place the path names, so `/z/box.zip` on a
    /// drive rooted at `C:/` (or a Mac volume at `/Volumes/USB`) confirmed nothing and a
    /// copy into the zip fell through to the local engine as `destination_not_a_folder`
    /// (#1369). On a root at `/` the two spellings coincide, which is why only Windows
    /// showed it.
    pub(crate) async fn resolve_destination(
        &self,
        dest_volume_id: &str,
        dest_path: String,
    ) -> Result<ResolvedDestination, WriteOperationError> {
        let volumes: &dyn host::OperationVolumes = self.host().volumes();
        let Some(drive) = volumes.get(dest_volume_id) else {
            return Err(dest_volume_missing(self.host(), dest_volume_id, &dest_path).await);
        };
        let path = resolve_dest_path(&drive, &dest_path).map_err(|_| no_such_destination(&dest_path))?;
        // A folder to land in: an archive inside an archive is entered, and refuses.
        let resolved = volumes.resolve_folder(dest_volume_id, &path).await;
        let Some(volume) = resolved.volume else {
            return Err(dest_volume_missing(self.host(), dest_volume_id, &path.wire()).await);
        };
        if resolved.routed.is_some_and(|kind| !kind.takes_writes()) {
            return Err(destination_takes_no_writes(&volume));
        }
        if let Some(kind) = resolved.unconfirmed {
            return Err(destination_undecided(kind, &path));
        }
        Ok(ResolvedDestination {
            volume,
            routed: resolved.routed,
            path,
        })
    }
}

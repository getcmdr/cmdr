//! What a successful mutation means for the listing cache.
//!
//! `Volume::notify_mutation` is fire-and-forget: after a create, delete, rename,
//! or `write_from_stream` lands, the backend tells the cache so the pane updates
//! without waiting for a watcher event (SMB and MTP watchers are lossy under
//! load). The trait's default is a no-op — `cmdr-fs` doesn't know this cache
//! exists — so each backend supplies the meaning. This module supplies it for
//! the backends whose paths are real `std::fs` paths.

use std::borrow::Cow;
use std::path::Path;

use super::reading::{LinkFollow, ListingDir, located, single_entry};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::host::listings::ListingHost;
use cmdr_fs::volume::{DirectoryChange, MutationEvent, VolumeId};

/// Patches the listing cache after a mutation on a LOCAL-FS-backed volume: stats
/// the affected entry through `std::fs` and turns it into the right
/// [`DirectoryChange`], which `listings` hands on (in Cmdr, to the composer:
/// index, badges, then panes).
///
/// This is what `Volume::notify_mutation` means for a backend whose paths are
/// real `std::fs` paths. It lives here rather than on the trait because
/// `cmdr-fs` knows nothing about the listing cache; a backend on a protocol that
/// can answer `get_metadata` faster than `std::fs` would (SMB, MTP) builds its
/// own entry and calls its `ListingHost::directory_changed` directly instead.
///
/// `parent_path` is a native path (on Windows either spelling, `C:\x` or the app path's
/// `C:/x`). The listing host hears of it by its app path: the one `located` reads it as, or on
/// macOS and Linux, where the OS path's text is the app path's, the path itself read through
/// `from_native` (a name that isn't Unicode text with its escape, the spelling its pane keys
/// on). A path `from_native` refuses (relative, a `..`) keys no listing, so that patch is
/// skipped and logged.
/// Fire-and-forget: a failed stat logs and drops the patch, because the mutation it follows
/// has already succeeded and a watcher event may still land.
pub fn patch_listing_after_local_mutation(
    listings: &dyn ListingHost,
    volume_id: &VolumeId,
    parent_path: &Path,
    mutation: MutationEvent,
) {
    let (os, app) = match located(parent_path) {
        Ok(found) => found,
        Err(e) => {
            log::warn!(
                "notify_mutation: no local path for {}: {e}",
                LogPrivate::path(parent_path)
            );
            return;
        }
    };
    let host_path = match &app {
        Some(app) => Cow::Borrowed(app.as_app_path()),
        None => match AppPathBuf::from_native(parent_path) {
            Ok(app) => Cow::Owned(app),
            Err(e) => {
                log::debug!(
                    "notify_mutation: {} isn't an app path, no pane patch: {e}",
                    LogPrivate::path(parent_path)
                );
                return;
            }
        },
    };
    patch_after_local_mutation(
        listings,
        volume_id,
        &host_path,
        &ListingDir::new(os, app.as_deref().map(Cow::Borrowed), LinkFollow::of(listings)),
        mutation,
    );
}

/// [`patch_listing_after_local_mutation`] for the folder `parent`, which the listing host
/// hears of as its app path `parent_path`.
pub(crate) fn patch_after_local_mutation(
    listings: &dyn ListingHost,
    volume_id: &VolumeId,
    parent_path: &AppPath,
    parent: &ListingDir<'_>,
    mutation: MutationEvent,
) {
    // One answer per mutation, never per entry.
    let follow = LinkFollow::of(listings);
    let restat = |name: &str| match parent.named_child(name) {
        Some((os, row)) => single_entry(&os, row, &follow).map_err(|e| {
            log::warn!("notify_mutation: couldn't stat {}: {}", LogPrivate::path(&os), e);
        }),
        None => {
            log::warn!(
                "notify_mutation: no local path for the name {} in {}",
                LogPrivate::name(name),
                LogPrivate::path(parent_path)
            );
            Err(())
        }
    };
    match mutation {
        MutationEvent::Created(ref name) | MutationEvent::Modified(ref name) => {
            if let Ok(entry) = restat(name) {
                let change = if matches!(mutation, MutationEvent::Created(_)) {
                    DirectoryChange::Added(entry)
                } else {
                    DirectoryChange::Modified(entry)
                };
                listings.directory_changed(volume_id, parent_path, change);
            }
        }
        MutationEvent::Deleted(name) => {
            listings.directory_changed(volume_id, parent_path, DirectoryChange::Removed(name));
        }
        MutationEvent::Renamed { from, to } => {
            if let Ok(entry) = restat(&to) {
                listings.directory_changed(
                    volume_id,
                    parent_path,
                    DirectoryChange::Renamed {
                        old_name: from,
                        new_entry: entry,
                    },
                );
            }
        }
    }
}

//! This app, acting as the listing engine's host.
//!
//! The mirror of `cmdr_listing::host`: that module declares everything
//! the listing engine needs from the application around it, and this is the
//! place that answers, once, at the top of `setup()`, by building the app's one
//! engine and handing it to `listing_host`, which everyone else asks. Each answer
//! is an adapter here or next to the subsystem that gives it.
//!
//! - events: [`events::TauriListingEvents`], the only place the engine's facts
//!   become wire events and the bookkeeping around them
//! - volumes: [`volumes::AppVolumes`] over the `VolumeManager`, mount adoption,
//!   and `unregistered_volumes`
//! - index: [`index::AppListingIndex`] over `index_host::index()`
//! - leases: [`leases::AppLeases`] over `priority::foreground`
//! - locale: [`locale::AppLocale`] over `intl::active_locale`
//! - mounts: [`mounts::AppMountTable`] over `getfsstat` / `/proc/mounts`
//! - runtime: the app's own tokio handle, so there's one thread pool
//! - overlays: the git portal's `.git/` rows (`file_system::git::overlay`), then
//!   the restic repo's `Browse snapshots` row (`file_system::restic::overlay`)
//! - observers, in this order: the change watch (`file_system::watcher`), git
//!   arming (`file_system::git::arming`), the restic snapshot watch
//!   (`file_system::restic::snapshot_watch`), then index sizes
//!   (`listing_index_sizes`)
//!
//! The other direction lives here too: [`backends::AppListings`] answers a
//! storage backend's `cmdr_fs` `ListingHost` questions from the engine, and
//! [`tell_before_panes`] is who hears of a changed directory before the panes do.
//! [`share_roots`] is a share's folder shown at two of its roots.

#[cfg(test)]
mod adapters_test;
pub(crate) mod backends;
pub(crate) mod events;
mod index;
mod leases;
mod locale;
mod mounts;
mod share_roots;
#[cfg(test)]
mod streaming_reaction_test;
mod tags;
pub(crate) mod volumes;

use cmdr_fs::app_path::AppPath;
use std::sync::Arc;

use cmdr_fs::volume::{DirectoryChange, VolumeId};

use tauri::AppHandle;

use cmdr_listing::host::{ListingEvents, ListingObserver};
use cmdr_listing::{Listings, ListingsBuilder};

use crate::listing_host::ChangeHooks;

/// Builds the app's listing engine, wired to this app: its events, its runtime,
/// its overlays, and its observers.
///
/// Call first thing in `setup()`, before anything can open a listing. An
/// adapter resolves the subsystem it answers from per call, never here: this
/// runs before `host_wiring::index::install`, and capturing `index()` now would win
/// its slot with an unconfigured index.
pub fn install(app: &AppHandle) {
    let listings = observers()
        .into_iter()
        .fold(
            builder(Arc::new(events::TauriListingEvents::new(app.clone())))
                // The app's own runtime, so a listing's background work shares one
                // thread pool with everything else, and a watcher's OS thread (no
                // reactor) can still start a refresh.
                .runtime(tauri::async_runtime::handle().inner().clone())
                // The portal's `.git/` landing rows. Everything below `.git/` is a
                // routed volume instead; this seam is what keeps the six rows out of
                // every walker.
                .overlay(crate::file_system::git::overlay::overlay())
                // The `Browse snapshots` row in a restic repo's listing. Everything
                // at and below it is a routed volume, same split as the portal's.
                .overlay(crate::file_system::restic::overlay::overlay()),
            ListingsBuilder::observer,
        )
        .build();
    crate::listing_host::install(listings, CHANGE_HOOKS);
}

/// The app's observers, in the order every listing open and close reaches them.
fn observers() -> [Arc<dyn ListingObserver>; 4] {
    [
        // FIRST: arms a listing's change watch on open and disarms it on close,
        // after the cache removal like every observer.
        crate::file_system::watcher::observer(),
        // Keeps a repo's `.git/*` watcher armed for as long as a pane shows one
        // of its virtual listings, so a lone `branches/` pane stays live.
        crate::file_system::git::arming::observer(),
        // Keeps a restic repo's `snapshots/` watched for as long as a pane shows
        // its `Browse snapshots` root, so a new backup appears there.
        crate::file_system::restic::snapshot_watch::observer(),
        // Routes the index's folder-size updates to the listings they touch.
        crate::listing_index_sizes::observer(),
    ]
}

/// An engine with the app's answers to its questions (which volume, what the
/// index knows, the foreground lease, the reading language, and the mount
/// table), reporting to `events`.
fn builder(events: Arc<dyn ListingEvents>) -> ListingsBuilder {
    Listings::builder(Arc::new(volumes::AppVolumes), events)
        .index(Arc::new(index::AppListingIndex))
        .leases(Arc::new(leases::AppLeases))
        .locale(Arc::new(locale::AppLocale))
        .mounts(Arc::new(mounts::AppMountTable))
        .tag_reader(Arc::new(tags::AppTags))
}

/// The engine the test binary shares, since nothing there calls [`install`]:
/// events dropped, the fallback runtime, every app answer (the tests list
/// through the real volume registry, index, lease, language, and mount table),
/// the git portal's and restic's overlays, and the change watch, git arming,
/// and restic snapshot watch observers, so a listing behaves in tests as it
/// does in the app. Index sizes stay out (its
/// worker needs an `AppHandle`); last comes the lifecycle probe the app's
/// ordering cells read (`listing_host/tests/support.rs`).
#[cfg(test)]
pub(crate) fn test_listings() -> (Listings, ChangeHooks) {
    let listings = builder(Arc::new(cmdr_listing::host::NoEvents))
        .overlay(crate::file_system::git::overlay::overlay())
        .overlay(crate::file_system::restic::overlay::overlay())
        .observer(crate::file_system::watcher::observer())
        .observer(crate::file_system::git::arming::observer())
        .observer(crate::file_system::restic::snapshot_watch::observer())
        .observer(crate::listing_host::tests::support::lifecycle_probe())
        .build();
    (listings, CHANGE_HOOKS)
}

/// An engine of a test's own with every app answer to its questions (the real
/// volume registry, index, lease, language, and mount table), reporting to
/// `events`: for a test that reads what the engine reported, which the shared
/// test engine drops. No observers, so nothing arms a watch.
#[cfg(test)]
pub(crate) fn engine_reporting_to(events: Arc<dyn ListingEvents>) -> Listings {
    builder(events).build()
}

/// The app's half of `listing_host::directory_changed`.
const CHANGE_HOOKS: ChangeHooks = ChangeHooks {
    before_panes: tell_before_panes,
    at_other_roots: share_roots::at_other_roots,
};

/// Everyone who hears of a changed directory before the panes do, in order: the
/// first half of `listing_host::directory_changed`, which tells the panes after.
///
/// 1. The drive index FIRST, before any pane work. The SMB watcher runs for the
///    WHOLE volume's lifetime, not just while a pane shows the share, so the
///    index must update even when no listing shows this path. And writing it
///    before the panes' enrich means the enrich (and the `DirsUpdated` the
///    writer emits) see the just-written sizes, not the pre-event ones. A no-op
///    for `root` and any non-indexed volume.
/// 2. The cloud badge, which caches per directory, so this is how it learns a
///    file it has an answer for moved on. One hash lookup, hit or miss.
/// 3. A restic repo's `Browse snapshots` panes, when the change is in that
///    repo's `snapshots/` (a direct SMB share's watcher reports a backup this
///    way). One hash lookup, and nothing at all while no such pane is open.
///
/// The coupling is one-directional: listing → indexer, never the reverse.
fn tell_before_panes(volume_id: &VolumeId, parent_path: &AppPath, change: &DirectoryChange) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    crate::index_host::index().apply_directory_change(volume_id, parent_path, change);

    // The badges cache local folders by their native path; a folder with none (a
    // scheme path) holds no badge.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(native) = parent_path.native_if_any() {
        crate::file_system::sync_status::invalidate_dir(&native);
    }

    crate::file_system::restic::snapshot_watch::directory_changed(volume_id, parent_path, change);
}

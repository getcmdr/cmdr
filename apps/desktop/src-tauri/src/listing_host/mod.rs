//! The app's one listing engine, and where every directory change enters.
//!
//! This is what everyone calls: [`listings`] hands out the engine, and
//! [`directory_changed`] tells every subsystem that keeps a copy of a directory, in
//! the one order they need. Who answers the engine's questions, who hears of a
//! change before the panes, and the launch step that builds the engine are
//! `host_wiring/listing/`, which knows the rest of the app so this module doesn't.

#[cfg(test)]
pub(crate) mod tests;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::sync::OnceLock;

use cmdr_fs::volume::{DirectoryChange, VolumeId};

use cmdr_listing::Listings;

/// What [`directory_changed`] asks of the rest of the app.
#[derive(Clone, Copy)]
pub(crate) struct ChangeHooks {
    /// Tells everyone who has to hear of a changed directory before the panes do.
    pub before_panes: fn(&VolumeId, &AppPath, &DirectoryChange),
    /// Every other spelling of the folder some pane shows, each with the change
    /// spelled there.
    pub at_other_roots: fn(&VolumeId, &AppPath, &DirectoryChange) -> Vec<(AppPathBuf, DirectoryChange)>,
}

/// The app's listing engine and what a changed directory asks of the app, once
/// [`install`] was handed them.
static INSTALLED: OnceLock<(Listings, ChangeHooks)> = OnceLock::new();

/// Keeps the engine `host_wiring::listing::install` built, the only caller, and
/// the app's half of [`directory_changed`].
pub(crate) fn install(listings: Listings, hooks: ChangeHooks) {
    if INSTALLED.set((listings, hooks)).is_err() {
        crate::log_error!(target: "listing", "the listing host was installed twice; keeping the first");
    }
    // Something read the engine before this ran and got a detached one: a
    // listing event before startup finished went nowhere.
    if early_reads::happened() {
        crate::log_error!(target: "listing", "the listing engine was read before install(); early events were dropped");
    }
}

/// What [`install`] was handed. In a test binary nothing installs, so the first
/// read builds the test engine (`host_wiring::listing::test_listings`) and keeps
/// it, quietly.
fn installed() -> Option<&'static (Listings, ChangeHooks)> {
    #[cfg(test)]
    {
        Some(INSTALLED.get_or_init(crate::host_wiring::listing::test_listings))
    }
    #[cfg(not(test))]
    {
        INSTALLED.get()
    }
}

/// The app's listing engine.
///
/// In a test binary that's the one test engine. In the app a read before
/// [`install`] is a bug that would leave every pane on "loading", so it's loud,
/// and it answers from a SEPARATE detached engine: the slot stays free for
/// [`install`], which then reports the early read.
pub(crate) fn listings() -> &'static Listings {
    match installed() {
        Some((listings, _)) => listings,
        None => early_reads::note(),
    }
}

/// A directory changed on a volume: tells every subsystem that keeps a copy of
/// it, in order. First whoever has to hear before the panes (the drive index, the
/// cloud badge, a restic repo's snapshot watch: `host_wiring::listing`, which says
/// why each comes where it does), then the panes (`Listings::directory_changed`), at
/// every spelling of the folder one of them shows (`host_wiring/listing/share_roots.rs`).
pub(crate) fn directory_changed(volume_id: &VolumeId, parent_path: &AppPath, change: DirectoryChange) {
    if let Some((_, hooks)) = installed() {
        (hooks.before_panes)(volume_id, parent_path, &change);
    }

    // Asked before the panes hear: a pane at another spelling of this folder.
    let elsewhere = match installed() {
        Some((_, hooks)) => (hooks.at_other_roots)(volume_id, parent_path, &change),
        None => Vec::new(),
    };
    listings().directory_changed(volume_id, parent_path, change);
    for (path, change) in elsewhere {
        listings().directory_changed(volume_id, &path, change);
    }
}

/// Every cached listing whose path `which` accepts, as `(volume id, path)`: what a
/// settings change that alters what a listing SHOWS asks before it re-reads them
/// ([`refresh_listings_where`]). Asks the listing cache, ❌ never a watcher registry:
/// a pane can show a folder nothing subscribed to.
pub(crate) fn listings_where(which: impl Fn(&AppPath) -> bool) -> Vec<(VolumeId, AppPathBuf)> {
    let listings = listings();
    listings
        .summaries()
        .into_iter()
        .filter_map(|entry| {
            listings
                .location(&entry.listing_id)
                .map(|(_, path)| (entry.volume_id, path))
        })
        .filter(|(_, path)| which(path))
        .collect()
}

/// Re-reads every cached listing whose path `which` accepts
/// ([`DirectoryChange::FullRefresh`] through the composer), so a setting that changes
/// what a listing shows (the `.git` portal, the names browsed as archives) lands in
/// the panes without a manual reload. Over-selecting costs a re-read and nothing more.
pub(crate) fn refresh_listings_where(which: impl Fn(&AppPath) -> bool) {
    for (volume_id, path) in listings_where(which) {
        directory_changed(&volume_id, &path, DirectoryChange::FullRefresh);
    }
}

#[cfg(not(test))]
mod early_reads {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    use cmdr_listing::Listings;

    static HAPPENED: AtomicBool = AtomicBool::new(false);
    static DETACHED: OnceLock<Listings> = OnceLock::new();

    pub(super) fn note() -> &'static Listings {
        if !HAPPENED.swap(true, Ordering::Relaxed) {
            crate::log_error!(target: "listing", "the listing engine was read before listing_host::install(); answering detached");
        }
        DETACHED.get_or_init(Listings::detached)
    }

    pub(super) fn happened() -> bool {
        HAPPENED.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod early_reads {
    use cmdr_listing::Listings;

    pub(super) fn note() -> &'static Listings {
        unreachable!("a test binary always has its engine")
    }

    pub(super) fn happened() -> bool {
        false
    }
}

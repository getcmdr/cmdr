//! What a favorite row tells the frontend about where it points, and what discovery learned about
//! it on the way. The types are `cmdr_fs::volume`'s (`favorite_target.rs`), beside the row that
//! carries them; here is how they get filled in.
//!
//! The listing builds a favorite row in two stages, because neither alone sees enough:
//!
//! 1. **Discovery** (each `discovery/platform/` arm's `get_favorites`) runs blocking under
//!    its own timeout and can look at the disk, but sees no servers and no devices. It stats a
//!    favorite's folder only where that can't hang ([`on_disk`]) and seeds the row's
//!    [`FavoriteTarget`](cmdr_fs::volume::FavoriteTarget) from the store ([`FavoriteTarget::discovered`](cmdr_fs::volume::FavoriteTarget::discovered)).
//! 2. **The reach pass** (`favorites::reach`) runs inside `volume_listing::complete`, sees every row
//!    (mounts, saved shares, server places, device storages) with its final connection state, and
//!    must never touch a disk. It decides the [`FavoriteReach`](cmdr_fs::volume::FavoriteReach).
//!
//! ❌ **Not `connection_state` on the favorite row.** A favorite is not a volume, and
//! `connection_state` is read by volume-shaped consumers (the switcher dot, the reconnect banner,
//! "answers now"). A favorite carrying `saved` would make each of them a question about a volume
//! that doesn't exist. The favorite's own vocabulary is [`FavoriteReach`](cmdr_fs::volume::FavoriteReach).

use std::path::Path;

use cmdr_fs::volume::OnDisk;

/// Whether discovery may stat a favorite's folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Probe {
    /// A local disk: stat it.
    Stat,
    /// The containing mount (from the mount-table snapshot) is a network one. A stat there can
    /// block for minutes on a dead share, and one dead share would cost the whole listing.
    NetworkMount,
    /// A TCC-protected folder while the Full Disk Access gate is pending: even `exists()` raises
    /// a system popup over the onboarding modal.
    #[cfg_attr(
        all(not(target_os = "macos"), not(test)),
        expect(dead_code, reason = "only macOS has TCC")
    )]
    TakenOnTrust,
}

/// What discovery learns about a favorite's folder, asking `exists` only where that can't hang.
///
/// A scheme path (`sftp://…`, `mtp://…`) is never stat'd: it isn't an OS path at all.
pub(crate) fn on_disk(path: &str, probe: Probe, exists: impl FnOnce(&Path) -> bool) -> OnDisk {
    // The stored app path's native folder: text with none (a server's, a phone's) is no OS path.
    let Some(path) = cmdr_fs::app_path::app_text::native_plain(path) else {
        return OnDisk::Unchecked;
    };
    match probe {
        Probe::NetworkMount => OnDisk::Unchecked,
        Probe::TakenOnTrust => OnDisk::Assumed,
        Probe::Stat if exists(&path) => OnDisk::Yes,
        Probe::Stat => OnDisk::No,
    }
}

#[cfg(test)]
#[path = "favorite_probe_tests.rs"]
mod tests;

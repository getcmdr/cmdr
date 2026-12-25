//! Archive routing for the [`VolumeManager`]: the half of
//! [`resolve`](VolumeManager::resolve) that sends a path crossing a `.zip`
//! boundary to a read-only, on-demand [`ArchiveVolume`], plus the LRU that caps
//! how many stay registered.
//!
//! The plain registry (hold volumes by ID) lives in the parent module,
//! the git-portal route in `git_routing.rs`, archives inside an archive in
//! `nested_archive_routing.rs`, and the dispatcher over them all in `routing.rs`. This
//! is one more inherent `impl VolumeManager` block
//! (a type's impl can span files within a crate), so every method stays at
//! `VolumeManager::…` regardless of which file it's in.

use super::VolumeManager;
use super::route_sources::sources;
use super::routing::ArchiveRoot;
use super::routing_disk::RoutingDisk;
use crate::ignore_poison::{IgnorePoison, RwLockIgnorePoison};
use cmdr_archive::{ArchiveConfirmer, ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic, RelativeAppPathBuf};
use cmdr_fs::archive_format::{
    ArchiveExtensions, archive_boundary_candidate_at_in, sfx_boundary_candidate_at_in, sniffed_format_for_name,
};
use cmdr_fs::volume::{ResolvedVolume, RoutedKind, Volume, VolumeId, VolumeRoute, WatchCoverage, routed_volume_id};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A confirmed archive boundary: the archive, the path inside it (empty for the
/// archive itself), the format it was confirmed as, and the registry id it
/// registers under.
struct ConfirmedArchive {
    zip_path: AppPathBuf,
    inner: RelativeAppPathBuf,
    format: ArchiveFormat,
    archive_id: VolumeId,
}

/// The file an `ArchiveVolume` reads, as the route confirmed it.
pub(super) struct ArchiveFile {
    pub(super) path: AppPathBuf,
    /// The format the confirm found: the name's for a built-in suffix, the bytes' for
    /// one the person added (`cmdr_fs::archive_format::NameVerdict::Added`). ❌ Never
    /// re-derived from the name at registration: an added name has no format there.
    pub(super) format: ArchiveFormat,
    /// Where a self-extracting RAR's archive starts inside its `.exe`; `None` for every ordinary archive.
    pub(super) sfx_offset: Option<u64>,
}

impl ArchiveFile {
    /// An ordinary archive confirmed as `format`, read from byte 0.
    pub(super) fn plain(path: AppPathBuf, format: ArchiveFormat) -> Self {
        Self {
            path,
            format,
            sfx_offset: None,
        }
    }
}

/// How writes into a confirmed archive go, by the format its route registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveWritability {
    /// A zip on the archive route: copy in, delete, rename, and new folders work.
    Writable,
    /// A document or app package on the archive route (`.docx`, or a zip whose
    /// extension the person added to the Docs & packs row): writable, with a
    /// document's guards (no `__MACOSX` sidecars, an EPUB's `mimetype` first).
    WritableDocument,
    /// An archive Cmdr browses read-only (tar, 7z, RAR, or one inside another
    /// archive or a snapshot).
    ReadOnly,
    /// No archive is routed there: a plain file, a folder, or a file whose bytes
    /// couldn't be read to tell (a cloud-only file, a read that failed). Enter opens it.
    NotAnArchive,
    /// The drive didn't answer inside the routing deadline (a hung OS mount): neither
    /// confirmed nor ruled out. A listing there shows the drive's own wait, with Try again.
    Undecided,
}

/// What the archive confirm answered for one path.
enum ArchiveConfirm {
    Confirmed(ConfirmedArchive),
    /// Not an archive here (no such file, a folder named like one, the magic
    /// doesn't match): the parent serves the path.
    NotAnArchive,
    /// The local disk didn't answer inside the routing deadline (a hung OS
    /// mount), or a connected parent's connection failed under the question, so
    /// it's neither confirmed nor ruled out.
    Undecided,
}

/// Max number of `ArchiveVolume`s kept registered at once. Browsing many zips
/// must not leak volumes + parents + index caches, so the archive LRU evicts the
/// least-recently-resolved archive past this cap. Eviction is harmless: the next
/// navigation re-resolves and re-registers lazily (`ArchiveVolume::new` is cheap;
/// the index re-parses on demand).
const ARCHIVE_LRU_CAP: usize = 16;

/// What an FSEvents watch on `backing_path`'s directory can observe, which is the
/// ceiling on what an archive's content watch can honestly report.
///
/// An archive on an OS-mounted share is watched by FSEvents like any other local
/// path, and FSEvents there is blind to other clients, so the archive inherits
/// [`WatchCoverage::ThisMachineOnly`]. A remote-BACKED archive (direct SMB / MTP
/// parent) never gets here: its watch can't arm at all.
///
/// One `statfs`, called once per archive registration.
fn watch_coverage_for_backing_file(backing_path: &AppPath) -> WatchCoverage {
    let on_network = backing_path
        .parent()
        .and_then(|folder| folder.to_native().ok())
        .is_some_and(|folder| cmdr_local::filesystem_kind::path_is_on_network_mount(&folder));
    if on_network {
        WatchCoverage::ThisMachineOnly
    } else {
        WatchCoverage::EveryWriter
    }
}

impl VolumeManager {
    /// The archive half of [`resolve`](Self::resolve): routes a path that
    /// crosses a `.zip` boundary to the read-only [`ArchiveVolume`] for that
    /// archive, registering it on demand.
    ///
    /// No archive-extension component → a plain [`get`](Self::get) with the path
    /// unchanged, and zero I/O (the pure candidate check gates everything below).
    /// A confirmed boundary (a path component that's a real archive FILE, magic-
    /// byte checked) → `register_if_absent` the archive under `archive-{hash(zip)}`,
    /// bump the LRU, and return `(archive_volume, path)`. The returned path is
    /// ALWAYS the input path — `ArchiveVolume` maps it to its inner namespace
    /// itself (see [`ResolvedVolume`]).
    ///
    /// Confirmation is parent-aware, which is why this is `async`: a local
    /// parent confirms with a `stat` and sniff on the blocking pool under the
    /// routing deadline (`routing_disk.rs`; a local parent can be an OS-mounted
    /// share), a remote one (direct SMB / MTP) through its own I/O. A local
    /// confirm that outruns the deadline answers [`ResolvedVolume::undecided`], and
    /// so does a remote one whose connection fails: reads go to the parent, a write
    /// refuses.
    pub(super) async fn resolve_archive(&self, volume_id: &str, path: &AppPath) -> ResolvedVolume {
        // Pure string pre-filter: no archive-extension component ⇒ zero I/O on
        // the hot listing path (neither disk nor network is touched here). One table
        // snapshot answers every name question this route asks.
        let confirmer = self.archive_confirmer();
        let direct = archive_boundary_candidate_at_in(confirmer.table(), path);
        if direct.is_none() && sfx_boundary_candidate_at_in(confirmer.table(), path).is_none() {
            return ResolvedVolume::passthrough_at(self.get_at(volume_id, path), path);
        }

        // The requested volume physically holds the `.zip`, so it's the archive's
        // parent (shared lane key, space info, and the remote byte source).
        let Some(parent) = self.get_at(volume_id, path) else {
            return ResolvedVolume::passthrough_at(None, path);
        };

        // A self-extracting RAR: an `.exe` the probe confirmed. Tried first when the `.exe`
        // is the leftmost archive-named component; an unconfirmed one routes nowhere.
        if let Some((exe, offset)) = self.confirm_sfx_on_parent(&parent, path).await.map(|c| (c.0, c.2)) {
            let archive_id = archive_volume_id_over(VolumeRoute::SelfExtractingArchive { offset }, &exe, |_| None);
            return self
                .register_archive(
                    archive_id,
                    volume_id,
                    parent,
                    ArchiveFile {
                        path: exe,
                        // A self-extracting RAR reads as a RAR (read-only), by the bytes after its stub.
                        format: ArchiveFormat::Rar,
                        sfx_offset: Some(offset),
                    },
                    path,
                    RoutedKind::Archive,
                )
                .unwrap_or_else(|| ResolvedVolume::passthrough_at(self.get_at(volume_id, path), path));
        }
        if direct.is_none() {
            return ResolvedVolume::passthrough_at(Some(parent), path);
        }

        let confirmed = match self.confirm_archive_on_parent(&confirmer, &parent, path).await {
            ArchiveConfirm::Confirmed(confirmed) => confirmed,
            ArchiveConfirm::NotAnArchive => return ResolvedVolume::passthrough_at(Some(parent), path),
            ArchiveConfirm::Undecided => return ResolvedVolume::undecided(Some(parent), path, RoutedKind::Archive),
        };
        let ConfirmedArchive {
            zip_path,
            archive_id,
            format,
            ..
        } = confirmed;
        self.register_archive(
            archive_id,
            volume_id,
            parent,
            ArchiveFile::plain(zip_path, format),
            path,
            RoutedKind::Archive,
        )
        .unwrap_or_else(|| ResolvedVolume::passthrough_at(self.get_at(volume_id, path), path))
    }

    /// The boundary confirm for `path` on `parent`, with the archive's registry
    /// id. A local parent asks the routing disk off the executor, under its
    /// deadline; a remote one confirms through its own I/O and keys its id on
    /// the path's text, since a `stat` of it here could reach through the OS
    /// mount a direct session exists to avoid.
    async fn confirm_archive_on_parent(
        &self,
        confirmer: &ArchiveConfirmer,
        parent: &Arc<dyn Volume>,
        path: &AppPath,
    ) -> ArchiveConfirm {
        if !parent.supports_local_fs_access() {
            let runtime = sources().volume_host().runtime();
            return match confirmer.confirm_on_parent(parent.as_ref(), path, &runtime).await {
                Ok(Some((zip_path, inner, format))) => ArchiveConfirm::Confirmed(ConfirmedArchive {
                    archive_id: archive_volume_id_over(VolumeRoute::Archive, &zip_path, |_| None),
                    zip_path,
                    inner,
                    format,
                }),
                Ok(None) => ArchiveConfirm::NotAnArchive,
                Err(fault) => {
                    log::debug!(
                        // The name log filters know this line by, from before the registry was its own module.
                        target: "cmdr_lib::file_system::volume::manager::archive_routing",
                        "archive routing: the parent couldn't say what's there: {fault:?}"
                    );
                    ArchiveConfirm::Undecided
                }
            };
        }
        let path = path.to_owned();
        let confirmer = confirmer.clone();
        match self
            .ask_routing_disk(move |disk| confirm_on_disk(disk, &confirmer, &path))
            .await
        {
            Some(Some(confirmed)) => ArchiveConfirm::Confirmed(confirmed),
            Some(None) => ArchiveConfirm::NotAnArchive,
            None => ArchiveConfirm::Undecided,
        }
    }

    /// An archive INSIDE a restic snapshot (#631): the first archive-named
    /// component below `view`'s root, confirmed and read THROUGH the view, as
    /// [`RoutedKind::ArchiveInSnapshot`]. `None` when there's no such component,
    /// when `path` is the archive itself and `archive_root` says that's a file,
    /// or when the view can't vouch for it (the repo is locked, the name is a
    /// folder, the magic doesn't match); the view then answers for the path.
    ///
    /// The confirm is the remote one: a snapshot's files are blobs in pack files,
    /// never something `std::fs` can stat. ❌ No `canonicalize` for the id either:
    /// the path isn't real, and on an OS-mounted share a stat of it is a network
    /// round trip that a wedged mount turns into minutes.
    pub(super) async fn resolve_archive_in_snapshot(
        &self,
        view_id: &str,
        view: Arc<dyn Volume>,
        path: &AppPath,
        archive_root: ArchiveRoot,
    ) -> Option<ResolvedVolume> {
        let confirmer = self.archive_confirmer();
        let (zip_path, inner) = archive_below(confirmer.table(), view.root(), path)?;
        if inner.is_empty() && archive_root == ArchiveRoot::File {
            return None;
        }
        let runtime = sources().volume_host().runtime();
        let format = confirmer.confirm_remote(view.as_ref(), &zip_path, &runtime).await?;
        let archive_id = archive_in_snapshot_volume_id(&view, &zip_path);
        self.register_archive(
            archive_id,
            view_id,
            view,
            ArchiveFile::plain(zip_path, format),
            path,
            RoutedKind::ArchiveInSnapshot,
        )
    }

    /// The archive half of [`resolve_local_only`](Self::resolve_local_only):
    /// confirms LOCAL boundaries only, because a remote confirm needs async I/O
    /// its caller can't do.
    ///
    /// It asks the routing disk inline: its one caller is a sync scan walker on
    /// its own thread, never the executor.
    pub(super) fn resolve_local_archive(&self, volume_id: &str, path: &AppPath) -> ResolvedVolume {
        let Some(ConfirmedArchive {
            zip_path,
            archive_id,
            format,
            ..
        }) = confirm_on_disk(self.routing_disk().as_ref(), &self.archive_confirmer(), path)
        else {
            return ResolvedVolume::passthrough_at(self.get_at(volume_id, path), path);
        };
        let Some(parent) = self.get_at(volume_id, path) else {
            return ResolvedVolume::passthrough_at(None, path);
        };
        self.register_archive(
            archive_id,
            volume_id,
            parent,
            ArchiveFile::plain(zip_path, format),
            path,
            RoutedKind::Archive,
        )
        .unwrap_or_else(|| ResolvedVolume::passthrough_at(self.get_at(volume_id, path), path))
    }

    /// Async, parent-aware sibling of the sync
    /// [`cmdr_archive::path_is_inside_archive`]: true when `path` points INSIDE a
    /// confirmed archive (a non-empty inner path), for BOTH local and remote
    /// (direct SMB / MTP) parents. The `.zip` file itself is a plain file → false.
    ///
    /// The write-routing seams (delete / rename / copy-out source) use this so a
    /// remote archive-inner write reaches the managed edit driver instead of
    /// falling through to a confusing parent-volume write. The sync free function
    /// is `std::fs`-only, so it silently returns false for `smb://` / `mtp://`
    /// paths — the bug this closes. Confirmation is [`resolve`](Self::resolve)'s.
    /// A local confirm that outruns the routing deadline answers false: the
    /// write then goes to the parent as a plain path, which can't land inside a
    /// real archive FILE (the parent refuses a child of a file).
    ///
    /// A path inside an archive INSIDE that one answers false: it's no edit of
    /// the outer archive, and its read-only route refuses the write
    /// ([`reaches_a_nested_archive`](Self::reaches_a_nested_archive)).
    pub async fn path_is_inside_archive(&self, volume_id: &str, path: &AppPath) -> bool {
        match self.confirm_boundary_on_parent(volume_id, path).await {
            Some((zip, inner)) if !inner.is_empty() => {
                !self
                    .reaches_a_nested_archive(volume_id, &zip, path, ArchiveRoot::File)
                    .await
            }
            _ => false,
        }
    }

    /// Async, parent-aware sibling of the sync
    /// [`cmdr_archive::path_crosses_archive_boundary`]: true when `path` crosses
    /// into a confirmed archive — the `.zip` file itself (empty inner) OR a path
    /// inside it.
    ///
    /// `create` uses this (not [`path_is_inside_archive`](Self::path_is_inside_archive)):
    /// a new entry's parent can BE the `.zip` file (creating at the archive root),
    /// which must still route to the managed edit driver.
    ///
    /// The `path` an entry is created IN is a folder entered, so an archive inside
    /// the outer one answers false here even as `path` itself: a new folder in it
    /// meets its read-only route.
    pub async fn path_crosses_archive_boundary(&self, volume_id: &str, path: &AppPath) -> bool {
        match self.confirm_boundary_on_parent(volume_id, path).await {
            Some((zip, _inner)) => {
                !self
                    .reaches_a_nested_archive(volume_id, &zip, path, ArchiveRoot::Folder)
                    .await
            }
            None => false,
        }
    }

    /// Shared confirm behind the two async boundary predicates above: the
    /// `(zip_path, inner_path)` split when `path` crosses into a CONFIRMED archive
    /// on `volume_id`'s volume, else `None` (not an archive path, or the volume
    /// isn't registered).
    async fn confirm_boundary_on_parent(
        &self,
        volume_id: &str,
        path: &AppPath,
    ) -> Option<(AppPathBuf, RelativeAppPathBuf)> {
        // The pure string check first, so a plain path never takes the registry lock.
        let confirmer = self.archive_confirmer();
        sfx_boundary_candidate_at_in(confirmer.table(), path)?;
        let parent = self.get_at(volume_id, path)?;
        if let Some((exe, inner, _offset)) = self.confirm_sfx_on_parent(&parent, path).await {
            return Some((exe, inner));
        }
        archive_boundary_candidate_at_in(confirmer.table(), path)?;
        match self.confirm_archive_on_parent(&confirmer, &parent, path).await {
            ArchiveConfirm::Confirmed(ConfirmedArchive { zip_path, inner, .. }) => Some((zip_path, inner)),
            ArchiveConfirm::NotAnArchive | ArchiveConfirm::Undecided => None,
        }
    }

    /// Registers (or reuses) the [`ArchiveVolume`] for a confirmed `.zip` under
    /// `archive_id`, bumps the LRU, and returns it resolved as `kind`. Shared by
    /// [`resolve`](Self::resolve) and [`resolve_local_only`](Self::resolve_local_only);
    /// the confirm step (the only local-vs-remote difference) happens before this.
    /// `None` when it was evicted before it could be read back, which only a
    /// pathologically small cap reaches, or when the archive's name no longer admits
    /// the format under the table in force; the caller picks the fallback.
    ///
    /// ❗ **Re-checked under the registration lock, against the table in force NOW**
    /// ([`registration_still_named`]), ❌ never the snapshot the confirm read: a
    /// confirm that started before the person removed (or moved) an extension must
    /// not land a route after `unregister_archives_no_longer_named` swept, which takes
    /// the same lock. An archive already registered under the id with ANOTHER format
    /// (a file replaced under its added name: a zip that became a 7z) is replaced, so
    /// writability and the format follow the bytes. So is one minted over a volume that has
    /// left the registry (a share that dropped and came back), which would read
    /// through the dead connection forever ([`still_serves`](Self::still_serves)).
    pub(super) fn register_archive(
        &self,
        archive_id: VolumeId,
        volume_id: &str,
        parent: Arc<dyn Volume>,
        file: ArchiveFile,
        path: &AppPath,
        kind: RoutedKind,
    ) -> Option<ResolvedVolume> {
        // The format is the confirm's, carried here by the caller: a built-in name's,
        // or the bytes' for a name the person added. ❌ No re-derivation from the
        // name, which for an added name has none (and a `Zip` guess would make any
        // such file writable).
        let ArchiveFile {
            path: zip_path,
            format,
            sfx_offset,
        } = file;
        let _registering = self.archive_registration.lock_ignore_poison();
        if !registration_still_named(&self.archive_extensions_now(), &zip_path, format) {
            return None;
        }
        if self
            .get(&archive_id)
            .is_some_and(|existing| !self.still_serves(&existing, format, &parent))
        {
            self.unregister(&archive_id);
        }
        let backing_path = zip_path.clone();
        let parent_is_local = parent.supports_local_fs_access();
        let mut volume = ArchiveVolume::new_at(parent, zip_path, format, sources().volume_host());
        if let Some(offset) = sfx_offset {
            volume = volume.with_sfx_offset(offset);
        }
        let archive = Arc::new(volume);
        // Only the resolve that actually registered starts the content watch, so
        // repeated resolves of an already-registered archive don't churn notify
        // watchers. The watch lives on the registered `ArchiveVolume` and stops
        // when the LRU evicts it (the volume's `Arc` drops). `volume_id` is the
        // parent drive id the listing cache keys on. Gated on there being panes: the
        // watch only refreshes frontend listings, so there's nothing to watch
        // before the frontend exists — and this keeps headless unit tests from
        // starting real OS watches (production sets the handle at startup, before
        // any archive is browsed). A non-local parent (direct SMB / MTP, a restic
        // snapshot) gets no watch at all: notify can't watch an `smb://` or a
        // snapshot path, so its `listing_watch_coverage` stays `None`, which keeps
        // pre-op rescans honest, and its coverage isn't even asked.
        //
        // The coverage ceiling is resolved HERE because the mount probe is
        // per-platform and app-side: the watch is an FSEvents watch on the
        // archive's parent directory, so an archive on an OS-mounted share can
        // only ever report this machine's writes. One `statfs` per archive
        // registration, and it and the arming run on the blocking pool, ❌ never
        // the caller's thread (an executor, under `resolve`): on a hung share
        // either can wait for minutes.
        //
        // The id is the registry's own key. A drive that left since the caller looked it up
        // has none, so no watch starts: the archive's coverage stays `None`, and nothing
        // trusts its listing unread.
        if self.register_if_absent(&archive_id, archive.clone())
            && parent_is_local
            && sources().panes_can_refresh()
            && let Some(volume_id) = self.registered_id(volume_id)
        {
            let watched = archive.clone();
            // Fire and forget: the watch lives on the volume, and a late arm
            // only means an edit in its first moments goes unheard.
            drop(tauri::async_runtime::spawn_blocking(move || {
                watched.start_content_watch(&volume_id, watch_coverage_for_backing_file(&backing_path));
            }));
        }
        self.touch_archive_lru(&archive_id);

        self.get(&archive_id).map(|volume| ResolvedVolume {
            volume: Some(volume),
            path: path.to_owned(),
            routed: Some(kind),
            unconfirmed: None,
        })
    }

    /// Whether an archive registered earlier can go on serving a route over `parent`: the
    /// bytes still say its format, and the volume it reads through is still here. A share
    /// that dropped and was mounted again is a new instance under the same id, and the old
    /// one stays disconnected for good.
    ///
    /// ❗ That volume needn't be `parent`. The registry id names the FILE, and one file is
    /// reachable through two live volumes (a zip in Dropbox or on a USB drive through that
    /// drive's id, and through `root`, which a paste asks). Minting it again on each change
    /// of asker would drop its password and parsed index every time. The one exception goes
    /// one way: an archive read through an OS mount moves to the share's direct connection,
    /// since the mount can hang.
    fn still_serves(&self, existing: &Arc<dyn Volume>, format: ArchiveFormat, parent: &Arc<dyn Volume>) -> bool {
        let Some(archive) = existing.as_any().downcast_ref::<ArchiveVolume>() else {
            return true;
        };
        if archive.format() != format {
            return false;
        }
        archive.reads_through(parent)
            || self.list_volumes_with_handles().iter().any(|(_, live)| {
                archive.reads_through(live) && (parent.supports_local_fs_access() || !live.supports_local_fs_access())
            })
    }

    /// Records `id` as the most-recently-resolved archive and unregisters the
    /// least-recently-resolved ones past [`ARCHIVE_LRU_CAP`] (each volume's
    /// `ArchiveIndexCache` drops with it). Eviction is lazy-safe: a later
    /// `resolve` re-registers. Unregisters OUTSIDE the LRU lock so the LRU and
    /// volumes locks are never held at once.
    fn touch_archive_lru(&self, id: &VolumeId) {
        let evicted = {
            let mut lru = self.archive_lru.lock_ignore_poison();
            super::routing::touch_routed_lru(&mut lru, id, ARCHIVE_LRU_CAP)
        };
        for old in evicted {
            self.unregister(&old);
        }
    }

    /// Unregisters every archive volume whose file NAME no longer admits its registered
    /// format (the person removed its extension in Settings, or moved it between the
    /// Archives and Docs & packs rows), so no route keeps serving it: the next listing
    /// of that path finds a plain file, or registers it afresh as what it is now. A
    /// self-extracting `.exe` stays (its name is the sniffed tier's, which no edit
    /// touches). Called after the table changes, before the panes re-list, under the
    /// registration lock ([`register_archive`](Self::register_archive)). Answers the
    /// roots it dropped, for the panes inside them. An archive nested inside a dropped
    /// one is left to the LRU: nothing resolves to it once its outer archive stops
    /// routing.
    pub(crate) fn unregister_archives_no_longer_named(&self) -> Vec<AppPathBuf> {
        let _registering = self.archive_registration.lock_ignore_poison();
        let table = self.archive_extensions_now();
        let ids: Vec<VolumeId> = self.archive_lru.lock_ignore_poison().iter().cloned().collect();
        let stale: Vec<(VolumeId, AppPathBuf)> = ids
            .into_iter()
            .filter_map(|id| {
                let volume = self.get(&id)?;
                let format = registered_format(&volume)?;
                let root = volume.root().to_owned();
                (!registration_still_named(&table, &root, format)).then_some((id, root))
            })
            .collect();
        if stale.is_empty() {
            return Vec::new();
        }
        self.archive_lru
            .lock_ignore_poison()
            .retain(|id| !stale.iter().any(|(gone, _)| gone == id));
        stale
            .into_iter()
            .map(|(id, root)| {
                self.unregister(&id);
                root
            })
            .collect()
    }

    /// The archive-name table this manager's routes read right now: a test's own, or
    /// the one in force.
    pub(super) fn archive_extensions_now(&self) -> Arc<ArchiveExtensions> {
        self.archive_extensions
            .read_ignore_poison()
            .clone()
            .unwrap_or_else(cmdr_fs::archive_format::archive_extensions)
    }

    /// The confirm a route asks: the table right now (one snapshot for the whole
    /// route) and this manager's memory of added names' formats.
    pub(crate) fn archive_confirmer(&self) -> ArchiveConfirmer {
        ArchiveConfirmer::new(self.archive_extensions_now(), Arc::clone(&self.added_formats))
    }

    /// A manager whose routes read `table` rather than the process-wide one: for a
    /// test, which must never edit the global (`docs/testing.md` § "Calling a
    /// walk-everything global mutator from a test").
    #[cfg(test)]
    pub(crate) fn with_archive_extensions(table: ArchiveExtensions) -> Self {
        let manager = Self::new();
        manager.set_archive_extensions_for_test(table);
        manager
    }

    /// Swaps this manager's own table, as a Settings edit swaps the global one.
    #[cfg(test)]
    pub(crate) fn set_archive_extensions_for_test(&self, table: ArchiveExtensions) {
        *self.archive_extensions.write_ignore_poison() = Some(Arc::new(table));
    }

    /// How writes into the archive at `path` on `volume_id` go, by the format its route
    /// registered: what the frontend asks for an archive whose name the person added,
    /// whose format only its bytes say (`archive_writability`). Resolves as a listing
    /// entering the archive would.
    pub(crate) async fn archive_writability(&self, volume_id: &str, path: &AppPath) -> ArchiveWritability {
        let table = self.archive_extensions_now();
        let Some((archive, _inner)) = sfx_boundary_candidate_at_in(&table, path) else {
            return ArchiveWritability::NotAnArchive;
        };
        let resolved = self.resolve_to_list(volume_id, &archive).await;
        if resolved.unconfirmed.is_some_and(RoutedKind::is_archive) {
            return ArchiveWritability::Undecided;
        }
        let format = resolved.volume.as_ref().and_then(registered_format);
        match (resolved.routed, format) {
            (Some(RoutedKind::Archive), Some(ArchiveFormat::Zip)) => ArchiveWritability::Writable,
            (Some(RoutedKind::Archive), Some(ArchiveFormat::Ooxml)) => ArchiveWritability::WritableDocument,
            (Some(kind), Some(_)) if kind.is_archive() => ArchiveWritability::ReadOnly,
            _ => ArchiveWritability::NotAnArchive,
        }
    }

    /// Drops the parsed index of the archive registered over `zip_path`, if any,
    /// so the next read sees an edit the app just committed. Nothing registered
    /// means nothing cached: the next resolve parses afresh anyway.
    ///
    /// The write engine names the zip through its host seam
    /// (`OperationVolumes::forget_archive_index`), as the OS spells it on a drive
    /// (`cmdr-operations`' `archive_edit/engine.rs::archive_app_path`).
    ///
    /// Checks both ids a zip can register under (a remote parent's keys on the
    /// path's text, a local one's on the canonical file), lexical first.
    pub fn forget_archive_index(&self, zip_path: &AppPath) {
        let lexical = archive_volume_id_over(VolumeRoute::Archive, zip_path, |_| None);
        let ids = std::iter::once(lexical).chain(std::iter::once_with(|| {
            let disk = self.routing_disk();
            archive_volume_id_over(VolumeRoute::Archive, zip_path, |native| disk.canonicalize(native))
        }));
        for id in ids {
            if let Some(volume) = self.get(&id)
                && let Some(archive) = volume.as_any().downcast_ref::<ArchiveVolume>()
            {
                archive.forget_parsed_index();
                return;
            }
        }
    }
}

/// The format the archive volume `volume` was registered with, when it is one.
fn registered_format(volume: &Arc<dyn Volume>) -> Option<ArchiveFormat> {
    volume
        .as_any()
        .downcast_ref::<ArchiveVolume>()
        .map(ArchiveVolume::format)
}

/// Whether a route over the archive at `root`, registered as `format`, still stands
/// under `table`: its name says archive and admits that format (a built-in name only
/// its own; an added one what its row allows, `NameVerdict::admits`), or it's a
/// self-extracting `.exe`, which no edit touches.
fn registration_still_named(table: &ArchiveExtensions, root: &AppPath, format: ArchiveFormat) -> bool {
    let Some(name) = root.file_name().and_then(AppName::native_text) else {
        return false;
    };
    sniffed_format_for_name(&name).is_some() || table.verdict(&name).is_some_and(|verdict| verdict.admits(format))
}

/// The local confirm and id for `path`, asked of `disk`: blocking, so the async
/// route asks it on the blocking pool.
fn confirm_on_disk(disk: &dyn RoutingDisk, confirmer: &ArchiveConfirmer, path: &AppPath) -> Option<ConfirmedArchive> {
    let (zip_path, inner, format) = disk.confirm_archive(confirmer, path)?;
    let archive_id = archive_volume_id_over(VolumeRoute::Archive, &zip_path, |native| disk.canonicalize(native));
    Some(ConfirmedArchive {
        zip_path,
        inner,
        format,
        archive_id,
    })
}

/// The registry id for the `ArchiveVolume` over `zip_path`:
/// `archive-{hash(native zip path)}`, spelled as `canonical` answers when it
/// can (a local parent's, so two spellings of the same file share one
/// registration), else as written. This id is backend-internal only — it never
/// enters frontend state, history, or persistence (the FE holds the parent drive
/// id for display), so a fixed-seed hash that's stable within a process is all
/// it needs.
///
/// An archive with no native file (a scheme path on a remote parent) hashes its
/// app text, the one spelling it has here.
///
/// A self-extracting `.exe` takes a [`VolumeRoute::SelfExtractingArchive`] and a
/// `canonical` that answers `None`: its route may do no disk I/O.
pub(super) fn archive_volume_id_over(
    route: VolumeRoute,
    zip_path: &AppPath,
    canonical: impl FnOnce(&Path) -> Option<PathBuf>,
) -> VolumeId {
    match zip_path.to_native() {
        Ok(native) => routed_volume_id(route, &canonical(&native).unwrap_or(native)),
        Err(_) => routed_volume_id(route, &zip_path.wire()),
    }
}

/// The first archive-named folder in `path` strictly below `view_root`, split
/// into the archive and the path inside it (empty for the archive itself): the
/// archive inside a restic snapshot, where an archive-named folder at or above
/// the view (outside the snapshot) isn't the one a listing is after.
pub(super) fn archive_below(
    table: &ArchiveExtensions,
    view_root: &AppPath,
    path: &AppPath,
) -> Option<(AppPathBuf, RelativeAppPathBuf)> {
    let path = path.to_canonical().ok()?;
    let mut ancestors: Vec<&AppPath> = std::iter::successors(Some(&*path), |ancestor| ancestor.parent()).collect();
    ancestors.reverse();
    let archive = ancestors.into_iter().find(|ancestor| {
        ancestor.starts_with(view_root)
            && *ancestor != view_root
            && ancestor
                .file_name()
                .and_then(AppName::native_text)
                .is_some_and(|name| table.names_archive(&name))
    })?;
    let inner = path.strip_prefix(archive)?.into_owned();
    Some((archive.to_owned(), inner))
}

/// The registry id for an archive inside a restic snapshot: the zip's path
/// hashed with the VIEW it reads through, by identity. A view is re-minted when
/// its parent is replaced (an SMB share reconnecting), and an archive keyed by
/// path alone would keep reading through the retired one. The address can't be
/// reused while this archive lives, since the archive holds its view.
fn archive_in_snapshot_volume_id(view: &Arc<dyn Volume>, zip_path: &AppPath) -> VolumeId {
    let view = std::ptr::addr_of!(**view).cast::<()>();
    routed_volume_id(VolumeRoute::ArchiveInSnapshot, &(view, zip_path))
}

#[cfg(test)]
#[path = "archive_routing_tests.rs"]
mod archive_routing_tests;

#[cfg(test)]
#[path = "added_extension_routing_tests.rs"]
mod added_extension_routing_tests;

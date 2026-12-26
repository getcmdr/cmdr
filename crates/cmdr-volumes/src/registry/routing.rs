//! Which volume serves a path: [`VolumeManager::resolve`] and what it answers.
//!
//! The registry proper (hold volumes by ID) is the parent module.
//! This is the dispatcher above the three ROUTES that can swap the volume out
//! from under a path: the git portal (`git_routing.rs`), restic snapshots
//! (`restic_routing.rs`), and archives (`archive_routing.rs`). Each mints a
//! volume on demand, registers it, and caps how many stay registered; each
//! hands the caller's path back verbatim. The dispatcher's one decision is the
//! ORDER: the leftmost confirmed boundary wins. One route nests: an archive
//! inside a restic snapshot reads through the snapshot's view.
//!
//! It's another inherent `impl VolumeManager` block (a type's impl can span
//! files within a crate), so every method stays at `VolumeManager::…`.

use super::VolumeManager;
use super::restic_routing::ResticAnswer;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic as _};
use cmdr_fs::volume::{FolderRoutes, ResolvedVolume, RoutedKind, VolumeId};
use std::collections::VecDeque;

/// Whether `path` could be served by a ROUTE rather than by the volume that
/// physically holds it. Pure string work over path segments: no `stat`, no
/// network, and deliberately permissive, because
/// [`VolumeManager::resolve`] is the authoritative answer.
///
/// True for a non-empty archive-inner path (an `.exe` counts, as a possible
/// self-extracting RAR), anything inside a repo's virtual
/// `.git` trees while the portal is switched on, and any path at or under a
/// `Browse snapshots` component (a real non-repo folder of that name too: the
/// restic half is a candidate the hub confirms). ❗ The `.zip` FILE itself is NOT
/// one of them — it's an ordinary file, and a copy, a move, and the viewer all
/// have to treat it as bytes on disk.
///
/// Call sites use it as the cheap gate in front of an `await`ed `resolve`, so an
/// ordinary local or remote path pays nothing; whoever then acts on the answer
/// reads [`ResolvedVolume::routed`], never this.
///
/// ❌ Not the same question as
/// [`Volume::routes_over_a_parent`](cmdr_fs::volume::Volume::routes_over_a_parent),
/// which asks whether a volume that already EXISTS is one a route minted (what
/// keeps it out of the mount lookup). This one is about a path, and is asked
/// before any volume has been resolved. Keeping them apart is what lets this one
/// stay lexical.
///
/// `git_portal_enabled` is [`RouteSources::git_portal_enabled`](super::RouteSources::git_portal_enabled),
/// asked for this one call.
pub fn app_path_routes_over_its_parent(path: &AppPath, git_portal_enabled: bool) -> bool {
    // The sfx-inclusive split, like `boundaries`: a path inside an `.exe` has no file of its own
    // either (it can only be an SFX entry), and `resolve` probes before it routes.
    let inside_an_archive =
        cmdr_fs::archive_format::sfx_boundary_candidate_at(path).is_some_and(|(_zip, inner)| !inner.is_empty());
    inside_an_archive
        || (git_portal_enabled && cmdr_git::portal_route(path).is_some())
        || path
            .names()
            .any(|name| name == cmdr_fs::restic_view::VIRTUAL_ENTRY_NAME)
}

/// [`app_path_routes_over_its_parent`] for every canonical path right in the canonical `folder`,
/// each of its three halves read off the folder:
///
/// - **An archive** counts only with names inside it, so a path's LAST name never makes one: the
///   folder's own split says it all, the folder being an archive itself included.
/// - **The git portal** needs a category right after the first `.git`: decided inside the folder,
///   or by the name when the folder ends in `.git`, where each path is asked.
/// - **`Browse snapshots`** counts at any place, so the last name is read for it.
///
/// ❗ A new half of the path predicate needs its answer here too
/// (`operations_host/source_routes_tests.rs` holds the two equal).
pub fn app_path_routes_in_folder(folder: &AppPath, git_portal_enabled: bool) -> FolderRoutes {
    let inside_an_archive = cmdr_fs::archive_format::sfx_boundary_candidate_at(folder).is_some();
    if inside_an_archive
        || (git_portal_enabled && cmdr_git::portal_route(folder).is_some())
        || cmdr_fs::restic_view::runs_through_view(folder)
    {
        FolderRoutes::EveryName
    } else if folder.file_name().is_some_and(|name| name == ".git") {
        FolderRoutes::AskEach
    } else {
        FolderRoutes::Named(&[cmdr_fs::restic_view::VIRTUAL_ENTRY_NAME])
    }
}

/// What a path naming an archive inside a restic snapshot ITSELF (no inner
/// path) resolves to: the snapshot's file, for every caller acting on it, or the
/// archive's root, for a listing entering it ([`VolumeManager::resolve_to_list`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ArchiveRoot {
    File,
    Folder,
}

/// A place in a path where a route could take over, by the component it sits
/// at. Lexical; each route confirms its own.
enum Boundary {
    /// A `.git/<category>`, under the worktree root that holds it (the portal
    /// decides with no I/O).
    GitPortal(AppPathBuf),
    /// A `Browse snapshots` component, under the repo folder that holds it.
    Restic(AppPathBuf),
    /// The first archive-named component.
    Archive,
}

/// Every route boundary in `path`, leftmost first: the order
/// [`VolumeManager::resolve`] tries them in. Each boundary's place is the index of
/// its name in `path`'s names (the app path's, every candidate's alike), so the order
/// counts one set of names. The git portal's (`cmdr_git::portal_route`, the routing
/// seam's one lexical question to the crate) and the archive's split are typed
/// (Decision: `crates/cmdr-git/DETAILS.md`).
fn boundaries(table: &cmdr_fs::archive_format::ArchiveExtensions, path: &AppPath) -> Vec<Boundary> {
    let mut found: Vec<(usize, Boundary)> = Vec::new();
    if let Some(worktree_root) = cmdr_git::portal_route(path) {
        found.push((worktree_root.names().count(), Boundary::GitPortal(worktree_root)));
    }
    for repo_root in cmdr_fs::restic_view::restic_route_candidates(path) {
        found.push((repo_root.names().count(), Boundary::Restic(repo_root.to_owned())));
    }
    // The sfx-inclusive split: an `.exe` may hold a RAR. `resolve_archive` decides, without
    // I/O unless the path is genuinely inside one.
    if let Some((archive, _inner)) = cmdr_fs::archive_format::sfx_boundary_candidate_at_in(table, path) {
        found.push((archive.names().count().saturating_sub(1), Boundary::Archive));
    }
    // Two boundaries can't share a component: each is a different name.
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, boundary)| boundary).collect()
}

impl VolumeManager {
    /// Path-aware volume lookup: routes a path that reaches into a repo's
    /// virtual `.git` trees to its read-only `GitPortalVolume`, one at or below
    /// a restic repo's `Browse snapshots` row to its read-only `ResticVolume`,
    /// and one that crosses a `.zip` boundary to its `ArchiveVolume`,
    /// registering each on demand. Everything else is a plain
    /// [`get`](Self::get) with the path unchanged.
    ///
    /// **The leftmost CONFIRMED boundary wins.** Routes nest both ways: a `.zip`
    /// or a `.git/branches` inside a restic snapshot is backed-up data, not a
    /// file on disk, and a restic repo inside a git snapshot is the portal's.
    /// So the boundaries are tried left to right, and one that doesn't confirm
    /// (a real folder named `photos.zip`, a non-repo folder named
    /// `Browse snapshots`, the portal switched off) hands over to the next one,
    /// ❌ never ends routing: a repo inside a real folder named `backups.zip/`
    /// still browses.
    ///
    /// This is `async` for its I/O, and ❌ none of it runs on the executor: a
    /// `.zip` boundary costs a `stat` and sniff (a local parent's on the
    /// blocking pool under the routing deadline, `routing_disk.rs`; a REMOTE
    /// parent's through its own `get_metadata` plus `read_range`,
    /// [`resolve_archive`](Self::resolve_archive)), a git portal's id one
    /// `canonicalize` under the same deadline, and a restic repo the hub hasn't
    /// met one listing of its folder, remembered either way
    /// ([`resolve_restic`](Self::resolve_restic)). A route whose local question
    /// outruns its deadline answers undecided (archive, restic: writes refuse)
    /// or decides from the path's text (git: lexical id).
    ///
    /// Adopt this at every site that did `get(volume_id)` then
    /// `volume.method(path)`. The sync-only
    /// [`resolve_local_only`](Self::resolve_local_only) exists for the one
    /// caller that can't `.await` (the write-op fresh-listing oracle).
    pub async fn resolve(&self, volume_id: &str, path: &AppPath) -> ResolvedVolume {
        self.resolve_as(volume_id, path, ArchiveRoot::File).await
    }

    /// [`resolve`](Self::resolve) for a LISTING, the one place an archive's root
    /// is a folder to enter rather than a file to act on. Differs only for an
    /// archive inside a restic snapshot: there the lexical gate every other
    /// caller asks ([`app_path_routes_over_its_parent`]) can't keep the `.zip` file a
    /// file (everything under `Browse snapshots` routes), so `resolve` keeps its
    /// root on the view, and only a listing enters it. A plain archive's root
    /// routes the same either way, since the gate already answers for it.
    pub async fn resolve_to_list(&self, volume_id: &str, path: &AppPath) -> ResolvedVolume {
        self.resolve_as(volume_id, path, ArchiveRoot::Folder).await
    }

    async fn resolve_as(&self, volume_id: &str, path: &AppPath, archive_root: ArchiveRoot) -> ResolvedVolume {
        // The leftmost route that couldn't decide, for when none confirms.
        let mut undecided: Option<RoutedKind> = None;
        for boundary in boundaries(&self.archive_extensions_now(), path) {
            let routed = match boundary {
                Boundary::GitPortal(worktree_root) => self.resolve_git_portal(volume_id, worktree_root, path).await,
                Boundary::Restic(repo_root) => match self.resolve_restic(volume_id, &repo_root, path).await {
                    ResticAnswer::Routed(routed) => Some(
                        self.inside_the_snapshot(volume_id, &repo_root, routed, path, archive_root)
                            .await,
                    ),
                    ResticAnswer::PassOn => None,
                    ResticAnswer::Undecided => {
                        undecided.get_or_insert(RoutedKind::Restic);
                        None
                    }
                },
                Boundary::Archive => {
                    let answer = self.resolve_archive(volume_id, path).await;
                    if let Some(kind) = answer.unconfirmed {
                        undecided.get_or_insert(kind);
                    }
                    if answer.is_routed() {
                        Some(
                            self.resolve_nested_archives(volume_id, answer, path, archive_root)
                                .await,
                        )
                    } else {
                        None
                    }
                }
            };
            if let Some(routed) = routed {
                return routed;
            }
        }
        if let Some(kind) = undecided {
            // Reads go to the drive; a write refuses rather than write into what
            // may be a repo's read-only view or an archive.
            return ResolvedVolume::undecided(self.get_at(volume_id, path), path, kind);
        }
        ResolvedVolume::passthrough_at(self.get_at(volume_id, path), path)
    }

    /// What serves a path the restic view `routed` took: an archive inside the
    /// snapshot when the path crosses into one the view confirms (#631), else the
    /// view. The one nesting a route does: an archive reads through any `Volume`,
    /// so it reads through a snapshot's too.
    async fn inside_the_snapshot(
        &self,
        volume_id: &str,
        repo_root: &AppPath,
        routed: ResolvedVolume,
        path: &AppPath,
        archive_root: ArchiveRoot,
    ) -> ResolvedVolume {
        let Some(view) = routed.volume.clone() else {
            return routed;
        };
        let view_id = super::restic_routing::restic_volume_id(volume_id, repo_root);
        match self
            .resolve_archive_in_snapshot(view_id.as_str(), view, path, archive_root)
            .await
        {
            Some(archive) => {
                self.resolve_nested_archives(view_id.as_str(), archive, path, archive_root)
                    .await
            }
            None => routed,
        }
    }

    /// Sync sibling of [`resolve`](Self::resolve), with the same leftmost order,
    /// that does no network or remote I/O. It confirms **only local** archive
    /// boundaries (a remote `.zip` path passes through, its confirm needs async
    /// I/O, and so does an archive inside a snapshot, which the view answers
    /// for), routes restic only on the hub's memo (❌ no confirm listing: a
    /// `read_dir` on a wedged OS mount would block a scan walker), and routes git
    /// identically. Its archive `stat` and git `canonicalize` run inline, on the
    /// caller's walker thread.
    ///
    /// The ONE caller is the write-op fresh-listing oracle
    /// (`Listings::authoritative_listing`), which runs on sync recursive scan
    /// walkers. That oracle declines a remote archive path and an unrouted path
    /// under a `Browse snapshots` component on its own, so a passthrough here
    /// only costs a re-read.
    pub fn resolve_local_only(&self, volume_id: &str, path: &AppPath) -> ResolvedVolume {
        for boundary in boundaries(&self.archive_extensions_now(), path) {
            let routed = match boundary {
                Boundary::GitPortal(worktree_root) => self.resolve_git_portal_inline(volume_id, worktree_root, path),
                Boundary::Restic(repo_root) => self.resolve_restic_from_memo(volume_id, &repo_root, path),
                Boundary::Archive => {
                    Some(self.resolve_local_archive(volume_id, path)).filter(ResolvedVolume::is_routed)
                }
            };
            if let Some(routed) = routed {
                return routed;
            }
        }
        ResolvedVolume::passthrough_at(self.get_at(volume_id, path), path)
    }
}

/// Records `id` as the most recently resolved entry in a routed-volume LRU and
/// hands back the IDs that fell off the end, for the caller to unregister
/// OUTSIDE the LRU lock (so the LRU and volumes locks are never held at once).
///
/// Shared by the archive and git-portal routes: both mint volumes on demand and
/// both must stay bounded, and a second copy of this would drift.
pub(super) fn touch_routed_lru(lru: &mut VecDeque<VolumeId>, id: &VolumeId, cap: usize) -> Vec<VolumeId> {
    lru.retain(|existing| existing != id);
    lru.push_back(id.clone());
    let mut evicted = Vec::new();
    while lru.len() > cap {
        if let Some(old) = lru.pop_front() {
            evicted.push(old);
        }
    }
    evicted
}

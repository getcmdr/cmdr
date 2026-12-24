//! Whether one volume serves a whole batch of sources (`Operations::source_on_another_volume`),
//! and the gate that keeps the question cheap over a huge selection ([`SourceGate`]).

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, ListedFolder, PathArithmetic};
use cmdr_fs::volume::{FolderRoutes, Volume};

use crate::host::OperationVolumes;

/// [`OperationVolumes::routes_over_its_parent`] over a batch's paths in order, with the folder's
/// half of the answer ([`OperationVolumes::routes_in_folder`]) kept for as long as the paths stay
/// in one folder. Each path's own name is still read, and a path whose folder can't answer for it
/// (or that's spelled in a way of its own) is asked about by itself.
///
/// ❗ Lives for one pass over one batch, ❌ never longer: the answer hangs on settings a person
/// can change.
struct SourceGate<'a> {
    volumes: &'a dyn OperationVolumes,
    folder: Option<(ListedFolder<'a>, FolderRoutes)>,
}

impl<'a> SourceGate<'a> {
    fn new(volumes: &'a dyn OperationVolumes) -> Self {
        Self { volumes, folder: None }
    }

    /// Whether `path` could be served by a route: `routes_over_its_parent`'s own answer.
    fn may_be_routed(&mut self, path: &'a AppPath) -> bool {
        self.ask_its_folder(path)
            .unwrap_or_else(|| self.volumes.routes_over_its_parent(path))
    }

    fn ask_its_folder(&mut self, path: &'a AppPath) -> Option<bool> {
        if let Some((folder, routes)) = &self.folder
            && let Some(name) = folder.child_name(path)
        {
            return routes.answer(name);
        }
        let parent = path.parent()?;
        let folder = ListedFolder::new(parent);
        // A path that is its folder and one name is canonical, and so is that folder.
        let name = folder.child_name(path)?;
        let routes = self.volumes.routes_in_folder(parent);
        self.folder = Some((folder, routes));
        routes.answer(name)
    }
}

impl crate::Operations {
    /// The first of `paths` that a different volume serves than the first path,
    /// or `None` when one volume serves them all: the drive for every one, or
    /// one route (one archive, one repo's snapshots, one `.git` portal).
    ///
    /// A transfer reads through ONE source volume, and
    /// [`resolve_source_volume`](Self::resolve_source_volume) lets the first path
    /// pick it. A selection that straddles a route boundary (the `Browse
    /// snapshots` row beside the repo's real files, a `.git` category folder
    /// beside the repository's own files) would then read every other item
    /// through the wrong volume, and a move could end half-done. Callers refuse
    /// it whole with [`SourcesSpanVolumes`](crate::WriteOperationError::SourcesSpanVolumes).
    ///
    /// Every path is looked at, wherever it stands, and an ordinary one costs no I/O: the
    /// lexical gate says it's the drive's ([`SourceGate`], the folder's half asked once per
    /// folder), and one inside a route already met is that route's.
    ///
    /// ❗ It tells ROUTES apart, not disks: a plain path is `volume_id`'s, whatever is mounted
    /// or linked there (`DETAILS.md` § "Routing a transfer").
    pub(crate) async fn source_on_another_volume(&self, volume_id: &str, paths: &[AppPathBuf]) -> Option<AppPathBuf> {
        let manager = self.host().volumes();
        let mut gate = SourceGate::new(manager);
        let mut routes_met: Vec<Arc<dyn Volume>> = Vec::new();
        let mut first: Option<Option<Arc<dyn Volume>>> = None;
        for path in paths {
            let serving = if !gate.may_be_routed(path) {
                None
            } else if let Some(route) = routes_met.iter().find(|route| path.starts_with(route.root())) {
                Some(Arc::clone(route))
            } else {
                let resolved = manager.resolve(volume_id, path).await;
                let route = resolved.routed.and(resolved.volume);
                if let Some(route) = &route {
                    routes_met.push(Arc::clone(route));
                }
                route
            };
            match &first {
                None => first = Some(serving),
                Some(expected) => {
                    let same = match (expected, &serving) {
                        (None, None) => true,
                        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                        _ => false,
                    };
                    if !same {
                        return Some(path.clone());
                    }
                }
            }
        }
        None
    }
}

/// The check with every path asked by itself: the plain reading `source_on_another_volume` has to
/// agree with, for its tests to hold it to and its bench to compare with.
#[cfg(any(test, feature = "testing"))]
pub(crate) mod reference {
    use super::*;

    /// `source_on_another_volume`, the whole gate question asked of every path.
    pub(crate) async fn source_on_another_volume_by_name(
        volumes: &dyn OperationVolumes,
        volume_id: &str,
        paths: &[AppPathBuf],
    ) -> Option<AppPathBuf> {
        let mut met: Vec<Arc<dyn Volume>> = Vec::new();
        let mut first = None;
        for path in paths {
            let mut route = None;
            if volumes.routes_over_its_parent(path) {
                route = met.iter().find(|met| path.starts_with(met.root())).cloned();
                if route.is_none() {
                    let resolved = volumes.resolve(volume_id, path).await;
                    route = resolved.routed.and(resolved.volume);
                    met.extend(route.clone());
                }
            }
            // `None` is the drive; two routes are one when they're the same volume object.
            let served_by = route.as_ref().map(|route| Arc::as_ptr(route).cast::<()>());
            if *first.get_or_insert(served_by) != served_by {
                return Some(path.clone());
            }
        }
        None
    }

    /// What the batch's gate says of each path, in order.
    pub(crate) fn gate_answers(volumes: &dyn OperationVolumes, paths: &[AppPathBuf]) -> Vec<bool> {
        let mut gate = SourceGate::new(volumes);
        paths.iter().map(|path| gate.may_be_routed(path)).collect()
    }
}

#[cfg(test)]
#[path = "source_routes_tests.rs"]
mod tests;

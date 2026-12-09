//! Where a restic repo's snapshot view sits in a path, lexically.
//!
//! The view is `<repo>/Browse snapshots`: a folder a pane shows inside a repo,
//! with no inode behind it. These are the naming questions about it, with no
//! I/O. They live here, not in `cmdr-restic`, so the listing engine and the
//! write guards can ask them without linking `rustic_core`, the same reason
//! `archive_format` holds the archive suffix test. `cmdr-restic` re-exports
//! both names; the confirm (is that folder really a repo?) stays there.

use crate::app_path::{AppPath, PathArithmetic};

/// The name of the folder a pane shows inside a repo, and the path component
/// every snapshot path runs through: `<repo>/Browse snapshots/latest/…`.
///
/// A path component, so it stays English in every locale: history, favorites,
/// and the agent all address paths, and a translated name would move them when
/// the language changes.
pub const VIRTUAL_ENTRY_NAME: &str = "Browse snapshots";

/// The repo folder a path would browse into, if it runs through the view: the
/// folder holding its first [`VIRTUAL_ENTRY_NAME`] name.
///
/// Lexical only, so it's a candidate, ❗ not a verdict: a real folder of that
/// name outside a repo answers too. A host confirms the candidate before it
/// routes.
pub fn restic_route(path: &AppPath) -> Option<&AppPath> {
    restic_route_candidates(path).next()
}

/// Whether an app path runs through the view: [`restic_route`]'s `is_some`,
/// asked by name. Lexical, so a candidate, ❗ not a verdict.
pub fn runs_through_view(path: &AppPath) -> bool {
    path.names().any(|name| name == VIRTUAL_ENTRY_NAME)
}

/// Every folder in `path` that holds a [`VIRTUAL_ENTRY_NAME`] name, left to
/// right. A router walks them in order and takes the first it confirms, so a
/// real non-repo folder of that name hands over to a repo deeper in the path.
///
/// Each is a slice of `path` cut by its own [`PathArithmetic::parent`], so a
/// remote root stays one root: `sftp://nas/backups`, ❌ never the `sftp:/nas/backups`
/// that `std::path` components rebuild (#1308).
pub fn restic_route_candidates(path: &AppPath) -> impl Iterator<Item = &AppPath> {
    let mut found = Vec::new();
    let mut at = Some(path);
    while let Some(here) = at {
        let up = here.parent();
        if here.file_name().is_some_and(|name| name == VIRTUAL_ENTRY_NAME)
            && let Some(repo) = up
        {
            found.push(repo);
        }
        at = up;
    }
    found.into_iter().rev()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_path::{AppPathBuf, PathFlavor};

    fn route(text: &str) -> Option<String> {
        restic_route(&app(text)).map(|root| root.as_str().to_owned())
    }

    /// `text` read with the POSIX grammar on every host: the route is lexical, and a Windows
    /// host's own reading would refuse a `/`-rooted local path as the wrong flavor.
    fn app(text: &str) -> AppPathBuf {
        AppPathBuf::parse(text, PathFlavor::Posix).unwrap_or_else(|e| panic!("{text:?}: {e}"))
    }

    #[test]
    fn the_first_view_component_names_the_repo() {
        assert_eq!(
            route("/r/Browse snapshots/latest/backup/Browse snapshots/x").as_deref(),
            Some("/r")
        );
        assert_eq!(route("/r/Browse snapshots").as_deref(), Some("/r"));
        assert_eq!(route("/Browse snapshots/latest").as_deref(), Some("/"));
        assert_eq!(route("/r/browse snapshots/latest"), None);
        assert_eq!(route("/r/Browse snapshots.txt"), None);
        assert_eq!(route("/"), None);
    }

    /// A Windows user's local repo routes the same way, read with that grammar on every host.
    #[test]
    fn a_drive_rooted_repo_routes_to_its_folder() {
        let route_win = |text: &str| {
            let path = AppPathBuf::parse(text, PathFlavor::Windows).unwrap_or_else(|e| panic!("{text:?}: {e}"));
            restic_route(&path).map(|root| root.as_str().to_owned())
        };
        assert_eq!(route_win("C:/r/Browse snapshots/latest").as_deref(), Some("C:/r"));
        assert_eq!(route_win("C:/Browse snapshots").as_deref(), Some("C:/"));
    }

    #[test]
    fn a_remote_root_stays_one_root() {
        assert_eq!(
            route("sftp://nas/backups/Browse snapshots/x").as_deref(),
            Some("sftp://nas/backups")
        );
        assert_eq!(route("sftp://nas/Browse snapshots").as_deref(), Some("sftp://nas/"));
    }

    #[test]
    fn an_app_path_runs_through_the_view_by_whole_name() {
        assert!(runs_through_view(crate::app_path!("/r/Browse snapshots/latest")));
        assert!(runs_through_view(crate::app_path!("/r/Browse snapshots")));
        assert!(!runs_through_view(crate::app_path!("/r/browse snapshots/latest")));
        assert!(!runs_through_view(crate::app_path!("/r/Browse snapshots.txt")));
        assert!(!runs_through_view(crate::app_path!("/")));
    }

    #[test]
    fn candidates_come_left_to_right() {
        let path = app("/a/Browse snapshots/b/Browse snapshots/c");
        let candidates: Vec<&str> = restic_route_candidates(&path).map(AppPath::as_str).collect();
        assert_eq!(candidates, ["/a", "/a/Browse snapshots/b"]);
    }
}

//! Batched per-path "is this a directory?" probe.
//!
//! Used by the drag-and-drop transfer path: dropped paths arrive from the OS
//! pasteboard as bare absolute paths with no type info, so the confirmation
//! dialog and completion toast can't split them into files vs. folders without
//! a stat. This command resolves the top-level kind of each path in ONE batched
//! IPC, never walking subtrees.
//!
//! Per-item failures (a path that doesn't resolve to the local filesystem — a
//! virtual MTP/SMB path that landed on the pasteboard, a vanished entry, a
//! permission error) map to `None` ("unknown"), never an error for the whole
//! batch. The caller treats `None` as "fall back to today's approximate
//! behavior" rather than blocking the drop.

use cmdr_fs::deadline::{TimedOut, blocking_with_timeout, blocking_with_timeout_flag};
use std::path::Path;
use tokio::time::Duration;

/// Reads stat for paths from the pasteboard, so use the read timeout. A batch
/// of plain `symlink_metadata` calls on local paths is microseconds each; the
/// timeout only bites if one of the paths sits on a hung mount.
const STAT_PATHS_TIMEOUT: Duration = Duration::from_secs(2);

/// For each input path, returns:
/// - `Some(true)`  — the path is a directory,
/// - `Some(false)` — the path is a non-directory (file, symlink, …),
/// - `None`        — the kind is unknown (stat failed: the path doesn't resolve
///   to the local filesystem, vanished, or we lack permission).
///
/// The result vector is index-aligned with `paths`. This is a pure,
/// Tauri-free helper so the kind logic stays unit-testable. We use
/// `symlink_metadata` (not `metadata`) so a symlink reports as a non-directory
/// rather than following into its (possibly slow / missing) target.
pub fn stat_paths_kinds_blocking(paths: &[String]) -> Vec<Option<bool>> {
    paths
        .iter()
        .map(|p| {
            stat_text(p, |p| std::fs::symlink_metadata(p))?
                .ok()
                .map(|meta| meta.is_dir())
        })
        .collect()
}

/// `stat` of path text read at the command edge (`wire_path`): `x/link/` stats the link, and a `..`
/// is refused (logged as the sender bug it is), so `None`: nothing to stat. Text that's no app path
/// (an MTP-shaped pasteboard string) stats as sent.
fn stat_text(
    text: &str,
    stat: fn(&Path) -> std::io::Result<std::fs::Metadata>,
) -> Option<std::io::Result<std::fs::Metadata>> {
    match crate::commands::wire_path::app_path(text).ok()? {
        Some(path) => Some(stat(&path.to_native().ok()?)),
        None => Some(stat(Path::new(text))),
    }
}

/// Batched per-path directory probe for the drag-and-drop transfer path.
///
/// Returns a `Vec<Option<bool>>` index-aligned with `paths` (see
/// `stat_paths_kinds_blocking`). Runs in `spawn_blocking` under the read
/// timeout; on a batch timeout the whole vector falls back to `None`
/// (all-unknown) with `timed_out: true`, so the caller cleanly degrades to the
/// approximate count shape rather than freezing the drop on slow volume I/O.
#[tauri::command]
#[specta::specta]
pub async fn stat_paths_kinds(paths: Vec<String>) -> TimedOut<Vec<Option<bool>>> {
    let count = paths.len();
    let fallback = vec![None; count];
    let paths_for_blocking = paths.clone();
    let mut result = blocking_with_timeout_flag(STAT_PATHS_TIMEOUT, fallback, move || {
        stat_paths_kinds_blocking(&paths_for_blocking)
    })
    .await;

    // A path a ROUTE serves can't be `symlink_metadata`'d (it's not a real FS
    // path): inside a `.zip`, or inside a repo's virtual `.git` trees. Both come
    // back `None`, and both recover their kind from the volume that does serve
    // them. Gate on "a route serves it" (not just "crosses one"): the `.zip` file
    // ITSELF is a real file that `symlink_metadata` already classified as a
    // non-directory, so it never reaches here — and if it did, we must NOT report
    // the archive ROOT's directory-ness for the file. The predicate does no I/O
    // beyond the archive half's extension check.
    if !result.timed_out {
        for (kind, path) in result.data.iter_mut().zip(paths.iter()) {
            // A `..` was refused (and logged) above, and stays unknown.
            if kind.is_some() || crate::commands::wire_path::has_dot_dot_name(path) {
                continue;
            }
            if !crate::commands::wire_path::routes_over_its_parent(path) {
                continue;
            }
            // Text that's no app path has no route to ask (its `symlink_metadata` answered).
            let Ok(Some(app_path)) = crate::commands::wire_path::app_path(path) else {
                continue;
            };
            let resolved = crate::volume_registry::get_volume_manager()
                .resolve(crate::file_system::volume::DEFAULT_VOLUME_ID, &app_path)
                .await;
            if let Some(volume) = resolved.volume
                && let Ok(is_dir) = volume.is_directory(&resolved.path).await
            {
                *kind = Some(is_dir);
            }
        }
    }
    result
}

/// How long Enter on an unfollowed link waits for its target's kind.
const LINK_TARGET_TIMEOUT: Duration = Duration::from_secs(2);

/// Whether the link at `path` points at a folder, FOLLOWING it (`stat`, where
/// `stat_paths_kinds_blocking` deliberately doesn't). Path text is read at the command edge as
/// `stat_paths_kinds_blocking` reads it. `false` for a file, a broken link, or text that names no
/// local place.
pub fn link_target_is_dir_blocking(path: &str) -> bool {
    stat_text(path, |p| std::fs::metadata(p)).is_some_and(|meta| meta.is_ok_and(|meta| meta.is_dir()))
}

/// Whether the link at `path` on `volume_id` points at a folder: the look Enter takes at a link its
/// listing left unfollowed (a target it wasn't allowed to touch while the Full Disk Access question
/// was open). A person chose to open it, so following it now is right, and a
/// macOS prompt there is expected. Bounded: a dead mount reads as `false` after the timeout.
/// Only a volume with local files answers; any other has no local target to follow.
#[tauri::command]
#[specta::specta]
pub async fn link_target_is_dir(volume_id: String, path: String) -> bool {
    let local = crate::volume_registry::get_volume_manager()
        .get(&volume_id)
        .is_some_and(|volume| volume.local_path().is_some());
    local && blocking_with_timeout(LINK_TARGET_TIMEOUT, false, move || link_target_is_dir_blocking(&path)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;
    use std::fs;

    fn test_dir(name: &str) -> TestDir {
        TestDir::new(&format!("stat_kinds_test_{name}"))
    }

    /// `stat_paths_kinds_blocking` reports a link as a link; this follows it, which is what Enter on
    /// a link the listing left unfollowed needs.
    #[test]
    fn a_link_to_a_folder_is_a_folder_when_followed() {
        if !cmdr_fs::testing::can_create_symlinks() {
            return;
        }
        let tmp = test_dir("link_target");
        let folder = tmp.join("folder");
        fs::create_dir(&folder).unwrap();
        let file = tmp.join("a.txt");
        fs::write(&file, b"hi").unwrap();
        let to_folder = tmp.join("to-folder");
        let to_file = tmp.join("to-file");
        let broken = tmp.join("broken");
        cmdr_fs::testing::symlink(&folder, &to_folder).unwrap();
        cmdr_fs::testing::symlink(&file, &to_file).unwrap();
        cmdr_fs::testing::symlink(tmp.join("gone"), &broken).unwrap();
        let text = |p: &Path| p.to_string_lossy().into_owned();

        assert!(link_target_is_dir_blocking(&text(&to_folder)));
        assert!(!link_target_is_dir_blocking(&text(&to_file)));
        assert!(!link_target_is_dir_blocking(&text(&broken)));
        // The batch probe still reports each link as the link it is, which drag-and-drop relies on.
        assert_eq!(stat_paths_kinds_blocking(&[text(&to_folder)]), vec![Some(false)]);

        let _ = cmdr_fs::dir_read::remove_dir_all(&tmp);
    }

    #[test]
    fn classifies_files_and_dirs() {
        let tmp = test_dir("mixed");
        let file = tmp.join("a.txt");
        fs::write(&file, b"hi").unwrap();
        let subdir = tmp.join("sub");
        fs::create_dir(&subdir).unwrap();

        let paths = vec![
            file.to_string_lossy().into_owned(),
            subdir.to_string_lossy().into_owned(),
        ];
        let kinds = stat_paths_kinds_blocking(&paths);
        assert_eq!(kinds, vec![Some(false), Some(true)]);

        let _ = cmdr_fs::dir_read::remove_dir_all(&tmp);
    }

    #[test]
    fn unknown_for_nonexistent_and_virtual_paths() {
        // A vanished local path, an MTP-shaped virtual path, and an SMB virtual
        // path all fail `symlink_metadata` → None. They must NOT poison the
        // whole batch, and the result stays index-aligned.
        let tmp = test_dir("unknown");
        let real = tmp.join("real");
        fs::create_dir(&real).unwrap();

        let paths = vec![
            real.to_string_lossy().into_owned(),
            "/this/does/not/exist/12345".to_string(),
            "mtp-1234://Internal storage/DCIM".to_string(),
            "smb://server/share/file".to_string(),
        ];
        let kinds = stat_paths_kinds_blocking(&paths);
        assert_eq!(kinds, vec![Some(true), None, None, None]);

        let _ = cmdr_fs::dir_read::remove_dir_all(&tmp);
    }

    #[test]
    fn empty_input_yields_empty() {
        assert_eq!(stat_paths_kinds_blocking(&[]), Vec::<Option<bool>>::new());
    }

    #[tokio::test]
    async fn command_returns_aligned_kinds_without_timeout() {
        let tmp = test_dir("cmd");
        let file = tmp.join("f");
        fs::write(&file, b"x").unwrap();
        let paths = vec![file.to_string_lossy().into_owned(), "/nope/nope".to_string()];

        let result = stat_paths_kinds(paths).await;
        assert!(!result.timed_out);
        assert_eq!(result.data, vec![Some(false), None]);

        let _ = cmdr_fs::dir_read::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn a_zip_file_itself_reports_as_a_file_not_a_directory() {
        // The `.zip` file is a real file: `symlink_metadata` classifies it, and the
        // archive-inner recovery branch must NOT re-report the archive ROOT's
        // directory-ness for it (which would mislead drag/transfer callers).
        let tmp = test_dir("zipfile");
        let zip = tmp.join("bundle.zip");
        fs::write(&zip, b"PK\x03\x04rest").unwrap();

        let result = stat_paths_kinds(vec![zip.to_string_lossy().into_owned()]).await;
        assert!(!result.timed_out);
        assert_eq!(result.data, vec![Some(false)], "the .zip file must report as a file");

        let _ = cmdr_fs::dir_read::remove_dir_all(&tmp);
    }

    /// A snapshot path has no inode either, so `symlink_metadata` answers `None`
    /// and the kind has to come from the volume that serves it. Without this the
    /// portal's rows report an unknown kind, which is what an archive-only
    /// recovery branch left them with.
    #[tokio::test]
    async fn a_path_in_a_repos_history_recovers_its_kind_from_the_portal() {
        use cmdr_git::test_fixtures::{Fixture, cleanup, temp_dir};
        let dir = temp_dir("stat_kinds", "snapshot");
        let mut fixture = Fixture::init(dir.clone());
        fixture.commit_file("README.md", b"hello\n", "initial");
        fixture.commit_file("scripts/run.sh", b"#!/bin/sh\n", "a script in a folder");

        // `stat` resolves against the default volume, so the repo has to be on it.
        crate::test_support::ensure_scratch_root_volume();
        crate::file_system::git::wiring::set_virtual_portal_enabled(true);

        // macOS resolves the scratch folder's `/var` link; Windows' canonical form is a verbatim
        // `\\?\` path no pane shows, and its scratch folder is already spelled long.
        let canonical = if cfg!(windows) {
            dir.clone()
        } else {
            fs::canonicalize(&dir).expect("canonical repo root")
        };
        let snapshot = canonical.join(".git/branches/main");
        let result = stat_paths_kinds(vec![
            crate::test_support::native_app_path(snapshot.join("README.md"))
                .wire()
                .into_owned(),
            crate::test_support::native_app_path(snapshot.join("scripts"))
                .wire()
                .into_owned(),
        ])
        .await;

        assert!(!result.timed_out);
        assert_eq!(
            result.data,
            vec![Some(false), Some(true)],
            "a blob is a file and a tree is a directory, both out of the snapshot"
        );

        cleanup(&dir);
    }

    /// A wire path a listing never builds, read at the command edge (`wire_path`): a
    /// trailing `/` is dropped, so `x/link/` stats the LINK (a non-folder), ❌ never
    /// the target `symlink_metadata` followed it to; and `x/link/../y` is refused
    /// (unknown), ❌ never `real/y`, the link TARGET's sibling the OS's `..` reached.
    /// Was the OS's answer for both until the edge took `from_wire`.
    #[cfg(unix)] // POSIX symlinks and the OS's own `..` through one.
    #[test]
    fn a_trailing_slash_names_the_link_and_a_dot_dot_is_refused() {
        let tmp = test_dir("wire_shapes");
        fs::create_dir_all(tmp.join("real/inner")).unwrap();
        fs::write(tmp.join("real/y"), b"real").unwrap();
        fs::create_dir_all(tmp.join("x/y")).unwrap();
        cmdr_fs::testing::symlink("../real/inner", tmp.join("x/link")).unwrap();
        let wire = |rel: &str| format!("{}/{rel}", tmp.to_string_lossy());

        let kinds = stat_paths_kinds_blocking(&[wire("x/link"), wire("x/link/"), wire("x/link/../y"), wire("x/y")]);
        assert_eq!(
            kinds,
            vec![Some(false), Some(false), None, Some(true)],
            "the link, the link again with its slash dropped, the `..` refused, and the folder `x/y`"
        );
    }
}

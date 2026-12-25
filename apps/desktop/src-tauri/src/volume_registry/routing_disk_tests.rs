//! `resolve` over an OS-mounted share whose disk never answers: the archive and
//! git routes ask it off the executor and give up at the routing deadline, so a
//! hung NAS stalls nothing else (#1182).
//!
//! Each test runs on tokio's current-thread runtime, so a disk call made on the
//! executor would block the test's only thread and the outer timeout could never
//! fire: finishing at all is the proof.

use super::*;
#[cfg(unix)]
use crate::file_system::git;
use crate::ignore_poison::IgnorePoison;
use crate::volume_registry::test_support::volume_host;
use cmdr_fs::app_path;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{InMemoryVolume, RoutedKind};
use std::sync::{Condvar, Mutex};

/// How long a test lets the routing disk take.
const DEADLINE: Duration = Duration::from_millis(100);

/// How long a test waits on `resolve` before calling it hung: well past
/// [`DEADLINE`], well short of a hung mount.
const OUTER: Duration = Duration::from_secs(5);

/// A share whose every `stat` hangs until the test ends.
struct ShareThatNeverAnswers {
    released: Arc<(Mutex<bool>, Condvar)>,
}

impl ShareThatNeverAnswers {
    fn hang(&self) {
        let (released, wake) = &*self.released;
        let mut done = released.lock_ignore_poison();
        while !*done {
            done = wake
                .wait(done)
                .expect("the release condvar's mutex is never poisoned: nothing panics holding it");
        }
    }
}

impl RoutingDisk for ShareThatNeverAnswers {
    fn confirm_archive(
        &self,
        _confirmer: &ArchiveConfirmer,
        _path: &AppPath,
    ) -> Option<(AppPathBuf, RelativeAppPathBuf, ArchiveFormat)> {
        self.hang();
        None
    }

    fn canonicalize(&self, _path: &Path) -> Option<PathBuf> {
        self.hang();
        None
    }
}

/// Lets the hung blocking threads go when the test ends (on unwind too), so the
/// runtime's shutdown doesn't wait on them.
struct Release(Arc<(Mutex<bool>, Condvar)>);

impl Drop for Release {
    fn drop(&mut self) {
        let (released, wake) = &*self.0;
        *released.lock_ignore_poison() = true;
        wake.notify_all();
    }
}

fn manager_over_a_hung_share() -> (VolumeManager, Release) {
    let released = Arc::new((Mutex::new(false), Condvar::new()));
    let disk = Arc::new(ShareThatNeverAnswers {
        released: Arc::clone(&released),
    });
    (VolumeManager::with_routing_disk(disk, DEADLINE), Release(released))
}

#[tokio::test]
async fn a_zip_path_on_a_hung_share_resolves_undecided_within_the_deadline() {
    let (manager, _release) = manager_over_a_hung_share();
    // An OS mount is a local-FS parent: the archive confirm is a `stat` on it.
    manager.register(
        &test_volume_id("share"),
        Arc::new(InMemoryVolume::new("Share").with_local_fs_access()),
    );

    let path = app_path!("/Volumes/share/bundle.zip/docs/readme.txt");
    let resolved = tokio::time::timeout(OUTER, manager.resolve("share", path))
        .await
        .expect("resolve must answer at the routing deadline, not when the share does");

    assert!(!resolved.is_routed());
    assert_eq!(
        resolved.unconfirmed,
        Some(RoutedKind::Archive),
        "a write refuses rather than guess what the share holds"
    );
    assert_eq!(resolved.volume.expect("the share itself").name(), "Share");
}

/// What Enter asks before it browses an archive whose extension the person added: a
/// confirm that outran the deadline is UNDECIDED, so the pane browses and shows the
/// drive's own wait (with Try again) rather than opening the file as if it were plain.
#[tokio::test]
async fn the_writability_of_an_archive_on_a_hung_share_is_undecided_within_the_deadline() {
    let (manager, _release) = manager_over_a_hung_share();
    manager.register(
        &test_volume_id("share"),
        Arc::new(InMemoryVolume::new("Share").with_local_fs_access()),
    );

    let answer = tokio::time::timeout(
        OUTER,
        manager.archive_writability("share", app_path!("/Volumes/share/bundle.zip")),
    )
    .await
    .expect("the answer comes at the routing deadline, not when the share does");
    assert_eq!(answer, super::super::ArchiveWritability::Undecided);
}

#[tokio::test]
async fn the_archive_predicates_on_a_hung_share_answer_within_the_deadline() {
    let (manager, _release) = manager_over_a_hung_share();
    manager.register(
        &test_volume_id("share"),
        Arc::new(InMemoryVolume::new("Share").with_local_fs_access()),
    );

    let path = app_path!("/Volumes/share/bundle.zip/docs/readme.txt");
    let inside = tokio::time::timeout(OUTER, manager.path_is_inside_archive("share", path))
        .await
        .expect("the predicate must answer at the routing deadline");
    assert!(!inside);
}

#[tokio::test]
#[cfg(unix)] // `LocalVolume` over a real folder (windows-port plan).
async fn a_git_portal_path_on_a_hung_share_routes_within_the_deadline() {
    let dir = cmdr_fs::testing::AppTestDir::new("routing-disk");
    let (manager, _release) = manager_over_a_hung_share();
    manager.register(
        &test_volume_id("share"),
        Arc::new(cmdr_local::LocalVolume::local_folder(
            "Share",
            dir.native(),
            volume_host(),
        )),
    );
    git::wiring::set_virtual_portal_enabled(true);

    let path = dir.native().join("repo/.git/branches");
    let resolved = tokio::time::timeout(
        OUTER,
        manager.resolve("share", &crate::test_support::native_app_path(&path)),
    )
    .await
    .expect("resolve must answer at the routing deadline, not when the share does");

    // The portal decides from the path's text; only its ID's canonical spelling
    // needed the disk, so it keys on the lexical root instead.
    assert_eq!(resolved.routed, Some(RoutedKind::GitPortal));
}

//! Unit tests for `naming.rs` (the volume-side ` (N)` namer), split out as a
//! `#[path]` child so the module itself stays readable. `super::` here is
//! `naming` and `super::super::` is `volume`, the same one-level-shallower rule
//! every other `*_tests.rs` in this directory follows.

use super::*;
use cmdr_fs::app_path;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::InMemoryVolume;
use std::path::Path;

/// The pick a search that finds one answers with.
async fn find_unique_volume_name(
    dest: &Arc<dyn Volume>,
    path: &AppPath,
    is_directory: bool,
    claimed: &ClaimedNames,
) -> ClaimedName {
    let pick = super::find_unique_volume_name(dest, path, is_directory, claimed, &Runtime::current()).await;
    pick.expect("a free name")
}

// ======================================================================
// find_unique_volume_name — TOCTOU reservation on local-FS dest volumes
// ======================================================================
//
// Volume-side sibling of `unique_name::find_unique_name`. For a Rename
// resolution the chosen `name (N)` must be atomically RESERVED with an
// `O_CREAT|O_EXCL` placeholder when the destination volume is backed by a
// local filesystem (`local_path().is_some()`), so a concurrent writer
// (second Cmdr op, cloud-sync agent, backup tool) can't land a file at the
// same name between our pick and the streaming write. A probe alone would
// leave a TOCTOU window. Mirrors the reservation suite in `unique_name_tests.rs`.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_fs_rename_reserves_the_chosen_name_on_disk() {
    use cmdr_local::LocalVolume;
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("notes.txt");
    std::fs::write(&target, b"original").unwrap();

    let vol: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "dst",
        temp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));

    let claimed = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        false,
        &ClaimedNames::default(),
    )
    .await;
    let unique = claimed.path;

    assert_eq!(unique.file_name().unwrap(), "notes (1).txt");
    // The O_EXCL placeholder must already exist on disk after the call.
    assert!(
        crate::testing::start_native_of(&unique).exists(),
        "reservation must create the placeholder on a local-FS dest"
    );
    // And the caller is TOLD, because it owes taking the placeholder back if its
    // write never happens.
    assert!(
        claimed.reserved_on_disk,
        "a reservation that put a file on disk has to say so"
    );
    // A second call escalates to (2), proving the first reservation persisted.
    let next = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(next.file_name().unwrap(), "notes (2).txt");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_fs_rename_keeps_extension_in_the_right_place() {
    use cmdr_local::LocalVolume;
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("report.pdf");
    std::fs::write(&target, b"x").unwrap();

    let vol: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "dst",
        temp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let unique = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "report (1).pdf");
    assert!(
        crate::testing::start_native_of(&unique).exists(),
        "reservation must create the placeholder"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_local_dest_does_not_reserve_a_placeholder() {
    // MTP / SMB / InMemory have no exclusive-create semantics here
    // (`local_path()` is `None`), so the function must NOT try to touch the
    // real local FS. It returns the next free name based on `exists()`,
    // accepting the documented narrow residual window.
    let dst = Arc::new(InMemoryVolume::new("dst"));
    dst.create_file(app_path!("/notes.txt"), b"old").await.unwrap();
    let dst_dyn: Arc<dyn Volume> = dst.clone();

    let claimed = find_unique_volume_name(
        &dst_dyn,
        &crate::testing::app_path_of(Path::new("/notes.txt")),
        false,
        &ClaimedNames::default(),
    )
    .await;
    let unique = claimed.path;
    assert_eq!(unique.file_name().unwrap(), "notes (1).txt");
    // No placeholder was created on the in-memory volume.
    assert!(
        !dst.exists(&unique).await,
        "non-local dest must not pre-create the renamed name"
    );
    // So nothing owes a cleanup, and a caller that deleted this name would be
    // deleting something it never created.
    assert!(!claimed.reserved_on_disk, "a probed name reserved nothing");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_fs_rename_continues_a_trailing_sequence() {
    // The volume namer shares `cmdr_fs::numbered_names` with
    // the local-FS namer, so a name that already ends in ` (N)` continues the
    // series here too instead of nesting into `notes (1) (1).txt`.
    use cmdr_local::LocalVolume;
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("notes (1).txt");
    std::fs::write(&target, b"original").unwrap();

    let vol: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "dst",
        temp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));

    let unique = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "notes (2).txt");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_local_dest_continues_a_trailing_sequence_too() {
    // The `exists()`-probe branch takes the same route through the shared
    // convention, so MTP / SMB dests number identically to local ones.
    let dst = Arc::new(InMemoryVolume::new("dst"));
    dst.create_file(app_path!("/notes (1).txt"), b"old").await.unwrap();
    let dst_dyn: Arc<dyn Volume> = dst.clone();

    let unique = find_unique_volume_name(
        &dst_dyn,
        &crate::testing::app_path_of(Path::new("/notes (1).txt")),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "notes (2).txt");
}

/// A DIRECTORY never takes the `O_CREAT|O_EXCL` reservation, even on a local-FS
/// destination: the placeholder is a file, and one sitting where the copy is
/// about to create a directory makes the merge walker's `create_directory`
/// report `AlreadyExists` and try to merge into it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_directory_name_is_never_reserved_with_a_file_placeholder() {
    use cmdr_local::LocalVolume;
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("docs");
    std::fs::create_dir(&target).unwrap();

    let vol: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "dst",
        temp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));

    let unique = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        true,
        &ClaimedNames::default(),
    )
    .await
    .path;

    assert_eq!(unique.file_name().unwrap(), "docs (1)");
    assert!(
        !crate::testing::start_native_of(&unique).exists(),
        "the picked directory name must be left free for the merge walker to create"
    );
}

/// A directory has no extension, so `is_directory` picks the candidate KIND too:
/// the number goes after the whole name, never inside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dot_in_a_directory_name_is_part_of_the_name_on_a_volume() {
    let dst = Arc::new(InMemoryVolume::new("dst"));
    dst.create_directory(app_path!("/backup.2024")).await.unwrap();
    let dst_dyn: Arc<dyn Volume> = dst.clone();

    let unique = find_unique_volume_name(
        &dst_dyn,
        &crate::testing::app_path_of(Path::new("/backup.2024")),
        true,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "backup.2024 (1)");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_numeric_parenthetical_is_not_a_sequence_on_a_volume() {
    let dst = Arc::new(InMemoryVolume::new("dst"));
    dst.create_file(app_path!("/Report (final).pdf"), b"old").await.unwrap();
    let dst_dyn: Arc<dyn Volume> = dst.clone();

    let unique = find_unique_volume_name(
        &dst_dyn,
        &crate::testing::app_path_of(Path::new("/Report (final).pdf")),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "Report (final) (1).pdf");
}

// ======================================================================
// The operation's own ledger: names on their way, and names handed out
// ======================================================================

/// An empty folder with a local path, and a volume without one.
fn both_destinations() -> (tempfile::TempDir, [Arc<dyn Volume>; 2]) {
    let temp = tempfile::TempDir::new().unwrap();
    let local = cmdr_local::LocalVolume::local_folder(
        "dst",
        temp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    );
    (temp, [Arc::new(local), Arc::new(InMemoryVolume::new("dst"))])
}

/// Every incoming number is stepped past, however long the series, and the destination
/// is asked about none of them (a thousand questions is where the namer gives up).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pick_steps_past_a_long_series_of_incoming_names() {
    let (_temp, destinations) = both_destinations();
    for dest in destinations {
        dest.create_file(app_path!("/trip (1).jpg"), b"old").await.unwrap();
        let claimed = ClaimedNames::default();
        let incoming: Vec<String> = (1..=1500).map(|n| format!("trip ({n}).jpg")).collect();
        let incoming = incoming.iter().map(|name| ListedName::new(name).unwrap());
        expect_incoming(&claimed, &dest, app_path!("/"), incoming);

        for expected in ["trip (1501).jpg", "trip (1502).jpg"] {
            let pick = find_unique_volume_name(&dest, app_path!("/trip (1).jpg"), false, &claimed).await;
            assert_eq!(pick.path.file_name().unwrap(), expected);
        }
    }
}

/// ❗ What the namer found taken is somebody else's: the ledger calls only the pick its own,
/// or an item meeting the person's `notes (1).txt` would be skipped without a question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_found_taken_is_not_one_the_operation_handed_out() {
    let (_temp, destinations) = both_destinations();
    for dest in destinations {
        for taken in [app_path!("/notes.txt"), app_path!("/notes (1).txt")] {
            dest.create_file(taken, b"old").await.unwrap();
        }
        let claimed = ClaimedNames::default();
        let pick = find_unique_volume_name(&dest, app_path!("/notes.txt"), false, &claimed).await;

        assert_eq!(pick.path, *app_path!("/notes (2).txt"));
        assert!(claimed.picked_on_volume(&pick.path).await.is_some());
        assert!(claimed.picked_on_volume(app_path!("/notes (1).txt")).await.is_none());
        assert!(
            claimed.picked_on_volume(app_path!("/Notes (2).txt")).await.is_none(),
            "another name"
        );
    }
}

/// A disk that takes its time over one placeholder holds up nobody but whoever would land on
/// that very name, who hears how it ended.
#[tokio::test]
async fn a_name_being_reserved_holds_up_only_itself() {
    let (slow, other) = (app_path!("/a (1).txt"), app_path!("/b (1).txt"));
    for ours in [Some(true), Some(false), None] {
        let claimed = ClaimedNames::default();
        let reserving = claimed.start_reserving(slow).expect("a free name");

        assert!(claimed.is_spoken_for_on_volume(slow));
        assert!(claimed.start_reserving(slow).is_none(), "no second pick gets it");
        claimed.expect_on_volume([app_path!("/c (1).txt").to_owned()].into_iter());
        assert!(claimed.claim_on_volume(other, false));
        let mut meeting_other = Box::pin(claimed.picked_on_volume(other));
        assert!(matches!(
            futures_util::poll!(meeting_other.as_mut()),
            std::task::Poll::Ready(Some(_))
        ));
        let mut meeting_slow = Box::pin(claimed.picked_on_volume(slow));
        assert!(futures_util::poll!(meeting_slow.as_mut()).is_pending());

        match ours {
            Some(true) => reserving.hand_out(slow, false),
            Some(false) => reserving.found_taken(),
            None => drop(reserving),
        }
        assert_eq!(meeting_slow.await.is_some(), ours == Some(true), "{ours:?}");
        assert_eq!(claimed.is_spoken_for_on_volume(slow), ours.is_some(), "{ours:?}");
    }
}

/// A pick abandoned while its disk was still creating the placeholder leaves nothing behind, and
/// takes nothing somebody else wrote into it.
#[test]
fn a_placeholder_nobody_holds_goes_again_while_its_empty() {
    let temp = tempfile::TempDir::new().unwrap();
    let at = temp.path().join("a (1).txt");
    let made = FreshPlaceholder::create(at.clone()).unwrap().unwrap();
    assert!(at.exists());
    drop(made);
    assert!(!at.exists());

    let made = FreshPlaceholder::create(at.clone()).unwrap().unwrap();
    std::fs::write(&at, "THEIRS").unwrap();
    drop(made);
    assert_eq!(std::fs::read_to_string(&at).unwrap(), "THEIRS");

    std::fs::remove_file(&at).unwrap();
    FreshPlaceholder::create(at.clone()).unwrap().unwrap().keep();
    assert!(at.exists(), "the op's ledger has it");
}

/// A volume that counts how often it's asked whether a name exists, and may say yes to all.
struct Asked {
    inner: Arc<InMemoryVolume>,
    times: std::sync::atomic::AtomicUsize,
    always_taken: bool,
}

crate::forward_volume_methods!(impl Volume for Asked, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn exists<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> std::pin::Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        self.times.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Box::pin(async move { self.always_taken || self.inner.exists(path).await })
    }
});

fn asked(always_taken: bool) -> (Arc<Asked>, Arc<dyn Volume>) {
    let asked = Arc::new(Asked {
        inner: Arc::new(InMemoryVolume::new("dst")),
        times: std::sync::atomic::AtomicUsize::new(0),
        always_taken,
    });
    (Arc::clone(&asked), asked)
}

/// Each round trip counts on a phone or a slow share, so a name one pick found taken isn't asked
/// about by the next.
#[tokio::test]
async fn a_name_found_taken_is_asked_about_once() {
    let (volume, dest) = asked(false);
    for n in 1..=40 {
        let path = format!("/trip ({n}).jpg");
        dest.create_file(AppPath::from_normalized(&path).unwrap(), b"old")
            .await
            .unwrap();
    }
    let claimed = ClaimedNames::default();
    for n in 41..=50 {
        let pick = find_unique_volume_name(&dest, app_path!("/trip (1).jpg"), false, &claimed).await;
        assert_eq!(pick.path.file_name().unwrap(), &*format!("trip ({n}).jpg"));
    }
    // `trip (2).jpg` to `trip (40).jpg`, and each pick's own name.
    assert_eq!(volume.times.load(std::sync::atomic::Ordering::Relaxed), 39 + 10);
}

/// Every search ends, and one that ends with no name found hands out none.
#[tokio::test]
async fn a_search_with_no_name_to_give_ends_without_one() {
    let (volume, dest) = asked(true);
    let runtime = Runtime::current();
    let claimed = ClaimedNames::default();
    let search = |path, dest| super::find_unique_volume_name(dest, path, false, &claimed, &runtime);
    assert!(search(app_path!("/a.txt"), &dest).await.is_none());
    assert_eq!(
        volume.times.load(std::sync::atomic::Ordering::Relaxed),
        MOST_NAMES_ASKED
    );

    // The last number there is goes to the first of two.
    let (_, dest) = asked(false);
    let last = app_path!("/a (4294967294).txt");
    let pick = search(last, &dest).await.expect("one number left");
    assert_eq!(pick.path, *app_path!("/a (4294967295).txt"));
    assert!(search(last, &dest).await.is_none());
}

#[test]
fn only_a_name_a_pick_could_take_is_numbered() {
    for name in ["a (1).txt", "a (12)", "v1.2 (3)", "a (1).tar"] {
        assert!(is_numbered(name), "{name}");
    }
    for name in [
        "a.txt",
        "a(1).txt",
        "a (final).txt",
        "a (1).tar.gz",
        "a (1) b.txt",
        "..",
    ] {
        assert!(!is_numbered(name), "{name}");
    }
}

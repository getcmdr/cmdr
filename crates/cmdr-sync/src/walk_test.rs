use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::volume::{Volume, VolumeError};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::model::{ChildState, CompareOptions, NodeId, NodeKind, SyncSide, SyncTree};
use crate::test_volume::{ScriptedVolume, path};

#[allow(
    clippy::disallowed_methods,
    reason = "a test runs on tokio's runtime; the host hands the real walk its own"
)]
fn runtime() -> Runtime {
    tokio::runtime::Handle::current()
}

struct Walked {
    trees: Result<(SyncTree, SyncTree), WalkError>,
    progress: Vec<WalkProgress>,
}

async fn walk_with(
    left: (Arc<ScriptedVolume>, &str),
    right: (Arc<ScriptedVolume>, &str),
    options: &CompareOptions,
    cancel: &CancellationToken,
) -> Walked {
    let progress = Mutex::new(Vec::new());
    let on_progress = |p: WalkProgress| progress.lock().expect("progress").push(p);
    let left_volume: Arc<dyn Volume> = left.0;
    let right_volume: Arc<dyn Volume> = right.0;
    let trees = walk_pair(
        (left_volume, path(left.1)),
        (right_volume, path(right.1)),
        options,
        &runtime(),
        cancel,
        &on_progress,
    )
    .await;
    Walked {
        trees,
        progress: progress.into_inner().expect("progress"),
    }
}

async fn walk(left: (Arc<ScriptedVolume>, &str), right: (Arc<ScriptedVolume>, &str)) -> Walked {
    walk_with(left, right, &CompareOptions::default(), &CancellationToken::new()).await
}

/// `id`'s children's names, sorted (a listing's order is the volume's).
fn names(tree: &SyncTree, id: NodeId) -> Vec<String> {
    let mut names: Vec<String> = tree.children(id).map(|child| tree.node(child).name.clone()).collect();
    names.sort();
    names
}

/// The node at `/`-separated `rel` below the root.
fn at(tree: &SyncTree, rel: &str) -> NodeId {
    rel.split('/').fold(tree.root(), |dir, name| {
        tree.children(dir)
            .find(|child| tree.node(*child).name == name)
            .unwrap_or_else(|| panic!("no {name} in {rel}"))
    })
}

async fn empty_side() -> (Arc<ScriptedVolume>, &'static str) {
    (ScriptedVolume::new().folder("/E").await.shared(), "/E")
}

#[tokio::test]
async fn both_trees_come_back_whole_with_sizes_and_times() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .file("/L/a.txt", b"hello")
        .await
        .folder("/L/sub")
        .await
        .file("/L/sub/b.txt", b"bb")
        .await
        .folder("/L/sub/deep")
        .await
        .file("/L/sub/deep/c.txt", b"ccc")
        .await
        .shared();
    let right = ScriptedVolume::new()
        .folder("/R")
        .await
        .file("/R/a.txt", b"hey")
        .await
        .folder("/R/sub")
        .await
        .shared();

    let (left, right) = walk((left, "/L"), (right, "/R")).await.trees.unwrap();

    assert_eq!(names(&left, left.root()), ["a.txt", "sub"]);
    assert_eq!(names(&left, at(&left, "sub")), ["b.txt", "deep"]);
    assert_eq!(names(&left, at(&left, "sub/deep")), ["c.txt"]);
    assert_eq!(left.child_state(at(&left, "sub/deep")), ChildState::Read);
    let file = left.node(at(&left, "sub/deep/c.txt"));
    assert_eq!(
        (file.kind, file.size, file.mtime),
        (NodeKind::File, Some(3), Some(2_000))
    );
    let folder = left.node(at(&left, "sub"));
    assert_eq!((folder.kind, folder.size), (NodeKind::Dir, None));
    assert_eq!(left.node_count(), 6, "the root and five entries");

    assert_eq!(names(&right, right.root()), ["a.txt", "sub"]);
    assert_eq!(
        right.child_state(at(&right, "sub")),
        ChildState::Read,
        "read, and empty"
    );
    assert_eq!(right.node(at(&right, "a.txt")).size, Some(3));
}

#[tokio::test]
async fn hidden_entries_are_read_only_when_asked_for() {
    let volume = || async {
        ScriptedVolume::new()
            .folder("/L")
            .await
            .file("/L/.env", b"x")
            .await
            .folder("/L/.config")
            .await
            .file("/L/.config/inside", b"x")
            .await
            .file("/L/seen", b"x")
            .await
            .shared()
    };

    let walked = walk((volume().await, "/L"), empty_side().await).await;
    let (left, _) = walked.trees.unwrap();
    assert_eq!(names(&left, left.root()), ["seen"]);

    let options = CompareOptions {
        include_hidden: true,
        ..CompareOptions::default()
    };
    let walked = walk_with(
        (volume().await, "/L"),
        empty_side().await,
        &options,
        &CancellationToken::new(),
    )
    .await;
    let (left, _) = walked.trees.unwrap();
    assert_eq!(names(&left, left.root()), [".config", ".env", "seen"]);
    assert_eq!(names(&left, at(&left, ".config")), ["inside"]);
}

/// OS junk stays out even with hidden entries in, and a FOLDER with a junk-shaped
/// name is the person's own.
#[tokio::test]
async fn os_junk_and_apple_double_sidecars_stay_out() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .file("/L/photo.jpg", b"x")
        .await
        .file("/L/._photo.jpg", b"sidecar")
        .await
        .file("/L/.DS_Store", b"x")
        .await
        .file("/L/Thumbs.db", b"x")
        .await
        .folder("/L/._kept")
        .await
        .shared();
    let options = CompareOptions {
        include_hidden: true,
        ..CompareOptions::default()
    };

    let walked = walk_with((left, "/L"), empty_side().await, &options, &CancellationToken::new()).await;

    let (left, _) = walked.trees.unwrap();
    assert_eq!(names(&left, left.root()), ["._kept", "photo.jpg"]);
}

#[tokio::test]
async fn a_symlink_is_a_leaf_never_followed() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .folder("/L/real")
        .await
        .file("/L/real/inside", b"x")
        .await
        .symlink("/L/to_real", "/L/real")
        .symlink("/L/to_root", "/L")
        .shared();

    let (left, _) = walk((left, "/L"), empty_side().await).await.trees.unwrap();

    assert_eq!(names(&left, left.root()), ["real", "to_real", "to_root"]);
    for link in ["to_real", "to_root"] {
        let id = at(&left, link);
        assert_eq!(left.node(id).kind, NodeKind::Symlink, "{link}");
        assert_eq!(left.children(id).count(), 0, "{link}");
    }
}

/// Samba lists `loop -> ..` as a plain folder; its node, the one the walk is
/// already inside, stops it on the first lap, and the folder reads as unknown.
#[tokio::test]
async fn a_folder_that_loops_back_up_the_path_is_unreadable_not_endless() {
    let left = ScriptedVolume::new()
        .like_samba()
        .folder("/L")
        .await
        .folder("/L/a")
        .await
        .file("/L/a/f", b"x")
        .await
        .folder("/L/a/loop")
        .await
        .alias("/L/a/loop", "/L")
        .shared();

    let walked = walk((left, "/L"), empty_side().await).await;

    let (left, _) = walked.trees.unwrap();
    assert_eq!(names(&left, at(&left, "a")), ["f", "loop"]);
    assert_eq!(left.child_state(at(&left, "a/loop")), ChildState::Unreadable);
    let last_left = walked.progress.iter().rev().find(|p| p.side == SyncSide::Left).unwrap();
    assert_eq!(last_left.unreadable, 1);
}

/// Samba lists a link to a folder elsewhere as a plain folder. Where a stat calls
/// it a link (Samba 4.23+), the walk never goes in: the folder reads as unknown,
/// so no delete of a mirror reaches the files it points at.
#[tokio::test]
async fn a_folder_row_a_stat_calls_a_link_is_never_entered_where_listings_hide_links() {
    let left = ScriptedVolume::new()
        .like_samba()
        .folder("/L")
        .await
        .folder("/L/real")
        .await
        .file("/L/real/r", b"x")
        .await
        .folder("/L/linked")
        .await
        .folder("/Elsewhere")
        .await
        .file("/Elsewhere/precious", b"x")
        .await
        .alias("/L/linked", "/Elsewhere")
        .stat_says_link("/L/linked")
        .shared();

    let walked = walk((left, "/L"), empty_side().await).await;

    let (left, _) = walked.trees.unwrap();
    assert_eq!(left.child_state(at(&left, "linked")), ChildState::Unreadable);
    assert_eq!(left.children(at(&left, "linked")).count(), 0);
    assert_eq!(names(&left, at(&left, "real")), ["r"], "a real folder is entered");
}

/// Where listings mark every link, a folder row is a folder: no stat per folder.
#[tokio::test]
async fn a_walk_asks_no_stat_where_listings_mark_links() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .folder("/L/real")
        .await
        .file("/L/real/r", b"x")
        .await
        .shared();
    let seen = Arc::clone(&left.seen);

    let (left, _) = walk((left, "/L"), empty_side().await).await.trees.unwrap();

    assert_eq!(names(&left, at(&left, "real")), ["r"]);
    assert_eq!(seen.kind_asks.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn hidden_and_junk_entries_mark_their_folder_as_holding_more() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .folder("/L/proj")
        .await
        .file("/L/proj/.env", b"x")
        .await
        .folder("/L/proj/.git")
        .await
        .folder("/L/plain")
        .await
        .file("/L/plain/a", b"x")
        .await
        .folder("/L/junky")
        .await
        .file("/L/junky/.DS_Store", b"x")
        .await
        .shared();

    let (left, _) = walk((left, "/L"), empty_side().await).await.trees.unwrap();

    assert!(left.left_out(at(&left, "proj")));
    assert!(left.left_out(at(&left, "junky")));
    assert!(!left.left_out(at(&left, "plain")));
    assert!(!left.left_out(left.root()));
}

#[tokio::test]
async fn the_second_row_of_one_name_on_a_mounted_share_is_marked_and_never_entered() {
    let rows = ["/L/cafe\u{301}.txt", "/L/cafe\u{301}", "/L/plain"];
    let volume = || async {
        ScriptedVolume::new()
            .folder("/L")
            .await
            .file(rows[0], b"x")
            .await
            .folder(rows[1])
            .await
            .file("/L/cafe\u{301}/inside", b"x")
            .await
            .file(rows[2], b"x")
            .await
            .mounted_listing_twice(&rows[..2])
            .shared()
    };

    let (left, _) = walk((volume().await, "/L"), empty_side().await).await.trees.unwrap();

    let children: Vec<NodeId> = left.children(left.root()).collect();
    assert_eq!(children.len(), 5);
    for name in ["cafe\u{301}.txt", "cafe\u{301}"] {
        let marks: Vec<(bool, ChildState)> = (children.iter())
            .filter(|&&id| left.node(id).name == name)
            .map(|&id| (left.unreached(id), left.child_state(id)))
            .collect();
        assert_eq!(
            marks.iter().map(|mark| mark.0).collect::<Vec<_>>(),
            [false, true],
            "{name}"
        );
        assert_eq!(marks[1].1, ChildState::NotRead);
    }
    assert!(!left.unreached(at(&left, "plain")));
}

#[tokio::test]
async fn an_unreadable_subfolder_is_unknown_and_the_walk_goes_on() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .folder("/L/locked")
        .await
        .file("/L/locked/secret", b"x")
        .await
        .folder("/L/open")
        .await
        .file("/L/open/f", b"x")
        .await
        .failing_list("/L/locked")
        .shared();

    let walked = walk((left, "/L"), empty_side().await).await;

    let (left, _) = walked.trees.unwrap();
    assert_eq!(left.child_state(at(&left, "locked")), ChildState::Unreadable);
    assert_eq!(left.children(at(&left, "locked")).count(), 0);
    assert_eq!(names(&left, at(&left, "open")), ["f"]);
    let last_left = walked.progress.iter().rev().find(|p| p.side == SyncSide::Left).unwrap();
    assert_eq!(last_left.unreadable, 1);
}

/// A phone can name an item in any folder and then not describe it. What the side doesn't list isn't
/// known to be missing from it then, so nothing the other side holds alone reads as extra.
#[tokio::test]
async fn a_side_that_turns_out_to_list_short_deep_down_may_hold_more() {
    let phone = ScriptedVolume::new()
        .folder("/L")
        .await
        .folder("/L/trip")
        .await
        .file("/L/trip/shown.jpg", b"a")
        .await
        .short_list("/L/trip")
        .shared();

    let (left, right) = walk((phone, "/L"), empty_side().await).await.trees.unwrap();

    assert!(left.may_hold_more());
    assert!(!right.may_hold_more());
}

#[tokio::test]
async fn a_missing_root_is_a_typed_error_naming_its_side() {
    let right = ScriptedVolume::new().shared();

    let walked = walk(empty_side().await, (right, "/gone")).await;

    assert!(
        matches!(
            walked.trees,
            Err(WalkError::RootUnreadable {
                side: SyncSide::Right,
                error: VolumeError::NotFound(_)
            })
        ),
        "{:?}",
        walked.trees.err()
    );
}

#[tokio::test]
async fn a_root_that_is_a_file_is_a_typed_error() {
    let left = ScriptedVolume::new().file("/f", b"x").await.shared();

    let walked = walk((left, "/f"), empty_side().await).await;

    assert!(matches!(
        walked.trees,
        Err(WalkError::RootUnreadable {
            side: SyncSide::Left,
            error: VolumeError::NotADirectory(_)
        })
    ));
}

#[tokio::test]
async fn an_unreadable_root_is_a_typed_error_too() {
    let left = ScriptedVolume::new().folder("/L").await.failing_list("/L").shared();

    let walked = walk((left, "/L"), empty_side().await).await;

    assert!(matches!(
        walked.trees,
        Err(WalkError::RootUnreadable {
            side: SyncSide::Left,
            error: VolumeError::PermissionDenied { .. }
        })
    ));
}

#[tokio::test]
async fn subfolders_off_reads_only_the_roots() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .file("/L/a", b"x")
        .await
        .folder("/L/sub")
        .await
        .file("/L/sub/b", b"x")
        .await
        .shared();
    let options = CompareOptions {
        subfolders: false,
        ..CompareOptions::default()
    };

    let walked = walk_with((left, "/L"), empty_side().await, &options, &CancellationToken::new()).await;

    let (left, _) = walked.trees.unwrap();
    assert_eq!(names(&left, left.root()), ["a", "sub"]);
    assert_eq!(left.child_state(at(&left, "sub")), ChildState::NotRead);
}

/// A listing that never answers is given up on once it has been silent for the
/// stall limit (tokio's paused clock waits it out at once), and the read itself is
/// told to stop, never dropped.
#[tokio::test(start_paused = true)]
async fn a_listing_that_goes_silent_is_unreadable_after_the_stall_limit() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .folder("/L/dead")
        .await
        .folder("/L/fine")
        .await
        .silent_list("/L/dead")
        .shared();

    let walked = walk((Arc::clone(&left), "/L"), empty_side().await).await;

    let (tree, _) = walked.trees.unwrap();
    assert_eq!(tree.child_state(at(&tree, "dead")), ChildState::Unreadable);
    assert_eq!(tree.child_state(at(&tree, "fine")), ChildState::Read);
    // allowed-test-sleep: virtual time (`start_paused`): one tick lets the dropped listing's task observe its drop, no wall-clock wait
    cmdr_fs::rt::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(
        left.seen.listings_in_flight.load(Ordering::SeqCst),
        0,
        "the detached listing stopped"
    );
}

#[tokio::test(start_paused = true)]
async fn cancel_ends_the_walk_and_stops_the_listings_in_flight() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .folder("/L/slow")
        .await
        .silent_list("/L/slow")
        .shared();
    let cancel = CancellationToken::new();
    let canceller = cancel.clone();
    drop(runtime().spawn(async move {
        // allowed-test-sleep: the canceller's head start is the subject: the cancel must land while a silent listing is in flight (virtual time, `start_paused`)
        cmdr_fs::rt::time::sleep(Duration::from_secs(5)).await;
        canceller.cancel();
    }));

    let walked = walk_with(
        (Arc::clone(&left), "/L"),
        empty_side().await,
        &CompareOptions::default(),
        &cancel,
    )
    .await;

    assert!(matches!(walked.trees, Err(WalkError::Cancelled)));
    // allowed-test-sleep: virtual time (`start_paused`): one tick lets the cancelled listing's task observe its drop, no wall-clock wait
    cmdr_fs::rt::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(left.seen.listings_in_flight.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn a_single_pipe_volume_lists_one_folder_at_a_time() {
    let mut phone = ScriptedVolume::new().ops(1).list_delay(Duration::from_millis(50));
    let mut wide = ScriptedVolume::new().list_delay(Duration::from_millis(50));
    phone = phone.folder("/P").await;
    wide = wide.folder("/W").await;
    for i in 0..20 {
        phone = phone.folder(&format!("/P/d{i}")).await;
        wide = wide.folder(&format!("/W/d{i}")).await;
    }
    let (phone, wide) = (phone.shared(), wide.shared());

    let walked = walk((Arc::clone(&phone), "/P"), (Arc::clone(&wide), "/W")).await;

    assert!(walked.trees.is_ok());
    assert_eq!(phone.seen.most_listings_in_flight.load(Ordering::SeqCst), 1);
    let wide_most = wide.seen.most_listings_in_flight.load(Ordering::SeqCst);
    assert!((2..=LISTINGS_PER_SIDE).contains(&wide_most), "{wide_most}");
}

#[tokio::test]
async fn progress_reports_each_sides_final_totals() {
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .file("/L/a", b"12345")
        .await
        .folder("/L/sub")
        .await
        .file("/L/sub/b", b"123")
        .await
        .shared();
    let right = ScriptedVolume::new()
        .folder("/R")
        .await
        .file("/R/c", b"1")
        .await
        .shared();

    let walked = walk((left, "/L"), (right, "/R")).await;

    let last = |side| *walked.progress.iter().rev().find(|p| p.side == side).unwrap();
    assert_eq!(
        last(SyncSide::Left),
        WalkProgress {
            side: SyncSide::Left,
            folders: 1,
            files: 2,
            bytes: 8,
            unreadable: 0
        }
    );
    assert_eq!(
        last(SyncSide::Right),
        WalkProgress {
            side: SyncSide::Right,
            folders: 0,
            files: 1,
            bytes: 1,
            unreadable: 0
        }
    );
}

/// #2224: a share the OS mounted calls `up -> ..` a folder, whether or not its folder ids can
/// tell. Walked, a mirror would delete the files above the compared folder as extras, one lap
/// after another; unknown, no run acts inside it.
#[tokio::test]
async fn a_hidden_link_back_up_on_a_mounted_share_is_unknown_and_never_entered() {
    use cmdr_fs::testing::{FolderIds, TestDir, hide_links_under, skip_without_symlinks, symlink};
    if skip_without_symlinks() {
        return;
    }
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let dir = TestDir::new("sync-hidden-loop");
        let album = dir.join("album");
        std::fs::create_dir_all(album.join("sub")).expect("mkdir");
        std::fs::write(dir.join("beside.txt"), b"beside").expect("write");
        std::fs::write(album.join("sub").join("b.txt"), b"bb").expect("write");
        symlink("..", album.join("up")).expect("symlink");
        symlink("..", album.join("sub").join("back")).expect("symlink");
        let _hidden = hide_links_under(&dir, ids);
        let volume: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
            "Share",
            dir.to_path_buf(),
            cmdr_fs::volume::host::VolumeHost::detached(),
        ));
        let root = AppPathBuf::from_native(&album).expect("a native test path");
        let (empty, empty_root) = empty_side().await;

        let (left, _) = walk_pair(
            (volume, root),
            (empty, path(empty_root)),
            &CompareOptions::default(),
            &runtime(),
            &CancellationToken::new(),
            &|_| {},
        )
        .await
        .expect("the walk ends");

        assert_eq!(names(&left, left.root()), ["sub", "up"], "{ids:?}");
        assert_eq!(left.child_state(at(&left, "up")), ChildState::Unreadable, "{ids:?}");
        assert_eq!(names(&left, at(&left, "sub")), ["b.txt", "back"], "{ids:?}");
        assert_eq!(
            left.child_state(at(&left, "sub/back")),
            ChildState::Unreadable,
            "{ids:?}"
        );
    }
}

/// Two links holding the same target are the same link, whatever their dates and the rule; two
/// holding different ones differ even where date and size agree. Only links facing a link are read.
#[tokio::test]
async fn links_facing_each_other_compare_by_what_they_hold() {
    use crate::classify::classify;
    use crate::model::{CompareBy, Verdict};
    let left = ScriptedVolume::new()
        .folder("/L")
        .await
        .symlink("/L/same", "real")
        .symlink("/L/other", "here")
        .symlink("/L/alone", "real")
        .shared();
    let right = ScriptedVolume::new()
        .folder("/R")
        .await
        .symlink("/R/SAME", "real")
        .symlink("/R/other", "there")
        .shared();
    let seen = [Arc::clone(&left.seen), Arc::clone(&right.seen)];

    let (left, right) = walk((left, "/L"), (right, "/R")).await.trees.unwrap();

    assert_eq!(seen.map(|seen| seen.targets_read.load(Ordering::SeqCst)), [2, 2]);
    for by in [CompareBy::DateAndSize, CompareBy::SizeOnly, CompareBy::Content] {
        // Shifted by a day, so no two dates agree.
        for time_offset_secs in [0, 86_400] {
            let options = CompareOptions {
                by,
                time_offset_secs,
                ..CompareOptions::default()
            };
            let pairs = classify(&left, &right, &options);
            let verdict = |name: &str| {
                let row = pairs
                    .iter()
                    .find(|(_, row)| row.left.is_some_and(|id| left.node(id).name == name));
                row.expect("a row").1.verdict
            };
            let what = format!("{by:?}, {time_offset_secs}");
            assert_eq!(verdict("same"), Verdict::Equal, "{what}");
            assert_ne!(verdict("other"), Verdict::Equal, "{what}");
            assert_ne!(verdict("other"), Verdict::Unknown, "{what}");
            assert_eq!(verdict("alone"), Verdict::LeftOnly, "{what}");
        }
    }
}

/// A drive that goes silent over a link's target costs one wait, not one per link, and the pairs
/// compare by date and size.
#[tokio::test(start_paused = true)]
async fn a_silent_target_leaves_the_links_to_their_dates() {
    let side = async |root: &str| {
        let mut volume = ScriptedVolume::new().folder(root).await.silent_targets();
        for n in 0..40 {
            volume = volume.symlink(&format!("{root}/{n}"), "real");
        }
        volume.shared()
    };
    let (left, right) = (side("/L").await, side("/R").await);
    let started = cmdr_fs::rt::time::now();

    let (left, _) = walk((left, "/L"), (right, "/R")).await.trees.unwrap();

    let waited = cmdr_fs::rt::time::now().saturating_duration_since(started);
    assert!(waited < LISTING_STALL_LIMIT * 2, "waited {waited:?}");
    assert_eq!(left.link_target(at(&left, "7")), None);
}

/// One side of `count` links in `/{root}`, each to a target of its own.
async fn side_of_links(root: &str, count: usize, shape: fn(ScriptedVolume) -> ScriptedVolume) -> Arc<ScriptedVolume> {
    let mut volume = shape(ScriptedVolume::new().folder(root).await);
    for n in 0..count {
        volume = volume.symlink(&format!("{root}/{n}"), &format!("real-{n}"));
    }
    volume.shared()
}

/// A server that's gone answers no better the next time: the links left aren't asked about, since
/// each could take a whole timeout.
#[tokio::test]
async fn a_connection_lost_over_a_target_ends_the_asking() {
    let left = side_of_links("/L", 500, ScriptedVolume::lost_at_targets).await;
    let right = side_of_links("/R", 500, |volume| volume).await;
    let (seen, slots) = (Arc::clone(&left.seen), listing_slots(&*left));

    let (left, _) = walk((left, "/L"), (right, "/R")).await.trees.unwrap();

    assert_eq!(left.link_target(at(&left, "7")), None);
    let asked = seen.targets_read.load(Ordering::SeqCst);
    assert!(asked <= slots * 2, "asked too often: {asked}");
}

/// Cancel lands while the targets are still being read.
#[tokio::test(start_paused = true)]
async fn a_cancel_while_targets_are_read_ends_the_walk() {
    let left = side_of_links("/L", 40, ScriptedVolume::silent_targets).await;
    let right = side_of_links("/R", 40, ScriptedVolume::silent_targets).await;
    let seen = Arc::clone(&left.seen);
    let cancel = CancellationToken::new();
    let options = CompareOptions::default();
    let started = cmdr_fs::rt::time::now();

    let (walked, ()) = tokio::join!(walk_with((left, "/L"), (right, "/R"), &options, &cancel), async {
        while seen.targets_read.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    });

    assert!(matches!(walked.trees, Err(WalkError::Cancelled)));
    let waited = cmdr_fs::rt::time::now().saturating_duration_since(started);
    assert!(waited < LISTING_STALL_LIMIT, "waited {waited:?}");
}

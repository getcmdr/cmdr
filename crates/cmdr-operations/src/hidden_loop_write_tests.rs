//! What a move, a merge, a change of attributes, and a tag rename do on a share the OS mounted
//! that calls `up -> ..` a folder (#2224): nothing above the selection is moved, replaced, or
//! changed. Copies are in `hidden_loop_tests.rs`, deletes in `delete/link_delete_tests.rs`.
#![cfg(unix)] // `LocalPosixVolume`, and modes.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::{AttributeChange, BitChange};
use cmdr_fs::testing::{FolderIds, TestDir, hide_links_under, symlink, wait_until_async};
use cmdr_operation_log::types::Initiator;

use crate::event_sinks::CollectorEventSink;
use crate::hidden_loop_tests::mounted_share;
use crate::testing::{TestOperations, app_path_of, app_paths_of};
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::transfer::move_op::move_files_with_progress_inner;
use crate::transfer::volume::{copy_volumes_with_progress, move_within_same_volume_with_progress};
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationConfig};
use crate::{AttributesConfig, AttributesInside};

/// The two ways a mount answers for a folder reached twice.
const IDS: [FolderIds; 2] = [FolderIds::Kept, FolderIds::MadeUpPerPath];

/// share/not-selected.txt, share/album/{a.txt, up -> ..}, and inbox/album/up/there.txt: moved
/// into `inbox`, the album merges, and `up` meets a real folder of its name.
fn album_and_inbox(name: &str) -> TestDir {
    let dir = TestDir::new(name);
    std::fs::create_dir_all(dir.join("share/album")).unwrap();
    std::fs::write(dir.join("share/not-selected.txt"), b"stays").unwrap();
    std::fs::write(dir.join("share/album/a.txt"), b"a").unwrap();
    symlink("..", dir.join("share/album/up")).unwrap();
    std::fs::create_dir_all(dir.join("inbox/album/up")).unwrap();
    std::fs::write(dir.join("inbox/album/up/there.txt"), b"there").unwrap();
    dir
}

/// Only the album's own file moved: the link met a folder, which is a clash the policy settles.
fn only_the_album_moved(dir: &TestDir, what: &str) {
    assert!(dir.join("inbox/album/a.txt").exists(), "{what}: the album merged");
    assert!(
        dir.join("share/not-selected.txt").exists(),
        "{what}: nothing beside the album moves through its link"
    );
    assert_eq!(
        std::fs::read_dir(dir.join("inbox/album/up")).unwrap().count(),
        1,
        "{what}: nor lands in the folder the link met"
    );
    assert!(
        std::fs::symlink_metadata(dir.join("share/album/up")).is_ok(),
        "{what}: a skipped link stays"
    );
}

#[test]
fn a_local_move_never_merges_through_a_hidden_link_back_up() {
    for ids in IDS {
        let dir = album_and_inbox("hidden-loop-merge-local");
        let _hidden = hide_links_under(&dir, ids);
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(200)));

        move_files_with_progress_inner(
            &CollectorEventSink::new(),
            "op-hidden-loop-merge",
            &state,
            &[dir.join("share/album")],
            &dir.join("inbox"),
            &WriteOperationConfig {
                conflict_resolution: ConflictResolution::Skip,
                ..WriteOperationConfig::default()
            },
        )
        .expect("the move finishes");

        only_the_album_moved(&dir, &format!("{ids:?}"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_move_never_merges_through_a_hidden_link_back_up() {
    for ids in IDS {
        let dir = album_and_inbox("hidden-loop-merge-volume");
        let _hidden = hide_links_under(&dir, ids);
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(200)));

        move_within_same_volume_with_progress(
            Arc::new(CollectorEventSink::new()),
            "op-hidden-loop-merge-volume",
            &state,
            mounted_share(&dir),
            &app_paths_of(&[dir.join("share/album")]),
            &app_path_of(&dir.join("inbox")),
            &VolumeCopyConfig {
                conflict_resolution: ConflictResolution::Skip,
                ..VolumeCopyConfig::default()
            },
        )
        .await
        .expect("the move finishes");

        only_the_album_moved(&dir, &format!("{ids:?}"));
    }
}

/// The link itself selected, where the pane's row calls it a folder and one of its name is there:
/// a merge would move everything on the share into that folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_move_of_a_selected_link_back_up_never_merges_through_it() {
    for ids in IDS {
        {
            let dir = album_and_inbox("hidden-loop-merge-selected");
            std::fs::create_dir_all(dir.join("share/inbox/up")).unwrap();
            std::fs::write(dir.join("share/inbox/up/there.txt"), b"there").unwrap();
            let _hidden = hide_links_under(&dir, ids);
            let engine = TestOperations::new();
            let state = Arc::new(engine.new_operation_state(Duration::from_millis(200)));

            move_within_same_volume_with_progress(
                Arc::new(CollectorEventSink::new()),
                "op-hidden-loop-merge-selected",
                &state,
                mounted_share(&dir),
                &app_paths_of(&[dir.join("share/album/up")]),
                &app_path_of(&dir.join("share/inbox")),
                &VolumeCopyConfig {
                    conflict_resolution: ConflictResolution::Skip,
                    ..VolumeCopyConfig::default()
                },
            )
            .await
            .expect("the move finishes");

            let what = format!("{ids:?}");
            assert!(dir.join("share/not-selected.txt").exists(), "{what}: not selected");
            assert!(dir.join("share/album/a.txt").exists(), "{what}: not selected");
            assert_eq!(
                std::fs::read_dir(dir.join("share/inbox/up")).unwrap().count(),
                1,
                "{what}: nothing lands in the folder the link met"
            );
            assert!(
                std::fs::symlink_metadata(dir.join("share/album/up")).is_ok(),
                "{what}: a skipped link stays"
            );
        }
    }
}

/// share/{up.txt, album/up -> ..} and source/album/up/up.txt: copied onto the share, the
/// source's real `up` meets the link, and through it `up.txt` would replace the share's own.
fn source_and_share(name: &str) -> TestDir {
    let dir = TestDir::new(name);
    std::fs::create_dir_all(dir.join("share/album")).unwrap();
    std::fs::write(dir.join("share/up.txt"), b"the share's own").unwrap();
    symlink("..", dir.join("share/album/up")).unwrap();
    std::fs::create_dir_all(dir.join("source/album/up")).unwrap();
    std::fs::write(dir.join("source/album/up/up.txt"), b"incoming").unwrap();
    dir
}

/// Overwrite, on purpose: the policy that would replace the file above.
fn nothing_above_was_replaced(dir: &TestDir, what: &str) {
    assert_eq!(
        std::fs::read(dir.join("share/up.txt")).unwrap(),
        b"the share's own",
        "{what}: a copy never lands through the link"
    );
}

#[test]
fn a_local_copy_never_lands_through_a_hidden_link_back_up() {
    for ids in IDS {
        let dir = source_and_share("hidden-loop-landing-local");
        let _hidden = hide_links_under(&dir.join("share"), ids);
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(200)));

        // What a file under a leaf in the way comes to is the policy's; it never lands through.
        let _ = copy_files_with_progress_inner(
            &CollectorEventSink::new(),
            "op-hidden-loop-landing",
            &state,
            &[dir.join("source/album")],
            &dir.join("share"),
            &WriteOperationConfig {
                conflict_resolution: ConflictResolution::Overwrite,
                ..WriteOperationConfig::default()
            },
        );

        nothing_above_was_replaced(&dir, &format!("{ids:?}"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_between_volumes_never_lands_through_a_hidden_link_back_up() {
    for ids in IDS {
        let dir = source_and_share("hidden-loop-landing-volume");
        let _hidden = hide_links_under(&dir.join("share"), ids);
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(200)));

        let _ = copy_volumes_with_progress(
            Arc::new(CollectorEventSink::new()),
            "op-hidden-loop-landing-volume",
            &state,
            mounted_share(&dir.join("source")),
            &app_paths_of(&[dir.join("source/album")]),
            mounted_share(&dir.join("share")),
            &app_path_of(&dir.join("share")),
            &VolumeCopyConfig {
                conflict_resolution: ConflictResolution::Overwrite,
                ..VolumeCopyConfig::default()
            },
        )
        .await;

        nothing_above_was_replaced(&dir, &format!("{ids:?}"));
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// share/{not-selected.txt, album/{a.txt, up -> ..}}, every file `rw-r--r--`.
fn album(name: &str) -> (TestDir, PathBuf, PathBuf) {
    let dir = TestDir::new(name);
    std::fs::create_dir(dir.join("album")).unwrap();
    let (inside, beside) = (dir.join("album/a.txt"), dir.join("not-selected.txt"));
    for file in [&inside, &beside] {
        std::fs::write(file, b"x").unwrap();
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    symlink("..", dir.join("album/up")).unwrap();
    (dir, inside, beside)
}

async fn settled(events: &CollectorEventSink) {
    wait_until_async(Duration::from_secs(20), "the operation to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(events.errors.lock_ignore_poison().is_empty(), "{:?}", events.errors);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_of_attributes_never_reaches_through_a_hidden_link_back_up() {
    for ids in IDS {
        // The album with the link in it, then the link itself.
        for selected in ["album", "album/up"] {
            let (dir, inside, beside) = album("hidden-loop-attributes");
            let _hidden = hide_links_under(&dir, ids);
            let engine = TestOperations::new();
            engine.volumes().register("share", mounted_share(&dir));
            let events = Arc::new(CollectorEventSink::new());

            engine
                .start_change_attributes(
                    Arc::clone(&events) as _,
                    "share".to_string(),
                    vec![app_path_of(&dir.join(selected))],
                    AttributesConfig {
                        change: AttributeChange::NONE.with_mode(0o044, BitChange::Off),
                        inside: Some(AttributesInside::Files),
                        progress_interval_ms: 0,
                    },
                    Initiator::User,
                )
                .await
                .expect("the change starts");
            settled(&events).await;

            assert_eq!(mode(&beside), 0o644, "{ids:?}, {selected}: not selected, not changed");
            let expected = if selected == "album" { 0o600 } else { 0o644 };
            assert_eq!(mode(&inside), expected, "{ids:?}, {selected}");
            let skips = events.complete.lock_ignore_poison()[0].attribute_skips;
            assert_eq!(skips.map(|skips| skips.link), Some(1), "{ids:?}, {selected}: counted");
        }
    }
}

/// macOS: Finder's xattr name has no `user.` prefix, which Linux requires.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_rename_never_reaches_through_a_hidden_link_back_up() {
    use cmdr_fs::entry::TagRef;
    use cmdr_fs::finder_tags::{FINDER_TAGS_XATTR, TagRename, decode, encode};

    use crate::{TagRenameConfig, TagRenameReach};

    let tag_of = |path: &Path| {
        decode(&xattr::get(path, FINDER_TAGS_XATTR).unwrap().unwrap())[0]
            .name
            .clone()
    };
    for ids in IDS {
        let (dir, inside, beside) = album("hidden-loop-tags");
        for file in [&inside, &beside] {
            let tags = [TagRef {
                name: "Work".to_string(),
                color: 0,
            }];
            xattr::set(file, FINDER_TAGS_XATTR, &encode(&tags).unwrap()).unwrap();
        }
        let _hidden = hide_links_under(&dir, ids);
        let engine = TestOperations::new();
        engine.volumes().register("share", mounted_share(&dir));
        let events = Arc::new(CollectorEventSink::new());

        engine
            .start_tag_rename(
                Arc::clone(&events) as _,
                "share".to_string(),
                TagRenameConfig {
                    rename: TagRename::new("Work", "Job", None).unwrap(),
                    reach: TagRenameReach::FolderAndInside(app_path_of(&dir.join("album"))),
                    progress_interval_ms: 0,
                },
                Initiator::User,
            )
            .await
            .expect("the rename starts");
        settled(&events).await;

        assert_eq!(tag_of(&inside), "Job", "{ids:?}");
        assert_eq!(tag_of(&beside), "Work", "{ids:?}: outside the folder, not renamed");
    }
}

/// The look an agent's move takes at what it carries: the files beside the album aren't in it.
#[test]
fn a_look_for_protected_entries_never_goes_through_a_hidden_link_back_up() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cmdr_fs::app_path::AppPath;

    use crate::host::{Grounds, ProtectedEntries};

    /// Protects nothing, and stops the walk once it asked about far more than the album holds.
    struct Asked(AtomicUsize);
    impl ProtectedEntries for Asked {
        fn sits_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
            self.0.fetch_add(1, Ordering::Relaxed);
            Grounds::NONE
        }
        fn lands_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
            Grounds::NONE
        }
    }
    for ids in IDS {
        let (dir, ..) = album("hidden-loop-carried");
        let _hidden = hide_links_under(&dir, ids);
        let asked = Asked(AtomicUsize::new(0));

        let found = crate::carried_protected::carried_local(
            &asked,
            crate::carried_protected::Walking::ForThePlan,
            &[dir.join("album")],
            None,
            &|| asked.0.load(Ordering::Relaxed) > 100,
        );

        assert!(found.is_ok_and(|found| found.is_empty()), "{ids:?}");
        assert_eq!(asked.0.load(Ordering::Relaxed), 2, "{ids:?}: the file and the link");
    }
}

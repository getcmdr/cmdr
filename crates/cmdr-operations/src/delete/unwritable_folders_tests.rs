use std::fs;
use std::path::{Path, PathBuf};

use super::{Ask, FolderFacts, what_cannot_go, write_block};
use crate::local_disk::RemovalProbe;
use crate::types::FolderWriteBlock::{self, Locked, OwnedByAnotherUser, ReadOnly};
use crate::types::{BlockedDeleteSource, WriteOperationError};

const EPERM: i32 = 1;
const EACCES: i32 = 13;

const REFUSED: FolderFacts = FolderFacts {
    is_dir: true,
    refused: Some(EACCES),
    ours: true,
};

#[test]
fn a_refused_folder_is_read_only_when_its_ours_and_someone_elses_otherwise() {
    assert_eq!(write_block(REFUSED), Some(ReadOnly));
    let foreign = FolderFacts { ours: false, ..REFUSED };
    assert_eq!(write_block(foreign), Some(OwnedByAnotherUser));
}

#[test]
fn a_writable_folder_a_file_and_a_locked_folder_are_no_such_thing() {
    let foreign = FolderFacts { ours: false, ..REFUSED };
    assert_eq!(
        write_block(FolderFacts {
            refused: None,
            ..foreign
        }),
        None,
        "a shared folder we may write"
    );
    assert_eq!(
        write_block(FolderFacts {
            is_dir: false,
            ..foreign
        }),
        None,
        "a file moves and deletes fine"
    );
    let locked = FolderFacts {
        refused: Some(EPERM),
        ..REFUSED
    };
    assert_eq!(write_block(locked), None, "a lock has a refusal of its own");
}

/// A file with something in it, and the folders on its way.
fn file(path: &Path) -> PathBuf {
    fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
    fs::write(path, b"x").expect("a file");
    path.to_path_buf()
}

/// The picked items a delete can't take, where only a folder's own answer decides.
fn blocked_by_folder(
    sources: &[PathBuf],
    items: &[PathBuf],
    block_at: &dyn Fn(&Path) -> Option<FolderWriteBlock>,
) -> Vec<BlockedDeleteSource> {
    let ask = Ask {
        item: &|_| RemovalProbe::AsItsFolder,
        folder: &|folder| block_at(folder).map(|_| EACCES),
        block: block_at,
        on_own_disk: &|_| true,
        locked: &|_| false,
    };
    what_cannot_go(sources, items.iter().map(PathBuf::as_path), &ask, &|| false).blocked
}

/// Each selected item answers for itself, and another owner's folder wins over a read-only one.
#[test]
fn a_mixed_selection_splits_per_item() {
    let tmp = cmdr_fs::testing::TestDir::new("unwritable_folders_split");
    let source = |name: &str| tmp.join(name);
    let sources: Vec<PathBuf> = ["clean", "ours", "both", "a.txt"].map(source).to_vec();
    let items = [
        file(&source("clean").join("in/1.txt")),
        file(&source("ours").join("closed/2.txt")),
        file(&source("both").join("closed/3.txt")),
        file(&source("both").join("root-owned/4.txt")),
        file(&source("a.txt")),
        source("clean"),
        source("clean").join("in"),
        source("ours"),
        source("ours").join("closed"),
        source("both"),
        source("both").join("closed"),
        source("both").join("root-owned"),
        // Empty: its parent can remove it, so nobody asks about it.
        source("clean").join("closed"),
    ];
    let block_at = |folder: &Path| match folder.file_name().and_then(|name| name.to_str()) {
        Some("closed") => Some(ReadOnly),
        Some("root-owned") => Some(OwnedByAnotherUser),
        _ => None,
    };

    let blocked = blocked_by_folder(&sources, &items, &block_at);

    let answers: Vec<_> = blocked.iter().map(|one| (one.path.clone(), one.block)).collect();
    let app = |name: &str| crate::wire_paths::engine_text(&source(name));
    assert_eq!(answers, [(app("ours"), ReadOnly), (app("both"), OwnedByAnotherUser)]);
}

/// The message names three of each kind, so the refusal carries no more, however many were picked.
#[test]
fn the_refusal_names_the_first_three_of_each_kind() {
    let one = |path: &str, block| BlockedDeleteSource {
        path: path.to_string(),
        block,
        lock: None,
    };
    let blocked = [
        one("/w/a", ReadOnly),
        one("/w/b", OwnedByAnotherUser),
        one("/w/c", ReadOnly),
        one("/w/d", ReadOnly),
        one("/w/e", ReadOnly),
        one("/w/f", OwnedByAnotherUser),
    ];

    let named: Vec<_> = super::named_items(&blocked).into_iter().map(|one| one.path).collect();

    assert_eq!(named, ["/w/a", "/w/b", "/w/c", "/w/d", "/w/f"]);
}

/// The named items are for the message. A log line keeps the one path and the counts, and IPC all of it.
#[test]
fn a_log_line_leaves_out_the_items_the_refusal_names() {
    let error = WriteOperationError::FoldersNotWritable {
        path: "/w/app".to_string(),
        item_count: 9,
        owned_by_another_user: 0,
        read_only: 1,
        locked: 1,
        named: vec![BlockedDeleteSource {
            path: "/w/private".to_string(),
            block: Locked,
            lock: Some("/w/private/deep".to_string()),
        }],
    };

    let line = format!("{:?}", error.log_detail());
    assert!(line.contains("itemCount") && !line.contains("private"), "{line}");
    let wrapped = cmdr_fs::log_error::LogError(&error).to_string();
    assert!(!wrapped.contains("private"), "{wrapped}");
    let ipc = serde_json::to_string(&error).expect("serializes");
    assert!(ipc.contains("/w/private"), "{ipc}");
}

/// On a share a question can be a round trip: an item is asked about only where its folder says no, and
/// goes if the server would let it.
#[test]
fn a_share_is_asked_per_folder_and_the_item_has_the_last_word() {
    let root = PathBuf::from("/share/picked");
    let items: Vec<PathBuf> = ["open/1", "open/2", "closed/1", "closed/2", "lenient/1", "lenient/2"]
        .map(|name| root.join(name))
        .to_vec();
    let asked = std::cell::RefCell::new(Vec::new());
    let ask = Ask {
        item: &|item| {
            asked.borrow_mut().push(item.to_path_buf());
            match item.starts_with(root.join("closed")) {
                true => RemovalProbe::Refused(EACCES),
                false => RemovalProbe::Allowed,
            }
        },
        folder: &|folder| {
            asked.borrow_mut().push(folder.to_path_buf());
            (!folder.ends_with("open")).then_some(EACCES)
        },
        block: &|_| Some(ReadOnly),
        on_own_disk: &|_| false,
        locked: &|_| false,
    };
    let sources = [root.clone()];

    let found = what_cannot_go(&sources, items.iter().map(PathBuf::as_path), &ask, &|| false);

    assert_eq!(found.blocked.len(), 1);
    let expected = ["open", "closed", "closed/1", "lenient", "lenient/1", "lenient/2"].map(|name| root.join(name));
    assert_eq!(*asked.borrow(), expected);
}

/// A lock is told apart from every other refusal and names what wears it, so the message can say what to
/// unlock. A folder's lock keeps what's in it, and the folder holding the selection isn't being deleted.
/// Unix only: Windows doesn't ask before it removes (`ASKS_BEFORE_REMOVING`), and `EPERM` means something else there.
#[cfg(unix)]
#[test]
fn a_locked_item_is_named_and_so_is_a_locked_folder_in_the_selection() {
    let sources = [PathBuf::from("/disk/picked")];
    let item = sources[0].join("inner/2.txt");
    let refused_over = |lock: Option<&str>| {
        let ask = Ask {
            item: &|_| RemovalProbe::Refused(EPERM),
            folder: &|_| None,
            block: &|_| None,
            on_own_disk: &|_| true,
            locked: &|path| lock.is_some_and(|lock| path == Path::new(lock)),
        };
        what_cannot_go(&sources, [item.as_path()].into_iter(), &ask, &|| false)
    };

    for lock in [item.as_path(), item.parent().expect("it's in a folder")] {
        let lock = lock.to_string_lossy();
        let found = refused_over(Some(&lock));
        let expected = BlockedDeleteSource {
            path: "/disk/picked".to_string(),
            block: Locked,
            lock: Some(lock.to_string()),
        };
        assert_eq!((found.blocked, found.other), (vec![expected], None), "{lock}");
    }
    for lock in [None, Some("/disk")] {
        let found = refused_over(lock);
        assert!(found.blocked.is_empty(), "{lock:?}");
        let error = found.other.expect("the item is refused").into_error();
        assert!(
            matches!(&error, WriteOperationError::PermissionDenied { errno: Some(EPERM), .. }),
            "{lock:?}: {error:?}"
        );
    }
}

/// Every locked item of a selection is found, not only the first, and "the others" are what's left. A folder we
/// can't change outweighs a lock in the same item: unlocking alone wouldn't help there.
#[cfg(unix)]
#[test]
fn every_picked_item_with_a_lock_is_found_and_a_closed_folder_outweighs_it() {
    let sources = ["a.txt", "b.txt", "free.txt", "deep", "both"].map(|name| Path::new("/disk").join(name));
    let locked = ["a.txt", "b.txt", "deep/in/x.txt", "both/x.txt"].map(|name| Path::new("/disk").join(name));
    let closed = Path::new("/disk/both/closed");
    let mut items = locked.to_vec();
    items.extend([sources[2].clone(), closed.join("1.txt")]);
    let ask = Ask {
        item: &|item| match locked.iter().any(|one| one == item) {
            true => RemovalProbe::Refused(EPERM),
            false if item.starts_with(closed) => RemovalProbe::Refused(EACCES),
            false => RemovalProbe::Allowed,
        },
        folder: &|_| None,
        block: &|folder| (folder == closed).then_some(ReadOnly),
        on_own_disk: &|_| true,
        locked: &|path| locked.iter().any(|one| one == path),
    };

    let found = what_cannot_go(&sources, items.iter().map(PathBuf::as_path), &ask, &|| false);

    let of = |path: &str, block, lock: Option<&str>| BlockedDeleteSource {
        path: path.to_string(),
        block,
        lock: lock.map(str::to_string),
    };
    assert_eq!(
        found.blocked,
        [
            of("/disk/a.txt", Locked, Some("/disk/a.txt")),
            of("/disk/b.txt", Locked, Some("/disk/b.txt")),
            of("/disk/deep", Locked, Some("/disk/deep/in/x.txt")),
            of("/disk/both", ReadOnly, None),
        ]
    );
    assert_eq!(found.other, None);
}

/// Cancel ends the questions at the next item.
#[test]
fn a_cancel_ends_the_questions() {
    let sources = [PathBuf::from("/disk/picked")];
    let items: Vec<PathBuf> = (0..1_000).map(|n| sources[0].join(n.to_string())).collect();
    let asked = std::cell::Cell::new(0);
    let ask = Ask {
        item: &|_| {
            asked.set(asked.get() + 1);
            RemovalProbe::Allowed
        },
        folder: &|_| None,
        block: &|_| None,
        on_own_disk: &|_| true,
        locked: &|_| false,
    };

    let found = what_cannot_go(&sources, items.iter().map(PathBuf::as_path), &ask, &|| asked.get() == 3);

    assert!(found.blocked.is_empty());
    assert_eq!(asked.get(), 3);
}

/// The real thing: `chmod 555`, a walk, and a delete.
#[cfg(unix)]
mod on_disk {
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::Arc;
    use std::time::Duration;

    use cmdr_fs::ignore_poison::IgnorePoison as _;
    use cmdr_fs::testing::{TestDir, wait_until_async};
    use cmdr_operation_log::types::Initiator;

    use super::*;
    use crate::event_sinks::{CollectorEventSink, CollectorScanPreviewSink, OperationEventSink};
    use crate::testing::TestOperations;
    use crate::types::{ScanPreviewPurpose, WriteOperationConfig};

    fn set_mode(folder: &Path, mode: u32) {
        fs::set_permissions(folder, fs::Permissions::from_mode(mode)).expect("chmod");
    }

    /// Runs a permanent delete of `sources` to its end.
    async fn delete(sources: &[&Path]) -> Arc<CollectorEventSink> {
        let events = Arc::new(CollectorEventSink::new());
        TestOperations::new()
            .delete_files_start(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                sources.iter().map(|path| crate::testing::app_path_of(path)).collect(),
                WriteOperationConfig::default(),
                None,
                Initiator::User,
                None,
            )
            .await
            .expect("the delete starts");
        wait_until_async(Duration::from_secs(5), "the delete to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        events
    }

    /// Without the check, the files met before the folder that refuses are gone for good.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_delete_that_would_stop_halfway_removes_nothing() {
        if cmdr_fs::testing::is_root() {
            return;
        }
        let dir = TestDir::new("unwritable_folder_delete");
        let (open, holds_closed) = (dir.join("a-open"), dir.join("b-app"));
        let closed = holds_closed.join("Contents");
        let kept = [open.join("1.txt"), holds_closed.join("2.txt"), closed.join("3.txt")];
        kept.iter().for_each(|path| drop(file(path)));
        set_mode(&closed, 0o555);

        let events = delete(&[&open, &holds_closed]).await;
        set_mode(&closed, 0o755);

        for path in &kept {
            assert!(path.exists(), "{path:?} is gone");
        }
        let errors = events.errors.lock_ignore_poison();
        let [event] = errors.as_slice() else {
            panic!("one write-error, got {errors:?}");
        };
        let WriteOperationError::FoldersNotWritable {
            path,
            item_count,
            owned_by_another_user,
            read_only,
            locked,
            named,
        } = &event.error
        else {
            panic!("the typed refusal, got {:?}", event.error);
        };
        assert_eq!(*path, crate::wire_paths::engine_text(&holds_closed));
        assert_eq!((*item_count, *owned_by_another_user, *read_only, *locked), (2, 0, 1, 0));
        assert_eq!(
            *named,
            [BlockedDeleteSource {
                path: path.clone(),
                block: ReadOnly,
                lock: None,
            }]
        );
    }

    /// The dialog hears of it before anybody presses Delete, per selected item. A copy's walk doesn't
    /// ask: it takes nothing out of a folder.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_delete_preview_names_the_items_that_cannot_go() {
        if cmdr_fs::testing::is_root() {
            return;
        }
        let dir = TestDir::new("unwritable_folder_preview");
        let (open, holds_closed) = (dir.join("a-open"), dir.join("b-app"));
        let closed = holds_closed.join("Contents");
        file(&open.join("1.txt"));
        file(&closed.join("2.txt"));
        set_mode(&closed, 0o555);

        let mut answers = Vec::new();
        for purpose in [ScanPreviewPurpose::Delete, ScanPreviewPurpose::Transfer] {
            let sink = Arc::new(CollectorScanPreviewSink::new());
            TestOperations::new()
                .start_scan_preview(
                    Arc::clone(&sink) as Arc<_>,
                    format!("preview-{purpose:?}"),
                    vec![
                        crate::testing::app_path_of(&open),
                        crate::testing::app_path_of(&holds_closed),
                    ],
                    cmdr_fs::volume::root_volume_id(),
                    50,
                    purpose,
                    cmdr_fs::os_junk_files::OsJunkFiles::Include,
                )
                .await
                .expect("the preview starts");
            wait_until_async(Duration::from_secs(5), "the preview", || {
                !sink.complete.lock_ignore_poison().is_empty()
            })
            .await;
            answers.push(sink.complete.lock_ignore_poison()[0].blocked_sources.clone());
        }
        set_mode(&closed, 0o755);

        let blocked = BlockedDeleteSource {
            path: crate::wire_paths::engine_text(&holds_closed),
            block: ReadOnly,
            lock: None,
        };
        assert_eq!(answers, [vec![blocked], vec![]]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_empty_read_only_folder_deletes_fine() {
        let dir = TestDir::new("unwritable_empty_folder");
        let outer = dir.join("outer");
        let empty = outer.join("empty");
        fs::create_dir_all(&empty).expect("the folders");
        set_mode(&empty, 0o555);

        let events = delete(&[&outer]).await;

        assert!(events.errors.lock_ignore_poison().is_empty());
        assert!(!outer.exists());
    }

    /// A selected folder `picked` with a file, a folder holding a file, and an empty folder, plus a file
    /// beside them that sorts first. The delete either takes all of it or leaves all of it.
    struct Tree {
        dir: TestDir,
        picked: PathBuf,
        inner: PathBuf,
    }

    impl Tree {
        fn new(label: &str) -> Self {
            let dir = TestDir::new(label);
            let picked = dir.join("picked");
            let inner = picked.join("inner");
            file(&picked.join("1.txt"));
            file(&inner.join("2.txt"));
            fs::create_dir(inner.join("empty")).expect("an empty folder");
            Self { dir, picked, inner }
        }

        fn is_whole(&self) -> bool {
            self.picked.join("1.txt").exists() && self.inner.join("2.txt").exists() && self.inner.join("empty").exists()
        }
    }

    /// Runs `chmod` or `chflags`, whose access control entries and flags `std` can't set.
    #[cfg(target_os = "macos")]
    fn run(tool: &str, args: &[&str], path: &Path) {
        let done = std::process::Command::new(tool).args(args).arg(path).status();
        assert!(done.is_ok_and(|status| status.success()), "{tool} {args:?}");
    }

    /// Makes a tree refuse, or not, and takes it back.
    #[cfg(target_os = "macos")]
    type Arrange = fn(&Tree);

    /// Every way macOS says no below a selected folder, and the look-alikes it says yes to: the delete
    /// takes everything or nothing, and refuses only what macOS would have refused.
    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_delete_takes_everything_or_nothing_whatever_macos_refuses() {
        let me = std::process::Command::new("id").arg("-un").output().expect("id");
        let me = String::from_utf8(me.stdout).expect("a name");
        let grant = format!("{} allow delete_child", me.trim());
        let (nothing, everything) = (true, false);
        // (what, stays, arrange)
        let cases: [(&str, bool, Arrange); 9] = [
            ("a folder whose entry denies removing from it", nothing, |tree| {
                run("chmod", &["+a", "everyone deny delete_child"], &tree.inner);
            }),
            ("a file nobody may delete", nothing, |tree| {
                run("chmod", &["+a", "everyone deny delete"], &tree.inner.join("2.txt"));
            }),
            ("a folder nobody may delete", nothing, |tree| {
                run("chmod", &["+a", "everyone deny delete"], &tree.inner);
            }),
            ("a locked folder", nothing, |tree| {
                run("chflags", &["uchg"], &tree.inner)
            }),
            ("a locked file", nothing, |tree| {
                run("chflags", &["uchg"], &tree.inner.join("2.txt"));
            }),
            ("the folder holding the selection", nothing, |tree| {
                set_mode(&tree.dir, 0o555)
            }),
            ("a read-only file", everything, |tree| {
                set_mode(&tree.inner.join("2.txt"), 0o444)
            }),
            ("a folder that takes no new files", everything, |tree| {
                run("chmod", &["+a", "everyone deny add_file"], &tree.inner);
            }),
            ("an empty read-only folder", everything, |tree| {
                set_mode(&tree.inner.join("empty"), 0o555);
            }),
        ];
        for (what, stays, arrange) in cases {
            let tree = Tree::new("unwritable_folder_case");
            arrange(&tree);
            let events = delete(&[&tree.picked]).await;
            let (whole, gone) = (tree.is_whole(), !tree.picked.exists());
            undo(&tree);
            assert_eq!((whole, gone), (stays, !stays), "{what}");
            let errors = events.errors.lock_ignore_poison();
            assert_eq!(errors.len(), usize::from(stays), "{what}");
            let locked = match what {
                "a locked folder" => Some(tree.inner.clone()),
                "a locked file" => Some(tree.inner.join("2.txt")),
                _ => None,
            };
            let named = errors.iter().find_map(|event| match &event.error {
                WriteOperationError::FileLocked { path } => Some(path.clone()),
                _ => None,
            });
            assert_eq!(
                named,
                locked.map(|path| crate::wire_paths::engine_text(&path)),
                "{what}"
            );
        }

        let tree = Tree::new("unwritable_folder_granted");
        run("chmod", &["+a", &grant], &tree.inner);
        set_mode(&tree.inner, 0o555);
        delete(&[&tree.picked]).await;
        let gone = !tree.picked.exists();
        undo(&tree);
        assert!(gone, "a read-only folder whose entry lets us remove from it");
    }

    /// Makes `tree` removable again, for its own cleanup.
    #[cfg(target_os = "macos")]
    fn undo(tree: &Tree) {
        set_mode(&tree.dir, 0o755);
        if tree.picked.exists() {
            run("chflags", &["-R", "nouchg"], &tree.picked);
            run("chmod", &["-RN"], &tree.picked);
            run("chmod", &["-R", "u+rwX"], &tree.picked);
        }
    }

    /// What "Delete the others" rests on: the preview names every locked item, a delete of the whole selection
    /// takes nothing, and a delete of the others takes those alone. One of them locked since the preview stops that
    /// one too, with nothing gone.
    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_others_go_without_the_locked_ones_and_a_new_lock_keeps_them_all() {
        let dir = TestDir::new("unwritable_locked_selection");
        let all = ["1.txt", "2.txt", "3.txt", "4.txt"].map(|name| file(&dir.join(name)));
        let [locked_a, free_a, locked_b, free_b] = &all;
        [locked_a, locked_b]
            .iter()
            .for_each(|path| run("chflags", &["uchg"], path));

        let sink = Arc::new(CollectorScanPreviewSink::new());
        TestOperations::new()
            .start_scan_preview(
                Arc::clone(&sink) as Arc<_>,
                "preview-locked".to_string(),
                all.iter().map(|path| crate::testing::app_path_of(path)).collect(),
                cmdr_fs::volume::root_volume_id(),
                50,
                ScanPreviewPurpose::Delete,
                cmdr_fs::os_junk_files::OsJunkFiles::Include,
            )
            .await
            .expect("the preview starts");
        wait_until_async(Duration::from_secs(5), "the preview", || {
            !sink.complete.lock_ignore_poison().is_empty()
        })
        .await;
        let blocked = sink.complete.lock_ignore_poison()[0].blocked_sources.clone();
        let whole = delete(&all.each_ref().map(PathBuf::as_path)).await;
        let stayed_whole = all.iter().all(|path| path.exists());

        run("chflags", &["uchg"], free_b);
        delete(&[free_a, free_b]).await;
        let stayed_with_a_new_lock = all.iter().all(|path| path.exists());
        run("chflags", &["nouchg"], free_b);
        delete(&[free_a, free_b]).await;
        let left = all.each_ref().map(|path| path.exists());
        [locked_a, locked_b]
            .iter()
            .for_each(|path| run("chflags", &["nouchg"], path));

        let expected = [locked_a, locked_b].map(|path| BlockedDeleteSource {
            path: crate::wire_paths::engine_text(path),
            block: Locked,
            lock: Some(crate::wire_paths::engine_text(path)),
        });
        assert_eq!(blocked, expected);
        assert!(stayed_whole);
        let errors = whole.errors.lock_ignore_poison();
        let WriteOperationError::FoldersNotWritable { locked, named, .. } = &errors[0].error else {
            panic!("the typed refusal, got {:?}", errors[0].error);
        };
        assert_eq!((*locked, named.as_slice()), (2, expected.as_slice()));
        assert!(stayed_with_a_new_lock, "asked again right before");
        assert_eq!(left, [true, false, true, false]);
    }

    /// An external drive and a cloud drive delete through their `Volume`, not the startup disk's walker.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_delete_on_another_drive_removes_nothing_either() {
        if cmdr_fs::testing::is_root() {
            return;
        }
        let tree = Tree::new("unwritable_folder_other_drive");
        set_mode(&tree.inner, 0o555);
        let engine = TestOperations::new();
        let id = cmdr_fs::testing::test_volume_id("unwritable-other-drive");
        let drive =
            cmdr_local::LocalPosixVolume::local_folder("Drive", &*tree.dir, crate::host::testing::pane_order_host());
        engine.volumes().register(&id, Arc::new(drive));
        let events = Arc::new(CollectorEventSink::new());

        engine
            .delete_files_start(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                vec![crate::testing::app_path_of(&tree.picked)],
                WriteOperationConfig::default(),
                Some(id),
                Initiator::User,
                None,
            )
            .await
            .expect("the delete starts");
        wait_until_async(Duration::from_secs(5), "the delete to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        set_mode(&tree.inner, 0o755);

        assert!(tree.is_whole());
        let errors = events.errors.lock_ignore_poison();
        assert!(
            matches!(
                errors.as_slice(),
                [event] if matches!(event.error, WriteOperationError::FoldersNotWritable { read_only: 1, .. })
            ),
            "{errors:?}"
        );
    }

    /// Search results can pick a folder and something inside it: neither goes whole, so neither is one
    /// of "the others".
    #[test]
    fn a_blocked_folder_blocks_every_picked_item_above_it() {
        let tree = Tree::new("unwritable_folder_nested_pick");
        let sources = [tree.picked.clone(), tree.inner.clone()];
        let items = [tree.picked.join("1.txt"), tree.inner.join("2.txt")];
        let inner = tree.inner.clone();
        let block_at = move |folder: &Path| (folder == inner).then_some(ReadOnly);

        let blocked = blocked_by_folder(&sources, &items, &block_at);

        let blocked: Vec<_> = blocked.iter().map(|one| one.path.clone()).collect();
        assert_eq!(blocked, sources.map(|path| crate::wire_paths::engine_text(&path)));
    }
}

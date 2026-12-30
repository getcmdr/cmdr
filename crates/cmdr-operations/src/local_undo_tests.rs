//! An undo on the local disk does what it says (#2453): real transfers through the engine's own
//! starts, journaled, then undone the way the app does it. What a random program of copies, moves,
//! and undos found (#881).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, symlink, test_volume_id};
use cmdr_operation_log::types::{NotRollbackableReason, OperationId};

use crate::host::OperationEventSink;
use crate::testing::app_path_of;
use crate::types::ConflictResolution;
use crate::undo_test_support::{Clicks, Journaled, Overwrites, Route, landed};

/// A disk with `from/` and `to/`.
struct Rig {
    engine: Journaled,
    dir: TestDir,
}

impl Rig {
    fn new() -> Self {
        Self::over(Journaled::new())
    }

    fn over(engine: Journaled) -> Self {
        let dir = TestDir::new("undo");
        for side in ["from", "to"] {
            std::fs::create_dir(dir.join(side)).expect("mkdir");
        }
        Self { engine, dir }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.join(path)
    }

    fn write(&self, path: &str, bytes: &str) {
        std::fs::create_dir_all(self.at(path).parent().expect("a parent")).expect("mkdir");
        std::fs::write(self.at(path), bytes).expect("write");
    }

    async fn transfer(
        &self,
        is_move: bool,
        name: &str,
        policy: ConflictResolution,
        sink: Arc<dyn OperationEventSink>,
    ) -> OperationId {
        let sources = vec![app_path_of(&self.at("from").join(name))];
        let into = app_path_of(&self.at("to"));
        self.engine
            .transfer(Route::on_the_disk(is_move), sources, &into, policy, sink)
            .await
    }

    async fn run(&self, is_move: bool, name: &str) -> OperationId {
        self.transfer(is_move, name, ConflictResolution::Skip, self.engine.events.clone())
            .await
    }
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[tokio::test]
async fn a_copy_that_put_a_folder_in_a_files_place_cannot_be_undone() {
    let rig = Rig::new();
    rig.write("from/a/one.txt", "new");
    rig.write("to/a", "the person's file");

    let id = rig
        .transfer(false, "a", ConflictResolution::Stop, Overwrites::on(&rig.engine))
        .await;

    assert!(rig.at("to/a/one.txt").is_file(), "the folder took the file's place");
    let report = rig.engine.undo(&id).await;
    assert!(
        report.operations[0].refusal.is_some(),
        "it says all went well, and the file is gone: {report:?}"
    );
}

#[tokio::test]
async fn undoing_a_folder_merge_cancelled_midway_brings_back_what_moved_or_says_it_cannot() {
    let rig = Rig::over(Journaled::stopping_at(|path| {
        path.parent().is_some_and(|folder| folder.ends_with("to/album"))
    }));
    for name in ["one", "two", "three"] {
        rig.write(&format!("from/album/{name}"), name);
    }
    std::fs::create_dir(rig.at("to/album")).unwrap();

    let id = rig.run(true, "album").await;

    assert_eq!(rig.engine.events.cancelled.lock_ignore_poison().len(), 1);
    let moved = std::fs::read_dir(rig.at("to/album")).unwrap().count();
    assert_eq!(moved, 1, "one file moved before the cancel");
    let report = rig.engine.undo(&id).await;
    let home = std::fs::read_dir(rig.at("to/album")).unwrap().count() == 0;
    assert!(
        home || report.operations[0].refusal.is_some() || report.skipped > 0,
        "{report:?}"
    );
}

/// A merge stopped before it moved anything has nothing to undo, ❌ not a merge that no undo can sort out.
#[tokio::test]
async fn a_folder_merge_cancelled_before_its_first_file_has_nothing_to_undo() {
    let rig = Rig::over(Journaled::stopping_at(|path| path.ends_with("to/album")));
    rig.write("from/album/one", "one");
    std::fs::create_dir(rig.at("to/album")).unwrap();

    let id = rig.run(true, "album").await;

    assert_eq!(rig.engine.events.cancelled.lock_ignore_poison().len(), 1);
    assert!(rig.at("from/album/one").is_file(), "nothing moved");
    let row = rig.engine.row(&id);
    assert_eq!(row.not_rollbackable_reason, Some(NotRollbackableReason::NothingToUndo));
}

#[tokio::test]
async fn undoing_a_move_brings_a_link_home() {
    let rig = Rig::new();
    rig.write("from/a.txt", "a");
    symlink("a.txt", rig.at("from/link")).unwrap();
    let id = rig.run(true, "link").await;
    let report = rig.engine.undo(&id).await;
    assert!(
        is_link(&rig.at("from/link")),
        "the link stays where it was moved: {report:?}"
    );
}

/// ❗ The date and the node still tell the moved link from another one at its name.
#[tokio::test]
async fn undoing_a_move_leaves_a_link_that_replaced_the_moved_one() {
    let rig = Rig::new();
    symlink("mine", rig.at("from/link")).unwrap();
    let id = rig.run(true, "link").await;
    symlink("somebody's", rig.at("to/other")).unwrap();
    std::fs::rename(rig.at("to/other"), rig.at("to/link")).unwrap();

    let report = rig.engine.undo(&id).await;

    assert_eq!(report.skipped, 1, "{report:?}");
    assert!(is_link(&rig.at("to/link")) && !is_link(&rig.at("from/link")));
}

#[tokio::test]
async fn an_undo_of_a_move_already_rolled_back_leaves_a_later_move_alone() {
    let rig = Rig::new();
    rig.write("from/a.txt", "a");
    let clicks = Clicks::on(&rig.engine).then_cancel(landed(1), true);
    let first = rig
        .transfer(true, "a.txt", ConflictResolution::Skip, Arc::new(clicks))
        .await;
    assert_eq!(rig.engine.events.cancelled.lock_ignore_poison().len(), 1);
    assert!(rig.at("from/a.txt").exists(), "rolled back");
    rig.run(true, "a.txt").await;
    let report = rig.engine.undo(&first).await;
    assert!(
        rig.at("to/a.txt").exists(),
        "the undo took the second move back: {report:?}"
    );
}

/// ❗ A rename carried the folder itself, so the undo made nothing here that it could take away: it
/// stays, though it's empty and somebody made a folder at its old place since.
#[tokio::test]
async fn undoing_a_rename_of_an_empty_folder_leaves_it_when_its_old_place_is_taken() {
    let rig = Rig::new();
    std::fs::create_dir(rig.at("from/album")).unwrap();
    let id = rig.run(true, "album").await;
    rig.write("from/album/new.txt", "somebody's");

    let report = rig.engine.undo(&id).await;

    assert_eq!((report.restored, report.skipped), (0, 1), "{report:?}");
    assert!(rig.at("to/album").is_dir(), "the person's own folder is gone");
    assert!(rig.at("from/album/new.txt").is_file());
}

/// To another drive no rename carries a link, so the undo makes it again, ❌ never a copy of what
/// it leads to: a link to a file, to a folder, and to nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_move_to_another_drive_brings_links_home_as_links() {
    let rig = Rig::over(Journaled::between_disks());
    for id in ["from", "to"] {
        let root = crate::host::testing::pane_order_host();
        let volume = cmdr_local::LocalVolume::local_folder(id, rig.at(id), root);
        rig.engine
            .engine
            .volumes()
            .register(&test_volume_id(id), Arc::new(volume));
    }
    rig.write("from/album/a.txt", "a");
    let links = [("file", "a.txt"), ("folder", "."), ("nowhere", "gone.txt")];
    for (name, target) in links {
        symlink(target, rig.at("from/album").join(name)).unwrap();
    }
    let route = Route {
        is_move: true,
        from: "from",
        to: "to",
    };
    let (sources, into) = (vec![app_path_of(&rig.at("from/album"))], app_path_of(&rig.at("to")));
    let events = rig.engine.events.clone();
    let id = (rig.engine)
        .transfer(route, sources, &into, ConflictResolution::Skip, events)
        .await;
    assert!(is_link(&rig.at("to/album/nowhere")) && !rig.at("from/album").exists());

    let report = rig.engine.undo(&id).await;

    assert_eq!(report.skipped, 0, "{report:?}");
    for (name, target) in links {
        let home = rig.at("from/album").join(name);
        assert_eq!(
            std::fs::read_link(&home).ok().as_deref(),
            Some(Path::new(target)),
            "{name}"
        );
    }
    assert!(!rig.at("to/album").exists(), "nothing stays: {report:?}");
}

/// Undo reads the items, ❌ never the header's count (#2549): a transfer that skipped some comes back
/// alike whether its header counts what it did or, like one from before, the skipped ones too.
#[tokio::test]
async fn an_undo_does_the_same_whatever_the_header_counts() {
    for is_move in [false, true] {
        let mut reports = Vec::new();
        for old_count in [false, true] {
            let rig = Rig::new();
            let names = ["a", "b", "c", "d", "e", "f"];
            for name in names {
                rig.write(&format!("from/{name}"), "ours");
            }
            for name in &names[2..] {
                rig.write(&format!("to/{name}"), "theirs, and longer");
            }
            let sources = names.map(|name| app_path_of(&rig.at("from").join(name))).to_vec();
            let into = app_path_of(&rig.at("to"));
            let route = Route::on_the_disk(is_move);
            let sink = rig.engine.events.clone();
            let id = rig
                .engine
                .transfer(route, sources, &into, ConflictResolution::Skip, sink)
                .await;
            let row = rig.engine.row(&id);
            assert_eq!((row.item_count, row.items_done, row.items_skipped), (2, 2, Some(4)));
            assert_eq!(rig.engine.items(&id).len(), 2, "the list under the title has as many");
            if old_count {
                let conn = cmdr_fs::sqlite_util::open(rig.engine.log.db()).expect("a second connection");
                conn.execute_batch("UPDATE operations SET item_count = 6, items_done = 6, items_skipped = NULL;")
                    .expect("the header an older build wrote");
            }

            let report = rig.engine.undo(&id).await;

            for name in names {
                let ours = std::fs::read_to_string(rig.at("from").join(name)).expect("the original is home");
                assert_eq!(ours, "ours", "{name}");
            }
            for name in &names[..2] {
                assert!(!rig.at("to").join(name).exists(), "{name} is gone from there");
            }
            for name in &names[2..] {
                let theirs = std::fs::read_to_string(rig.at("to").join(name)).expect("what was there stays");
                assert_eq!(theirs, "theirs, and longer", "{name}");
            }
            reports.push((report.restored, report.skipped, rig.engine.row(&id).rollback_state));
        }
        assert_eq!(reports[0], reports[1], "is_move: {is_move}");
        assert_eq!((reports[0].0, reports[0].1), (2, 0), "is_move: {is_move}");
    }
}

/// A rig whose `from/` and `to/` are two drives, each a volume of its own, and the route of a move
/// between them.
fn two_drives() -> (Rig, Route) {
    let rig = Rig::over(Journaled::between_disks());
    for id in ["from", "to"] {
        let root = crate::host::testing::pane_order_host();
        let volume = cmdr_local::LocalVolume::local_folder(id, rig.at(id), root);
        rig.engine
            .engine
            .volumes()
            .register(&test_volume_id(id), Arc::new(volume));
    }
    let route = Route {
        is_move: true,
        from: "from",
        to: "to",
    };
    (rig, route)
}

impl Rig {
    async fn move_over(&self, route: Route, name: &str) -> OperationId {
        let sources = vec![app_path_of(&self.at("from").join(name))];
        let into = app_path_of(&self.at("to"));
        self.engine
            .transfer(
                route,
                sources,
                &into,
                ConflictResolution::Skip,
                self.engine.events.clone(),
            )
            .await
    }
}

/// Both ends are the person's own disks, so a file comes home as it left, ❌ never with its mode
/// passed through the umask, which is for files off a server or out of a zip (#2423).
#[cfg(unix)] // POSIX modes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_move_to_another_drive_keeps_each_files_exact_mode() {
    use std::os::unix::fs::PermissionsExt;

    let (rig, route) = two_drives();
    let modes = [0o664, 0o600, 0o755, 0o444];
    let mode_at = |path: &Path| std::fs::metadata(path).expect("a file").permissions().mode() & 0o7777;
    for mode in modes {
        let name = format!("from/album/{mode:o}.txt");
        rig.write(&name, "bytes");
        std::fs::set_permissions(rig.at(&name), std::fs::Permissions::from_mode(mode)).expect("chmod");
    }
    let id = rig.move_over(route, "album").await;
    for mode in modes {
        assert_eq!(mode_at(&rig.at(&format!("to/album/{mode:o}.txt"))), mode, "the move");
    }

    let report = rig.engine.undo(&id).await;

    assert_eq!(report.skipped, 0, "{report:?}");
    for mode in modes {
        assert_eq!(mode_at(&rig.at(&format!("from/album/{mode:o}.txt"))), mode, "the undo");
    }
    assert!(!rig.at("to/album").exists(), "nothing stays: {report:?}");
}

/// Another program's data and a Finder tag come home with their file (#2423).
#[cfg(target_os = "windows")] // NTFS' alternate data streams; no other OS has them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_move_to_another_drive_brings_a_files_streams_home() {
    const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";
    let (rig, route) = two_drives();
    rig.write("from/tagged.txt", "bytes");
    let home = rig.at("from/tagged.txt");
    let extra = |file: &Path| format!("{}:extra", file.display());
    std::fs::write(extra(&home), "another app's data").expect("a named stream");
    cmdr_fs::metadata::set_xattr_at(&home, TAGS.as_ref(), b"red").expect("a tag");
    let id = rig.move_over(route, "tagged.txt").await;
    assert!(!home.exists() && std::fs::read(extra(&rig.at("to/tagged.txt"))).is_ok());

    let report = rig.engine.undo(&id).await;

    assert_eq!(report.skipped, 0, "{report:?}");
    assert_eq!(std::fs::read(extra(&home)).expect("the stream"), b"another app's data");
    assert_eq!(cmdr_fs::metadata::xattr_names_at(&home).expect("a list"), [TAGS]);
    assert!(!rig.at("to/tagged.txt").exists());
}

/// ❗ A link is judged by itself, ❌ never by what it leads to: every copied one goes while its original
/// stands, and one that was changed since stays (#2423).
#[tokio::test]
async fn undoing_a_copy_removes_links_whatever_they_lead_to_but_not_a_changed_one() {
    let rig = Rig::new();
    rig.write("from/album/a.txt", "a");
    rig.write("from/album/inner/b.txt", "b");
    let links = [
        ("file", "a.txt"),
        ("folder", "inner"),
        ("nowhere", "gone.txt"),
        ("changed", "a.txt"),
    ];
    for (name, target) in links {
        symlink(target, rig.at("from/album").join(name)).unwrap();
    }
    let id = rig.run(false, "album").await;
    let copied = rig.at("to/album");
    std::fs::remove_file(copied.join("changed")).unwrap();
    symlink("inner/b.txt", copied.join("changed")).unwrap();

    let report = rig.engine.undo(&id).await;

    for (name, _) in &links[..3] {
        assert!(!is_link(&copied.join(name)), "the copy of {name}: {report:?}");
        assert!(is_link(&rig.at("from/album").join(name)), "{name}'s original");
    }
    assert!(is_link(&copied.join("changed")), "{report:?}");
}

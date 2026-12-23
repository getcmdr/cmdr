//! Copy and move INTO an existing zip with a file whose name Win32 rewrites (`notes.`) beside the
//! neighbor a plain path reaches (`notes`), and a zip in a folder like that (#1842). The rewrite
//! reads the sources and the archive in `cmdr-archive`, after the plan judged them here, so a
//! plain open there packs the neighbor's bytes and the move then deletes the only right ones.

use super::test_support::*;
use crate::testing::app_path_of;
use crate::wire_paths::start_native;

/// `path`, verbatim: the test's own way to the exact file.
fn exact(path: &Path) -> PathBuf {
    app_path_of(path).to_native().expect("a drive path")
}

/// `path` as a start hands it to the engine.
fn picked(path: &Path) -> PathBuf {
    start_native(&app_path_of(&exact(path))).expect("a start takes it")
}

/// Copies or moves `sources` of `folder` into the root of `archive`, to the end.
async fn put_into(folder: &Path, sources: Vec<PathBuf>, archive: &Path, is_move: bool) {
    let engine = TestOperations::new();
    let source_volume: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
        "src",
        folder.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            sources,
            archive.to_path_buf(),
            unique_lane_id(),
            ConflictResolution::Skip,
            0,
            is_move,
            None,
            None,
        )
        .await
        .expect("start the edit");
    wait_until_async(Duration::from_secs(30), "a terminal event", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    let errors = events.errors.lock_ignore_poison();
    assert!(errors.is_empty(), "{errors:?}");
}

/// The original goes once its bytes are in the zip, so the bytes in the zip have to be ITS bytes.
#[tokio::test]
async fn a_move_into_a_zip_packs_the_file_it_deletes_and_never_its_neighbor() {
    let dir = tempfile::tempdir().expect("a temp folder");
    let work = dir.path().join("work");
    std::fs::create_dir_all(exact(&work).join("sub.")).expect("the odd folder");
    std::fs::create_dir(work.join("sub")).expect("its neighbor");
    for name in ["notes.", "notes", "sub.\\in.txt", "sub\\in.txt"] {
        std::fs::write(exact(&work).join(name), format!("this is {name}")).expect("a file");
    }
    let archive = dir.path().join("a.zip");
    write_simple_zip(&archive, "kept.txt", b"kept");

    let sources = vec![picked(&work.join("notes.")), picked(&work.join("sub."))];
    put_into(&work, sources, &archive, true).await;

    let packed = |name: &str| read_entry(&archive, name).map(|bytes| String::from_utf8(bytes).expect("text"));
    assert_eq!(packed("notes.").as_deref(), Some("this is notes."));
    assert_eq!(packed("sub./in.txt").as_deref(), Some("this is sub.\\in.txt"));
    assert_eq!(packed("kept.txt").as_deref(), Some("kept"));
    for gone in ["notes.", "sub."] {
        assert!(
            std::fs::symlink_metadata(exact(&work).join(gone)).is_err(),
            "{gone} moved"
        );
    }
    for (name, text) in [("notes", "this is notes"), ("sub\\in.txt", "this is sub\\in.txt")] {
        assert_eq!(std::fs::read_to_string(work.join(name)).expect("a neighbor"), text);
    }
}

/// The edit rewrites the zip in `new.`, ❌ never the same-named one in `new`.
#[tokio::test]
async fn an_edit_rewrites_the_zip_in_the_folder_it_names() {
    let dir = tempfile::tempdir().expect("a temp folder");
    let root = exact(dir.path());
    for (folder, entry) in [("new.", "odd.txt"), ("new", "neighbor.txt")] {
        std::fs::create_dir(root.join(folder)).expect("a folder");
        write_simple_zip(&root.join(folder).join("a.zip"), entry, entry.as_bytes());
    }
    let neighbor = std::fs::read(root.join("new").join("a.zip")).expect("the neighbor's bytes");
    std::fs::write(dir.path().join("added.txt"), "added").expect("a source");

    let archive = picked(&dir.path().join("new.").join("a.zip"));
    put_into(dir.path(), vec![dir.path().join("added.txt")], &archive, false).await;

    let edited = root.join("new.").join("a.zip");
    assert_eq!(read_entry(&edited, "added.txt").as_deref(), Some(&b"added"[..]));
    assert_eq!(read_entry(&edited, "odd.txt").as_deref(), Some(&b"odd.txt"[..]));
    assert_eq!(
        std::fs::read(root.join("new").join("a.zip")).expect("still there"),
        neighbor
    );
    let left: Vec<_> = cmdr_fs::dir_read::read_dir(root.join("new."))
        .expect("a listing")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(left, ["a.zip"], "no build left beside it");
}

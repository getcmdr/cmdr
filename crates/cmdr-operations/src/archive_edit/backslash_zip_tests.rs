//! Edits of a zip that stores its paths with `\`, as some Windows tools write
//! them, end to end: the item the pane shows is the one that changes, and an item
//! that isn't there anymore fails the edit (#2379). Every spelling, and what the
//! zip holds afterwards byte by byte: `cmdr-archive`'s `mutator_backslash_test.rs`.

use super::test_support::*;
use super::*;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::listings::ListingHost;
use cmdr_fs::volume::{DirectoryChange, VolumeId};
use std::future::Future;
use std::pin::Pin;

/// Every entry's stored name, in order.
fn stored_names(path: &Path) -> Vec<String> {
    let file = std::fs::File::open(path).expect("open the zip");
    let archive = ZipArchive::new(file).expect("the zip parses");
    archive
        .file_names()
        .map(|name| name.expect("a text name").into_owned())
        .collect()
}

async fn wait_terminal(events: &CollectorEventSink) {
    wait_until_async(Duration::from_secs(30), "a terminal event", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
}

/// The number of items the finished edit says it changed.
fn changed(events: &CollectorEventSink) -> usize {
    assert!(events.errors.lock_ignore_poison().is_empty(), "the edit goes through");
    events.complete.lock_ignore_poison()[0].files_processed
}

/// Presses F8 on `items`, paths inside the zip.
async fn delete(engine: &TestOperations, zip: &Path, items: &[&str]) -> Arc<CollectorEventSink> {
    let events = Arc::new(CollectorEventSink::new());
    let sources: Vec<PathBuf> = items.iter().map(|item| zip.join(item)).collect();
    engine
        .route_archive_delete(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            &crate::testing::app_paths_of(&sources),
            &unique_lane_id(),
            0,
            None,
            None,
        )
        .await
        .expect("start the delete");
    wait_terminal(&events).await;
    events
}

#[tokio::test]
async fn deleting_in_a_backslash_zip_removes_what_was_picked() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let zip = tmp.path().join("windows.zip");
    write_multi_zip(
        &zip,
        &[(r"dir\a.txt", b"a"), (r"dir\sub\b.txt", b"b"), (r"other\c.txt", b"c")],
    );

    let events = delete(&engine, &zip, &["dir/a.txt"]).await;
    assert_eq!(changed(&events), 1);
    assert_eq!(stored_names(&zip), [r"dir\sub\b.txt", r"other\c.txt"]);

    let events = delete(&engine, &zip, &["dir"]).await;
    assert_eq!(changed(&events), 1);
    assert_eq!(stored_names(&zip), [r"other\c.txt"]);
}

#[tokio::test]
async fn renaming_in_a_backslash_zip_renames_what_was_picked() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let zip = tmp.path().join("windows.zip");
    write_multi_zip(&zip, &[(r"dir\a.txt", b"a"), (r"dir\b.txt", b"b")]);
    let events = Arc::new(CollectorEventSink::new());
    let request = ArchiveEditRequest {
        archive_path: crate::testing::app_path_of(&zip),
        parent_volume_id: unique_lane_id(),
        changeset: Changeset {
            renames: vec![("dir/a.txt".to_string(), "dir/c.txt".to_string())],
            ..Default::default()
        },
        summary: OperationSummaryText::default(),
        skipped_count: 0,
        preview_id: None,
        packed_by: None,
    };

    engine
        .archive_edit_start(Arc::clone(&events) as Arc<dyn OperationEventSink>, request, 0)
        .await
        .expect("start the rename");
    wait_terminal(&events).await;

    assert_eq!(changed(&events), 1);
    assert_eq!(stored_names(&zip), [r"dir\c.txt", r"dir\b.txt"]);
}

/// Moves `src/<item>` into the zip's root, overwriting.
async fn move_in(engine: &TestOperations, zip: &Path, src: &Path, item: &str) -> Arc<CollectorEventSink> {
    let source_volume: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
        "src",
        src.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src.join(item)],
            zip.to_path_buf(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            true,
            None,
            None,
        )
        .await
        .expect("start the move");
    wait_terminal(&events).await;
    events
}

/// The folder merges into the `\`-spelled one, its file replaces the one there,
/// and only then do the originals go.
#[tokio::test]
async fn moving_a_folder_into_a_backslash_zip_replaces_the_file_it_meets() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let zip = tmp.path().join("windows.zip");
    write_multi_zip(&zip, &[(r"dir\a.txt", b"old"), (r"dir\b.txt", b"b")]);
    let src = tmp.path().join("src");
    std::fs::create_dir_all(src.join("dir")).expect("mkdir");
    std::fs::write(src.join("dir/a.txt"), b"new").expect("write");

    let events = move_in(&engine, &zip, &src, "dir").await;

    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 0);
    assert_eq!(stored_names(&zip), ["dir/a.txt", r"dir\b.txt"]);
    assert_eq!(read_entry(&zip, "dir/a.txt").as_deref(), Some(b"new".as_slice()));
    assert!(!src.join("dir/a.txt").exists(), "the original moved");
}

/// A pane host that counts how often an archive's panes were read again.
#[derive(Default)]
struct CountsArchiveRefreshes(Mutex<usize>);

impl ListingHost for CountsArchiveRefreshes {
    fn directory_changed(&self, _volume_id: &VolumeId, _parent_path: &AppPath, _change: DirectoryChange) {}

    fn authoritative_listing(&self, _volume_id: &VolumeId, _path: &AppPath) -> Option<Vec<cmdr_fs::entry::FileEntry>> {
        None
    }

    fn volumes_with_open_listings(&self, _volume_id_prefix: &str) -> Vec<VolumeId> {
        Vec::new()
    }

    fn refresh_archive_listings<'a>(
        &'a self,
        _volume_id: &'a VolumeId,
        _archive_path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        *self.0.lock_ignore_poison() += 1;
        Box::pin(async {})
    }

    fn sort_listing(&self, _entries: &mut [cmdr_fs::entry::FileEntry]) {}
}

/// ❗ Never a success with nothing done. The zip stays as it is, with the picked
/// item that IS there still in it, and the panes read the zip again, since what
/// they show is out of date.
#[tokio::test]
async fn deleting_an_item_the_zip_no_longer_holds_fails_and_refreshes_the_pane() {
    let panes = Arc::new(CountsArchiveRefreshes::default());
    let host = VolumeHost::builder()
        .listings(Arc::clone(&panes) as Arc<dyn ListingHost>)
        .build();
    let engine = TestOperations::with(|builder| builder.volume_host(host));
    let tmp = tempfile::tempdir().expect("tempdir");
    let zip = tmp.path().join("windows.zip");
    write_multi_zip(&zip, &[(r"dir\a.txt", b"a")]);
    let before = std::fs::read(&zip).expect("read");

    let events = delete(&engine, &zip, &["dir/a.txt", "dir/gone.txt"]).await;

    assert!(
        events.complete.lock_ignore_poison().is_empty(),
        "nothing says it went well"
    );
    let errors = events.errors.lock_ignore_poison();
    assert!(
        matches!(&errors[0].error, WriteOperationError::ArchiveEntryNotFound { name, .. } if name == "dir/gone.txt"),
        "got {:?}",
        errors[0].error
    );
    assert_eq!(std::fs::read(&zip).expect("reread"), before);
    assert_eq!(*panes.0.lock_ignore_poison(), 1);
}

//! The tag pass over a made-up disk: `read_tags` answers from a map, so every Unix runs these.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;

use cmdr_fs::testing::test_volume_id;

use super::*;
use crate::indexing::store::{EntryRow, ROOT_ID, TagProgress};

const VOLUME: &str = "tag-pass-test";

fn tag(name: &str) -> TagRef {
    TagRef {
        name: name.to_string(),
        color: 6,
    }
}

/// An index whose scan is done, and the disk its files are on.
struct Drive {
    writer: IndexWriter,
    conn: Connection,
    work: VolumeWork,
    /// What each path carries. A path missing here is gone.
    disk: RefCell<BTreeMap<String, Vec<TagRef>>>,
    asked: RefCell<Vec<String>>,
    _dir: tempfile::TempDir,
}

impl Drive {
    fn with_files(names: &[&str]) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("tags.db");
        drop(IndexStore::open(&db_path).expect("open store"));
        let volume_id = test_volume_id(VOLUME);
        let writer = IndexWriter::spawn_for(&db_path, crate::NoopEventSink::shared(), false, volume_id.clone())
            .expect("spawn writer");
        let drive = Self {
            conn: IndexStore::open_read_connection(&db_path).expect("read connection"),
            writer,
            work: VolumeWork::for_test(&volume_id),
            disk: RefCell::default(),
            asked: RefCell::default(),
            _dir: dir,
        };
        drive.scan(names);
        drive.finish_the_scan();
        drive
    }

    /// Rows as a scan writes them, on disk with no tags.
    fn scan(&self, names: &[&str]) {
        let first = self
            .writer
            .next_id()
            .fetch_add(names.len() as i64, std::sync::atomic::Ordering::Relaxed);
        let rows = names.iter().zip(first..).map(|(name, id)| row(id, name)).collect();
        for name in names {
            self.disk.borrow_mut().entry(format!("/{name}")).or_default();
        }
        self.send(WriteMessage::InsertEntriesV2(rows));
    }

    fn finish_the_scan(&self) {
        self.send(WriteMessage::UpdateMeta {
            key: "scan_completed_at".to_string(),
            value: "1".to_string(),
        });
    }

    fn send(&self, message: WriteMessage) {
        self.writer.send(message).expect("send");
        self.writer.flush_blocking().expect("flush");
    }

    fn tag_on_disk(&self, name: &str, tags: Vec<TagRef>) {
        self.disk.borrow_mut().insert(format!("/{name}"), tags);
    }

    fn read(&self, path: &Path) -> io::Result<Vec<TagRef>> {
        let path = app_text::native_text(path).into_owned();
        self.asked.borrow_mut().push(path.clone());
        let tags = self.disk.borrow().get(&path).cloned();
        tags.ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn pass(&self) -> PassEnd {
        self.pass_reading(&|path| self.read(path))
    }

    fn pass_reading(&self, read_tags: ReadTags<'_>) -> PassEnd {
        let end = run(&self.writer, &IndexPathSpace::root(), &self.work, read_tags, &|| {});
        self.writer.flush_blocking().expect("flush");
        end
    }

    fn row(&self, name: &str) -> EntryRow {
        let id = IndexStore::resolve_component(&self.conn, ROOT_ID, name)
            .expect("look the row up")
            .unwrap_or_else(|| panic!("no row for {name}"));
        IndexStore::get_entry_by_id(&self.conn, id).expect("read").expect("row")
    }

    fn progress(&self) -> TagProgress {
        IndexStore::tag_progress(&self.conn).expect("progress")
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        self.writer.shutdown();
    }
}

fn row(id: i64, name: &str) -> EntryRow {
    EntryRow {
        id,
        parent_id: ROOT_ID,
        name: name.to_string(),
        is_directory: false,
        is_symlink: false,
        logical_size: Some(1),
        physical_size: Some(1),
        modified_at: None,
        inode: None,
        tags: Vec::new(),
    }
}

/// An upsert that didn't read tags (`None`) or did.
fn upsert(name: &str, tags: Option<Vec<TagRef>>) -> WriteMessage {
    WriteMessage::UpsertEntryV2 {
        parent_id: ROOT_ID,
        name: name.to_string(),
        is_directory: false,
        is_symlink: false,
        logical_size: Some(2),
        physical_size: Some(2),
        modified_at: None,
        inode: None,
        nlink: None,
        tags,
    }
}

#[test]
fn the_pass_fills_in_what_a_scan_left_out_and_then_rests() {
    let drive = Drive::with_files(&["a", "b", "c"]);
    drive.tag_on_disk("b", vec![tag("Red"), tag("Work")]);
    assert!(drive.row("b").tags.is_empty(), "a scan reads no tags");

    assert_eq!(drive.pass(), PassEnd::AllRead);
    assert_eq!(drive.row("b").tags, vec![tag("Red"), tag("Work")]);
    assert_eq!(drive.progress().unread_from, None);

    drive.asked.borrow_mut().clear();
    assert_eq!(drive.pass(), PassEnd::AllRead);
    assert!(drive.asked.borrow().is_empty(), "nothing is owed, so nothing is asked");
}

/// A quit, or a drive pulled out, costs one batch at most: the next run starts where the last
/// stored one ended.
#[test]
fn a_stopped_pass_carries_on_where_it_stopped() {
    let names: Vec<String> = (0..BATCH_ROWS + 10).map(|i| format!("f{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut drive = Drive::with_files(&names);
    let asked = Cell::new(0);
    let stop = drive.work.cancel.clone();
    let end = drive.pass_reading(&|path| {
        asked.set(asked.get() + 1);
        if asked.get() == BATCH_ROWS + 5 {
            stop.cancel();
        }
        drive.read(path)
    });
    assert_eq!(end, PassEnd::Stopped);
    assert_eq!(asked.get(), BATCH_ROWS + 5, "it stops between two files");

    // The next launch: a writer that knows only what the database says.
    drive.writer.shutdown();
    let volume_id = test_volume_id(VOLUME);
    drive.writer = IndexWriter::spawn_for(
        &drive.writer.db_path(),
        crate::NoopEventSink::shared(),
        false,
        volume_id.clone(),
    )
    .expect("spawn writer");
    drive.work = VolumeWork::for_test(&volume_id);
    drive.asked.borrow_mut().clear();
    drive.tag_on_disk("f1009", vec![tag("Red")]);

    assert_eq!(drive.pass(), PassEnd::AllRead);
    assert_eq!(
        drive.asked.borrow().len(),
        10 + 1,
        "only the batch that was thrown away, and the tagged file once more after its store"
    );
    assert_eq!(drive.row("f1009").tags, vec![tag("Red")]);
}

#[test]
fn an_index_without_a_finished_scan_waits() {
    let drive = Drive::with_files(&["a"]);
    drive.send(WriteMessage::DeleteMeta("scan_completed_at".to_string()));
    assert_eq!(drive.pass(), PassEnd::NotYet);
    drive.finish_the_scan();
    drive.send(WriteMessage::UpdateMeta {
        key: RESCAN_IN_PLACE_KEY.to_string(),
        value: "1".to_string(),
    });
    assert_eq!(
        drive.pass(),
        PassEnd::NotYet,
        "a rescan in place reads them all again anyway"
    );
    assert!(drive.asked.borrow().is_empty());
}

/// Files a drive took with it answer "gone", and the pass must not take that for "no tags".
#[test]
fn a_drive_that_left_mid_batch_costs_no_tags() {
    use crate::indexing::host::volumes::{FakeVolumeProvider, MountIdentity, VolumeProvider, install_for_test};
    let _serialized = crate::indexing::handle::test_lock();
    let identity = MountIdentity::from_raw(0x7A65);
    let provider = FakeVolumeProvider::shared();
    provider.mount("/Volumes/cmdr-tag-test-drive", identity);
    let _installed = install_for_test(Arc::clone(&provider) as Arc<dyn VolumeProvider>);

    let mut drive = Drive::with_files(&["a", "b"]);
    drive.work = VolumeWork::for_test_on(&test_volume_id(VOLUME), identity);
    drive.tag_on_disk("b", vec![tag("Red")]);
    let end = drive.pass_reading(&|_| {
        provider.mark_unmounted("/Volumes/cmdr-tag-test-drive");
        Err(io::ErrorKind::NotFound.into())
    });
    assert_eq!(end, PassEnd::Stuck);

    provider.mount("/Volumes/cmdr-tag-test-drive", identity);
    assert_eq!(drive.pass(), PassEnd::AllRead);
    assert_eq!(drive.row("b").tags, vec![tag("Red")]);
}

#[test]
fn a_file_that_cannot_be_read_keeps_the_tags_it_had() {
    let drive = Drive::with_files(&["a"]);
    drive.send(upsert("a", Some(vec![tag("Red")])));
    let end = drive.pass_reading(&|_| Err(io::ErrorKind::PermissionDenied.into()));
    assert_eq!(end, PassEnd::AllRead);
    assert_eq!(drive.row("a").tags, vec![tag("Red")]);
}

/// The watcher heard of a change after the pass read the file, and before the pass's batch landed.
#[test]
fn a_watched_change_beats_what_the_pass_read_before_it() {
    let drive = Drive::with_files(&["a"]);
    let end = drive.pass_reading(&|_| {
        drive.send(upsert("a", Some(vec![tag("Blue")])));
        Ok(vec![tag("Red")])
    });
    assert_eq!(end, PassEnd::AllRead);
    assert_eq!(drive.row("a").tags, vec![tag("Blue")]);
}

/// The row had no tags before and has none after the change, so the batch can't tell from the row
/// that the watcher was there.
#[test]
fn a_tag_cleared_after_the_pass_read_it_does_not_come_back() {
    let drive = Drive::with_files(&["a"]);
    drive.tag_on_disk("a", vec![tag("Red")]);
    let first = Cell::new(true);
    let end = drive.pass_reading(&|path| {
        let answer = drive.read(path);
        if first.replace(false) {
            drive.tag_on_disk("a", Vec::new());
            drive.send(upsert("a", Some(Vec::new())));
        }
        answer
    });
    assert_eq!(end, PassEnd::AllRead);
    assert!(drive.row("a").tags.is_empty());
}

/// A folder renamed under the pass takes its files' paths along; the rename reaches the index a
/// moment later, and the files keep their ids.
#[test]
fn a_file_that_moved_under_the_pass_is_found_again() {
    let drive = Drive::with_files(&["old", "z"]);
    drive.disk.borrow_mut().remove("/old");
    drive.tag_on_disk("new", vec![tag("Red")]);
    let id = drive.row("old").id;
    let end = drive.pass_reading(&|path| {
        let answer = drive.read(path);
        if path == Path::new("/z") {
            drive.send(WriteMessage::MoveEntryV2 {
                entry_id: id,
                new_parent_id: ROOT_ID,
                new_name: "new".to_string(),
            });
        }
        answer
    });
    assert_eq!(end, PassEnd::AllRead);
    assert_eq!(drive.row("new").tags, vec![tag("Red")]);
}

/// A subfolder a cover walk or a live scan adds later: its rows go in without tags too.
#[test]
fn rows_added_without_tags_later_are_owed_and_nothing_else_is() {
    let drive = Drive::with_files(&["a"]);
    drive.pass();
    drive.asked.borrow_mut().clear();

    drive.send(upsert("read-live", Some(vec![tag("Red")])));
    assert_eq!(drive.progress().unread_from, None, "a live change brings its own tags");

    drive.scan(&["b"]);
    drive.tag_on_disk("b", vec![tag("Blue")]);
    assert_eq!(drive.pass(), PassEnd::AllRead);
    drive.asked.borrow_mut().dedup(); // once more after its store
    assert_eq!(*drive.asked.borrow(), vec!["/b".to_string()]);
    assert_eq!(drive.row("b").tags, vec![tag("Blue")]);
}

/// Parallel scan workers' batches land out of id order.
#[test]
fn a_row_that_lands_below_the_pass_is_still_read() {
    let drive = Drive::with_files(&["a"]);
    drive.pass();
    drive.send(WriteMessage::InsertEntriesV2(vec![row(900, "late")]));
    drive.send(WriteMessage::InsertEntriesV2(vec![row(800, "later")]));
    assert_eq!(drive.progress().unread_from, Some(800));
}

/// Tags change while nothing watches, so a finished rescan sends the pass over everything again.
#[test]
fn a_rescan_reads_every_files_tags_again_and_keeps_them_until_then() {
    let drive = Drive::with_files(&["a", "b"]);
    drive.tag_on_disk("a", vec![tag("Red")]);
    drive.pass();
    drive.tag_on_disk("a", Vec::new());
    drive.tag_on_disk("b", vec![tag("Blue")]);

    // A rescan in place re-sends the rows that changed, without tags.
    drive.send(upsert("a", None));
    assert_eq!(
        drive.row("a").tags,
        vec![tag("Red")],
        "a rescan clears nothing it didn't read"
    );
    drive.send(WriteMessage::ReadAllTagsAgain);

    assert_eq!(drive.pass(), PassEnd::AllRead);
    assert!(drive.row("a").tags.is_empty());
    assert_eq!(drive.row("b").tags, vec![tag("Blue")]);
}

/// A truncate starts the ids over, so a batch read before it speaks for other files.
#[test]
fn a_batch_read_before_a_truncate_is_dropped() {
    let drive = Drive::with_files(&["a", "b"]);
    let truncated = Cell::new(false);
    drive.pass_reading(&|_| {
        if !truncated.replace(true) {
            drive.send(WriteMessage::TruncateData);
            drive.scan(&["a", "b"]);
            return Ok(vec![tag("Red")]);
        }
        Ok(Vec::new())
    });
    assert!(
        drive.row("a").tags.is_empty(),
        "the old scan's answer isn't the new row's"
    );
    assert_eq!(drive.progress().unread_from, None);
}

/// On a mount-rooted drive the rows are relative to the mount.
#[test]
fn an_external_drives_files_are_asked_for_under_its_mount() {
    let drive = Drive::with_files(&["a"]);
    let asked: RefCell<Vec<PathBuf>> = RefCell::default();
    let read = |path: &Path| {
        asked.borrow_mut().push(path.to_path_buf());
        Ok(Vec::new())
    };
    let space = IndexPathSpace::mount_rooted("/Volumes/cmdr-tag-test-drive");
    run(&drive.writer, &space, &drive.work, &read, &|| {});
    assert_eq!(*asked.borrow(), vec![PathBuf::from("/Volumes/cmdr-tag-test-drive/a")]);
}

/// The whole task, over a real file: it wakes by itself, and it lets go of the volume when stopped.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_task_wakes_when_rows_are_owed_and_ends_with_the_volume() {
    use crate::indexing::hold::{Release, wait_until_released};
    let folder = tempfile::tempdir().expect("temp dir");
    let mount = folder.path().canonicalize().expect("canonical");
    std::fs::write(mount.join("tagged"), "x").expect("write");
    cmdr_fs::testing::metadata_fixture::set_finder_tags(&mount.join("tagged"), &[tag("Red")]);

    let mut drive = Drive::with_files(&[]);
    let volume_id = test_volume_id("tag-pass-task-test");
    drive.work = VolumeWork::for_test(&volume_id);
    let space = IndexPathSpace::mount_rooted(mount.to_str().expect("text"));
    start(&drive.writer, space, &drive.work);
    drive.scan(&["tagged"]);
    cmdr_fs::testing::wait_until(Duration::from_secs(20), "the pass to read the tag", || {
        drive.row("tagged").tags == vec![tag("Red")]
    });

    let cancel = drive.work.cancel.clone();
    drive.work = VolumeWork::for_test(&test_volume_id("tag-pass-other"));
    cancel.cancel();
    let released = tokio::task::spawn_blocking(move || wait_until_released(&volume_id, Duration::from_secs(20)))
        .await
        .expect("join");
    assert!(matches!(released, Release::Released), "{released:?}");
}

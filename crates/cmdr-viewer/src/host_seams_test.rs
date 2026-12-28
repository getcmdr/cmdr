//! What a session does with its host's answers: the log view's rows, a host with no local
//! files, what the window hears, and a pulled copy two sessions of one window share.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{app_path_of_native, test_volume_id, wait_until};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, VolumeError, VolumeId, root_volume_id};

use super::content_kind::ViewerContentKind;
use super::host::ViewerHost;
use super::host::analytics::ViewerAnalytics;
use super::host::events::{FileChange, ViewerEvents};
use super::host::pulls::{PreviewTemp, TempRemoval, ViewerPulls};
use super::pending_open::{AbandonReason, PendingOpen};
use super::session_store::{SearchStatus, ViewerOpenResult};
use super::session_test_support::{
    append_test_file, create_test_dir, literal_mode, wait_for_watcher_subscribed, write_test_file,
};
use super::testing::TestVolumes;
use super::{FULL_LOAD_THRESHOLD, RowText, SeekTarget, Viewer, ViewerError};

fn viewer_over(host: ViewerHost) -> Viewer {
    Viewer::new(host, VolumeHost::detached().runtime())
}

fn rows_of(viewer: &Viewer, sid: &str, count: usize) -> Vec<String> {
    viewer
        .get_lines(sid, SeekTarget::Row(0), count, &AtomicBool::new(false))
        .unwrap()
        .texts()
}

// ─── The log view ─────────────────

/// Hides `<` and `>`, standing in for the app's log-marker reader.
fn without_marks(line: &str) -> Cow<'_, str> {
    if line.contains(['<', '>']) {
        Cow::Owned(line.replace(['<', '>'], ""))
    } else {
        Cow::Borrowed(line)
    }
}

fn open_log(viewer: &Viewer, path: &Path, rows: RowText) -> ViewerOpenResult {
    viewer
        .open_for_window(
            &app_path_of_native(path),
            &root_volume_id(),
            "",
            true,
            rows,
            &PendingOpen::new(),
        )
        .unwrap()
}

/// The rows, a copy, and a search all read the text the log view shows, and keep doing so
/// after the backend under it was replaced.
#[test]
fn the_log_view_shows_copies_and_searches_the_same_text() {
    let viewer = viewer_over(ViewerHost {
        log_display: without_marks,
        ..ViewerHost::detached()
    });
    let dir = create_test_dir("log_view");
    let file = write_test_file(&dir, "cmdr.log", "opened <notes> fine\nclosed\n");
    let opened = open_log(&viewer, &file, RowText::LogDisplay);
    let sid = opened.session_id;
    assert_eq!(opened.initial_lines.texts(), ["opened notes fine", "closed"]);
    assert_eq!(rows_of(&viewer, &sid, 1), ["opened notes fine"]);
    viewer.reload(&sid).unwrap();
    assert_eq!(rows_of(&viewer, &sid, 1), ["opened notes fine"]);

    let whole = super::RangeEnd::Row { row: 0, offset: 0 };
    assert_eq!(
        viewer.read_range(&sid, 1, whole, super::RangeEnd::Eof).unwrap(),
        "opened notes fine\nclosed\n"
    );
    viewer.search_start(&sid, "s fine".to_string(), literal_mode()).unwrap();
    wait_until(Duration::from_secs(5), "the search to finish", || {
        matches!(viewer.search_poll(&sid, 0).unwrap().status, SearchStatus::Done)
    });
    let poll = viewer.search_poll(&sid, 0).unwrap();
    assert_eq!(poll.new_matches.iter().map(|m| m.column).collect::<Vec<_>>(), [11]);
    // Sizes stay the file's own: what the view hides still takes its bytes.
    assert_eq!((poll.total_bytes, poll.bytes_scanned), (27, 27));
    assert_eq!(viewer.get_session_status(&sid).unwrap().total_lines, Some(2));
    viewer.close_session(&sid).unwrap();

    let raw = open_log(&viewer, &file, RowText::Raw);
    assert_eq!(raw.initial_lines.texts(), ["opened <notes> fine", "closed"]);
    assert_eq!(rows_of(&viewer, &raw.session_id, 1), ["opened <notes> fine"]);
    viewer.close_session(&raw.session_id).unwrap();
}

// ─── A host with no local files ─────────────────

/// A viewer over one in-memory volume that holds no reader, on a host with or without local
/// files. The volume's `notes.txt` is nowhere on disk.
fn over_a_volume_without_readers(volume: InMemoryVolume, local_files: bool) -> (Viewer, AppPathBuf, VolumeId) {
    let volumes = Arc::new(TestVolumes::default());
    volumes.register("viewer-no-readers", Arc::new(volume));
    let viewer = viewer_over(ViewerHost {
        volumes,
        local_files,
        ..ViewerHost::detached()
    });
    let path = AppPath::from_normalized("/cmdr-test-nowhere-notes.txt")
        .expect("a canonical path")
        .to_owned();
    (viewer, path, test_volume_id("viewer-no-readers"))
}

async fn with_notes(volume: InMemoryVolume) -> InMemoryVolume {
    volume
        .import_file(
            Path::new("/cmdr-test-nowhere-notes.txt"),
            b"from the volume\n".to_vec(),
            None,
        )
        .await
        .unwrap();
    volume
}

/// The browser has no local file to fall back on, so a volume that holds no reader is read
/// a range at a time.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_without_local_files_reads_text_through_the_volume() {
    let volume = with_notes(InMemoryVolume::new("Demo")).await;
    let (viewer, path, id) = over_a_volume_without_readers(volume, false);
    tokio::task::spawn_blocking(move || {
        let opened = viewer.open_session(&path, &id).unwrap();
        assert_eq!(opened.initial_lines.texts(), ["from the volume"]);
        viewer.close_session(&opened.session_id).unwrap();
    })
    .await
    .unwrap();
}

/// There the volume's refusal is the answer. With local files, the viewer goes on to the
/// local path, and answers what it finds there.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_volume_read_is_the_answer_only_without_local_files() {
    for (local_files, says_disconnected) in [(false, true), (true, false)] {
        let volume = with_notes(InMemoryVolume::new("Demo")).await;
        volume.set_stat_answering(
            Path::new("/cmdr-test-nowhere-notes.txt"),
            VolumeError::DeviceDisconnected("gone".into()),
        );
        let (viewer, path, id) = over_a_volume_without_readers(volume, local_files);
        let answer = tokio::task::spawn_blocking(move || viewer.open_session(&path, &id))
            .await
            .unwrap();
        match answer {
            Err(ViewerError::DeviceDisconnected) => assert!(says_disconnected),
            Err(ViewerError::NotFound { .. }) => assert!(!says_disconnected),
            other => panic!("local files {local_files}: got {:?}", other.err()),
        }
    }
}

/// A picture on a phone or a server renders through ranged reads, with nothing pulled. "View
/// as text" on the same file asks for its text, so it pulls the copy text needs.
#[tokio::test(flavor = "multi_thread")]
async fn view_as_text_on_a_far_picture_opens_text() {
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
    let volume = InMemoryVolume::new("Phone");
    volume
        .import_file(Path::new("/pixel.png"), PNG.to_vec(), None)
        .await
        .unwrap();
    let volumes = Arc::new(TestVolumes::default());
    volumes.register("viewer-phone", Arc::new(volume));
    let dir = create_test_dir("as_text");
    let copy = dir.join("copy.png");
    std::fs::write(&copy, PNG).unwrap();
    let copies = Arc::new(Copies::of(&copy, |_| {}));
    let viewer = viewer_over(ViewerHost {
        volumes,
        pulls: Arc::clone(&copies) as Arc<dyn ViewerPulls>,
        ..ViewerHost::detached()
    });
    let path = AppPath::from_normalized("/pixel.png")
        .expect("a canonical path")
        .to_owned();
    tokio::task::spawn_blocking(move || {
        let id = test_volume_id("viewer-phone");
        let pulled = || copies.pulled.load(Ordering::SeqCst);
        let picture = viewer.open_session(&path, &id).unwrap();
        assert_eq!((picture.kind, pulled()), (ViewerContentKind::Image, 0));
        let text = viewer.open_session_as_text(&path, &id).unwrap();
        assert_eq!((text.kind, pulled()), (ViewerContentKind::Text, 1));
        viewer.close_session(&picture.session_id).unwrap();
        viewer.close_session(&text.session_id).unwrap();
    })
    .await
    .unwrap();
}

// ─── What the host counts ─────────────────

#[derive(Default)]
struct Counted(Mutex<Vec<(bool, bool, bool)>>);

impl ViewerAnalytics for Counted {
    fn viewer_opened(&self, result: &Result<ViewerOpenResult, ViewerError>, from_archive: bool, force_text: bool) {
        self.0
            .lock_ignore_poison()
            .push((result.is_ok(), from_archive, force_text));
    }
}

/// Every open counts once, a failed one too, and says whether it was inside an archive (the
/// archive itself isn't) and whether the user asked for text.
#[test]
fn every_open_is_counted_once_with_where_it_was() {
    let counted = Arc::new(Counted::default());
    let viewer = viewer_over(ViewerHost {
        analytics: Arc::clone(&counted) as Arc<dyn ViewerAnalytics>,
        ..ViewerHost::detached()
    });
    let dir = create_test_dir("counted");
    let zip = app_path_of_native(&write_test_file(&dir, "pack.zip", "PK"));
    let inside = app_path_of_native(&dir.join("pack.zip").join("notes.txt"));
    let sid = viewer.open_session(&zip, &root_volume_id()).unwrap().session_id;
    viewer.open_session_as_text(&inside, &root_volume_id()).unwrap_err();
    assert_eq!(
        *counted.0.lock_ignore_poison(),
        [(true, false, false), (false, true, true)]
    );
    viewer.close_session(&sid).unwrap();
}

/// Going on to a folder's next file opens it like any other, and isn't one somebody asked for.
#[test]
fn an_open_left_uncounted_is_not_counted() {
    let counted = Arc::new(Counted::default());
    let viewer = viewer_over(ViewerHost {
        analytics: Arc::clone(&counted) as Arc<dyn ViewerAnalytics>,
        ..ViewerHost::detached()
    });
    let dir = create_test_dir("step_not_counted");
    let next = app_path_of_native(&write_test_file(&dir, "next.txt", "next"));
    let open = viewer.begin_pending_open("viewer-step");
    open.leave_uncounted();
    viewer
        .open_for_window(&next, &root_volume_id(), "viewer-step", false, RowText::Raw, &open)
        .unwrap();
    assert!(counted.0.lock_ignore_poison().is_empty());
    viewer.close_session_for_window("viewer-step");
}

// ─── What the window hears ─────────────────

#[derive(Default)]
struct Heard(Mutex<Vec<FileChange>>);

impl ViewerEvents for Heard {
    fn file_changed(&self, _session_id: &str, change: FileChange) {
        self.0.lock_ignore_poison().push(change);
    }

    fn media_token_dropped(&self, _token: &str) {}
}

/// A growth nothing announced (it landed before the watch was up, or while tail mode was off)
/// is caught up with: the window hears of it, and the rows take it in.
#[test]
fn a_growth_nobody_announced_is_caught_up_with() {
    let heard = Arc::new(Heard::default());
    let viewer = viewer_over(ViewerHost {
        events: Arc::clone(&heard) as Arc<dyn ViewerEvents>,
        ..ViewerHost::detached()
    });
    let dir = create_test_dir("caught_up");
    let file = write_test_file(&dir, "log.txt", "one\n");
    let sid = viewer
        .open_session(&app_path_of_native(&file), &root_volume_id())
        .unwrap()
        .session_id;
    let heard_so_far = |what: &str, count: usize| {
        wait_until(Duration::from_secs(5), what, || {
            heard.0.lock_ignore_poison().len() >= count
        });
        heard.0.lock_ignore_poison().clone()
    };
    // The watch says one thing the test told it to, so its own catch-up is behind it.
    wait_for_watcher_subscribed();
    let canonical = std::fs::canonicalize(&file).unwrap();
    super::watcher::test_only_emit(&canonical, super::watcher::WatcherEvent::Grew(4));
    let mut expected = vec![FileChange::Grew { new_size: 4 }];
    assert_eq!(heard_so_far("the watch to be up", 1), expected);

    let new_size = append_test_file(&file, "two\n");
    viewer.set_tail_mode(&sid, true).unwrap();
    expected.push(FileChange::Grew { new_size });
    assert_eq!(heard_so_far("tail mode to catch up", 2), expected);
    wait_until(Duration::from_secs(5), "the second row", || {
        rows_of(&viewer, &sid, 9) == ["one", "two"]
    });

    let new_size = append_test_file(&file, "three\n");
    viewer.catch_up_after_subscribe(&sid, &file);
    expected.push(FileChange::Grew { new_size });
    assert_eq!(*heard.0.lock_ignore_poison(), expected);
    assert_eq!(rows_of(&viewer, &sid, 9), ["one", "two", "three"]);
    // Nothing new since: nothing to say.
    viewer.catch_up_after_subscribe(&sid, &file);
    assert_eq!(*heard.0.lock_ignore_poison(), expected);
    viewer.close_session(&sid).unwrap();
}

/// A watched file's changes reach the window in the words it acts on, tail mode or not. A
/// change that moved no byte says nothing.
#[test]
fn a_change_to_the_file_reaches_the_window() {
    let heard = Arc::new(Heard::default());
    let viewer = viewer_over(ViewerHost {
        events: Arc::clone(&heard) as Arc<dyn ViewerEvents>,
        ..ViewerHost::detached()
    });
    let dir = create_test_dir("heard");
    let file = write_test_file(&dir, "log.txt", "one\n");
    let sid = viewer
        .open_session(&app_path_of_native(&file), &root_volume_id())
        .unwrap()
        .session_id;
    wait_for_watcher_subscribed();

    use super::watcher::{WatcherEvent, test_only_emit};
    let canonical = std::fs::canonicalize(&file).unwrap();
    for event in [
        WatcherEvent::MetadataOnly,
        WatcherEvent::Grew(9),
        WatcherEvent::Shrunk,
        WatcherEvent::Replaced,
    ] {
        test_only_emit(&canonical, event);
    }
    wait_until(Duration::from_secs(5), "the window to hear three changes", || {
        heard.0.lock_ignore_poison().len() == 3
    });
    assert_eq!(
        *heard.0.lock_ignore_poison(),
        [
            FileChange::Grew { new_size: 9 },
            FileChange::Rotated,
            FileChange::Rotated
        ]
    );
    viewer.close_session(&sid).unwrap();
}

// ─── A pulled copy ─────────────────

/// Pulls every file as one copy, counting the pulls and the removals.
struct Copies {
    copy: PathBuf,
    pulled: AtomicUsize,
    removed: Arc<AtomicUsize>,
    /// Runs while the pull is under way.
    during: Box<dyn Fn(&PendingOpen) + Send + Sync>,
}

#[derive(Debug)]
struct CountedRemoval(Arc<AtomicUsize>);

impl TempRemoval for CountedRemoval {}

impl Drop for CountedRemoval {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl ViewerPulls for Copies {
    fn pull_for_viewer(
        &self,
        requested: &AppPath,
        volume_id: &VolumeId,
        open: &PendingOpen,
    ) -> Result<Option<PreviewTemp>, ViewerError> {
        self.pulled.fetch_add(1, Ordering::SeqCst);
        (self.during)(open);
        Ok(Some(PreviewTemp::new(
            self.copy.clone(),
            requested.to_owned(),
            volume_id,
            Box::new(CountedRemoval(Arc::clone(&self.removed))),
        )))
    }
}

impl Copies {
    fn of(copy: &Path, during: impl Fn(&PendingOpen) + Send + Sync + 'static) -> Self {
        Self {
            copy: copy.to_path_buf(),
            pulled: AtomicUsize::new(0),
            removed: Arc::default(),
            during: Box::new(during),
        }
    }
}

fn over_copies(copy: &Path, during: impl Fn(&PendingOpen) + Send + Sync + 'static) -> (Viewer, Arc<Copies>) {
    let copies = Arc::new(Copies::of(copy, during));
    let viewer = viewer_over(ViewerHost {
        pulls: Arc::clone(&copies) as Arc<dyn ViewerPulls>,
        ..ViewerHost::detached()
    });
    (viewer, copies)
}

fn on_a_phone(name: &str) -> AppPathBuf {
    AppPath::from_normalized(&format!("/cmdr-test-phone/{name}"))
        .expect("a canonical path")
        .to_owned()
}

fn open_in_window(viewer: &Viewer, path: &AppPath, label: &str) -> Result<String, ViewerError> {
    viewer
        .open_for_window(path, &root_volume_id(), label, true, RowText::Raw, &PendingOpen::new())
        .map(|opened| opened.session_id)
}

/// A view switch reopens the file for the same window from the copy it holds. Another
/// window, or another file, pulls its own. The copy goes with the last session holding it.
#[test]
fn a_view_switch_shares_the_windows_copy_until_the_last_session_closes() {
    let dir = create_test_dir("shared_copy");
    let copy = write_test_file(&dir, "copy.txt", "pulled\n");
    let (viewer, copies) = over_copies(&copy, |_| {});
    let pulled = || copies.pulled.load(Ordering::SeqCst);
    let removed = || copies.removed.load(Ordering::SeqCst);
    let file = on_a_phone("a.txt");

    let first = open_in_window(&viewer, &file, "viewer-1").unwrap();
    let switched = open_in_window(&viewer, &file, "viewer-1").unwrap();
    assert_eq!(pulled(), 1, "the switch pulled nothing");
    assert_eq!(rows_of(&viewer, &switched, 1), ["pulled"]);
    viewer.close_session(&first).unwrap();
    assert_eq!(removed(), 0, "the switched view still reads the copy");

    open_in_window(&viewer, &file, "viewer-2").unwrap();
    assert_eq!(pulled(), 2, "another window pulls its own");
    open_in_window(&viewer, &on_a_phone("b.txt"), "viewer-1").unwrap();
    assert_eq!(pulled(), 3, "another file does too");

    viewer.close_session(&switched).unwrap();
    assert_eq!(removed(), 1);
    viewer.close_session_for_window("viewer-1");
    viewer.close_session_for_window("viewer-2");
    assert_eq!(removed(), 3);
}

/// A window that closes while its file is being pulled gets no session, and the copy goes.
#[test]
fn a_window_closed_during_the_pull_leaves_no_session_and_no_copy() {
    let dir = create_test_dir("closed_mid_pull");
    let copy = write_test_file(&dir, "copy.txt", "pulled\n");
    let (viewer, copies) = over_copies(&copy, |open| {
        open.abandon(AbandonReason::Cancelled);
    });
    let answer = open_in_window(&viewer, &on_a_phone("a.txt"), "viewer-1");
    assert!(matches!(answer, Err(ViewerError::Cancelled)), "got {answer:?}");
    assert!(viewer.sessions().is_empty());
    assert!(viewer.windows().is_empty());
    assert_eq!(copies.removed.load(Ordering::SeqCst), 1);
}

/// A pulled copy never changes and nothing watches it, however big: it still gets its index.
#[test]
fn a_big_pulled_copy_is_indexed_but_not_watched() {
    let dir = create_test_dir("big_copy");
    let copy = write_test_file(
        &dir,
        "copy.txt",
        &"line\n".repeat(FULL_LOAD_THRESHOLD as usize / 5 + 500),
    );
    let (viewer, _copies) = over_copies(&copy, |_| {});
    let sid = open_in_window(&viewer, &on_a_phone("a.txt"), "viewer-1").unwrap();
    wait_until(Duration::from_secs(5), "the index", || {
        let status = viewer.get_session_status(&sid).unwrap();
        !status.is_indexing && status.total_rows.is_exact()
    });
    assert_eq!(super::watcher::VIEWER_WATCHER_MANAGER.watch_count(), 0);
    viewer.close_session(&sid).unwrap();
}

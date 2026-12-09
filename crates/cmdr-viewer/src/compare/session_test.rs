//! The compare session through the `Viewer`: opening each kind, a side on a volume or
//! behind a pull, the typed refusals, the view, and the close that frees both temps.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{ListingProgress, LockedContainer, RoutedKind, Volume, VolumeError, VolumeRandomReader};

use super::{
    CompareAxis, CompareError, CompareKind, CompareMode, CompareOpenWatch, CompareProgress, CompareRequest,
    CompareSegmentKind, CompareSide, CompareView,
};
use crate::encoding::FileEncoding;
use crate::host::ViewerHost;
use crate::host::pulls::{PreviewTemp, TempRemoval, ViewerPulls};
use crate::host::volumes::ViewerVolumes;
use crate::pending_open::{AbandonReason, PendingOpen};
use crate::testing::{test_viewer, test_volumes};
use crate::volume_error::map_volume_error;
use crate::{Viewer, ViewerError};
use cmdr_fs::testing::app_path_of_native;

fn view() -> CompareView {
    CompareView {
        ignore_whitespace: false,
        ignore_line_endings: false,
        show_all: false,
        expanded_folds: Vec::new(),
    }
}

fn request(window: &str, left: &Path, left_volume: &str, right: &Path, right_volume: &str) -> CompareRequest {
    CompareRequest {
        window_label: window.to_string(),
        left_path: app_path_of_native(left),
        left_volume_id: left_volume.to_string(),
        right_path: app_path_of_native(right),
        right_volume_id: right_volume.to_string(),
        mode: CompareMode::Auto,
        view: view(),
    }
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

fn open_local(viewer: &Viewer, request: &CompareRequest) -> Result<super::CompareOpenResult, CompareError> {
    viewer.open_compare_for_window(request, &PendingOpen::new(), &CompareOpenWatch::new())
}

#[test]
fn two_text_files_open_as_a_text_compare_that_serves_rows_and_changes() {
    let dir = TestDir::new("compare_session_text");
    let left = write(&dir, "a.txt", b"one\ntwo\nthree\n");
    let right = write(&dir, "b.txt", b"one\nTWO\nthree\n");
    let viewer = test_viewer();
    let opened = open_local(viewer, &request("", &left, "root", &right, "root")).expect("opens");

    assert_eq!(opened.kind, CompareKind::Text);
    assert_eq!(opened.left.file_name, "a.txt");
    assert_eq!(opened.right.total_bytes, 14);
    assert_eq!(opened.left.encoding, Some(FileEncoding::Utf8));
    let layout = opened.layout.as_ref().expect("a text compare has a layout");
    assert_eq!((layout.left_rows, layout.changes, layout.identical), (3, 1, false));
    assert!(opened.bytes.is_none());

    let chunk = viewer
        .compare_lines(&opened.session_id, CompareSide::Right, 1, 10)
        .expect("lines");
    assert_eq!((chunk.side, chunk.first_row), (CompareSide::Right, 1));
    assert_eq!(chunk.rows.len(), 2);
    assert_eq!(chunk.rows[0].kind, CompareSegmentKind::Modified);
    assert_eq!(chunk.rows[0].text, "TWO");
    let segments = viewer
        .compare_segments(&opened.session_id, CompareAxis::Aligned, 0, 3)
        .expect("segments");
    assert_eq!(segments.axis, CompareAxis::Aligned);
    assert_eq!(segments.segments.len(), 3);
    let target = viewer
        .find_compare_change(&opened.session_id, CompareAxis::Left, 0, true, false)
        .expect("finds")
        .expect("a change");
    assert_eq!(
        (target.change, target.left_row, target.right_row, target.aligned_row),
        (1, 1, 1, 1)
    );
    assert_eq!(
        viewer
            .find_compare_change(&opened.session_id, CompareAxis::Right, 1, true, false)
            .expect("finds"),
        None
    );

    let bytes = viewer
        .compare_bytes(&opened.session_id, CompareSide::Right, 4, 3)
        .expect("bytes");
    assert_eq!(bytes, b"TWO");
    let past_the_end = viewer
        .compare_bytes(&opened.session_id, CompareSide::Left, 100, 10)
        .expect("bytes");
    assert!(past_the_end.is_empty());

    viewer.close_session(&opened.session_id).expect("closes");
    assert!(matches!(
        viewer.compare_lines(&opened.session_id, CompareSide::Left, 0, 1),
        Err(CompareError::SessionNotFound { .. })
    ));
}

#[test]
fn changing_the_view_relays_out_and_rediffs_only_for_the_ignore_options() {
    let dir = TestDir::new("compare_session_view");
    let body: String = (0..30).map(|n| format!("line {n}\r\n")).collect();
    let left = write(&dir, "a.txt", body.as_bytes());
    let right = write(&dir, "b.txt", body.replace("\r\n", "\n").as_bytes());
    let viewer = test_viewer();
    let opened = open_local(viewer, &request("", &left, "root", &right, "root")).expect("opens");
    assert_eq!(opened.layout.as_ref().map(|l| l.modified_lines), Some(30));

    let never = AtomicBool::new(false);
    let relaxed = viewer
        .set_compare_view(
            &opened.session_id,
            CompareView {
                ignore_line_endings: true,
                ..view()
            },
            &never,
        )
        .expect("relays out");
    assert!(relaxed.identical);
    assert_eq!((relaxed.left_rows, relaxed.aligned_rows), (1, 1), "one fold");

    let shown = viewer
        .set_compare_view(
            &opened.session_id,
            CompareView {
                ignore_line_endings: true,
                show_all: true,
                ..view()
            },
            &never,
        )
        .expect("relays out");
    assert_eq!(shown.left_rows, 30);
    let rows = viewer
        .compare_lines(&opened.session_id, CompareSide::Left, 0, 100)
        .expect("lines");
    assert_eq!(rows.rows.len(), 30);
    assert!(rows.rows.iter().all(|row| row.kind == CompareSegmentKind::Equal));

    let cancelled = viewer.set_compare_view(&opened.session_id, view(), &AtomicBool::new(true));
    assert!(matches!(cancelled, Err(CompareError::Cancelled)), "got {cancelled:?}");
    viewer.close_session(&opened.session_id).expect("closes");
}

#[test]
fn an_older_view_change_finishing_after_a_newer_one_does_not_overwrite_it() {
    let dir = TestDir::new("compare_session_view_order");
    let body: String = (0..30).map(|n| format!("line {n}\n")).collect();
    let left = write(&dir, "a.txt", body.as_bytes());
    let right = write(&dir, "b.txt", body.replace("line 15", "LINE 15").as_bytes());
    let viewer = test_viewer();
    let opened = open_local(viewer, &request("", &left, "root", &right, "root")).expect("opens");
    let id = &opened.session_id;
    let never = AtomicBool::new(false);

    // The slow re-diff starts first; a fold expansion starts while it runs and lands first.
    let older = viewer.compare_view_ticket(id).expect("ticket");
    let newer = viewer.compare_view_ticket(id).expect("ticket");
    let shown = CompareView {
        show_all: true,
        ..view()
    };
    let installed = viewer
        .set_compare_view_as(id, newer, shown, &never)
        .expect("the newest change installs");
    assert_eq!(installed.left_rows, 30);
    let late = viewer.set_compare_view_as(
        id,
        older,
        CompareView {
            ignore_whitespace: true,
            ..view()
        },
        &never,
    );

    assert!(matches!(late, Err(CompareError::Cancelled)), "got {late:?}");
    let rows = viewer.compare_lines(id, CompareSide::Left, 0, 100).expect("lines");
    assert_eq!(rows.rows.len(), 30, "the newer view's layout stays");
    viewer.close_session(id).expect("closes");
}

#[test]
fn a_binary_side_makes_an_auto_compare_a_byte_scan() {
    let dir = TestDir::new("compare_session_binary");
    let left = write(&dir, "a.bin", b"\x00\x01\x02\x03rest");
    let right = write(&dir, "b.bin", b"\x00\x01\xFF\x03rest and more");
    let viewer = test_viewer();
    let opened = open_local(viewer, &request("", &left, "root", &right, "root")).expect("opens");
    assert_eq!(opened.kind, CompareKind::Bytes);
    assert!(opened.layout.is_none());
    let verdict = opened.bytes.expect("a byte verdict");
    assert_eq!(
        (verdict.left_size, verdict.right_size, verdict.first_difference),
        (8, 17, Some(2))
    );
    assert!(opened.left.encoding.is_none());
    // A byte compare has no rows, changes, or layout to change.
    assert!(
        viewer
            .compare_lines(&opened.session_id, CompareSide::Left, 0, 10)
            .expect("lines")
            .rows
            .is_empty()
    );
    assert!(
        viewer
            .compare_segments(&opened.session_id, CompareAxis::Left, 0, 10)
            .expect("segments")
            .segments
            .is_empty()
    );
    assert_eq!(
        viewer
            .find_compare_change(&opened.session_id, CompareAxis::Aligned, 0, true, false)
            .expect("finds"),
        None
    );
    assert!(matches!(
        viewer.set_compare_view(&opened.session_id, view(), &AtomicBool::new(false)),
        Err(CompareError::SessionNotFound { .. })
    ));
    // Both sides' bytes in one answer, with a bit set for each byte that differs or that
    // only the longer side has.
    let pair = viewer.compare_byte_pair(&opened.session_id, 1, 9).expect("reads");
    assert_eq!(pair.offset, 1);
    assert_eq!(pair.left, b"\x01\x02\x03rest");
    assert_eq!(pair.right, b"\x01\xFF\x03rest a");
    // Byte 1 (\x02 vs \xFF), and bytes 7 and 8 (only the right has them).
    assert_eq!(pair.differs, vec![0b1000_0010, 0b0000_0001]);
    let past = viewer.compare_byte_pair(&opened.session_id, 100, 10).expect("reads");
    assert!(past.left.is_empty() && past.right.is_empty() && past.differs.is_empty());
    viewer.close_session(&opened.session_id).expect("closes");
}

#[test]
fn bytes_mode_scans_even_two_text_files() {
    let dir = TestDir::new("compare_session_bytes_mode");
    let left = write(&dir, "a.txt", b"same");
    let right = write(&dir, "b.txt", b"same");
    let mut asked = request("", &left, "root", &right, "root");
    asked.mode = CompareMode::Bytes;
    let opened = open_local(test_viewer(), &asked).expect("opens");
    assert_eq!(opened.kind, CompareKind::Bytes);
    assert_eq!(opened.bytes.and_then(|v| v.first_difference), None);
    test_viewer().close_session(&opened.session_id).expect("closes");
}

#[test]
fn a_utf16_side_and_a_windows_1252_side_compare_by_their_decoded_text() {
    let dir = TestDir::new("compare_session_encodings");
    let text = "café\nnaïve\n";
    let mut utf16 = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    let (cp1252, _, _) = encoding_rs::WINDOWS_1252.encode(text);
    let left = write(&dir, "a.txt", &utf16);
    let right = write(&dir, "b.txt", &cp1252);
    let opened = open_local(test_viewer(), &request("", &left, "root", &right, "root")).expect("opens");
    assert_eq!(opened.kind, CompareKind::Text);
    assert_eq!(opened.left.encoding, Some(FileEncoding::Utf16Le));
    assert_eq!(opened.right.encoding, Some(FileEncoding::Windows1252));
    assert!(opened.layout.expect("a layout").identical);
    test_viewer().close_session(&opened.session_id).expect("closes");
}

#[test]
fn a_missing_side_answers_not_found_for_that_side() {
    let dir = TestDir::new("compare_session_missing");
    let left = write(&dir, "a.txt", b"here");
    let result = open_local(
        test_viewer(),
        &request("", &left, "root", &dir.join("nope.txt"), "root"),
    );
    assert!(
        matches!(
            result,
            Err(CompareError::Side {
                side: CompareSide::Right,
                error: ViewerError::NotFound { .. }
            })
        ),
        "got {:?}",
        result.err()
    );
    let directory = open_local(test_viewer(), &request("", &dir, "root", &left, "root"));
    assert!(
        matches!(
            directory,
            Err(CompareError::Side {
                side: CompareSide::Left,
                error: ViewerError::IsDirectory
            })
        ),
        "got {:?}",
        directory.err()
    );
}

#[test]
fn an_over_cap_side_is_refused_typed_before_either_side_is_read() {
    let dir = TestDir::new("compare_session_over_cap");
    let small = write(&dir, "a.txt", b"small\n");
    // A sparse file: a NUL would read as binary, so the hole starts past the 64 KiB head
    // the binary sniff reads.
    let big = write(&dir, "big.txt", "text\n".repeat(20_000).as_bytes());
    let file = std::fs::OpenOptions::new().write(true).open(&big).expect("opens");
    file.set_len(super::TEXT_COMPARE_MAX_BYTES + 1)
        .expect("sizes a sparse file");
    drop(file);
    let watch = CompareOpenWatch::new();
    let open = PendingOpen::new();
    let result = test_viewer().open_compare_for_window(&request("", &small, "root", &big, "root"), &open, &watch);
    match result {
        Err(CompareError::TooLargeForText {
            side, size, max_bytes, ..
        }) => {
            assert_eq!(side, CompareSide::Right);
            assert_eq!(size, super::TEXT_COMPARE_MAX_BYTES + 1);
            assert_eq!(max_bytes, super::TEXT_COMPARE_MAX_BYTES);
        }
        other => panic!("expected TooLargeForText, got {:?}", other.err()),
    }
    // Refused before any read: the last stage reported is the right side's open.
    assert!(
        matches!(
            watch.progress(&open),
            Some(CompareProgress::Opening {
                side: CompareSide::Right,
                ..
            })
        ),
        "got {:?}",
        watch.progress(&open)
    );
}

#[test]
fn an_abandoned_open_answers_cancelled_and_leaves_no_session() {
    let dir = TestDir::new("compare_session_abandoned");
    let left = write(&dir, "a.txt", b"a\n");
    let right = write(&dir, "b.txt", b"b\n");
    let open = PendingOpen::new();
    open.abandon(AbandonReason::StoppedResponding);
    let result = test_viewer().open_compare_for_window(
        &request("compare-abandoned", &left, "root", &right, "root"),
        &open,
        &CompareOpenWatch::new(),
    );
    assert!(
        matches!(result, Err(CompareError::StoppedResponding)),
        "got {:?}",
        result.err()
    );
}

// ── A side on a volume ──────────────────────────────────────────────────────────────

/// A share holding one file it serves through a held reader, nowhere on disk.
struct OneFileShare {
    root: AppPathBuf,
    file: AppPathBuf,
    bytes: Vec<u8>,
}

struct OneFileReader(Vec<u8>);

impl VolumeRandomReader for OneFileReader {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(
        &self,
        offset: u64,
        len: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, VolumeError>> + Send + '_>> {
        let start = (offset as usize).min(self.0.len());
        let end = (start + len).min(self.0.len());
        let bytes = self.0[start..end].to_vec();
        Box::pin(async move { Ok(bytes) })
    }

    fn close(self: Box<Self>) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send>> {
        Box::pin(async { Ok(()) })
    }
}

impl Volume for OneFileShare {
    fn name(&self) -> &str {
        "Share"
    }

    fn root(&self) -> &AppPath {
        &self.root
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if *path != *self.file {
                return Err(VolumeError::NotFound(path.wire().into_owned()));
            }
            let mut entry = FileEntry::new(
                cmdr_fs::app_name!("notes.txt").to_owned(),
                path.to_owned(),
                false,
                false,
            );
            entry.size = Some(self.bytes.len() as u64);
            Ok(entry)
        })
    }

    fn paths_are_os_visible(&self) -> bool {
        false
    }

    fn open_random_reader<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeRandomReader>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if *path != *self.file {
                return Err(VolumeError::NotFound(path.wire().into_owned()));
            }
            Ok(Box::new(OneFileReader(self.bytes.clone())) as Box<dyn VolumeRandomReader>)
        })
    }
}

#[test]
fn a_side_on_a_share_reads_through_its_held_reader() {
    let root = AppPath::from_normalized("/Volumes/cmdr-test-compare-share")
        .expect("a canonical share root")
        .to_owned();
    let file = root
        .join(AppName::from_app_spelling("notes.txt").expect("a name"))
        .expect("the file joins");
    let share = OneFileShare {
        root,
        file: file.clone(),
        bytes: b"shared\nline\n".to_vec(),
    };
    test_volumes().register("compare-share", Arc::new(share));
    let dir = TestDir::new("compare_session_share");
    let local = write(&dir, "notes.txt", b"shared\nLINE\n");

    let mut asked = request("", &local, "root", &local, "compare-share");
    asked.right_path = file.clone();
    let opened = open_local(test_viewer(), &asked).expect("opens");
    assert_eq!(opened.right.file_name, "notes.txt");
    assert_eq!(opened.layout.expect("a layout").modified_lines, 1);
    test_viewer().close_session(&opened.session_id).expect("closes");
    test_volumes().unregister("compare-share");
}

// ── Sides behind a pull ─────────────────────────────────────────────────────────────

/// Removes its temp directory on drop, as the app's materializer does.
#[derive(Debug)]
struct RemoveDir(PathBuf);

impl TempRemoval for RemoveDir {}

impl Drop for RemoveDir {
    fn drop(&mut self) {
        let _ = cmdr_fs::dir_read::remove_dir_all(&self.0);
    }
}

/// Pulls volume `pulled`'s files (local files, for the test) into temps under `root`,
/// and answers a locked archive for volume `locked`.
struct TestPulls {
    root: PathBuf,
    temps: Mutex<Vec<PathBuf>>,
}

impl ViewerPulls for TestPulls {
    fn pull_for_viewer(
        &self,
        requested: &AppPath,
        volume_id: &str,
        open: &PendingOpen,
    ) -> Result<Option<PreviewTemp>, ViewerError> {
        match volume_id {
            "locked" => Err(map_volume_error(
                VolumeError::NeedsPassword {
                    container: LockedContainer::Archive,
                    wrong_attempt: false,
                },
                Some(RoutedKind::Archive),
                requested,
            )),
            "pulled" => {
                let mut temps = self.temps.lock_ignore_poison();
                let dir = self.root.join(format!("pull-{}", temps.len()));
                std::fs::create_dir_all(&dir)?;
                let temp_file = dir.join(&*requested.file_name().expect("a file name").wire());
                let native = requested.to_native().expect("a pulled test file is local");
                let copied = std::fs::copy(native, &temp_file)?;
                open.record_pull(copied, Some(copied));
                temps.push(temp_file.clone());
                Ok(Some(PreviewTemp::new(
                    temp_file,
                    requested.to_owned(),
                    volume_id,
                    Box::new(RemoveDir(dir)),
                )))
            }
            _ => Ok(None),
        }
    }
}

struct NoVolumesHere;

impl ViewerVolumes for NoVolumesHere {
    fn get(&self, _volume_id: &str) -> Option<Arc<dyn Volume>> {
        None
    }

    fn routes_over_its_parent(&self, _path: &AppPath) -> bool {
        false
    }
}

fn pulling_viewer(root: &Path) -> (Viewer, Arc<TestPulls>) {
    let pulls = Arc::new(TestPulls {
        root: root.to_path_buf(),
        temps: Mutex::new(Vec::new()),
    });
    let host = ViewerHost {
        volumes: Arc::new(NoVolumesHere),
        pulls: Arc::clone(&pulls) as Arc<dyn ViewerPulls>,
        ..ViewerHost::detached()
    };
    (Viewer::new(host, VolumeHost::detached().runtime()), pulls)
}

#[test]
fn a_locked_archive_side_answers_needs_password_for_that_side() {
    let dir = TestDir::new("compare_session_locked");
    let left = write(&dir, "a.txt", b"a\n");
    let (viewer, _pulls) = pulling_viewer(&dir);
    let result = open_local(
        &viewer,
        &request("", &left, "root", &dir.join("x.zip/inner.txt"), "locked"),
    );
    assert!(
        matches!(
            result,
            Err(CompareError::Side {
                side: CompareSide::Right,
                error: ViewerError::NeedsPassword {
                    container: LockedContainer::Archive,
                    wrong_attempt: false,
                }
            })
        ),
        "got {:?}",
        result.err()
    );
}

#[test]
fn closing_the_compare_window_frees_both_pulled_temps() {
    let dir = TestDir::new("compare_session_temps");
    let sources = TestDir::new("compare_session_temps_sources");
    let left = write(&sources, "left.txt", b"one\ntwo\n");
    let right = write(&sources, "right.txt", b"one\n2\n");
    let (viewer, pulls) = pulling_viewer(&dir);

    let open = PendingOpen::new();
    let watch = CompareOpenWatch::new();
    let opened = viewer
        .open_compare_for_window(&request("compare-1", &left, "pulled", &right, "pulled"), &open, &watch)
        .expect("opens");
    let temps = pulls.temps.lock_ignore_poison().clone();
    assert_eq!(temps.len(), 2);
    assert!(
        temps.iter().all(|temp| temp.exists()),
        "both temps live while the compare does"
    );
    assert_eq!(opened.left.file_name, "left.txt");
    assert_eq!(watch.progress(&open), Some(CompareProgress::Diffing));

    viewer.close_session_for_window("compare-1");
    assert!(
        temps.iter().all(|temp| !temp.exists()),
        "closing the window removed both temps"
    );
    assert!(matches!(
        viewer.compare_lines(&opened.session_id, CompareSide::Left, 0, 1),
        Err(CompareError::SessionNotFound { .. })
    ));
}

#[test]
fn an_opening_sides_progress_carries_its_pulls_bytes() {
    let open = PendingOpen::new();
    let watch = CompareOpenWatch::new();
    assert_eq!(watch.progress(&open), None);
    watch.record(CompareProgress::Opening {
        side: CompareSide::Right,
        bytes_done: 0,
        bytes_total: None,
    });
    open.record_pull(10, Some(40));
    assert_eq!(
        watch.progress(&open),
        Some(CompareProgress::Opening {
            side: CompareSide::Right,
            bytes_done: 10,
            bytes_total: Some(40),
        })
    );
}

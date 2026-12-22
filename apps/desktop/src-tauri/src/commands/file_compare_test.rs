//! Tests for the compare window's commands: the pulling open's progress and stall rule,
//! the view change's deadline, and the typed answers for an unknown compare.

use super::*;
use crate::file_viewer::compare::CompareKind;
use crate::ignore_poison::IgnorePoison;
use cmdr_fs::app_path::AppPath;

/// Registers an in-memory phone under `id` whose 64 KiB chunks arrive `delay` apart,
/// holding `len` bytes of text at `notes.txt`, and returns that file's path.
async fn a_phone_sending_slowly(id: &str, len: usize, delay: Duration) -> String {
    use crate::file_system::volume::manager::get_volume_manager;
    use crate::file_system::volume::{InMemoryVolume, Volume as _};

    let root = format!("mtp://{id}/1");
    let volume = InMemoryVolume::new("Phone")
        .with_root(&root)
        .with_read_chunk_delay(delay);
    let path = format!("{root}/notes.txt");
    volume
        .create_file(
            AppPath::from_normalized(&path).expect("a canonical phone path"),
            &b"line\n".repeat(len / 5),
        )
        .await
        .expect("seed the file");
    get_volume_manager().register(&cmdr_fs::testing::test_volume_id(id), Arc::new(volume));
    path
}

fn request(left_path: String, left_volume_id: &str, right_path: String) -> CompareRequest {
    CompareRequest {
        window_label: String::new(),
        left_path: crate::commands::file_viewer::sent_path(&left_path).expect("an app path"),
        left_volume_id: left_volume_id.to_string(),
        right_path: crate::commands::file_viewer::sent_path(&right_path).expect("an app path"),
        right_volume_id: "root".to_string(),
        mode: CompareMode::Auto,
        view: CompareView {
            ignore_whitespace: false,
            ignore_line_endings: false,
            show_all: false,
            expanded_folds: Vec::new(),
        },
    }
}

/// While a side pulls, the window hears that side's bytes arriving; the open then
/// diffs, and closing the compare lets go of the pulled temp, which goes once its two
/// minutes in the kept copies run out.
#[tokio::test]
async fn a_compare_reports_a_pulling_sides_progress_and_lets_go_of_its_temp_on_close() {
    let extract = crate::test_support::TestDir::new("compare_pull_emit");
    file_viewer::init_materialize_dir(extract.to_path_buf());
    let len = 6 * 64 * 1024;
    let phone = a_phone_sending_slowly("compare-emit-cell", len, Duration::from_millis(100)).await;
    let local = crate::test_support::TestDir::new("compare_pull_emit_local");
    let right = local.join("notes.txt");
    std::fs::write(&right, b"line\nchanged\n").expect("writes the right side");
    let heard = Arc::new(std::sync::Mutex::new(Vec::<CompareProgress>::new()));

    let outcome = {
        let heard = Arc::clone(&heard);
        open_compare(
            request(
                phone,
                "compare-emit-cell",
                crate::test_support::native_app_path(&right).to_text().into_owned(),
            ),
            Duration::from_secs(5),
            move |progress| heard.lock_ignore_poison().push(progress),
        )
        .await
    };
    let opened = outcome.expect("the compare opens");
    assert_eq!(opened.kind, CompareKind::Text);
    assert!(
        heard.lock_ignore_poison().iter().any(|progress| matches!(
            progress,
            CompareProgress::Opening {
                side: CompareSide::Left,
                bytes_done,
                bytes_total: Some(total),
            } if *bytes_done > 0 && *total == len as u64 / 5 * 5
        )),
        "the window hears the left side's pull, got {:?}",
        heard.lock_ignore_poison()
    );
    assert!(cmdr_fs::dir_read::read_dir(&extract).is_ok_and(|entries| entries.count() == 1));

    compare_close(opened.session_id.clone()).expect("closes");
    file_viewer::copy_cache::COPIES.run_out_the_clock();
    assert!(
        cmdr_fs::dir_read::read_dir(&extract).is_ok_and(|entries| entries.count() == 0),
        "closing the compare let go of the temp"
    );
    // A second close is a no-op, and the closed compare is gone.
    compare_close(opened.session_id.clone()).expect("closes again");
    assert!(matches!(
        compare_get_lines(opened.session_id.clone(), CompareSide::Left, 0, 10).await,
        Err(CompareError::SessionNotFound { .. })
    ));
    assert!(matches!(
        compare_get_segments(opened.session_id, CompareAxis::Aligned, 0, 10).await,
        Err(CompareError::SessionNotFound { .. })
    ));
}

/// A side whose pull gets no bytes for the stall limit answers the typed
/// `StoppedResponding`, and the detached pull still removes its temp.
#[tokio::test]
async fn a_side_that_goes_quiet_answers_stopped_responding_and_leaves_no_temp() {
    let extract = crate::test_support::TestDir::new("compare_pull_stall");
    file_viewer::init_materialize_dir(extract.to_path_buf());
    let phone = a_phone_sending_slowly("compare-stall-cell", 3 * 64 * 1024, Duration::from_millis(900)).await;
    let local = crate::test_support::TestDir::new("compare_pull_stall_local");
    let right = local.join("b.txt");
    std::fs::write(&right, b"b\n").expect("writes the right side");

    let outcome = open_compare(
        request(
            phone,
            "compare-stall-cell",
            crate::test_support::native_app_path(&right).to_text().into_owned(),
        ),
        Duration::from_millis(250),
        |_| {},
    )
    .await;

    assert!(
        matches!(outcome, Err(CompareError::StoppedResponding)),
        "a quiet pull answers StoppedResponding, got {outcome:?}"
    );
    crate::test_support::wait_until_async(Duration::from_secs(5), "the quiet pull to remove its temp", || {
        cmdr_fs::dir_read::read_dir(&extract).is_ok_and(|entries| entries.count() == 0)
    })
    .await;
}

/// A view change past its deadline answers `TimedOut`, and the re-layout is told to stop.
#[tokio::test]
async fn a_view_change_that_times_out_is_told_to_stop() {
    let stopped = Arc::new(AtomicBool::new(false));
    let work_stopped = Arc::clone(&stopped);
    let outcome = set_view_within(Duration::from_millis(20), move |cancel| {
        crate::test_support::wait_until(Duration::from_secs(5), "the deadline to flip the flag", || {
            cancel.load(Ordering::Relaxed)
        });
        work_stopped.store(true, Ordering::Relaxed);
        Err(CompareError::Cancelled)
    })
    .await;

    assert!(matches!(outcome, Err(CompareError::TimedOut)), "got {outcome:?}");
    crate::test_support::wait_until_async(Duration::from_secs(5), "the orphaned re-layout to stop", || {
        stopped.load(Ordering::Relaxed)
    })
    .await;
}

/// A panic in a compare's blocking work answers the typed `Internal`, never an I/O
/// failure pinned on a side that did nothing wrong.
#[tokio::test]
async fn a_panicking_view_change_answers_internal() {
    let outcome = set_view_within(Duration::from_secs(5), |_cancel| panic!("a bug in the layout")).await;
    assert!(matches!(outcome, Err(CompareError::Internal { .. })), "got {outcome:?}");
}

/// Every read of a compare that isn't open answers `SessionNotFound`, typed.
#[tokio::test]
async fn reads_of_an_unknown_compare_answer_session_not_found() {
    let id = || "no-such-compare".to_string();
    assert!(matches!(
        compare_find_change(id(), CompareAxis::Left, 0, true, false).await,
        Err(CompareError::SessionNotFound { .. })
    ));
    assert!(matches!(
        compare_row_of_line(id(), CompareSide::Left, 1).await,
        Err(CompareError::SessionNotFound { .. })
    ));
    assert!(matches!(
        compare_get_byte_pair(id(), 0, 10).await,
        Err(CompareError::SessionNotFound { .. })
    ));
    let view = CompareView {
        ignore_whitespace: true,
        ignore_line_endings: false,
        show_all: false,
        expanded_folds: Vec::new(),
    };
    assert!(matches!(
        compare_set_view(id(), view).await,
        Err(CompareError::SessionNotFound { .. })
    ));
}

//! A top-level folder skipped whole still fills both progress bars (#2248): the totals hold
//! every file in it, so the skip credits every one of them, whichever driver runs and however
//! the folder came to be skipped. What the operation REPORTS stays one skipped item, and the
//! completion never counts the folder's files as copied.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{InMemoryVolume, Volume};

use super::faulty_volume::FaultyVolume;
use super::{copy_volumes_with_progress, move_volumes_with_progress};
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, StartAnswers, VolumeCopyConfig, WriteOperationPhase};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Driver {
    SerialCopy,
    ConcurrentCopy,
    Move,
}

/// Why the folder is skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    /// A file has its name at the destination.
    Clash,
    /// The destination can't store its name.
    RefusedName,
}

/// Longer than any name the destination takes here.
const LONG_FOLDER: &str = "a folder with a name this destination can't store";

async fn put(volume: &InMemoryVolume, path: &str, bytes: &[u8]) {
    let path = AppPath::from_normalized(path).expect("a canonical path");
    volume
        .create_directory_all(path.parent().expect("a parent"))
        .await
        .expect("parent folder");
    volume.create_file(path, bytes).await.expect("file");
}

/// Skips the folder named `skipped` (three files, 12 bytes) while the files in `copied`
/// (one byte each) go, and checks how it ended.
async fn assert_both_bars_fill(driver: Driver, cause: Cause, skipped: &str, copied: &[&str], interval: Duration) {
    let case = format!("{driver:?}, {cause:?}, {skipped}, {interval:?}");
    let engine = TestOperations::new();
    let source = InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000);
    for (name, bytes) in [("1.bin", 3), ("2.bin", 4), ("sub/3.bin", 5)] {
        put(&source, &format!("/src/{skipped}/{name}"), &vec![b'x'; bytes]).await;
    }
    for name in copied {
        put(&source, &format!("/src/{name}"), b"y").await;
    }
    let dest = InMemoryVolume::new("Dest").with_space_info(10_000_000, 10_000_000);
    dest.create_directory(app_path!("/dst")).await.expect("dst");
    if cause == Cause::Clash {
        put(&dest, &format!("/dst/{skipped}"), b"a file of that name").await;
    }
    let dest = FaultyVolume::wrapping(Arc::new(dest)).with_max_concurrent_ops(match driver {
        Driver::SerialCopy => 1,
        Driver::ConcurrentCopy | Driver::Move => 4,
    });
    let dest = match cause {
        Cause::Clash => dest,
        Cause::RefusedName => dest.refusing_names_longer_than(LONG_FOLDER.len() - 1),
    }
    .arc();
    let source = FaultyVolume::wrapping(Arc::new(source))
        .with_max_concurrent_ops(4)
        .arc();
    // Nobody to ask about the refused name: it's skipped.
    let state = Arc::new(
        engine
            .new_operation_state(interval)
            .answering((cause == Cause::RefusedName).then(StartAnswers::skipping_clashes)),
    );
    let sources: Vec<AppPathBuf> = std::iter::once(skipped)
        .chain(copied.iter().copied())
        .map(|name| {
            AppPath::from_normalized(&format!("/src/{name}"))
                .expect("a canonical path")
                .to_owned()
        })
        .collect();
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    };

    let result = match driver {
        Driver::SerialCopy | Driver::ConcurrentCopy => {
            copy_volumes_with_progress(
                events.clone(),
                "op-skipped-folder",
                &state,
                source.clone(),
                &sources,
                dest.clone(),
                app_path!("/dst"),
                &config,
            )
            .await
        }
        Driver::Move => {
            move_volumes_with_progress(
                events.clone(),
                "op-skipped-folder",
                &state,
                source.clone(),
                &sources,
                dest.clone(),
                app_path!("/dst"),
                &config,
            )
            .await
        }
    };

    result.unwrap_or_else(|e| panic!("{case}: {e:?}"));
    let kept = AppPath::from_normalized(&format!("/src/{skipped}/sub/3.bin"))
        .expect("a canonical path")
        .to_owned();
    assert!(source.exists(&kept).await, "{case}: the skipped folder stays whole");
    let (all_files, all_bytes) = (3 + copied.len(), 12 + copied.len() as u64);
    let progress = events.progress.lock_ignore_poison();
    let last = progress
        .iter()
        .rfind(|event| event.phase == WriteOperationPhase::Copying)
        .unwrap_or_else(|| panic!("{case}: no progress"));
    assert_eq!((last.files_total, last.bytes_total), (all_files, all_bytes), "{case}");
    assert_eq!(
        (last.files_done, last.bytes_done),
        (all_files, all_bytes),
        "{case}: both bars reach their totals"
    );
    let complete = &events.complete.lock_ignore_poison()[0];
    assert_eq!(complete.files_skipped, 1, "{case}: one item, as it always read");
    assert_eq!(
        complete.files_processed,
        copied.len() + 1,
        "{case}: the folder's files are never counted as copied"
    );
    assert_eq!(
        complete.bytes_processed,
        copied.len() as u64,
        "{case}: nor are its bytes"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_skipped_beside_files_that_go_fills_both_bars() {
    for (driver, copied) in [
        (Driver::SerialCopy, &["z.txt"][..]),
        (Driver::ConcurrentCopy, &["x.txt", "y.txt", "z.txt"][..]),
        (Driver::Move, &["z.txt"][..]),
    ] {
        for (cause, skipped) in [(Cause::Clash, "album"), (Cause::RefusedName, LONG_FOLDER)] {
            assert_both_bars_fill(driver, cause, skipped, copied, Duration::ZERO).await;
        }
    }
}

/// The skip that ends the bars goes out past the throttle, or they'd stand short until the
/// operation settles. Folders go first, so here the folder is all there is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skip_that_ends_the_bars_isnt_eaten_by_the_throttle() {
    for driver in [Driver::SerialCopy, Driver::Move] {
        assert_both_bars_fill(driver, Cause::Clash, "album", &[], Duration::from_secs(60)).await;
    }
}

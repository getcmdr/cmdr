//! What the flushes before the removals cost an undo of a move between two drives
//! (`crates/cmdr-operation-log/DETAILS.md` § "Many files share one flush"), on this computer's
//! disk. By hand, straight from the test binary, since nextest stops a test after 8 s:
//! `cargo test -p cmdr-operations --lib move_back_cost_tests:: -- --ignored --nocapture`.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::test_support::*;
use crate::host::testing::pane_order_host;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::{OpKind, RollbackState};
use cmdr_operation_log::writer::JournalItem;

/// What a flush of the home does.
#[derive(Clone, Copy, Debug)]
enum Flush {
    /// Says "flushed" and does nothing: what the undo costs without the barrier.
    Free,
    /// This disk's own.
    Real,
    /// This disk's own, and then as long as an internal SSD's `F_FULLFSYNC` in a Mac took, for a
    /// computer whose disk has no barrier of its own (Linux syncs each file as it's written).
    LikeAMacs,
}

const MACS_BARRIER: Duration = Duration::from_millis(10);

/// The home, counting its flushes.
struct Counted {
    inner: Arc<dyn Volume>,
    flush: Flush,
    flushes: AtomicUsize,
}

crate::forward_volume_methods!(impl Volume for Counted, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn flush_writes(&self) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + '_>> {
        Box::pin(async {
            self.flushes.fetch_add(1, Ordering::Relaxed);
            match self.flush {
                Flush::Free => Ok(()),
                Flush::Real => self.inner.flush_writes().await,
                Flush::LikeAMacs => {
                    // allowed-test-sleep: the cost being measured, not a wait for anything.
                    tokio::time::sleep(MACS_BARRIER).await;
                    self.inner.flush_writes().await
                }
            }
        })
    }
});

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, not a check: it prints how long an undo takes"]
async fn an_undo_of_500_small_files() {
    // Taking turns, so a busy computer doesn't slow only one of them.
    for _round in 0..3 {
        for flush in [Flush::Free, Flush::Real, Flush::LikeAMacs] {
            undo_of(500, flush).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, not a check: it prints how long an undo takes"]
async fn an_undo_of_10_000_small_files() {
    for flush in [Flush::Free, Flush::Real, Flush::LikeAMacs] {
        undo_of(10_000, flush).await;
    }
}

#[allow(clippy::print_stderr, reason = "a measurement prints its numbers")]
async fn undo_of(count: usize, flush: Flush) {
    let dir = TestDir::new("move_back_cost");
    let (home, there) = (dir.join("home"), dir.join("there"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&there).unwrap();
    let text = |path: &std::path::Path| path.to_str().expect("a plain name").to_owned();
    let mut rows = Vec::new();
    for i in 0..count {
        let moved = there.join(format!("{i}.txt"));
        std::fs::write(&moved, vec![b'x'; 4_096]).unwrap();
        let saved = std::fs::metadata(&moved).unwrap().modified().unwrap();
        let saved = saved.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let back = home.join(format!("{i}.txt"));
        rows.push(JournalItem {
            mtime: Some(i64::try_from(saved).unwrap()),
            ..file_unit(i as i64, "home", &text(&back), "there", &text(&moved), 4_096)
        });
    }
    let rig = Rig::new();
    let at_home = Arc::new(Counted {
        inner: Arc::new(LocalVolume::local_folder("Home", home.clone(), pane_order_host())),
        flush,
        flushes: AtomicUsize::new(0),
    });
    rig.vm.register("home", Arc::clone(&at_home) as Arc<dyn Volume>);
    let there = Arc::new(LocalVolume::local_folder("There", there.clone(), pane_order_host()));
    rig.vm.register("there", there);
    rig.seed(
        "op",
        OpKind::Move,
        "home",
        Some("there"),
        RollbackState::Rollbackable,
        rows,
    );

    let started = Instant::now();
    let report = rig.rollback("op").await;
    let took = started.elapsed();
    assert_eq!(
        report.final_state,
        RollbackState::RolledBack,
        "{:?}",
        report.skips.first()
    );
    let each = took / u32::try_from(count).expect("a small count");
    let flushes = at_home.flushes.load(Ordering::Relaxed);
    eprintln!("count: {count}, flush: {flush:?}, flushes: {flushes}, took: {took:?}, each: {each:?}");
}

//! What the flush before each removal costs an undo of a move between two drives
//! (`crates/cmdr-operation-log/DETAILS.md` § "A move back that's half done"), on this computer's
//! disk. By hand, straight from the test binary, since nextest stops a test after 8 s:
//! `cargo test -p cmdr-operations --lib move_back_cost_tests:: -- --ignored --nocapture`.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use super::test_support::*;
use crate::host::testing::pane_order_host;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::{OpKind, RollbackState};
use cmdr_operation_log::writer::JournalItem;

/// Per round. Few enough for half a minute, and the cost is per file.
const FILES: usize = 500;

/// A home that says "flushed" and does nothing: what the undo costs without the barrier.
struct Unflushed {
    inner: Arc<dyn Volume>,
}

crate::forward_volume_methods!(impl Volume for Unflushed, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn flush_writes(&self) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
});

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, not a check: it prints how long an undo takes"]
#[allow(clippy::print_stderr, reason = "a measurement prints its numbers")]
async fn an_undo_of_many_small_files_with_and_without_the_flush() {
    // Taking turns, so a busy computer doesn't slow only one of the two.
    for flushes in [false, true, false, true, false, true] {
        let dir = TestDir::new("move_back_cost");
        let (home, there) = (dir.join("home"), dir.join("there"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&there).unwrap();
        let text = |path: &std::path::Path| path.to_str().expect("a plain name").to_owned();
        let mut rows = Vec::new();
        for i in 0..FILES {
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
        let at_home: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder("Home", home.clone(), pane_order_host()));
        rig.vm.register(
            "home",
            match flushes {
                true => at_home,
                false => Arc::new(Unflushed { inner: at_home }),
            },
        );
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
        let each = took / u32::try_from(FILES).expect("a small count");
        eprintln!("count: {FILES}, flushes: {flushes}, took: {took:?}, each: {each:?}");
    }
}

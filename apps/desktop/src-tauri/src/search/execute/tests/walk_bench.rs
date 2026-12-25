//! What a search costs on ground the index doesn't cover: the walk itself, and every search after it over
//! the same ground.
//!
//! `cargo test --release -p cmdr --lib bench_a_walked_drive -- --ignored --nocapture`, on a drive of
//! `CMDR_WALK_BENCH_FILES` files (200,000), 20 to a folder. Each number is the best and the median of
//! `PASSES`. To compare two versions, build each one's test binary and alternate their runs.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_index::testing::host::{FakeVolumeProvider, test_lock};
use cmdr_index::{Index, NoopEventSink};

use super::super::live_run::run_live_blocking;
use super::live_drive::{MOUNT_PREFIX, VOLUME_ID, pattern_query_for};
use super::*;
use crate::ignore_poison::IgnorePoison;
use crate::search::live::events::CollectorSearchEventSink;
use crate::search::live::{self, RunOrigin};

const PASSES: usize = 5;
const FILES_PER_FOLDER: usize = 20;

fn build_tree(root: &Path, files: usize) {
    let folders = files / FILES_PER_FOLDER;
    for folder in 0..folders {
        let dir = root.join(format!("part-{}/group-{}/folder-{folder}", folder % 10, folder % 100));
        std::fs::create_dir_all(&dir).expect("folder");
        for file in 0..FILES_PER_FOLDER {
            std::fs::File::create(dir.join(format!("item-{folder}-{file}.txt"))).expect("file");
        }
    }
}

/// One live search over the whole drive: until its first rows, until its end, and how many matched.
fn live(root: &str, pattern: &str, limit: u32) -> (Duration, Duration, u32) {
    struct Timed {
        started: Instant,
        first: std::sync::Mutex<Option<Duration>>,
        inner: CollectorSearchEventSink,
    }
    impl live::RunSink for Timed {
        fn progress(&self, fact: cmdr_search::run::RunProgress) {
            if !fact.entries.is_empty() {
                self.first.lock_ignore_poison().get_or_insert(self.started.elapsed());
            }
            self.inner.progress(fact);
        }
        fn complete(&self, fact: cmdr_search::run::RunEnded) {
            self.inner.complete(fact);
        }
        fn cancelled(&self, fact: cmdr_search::run::RunEnded) {
            self.inner.cancelled(fact);
        }
        fn failed(&self, fact: cmdr_search::run::RunFailed) {
            self.inner.failed(fact);
        }
    }
    let mut query = pattern_query_for(root, pattern);
    query.limit = limit;
    let target = Target {
        volume_id: VOLUME_ID.to_string(),
        include_paths: vec![root.to_string()],
        from_scope: true,
        can_be_indexed: true,
        namespace: crate::search::index_source::path_namespace(VOLUME_ID),
    };
    let sink = Timed {
        started: Instant::now(),
        first: std::sync::Mutex::new(None),
        inner: CollectorSearchEventSink::default(),
    };
    let run = live::register("walk-bench", VOLUME_ID, RunOrigin::Dialog { order: 1 });
    run_live_blocking(query, target, &run, &sink);
    let ended = sink.started.elapsed();
    live::deregister("walk-bench");
    let matched = sink
        .inner
        .complete
        .lock_ignore_poison()
        .first()
        .map_or(0, |end| end.match_count);
    let first = sink.first.lock_ignore_poison().unwrap_or(ended);
    (first, ended, matched)
}

/// What typing, paging, and "Show all" ask.
fn typed(root: &str, pattern: &str, limit: u32) -> (Duration, usize, u32) {
    let mut query = pattern_query_for(root, pattern);
    query.limit = limit;
    let started = Instant::now();
    let answer = run_blocking(query).expect("the search");
    (started.elapsed(), answer.entries.len(), answer.total_count)
}

fn best_and_median(mut times: Vec<Duration>) -> String {
    times.sort_unstable();
    format!("best {:>9.2?}  median {:>9.2?}", times[0], times[times.len() / 2])
}

#[test]
#[ignore = "a measurement"]
#[allow(clippy::print_stdout, reason = "a measurement's output")]
fn bench_a_walked_drive() {
    let files = std::env::var("CMDR_WALK_BENCH_FILES")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(200_000);
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    let mount = tempfile::Builder::new()
        .prefix("cmdr-walk-bench-")
        .tempdir_in(MOUNT_PREFIX)
        .expect("a folder to mount at");
    build_tree(mount.path(), files);
    let root = mount.path().to_str().expect("a plain path").to_string();
    let volumes = FakeVolumeProvider::shared();
    volumes.register(
        &test_volume_id(VOLUME_ID),
        Arc::new(InMemoryVolume::new("Bench").with_root(&root).with_local_fs_access()),
    );

    let mut first_rows = Vec::new();
    let mut walked = Vec::new();
    let mut again = Vec::new();
    let mut refined = Vec::new();
    let mut page = Vec::new();
    let mut show_all = Vec::new();
    let mut typing = Vec::new();
    let mut seen = Vec::new();
    for _ in 0..PASSES {
        // A drive nobody has looked at, each time.
        let data = tempfile::tempdir().expect("index data dir");
        let _search_data = volumes::install_data_dir_for_test(data.path());
        let (index, _installed) = Index::builder()
            .data_dir(data.path())
            .volumes(Arc::clone(&volumes) as Arc<_>)
            .events(NoopEventSink::shared())
            .install_for_test();
        let (first, whole, matched) = live(&root, "item-1", 30);
        first_rows.push(first);
        walked.push(whole);
        let (_, whole, matched_again) = live(&root, "item-1", 30);
        again.push(whole);
        let (_, whole, _) = live(&root, "item-12", 30);
        refined.push(whole);
        let (time, rows, total) = typed(&root, "item-1", 30);
        page.push(time);
        let (time, all_rows, _) = typed(&root, "item", 10_000);
        show_all.push(time);
        let (time, _, _) = typed(&root, "m-19", 30);
        typing.push(time);
        seen = vec![matched, matched_again, rows as u32, total, all_rows as u32];
        volumes::forget_volume_for_test(VOLUME_ID);
        let _ = index.forget_volume(&test_volume_id(VOLUME_ID));
    }
    println!("  files: {files}, passes: {PASSES}; matched, matched again, page rows, page total, all rows: {seen:?}");
    println!("  the walk, to its first rows     {}", best_and_median(first_rows));
    println!("  the walk, to its end            {}", best_and_median(walked));
    println!("  the same search again (Enter)   {}", best_and_median(again));
    println!("  a refined search (Enter)        {}", best_and_median(refined));
    println!("  the first page, as typed        {}", best_and_median(page));
    println!("  10,000 rows (\"Show all\")        {}", best_and_median(show_all));
    println!("  another pattern, as typed       {}", best_and_median(typing));
}

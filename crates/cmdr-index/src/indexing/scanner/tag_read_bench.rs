//! What reading Finder tags costs a full scan, one arm per way to read them.
//!
//! Run it on a release build over a tree of your own (`docs/notes/finder-tags-in-the-index-2026-12-24.md`
//! has the tree and the numbers):
//!
//! `CMDR_BENCH_DIR=<tree> cargo nextest run --release -p cmdr-index --run-ignored only tag_read_bench --no-capture`

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use cmdr_fs::entry::{FINDER_TAGS_XATTR, TagRef};
use cmdr_fs::finder_tags;
use cmdr_fs::testing::test_volume_id;

use super::test_fixtures::setup_writer;
use super::walker::bulk_read::reader_reading_tags_by;
use super::*;
use crate::indexing::store::IndexStore;

/// Rounds over every arm, interleaved so a busy moment on the machine hits them all.
const ROUNDS: usize = 9;

fn no_tags(_: &Path) -> Vec<TagRef> {
    Vec::new()
}

/// The value asked for outright, with no look at the names first.
fn value_outright(path: &Path) -> Vec<TagRef> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).expect("no NUL in a path");
    let name = std::ffi::CString::new(FINDER_TAGS_XATTR).expect("no NUL in the name");
    let mut value = [0u8; 4096];
    // SAFETY: both strings are NUL-terminated and outlive the call, and `value` is writable for
    // exactly the length passed.
    let len = unsafe {
        libc::getxattr(
            c_path.as_ptr(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    usize::try_from(len).map_or_else(|_| Vec::new(), |len| finder_tags::decode(&value[..len]))
}

/// One full scan of `root`, to its last row and aggregate written: how long, and how many
/// rows carry tags.
fn scan(root: &Path, read_tags: fn(&Path) -> Vec<TagRef>) -> (Duration, i64) {
    let (writer, db_path, _dir) = setup_writer();
    let work = VolumeWork::for_test(&test_volume_id("tag-read-bench"));
    let space = IndexPathSpace::root();
    let start = Instant::now();
    run_scan(
        root,
        &work,
        &ScanProgress::new(),
        &writer,
        2000,
        0,
        WalkPolicy::for_walk(ScanRoot::Volume, &space, root),
        &space,
        reader_reading_tags_by(read_tags),
        LOCAL_LIST_TIMEOUT,
        None,
        None,
    )
    .expect("the scan runs");
    writer
        .send(WriteMessage::ComputeAllAggregates {
            source: AggSource::Maps,
        })
        .expect("the writer takes the aggregate");
    writer.flush_blocking().expect("the writer drains");
    let elapsed = start.elapsed();
    let conn = IndexStore::open_read_connection(&db_path).expect("read connection");
    let tagged = conn
        .query_row("SELECT COUNT(*) FROM entries WHERE tags IS NOT NULL", [], |row| {
            row.get(0)
        })
        .expect("count");
    writer.shutdown();
    (elapsed, tagged)
}

type ReadTags = fn(&Path) -> Vec<TagRef>;

#[test]
#[ignore = "benchmark over a tree of your own; run on a release build with CMDR_BENCH_DIR"]
fn a_full_scan_per_way_to_read_tags() {
    let Some(root) = cmdr_fs::native_text::env_path("CMDR_BENCH_DIR") else {
        return;
    };
    // The priority `scan_volume` runs a scan at.
    cmdr_fs::thread_qos::set_current_thread_qos(cmdr_fs::thread_qos::QosClass::Utility);
    let mut arms: Vec<(&str, ReadTags)> = vec![("no tags read", no_tags), ("names first", finder_tags::read_tags)];
    // Many times slower than the others, so it's asked for on its own.
    if std::env::var_os("CMDR_BENCH_OUTRIGHT").is_some() {
        arms.push(("value outright", value_outright));
    }
    let mut times = vec![Vec::new(); arms.len()];
    let mut tagged = vec![0; arms.len()];
    scan(&root, no_tags); // warm the cache
    for _ in 0..ROUNDS {
        for (i, (_, read_tags)) in arms.iter().enumerate() {
            let (elapsed, found) = scan(&root, *read_tags);
            times[i].push(elapsed);
            tagged[i] = found;
        }
    }
    let mut err = std::io::stderr();
    let rounds = times.clone();
    let base = median(&mut times[0]);
    for (i, (name, _)) in arms.iter().enumerate() {
        let mid = median(&mut times[i]);
        let _ = writeln!(
            err,
            "{name:<15} best {:>5} ms, median {:>5} ms ({:+.1}%), {} tagged",
            times[i][0].as_millis(),
            mid.as_millis(),
            (mid.as_secs_f64() / base.as_secs_f64() - 1.0) * 100.0,
            tagged[i]
        );
        // Each round against its own baseline scan, so a slow minute cancels out.
        let mut ratios: Vec<f64> = (0..ROUNDS)
            .map(|r| (rounds[i][r].as_secs_f64() / rounds[0][r].as_secs_f64() - 1.0) * 100.0)
            .collect();
        ratios.sort_by(f64::total_cmp);
        let _ = writeln!(err, "{:<15} round by round {ratios:+.1?} %", "");
    }
}

/// The middle of `times`, sorted as a side effect.
fn median(times: &mut [Duration]) -> Duration {
    times.sort_unstable();
    times[times.len() / 2]
}

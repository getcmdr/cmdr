//! What the tag pass costs beside the scan it follows, and whether anybody waits on it.
//!
//! Run it on a release build over a tree of your own
//! (`docs/notes/finder-tags-in-the-index-2026-12-24.md` has the trees and the numbers):
//!
//! `CMDR_BENCH_DIR=<tree> cargo nextest run --release -p cmdr-index --run-ignored only tag_pass::bench --no-capture`

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use cmdr_fs::testing::test_volume_id;

use super::*;
use crate::indexing::scanner::{ScanConfig, scan_volume};
use crate::indexing::writer::AggSource;

/// Folders a pane would open, spread over the tree.
const FOLDERS: usize = 400;

/// What opening a folder reads: the names, each entry's stat, and its tags; plus the index's rows
/// for it, which is where the pane's sizes come from.
fn open_folder(conn: &Connection, folder: &Path, id: i64) -> Duration {
    let started = Instant::now();
    for entry in cmdr_fs::dir_read::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let _ = std::hint::black_box((std::fs::symlink_metadata(&path), finder_tags::read_tags(&path)));
    }
    let _ = std::hint::black_box(IndexStore::list_children_on(id, conn));
    started.elapsed()
}

fn at(sorted: &[Duration], share: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * share) as usize].as_secs_f64() * 1e3
}

#[test]
#[ignore = "benchmark over a tree of your own; run on a release build with CMDR_BENCH_DIR"]
fn a_scan_then_the_pass_with_somebody_browsing() {
    let Some(root) = cmdr_fs::native_text::env_path("CMDR_BENCH_DIR") else {
        return;
    };
    let mut out = io::stderr();
    let space = IndexPathSpace::mount_rooted(app_text::native_text(&root).into_owned());
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("bench.db");
    drop(IndexStore::open(&db_path).expect("open store"));
    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).expect("spawn writer");
    let work = VolumeWork::for_test(&test_volume_id("tag-pass-bench"));

    // Twice: the first one warms the cache.
    for round in ["cold", "warm"] {
        let started = Instant::now();
        writer.send(WriteMessage::TruncateData).expect("send");
        let config = ScanConfig {
            root: root.clone(),
            space: space.clone(),
            ..Default::default()
        };
        let (_handle, scan) = scan_volume(config, &writer, work.child(HoldKind::Scanner)).expect("scan starts");
        let summary = scan.join().expect("scan thread").expect("scan runs");
        writer
            .send(WriteMessage::ComputeAllAggregates {
                source: AggSource::Maps,
            })
            .expect("send");
        writer.flush_blocking().expect("flush");
        let _ = writeln!(
            out,
            "{round} scan: {} entries in {} ms",
            summary.total_entries,
            started.elapsed().as_millis()
        );
    }
    writer
        .send(WriteMessage::UpdateMeta {
            key: "scan_completed_at".to_string(),
            value: "1".to_string(),
        })
        .expect("send");
    writer.flush_blocking().expect("flush");

    let conn = IndexStore::open_read_connection(&db_path).expect("read connection");
    let mut folders: Vec<(PathBuf, i64)> = Vec::new();
    let all = IndexStore::all_directories(&conn).expect("folders");
    for row in all.iter().step_by((all.len() / FOLDERS).max(1)) {
        let relative = IndexStore::reconstruct_path(&conn, row.id).expect("path");
        folders.push((
            PathBuf::from(join_volume_relative(&space.volume_root_string(), &relative)),
            row.id,
        ));
    }

    let pass = |label: &str| {
        writer.send(WriteMessage::ReadAllTagsAgain).expect("send");
        writer.flush_blocking().expect("flush");
        let started = Instant::now();
        let end = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    set_current_thread_qos(QosClass::Utility);
                    let read = || run(&writer, &space, &work, &finder_tags::try_read_tags, &|| {});
                    cmdr_fs::cloud_files::without_downloads(read).expect("downloads off")
                })
                .join()
                .expect("pass")
        });
        assert_eq!(end, PassEnd::AllRead);
        let mut err = io::stderr();
        let _ = writeln!(err, "pass {label}: {} ms", started.elapsed().as_millis());
    };
    pass("alone, first");
    pass("alone, again");
    let tagged: i64 = conn
        .query_row("SELECT COUNT(*) FROM entries WHERE tags IS NOT NULL", [], |row| {
            row.get(0)
        })
        .expect("count");
    let _ = writeln!(out, "{tagged} tagged");

    let browse = |label: &str, until: &dyn Fn() -> bool| {
        set_current_thread_qos(QosClass::UserInitiated);
        let mut times = Vec::new();
        while !until() || times.len() < folders.len() {
            times.extend(folders.iter().map(|(path, id)| open_folder(&conn, path, *id)));
        }
        times.sort_unstable();
        let mut err = io::stderr();
        let _ = writeln!(
            err,
            "opening a folder {label}: median {:.3} ms, p95 {:.3} ms, p99 {:.3} ms ({} opened)",
            at(&times, 0.5),
            at(&times, 0.95),
            at(&times, 0.99),
            times.len()
        );
    };
    for _round in 0..3 {
        browse("with nothing running", &|| true);
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                pass("while browsing");
                done.store(true, Ordering::SeqCst);
            });
            browse("during the pass", &|| done.load(Ordering::SeqCst));
        });
    }
    writer.shutdown();
}

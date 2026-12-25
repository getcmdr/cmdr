//! A folder deleted while a rescan above it waits its turn (#2020).

use super::rename::{rename_test_setup, rename_test_tempdir, run_live_batch, seed_files_under};
use super::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crate::indexing::reconcile::reconciler::EventReconciler;

/// The folder the rescan is queued on, and what's in it. None of it is on disk, so
/// every removal here is a real one.
const SCOPE: &str = "/Users/cmdr-deleted-trees/projects/repo/worktrees";

fn removed(path: &str, event_id: u64, is_dir: bool) -> (String, watcher::FsChangeEvent) {
    let flags = watcher::FsEventFlags {
        item_removed: true,
        item_is_dir: is_dir,
        item_is_file: !is_dir,
        ..Default::default()
    };
    (path.to_string(), make_event(path, event_id, flags))
}

/// A reconciler whose rescan of [`SCOPE`] is queued and resting: its last walk cost a
/// minute, so the next one is half an hour away.
fn resting_on_the_scope() -> EventReconciler {
    let mut reconciler = EventReconciler::new();
    reconciler.switch_to_live();
    let scope = PathBuf::from(SCOPE);
    reconciler.record_rescan_completion_for_test(&scope, Duration::from_secs(60));
    reconciler.insert_pending_rescan_for_test(scope);
    reconciler
}

fn is_indexed(db_path: &Path, path: &str) -> bool {
    let conn = IndexStore::open_read_connection(db_path).unwrap();
    store::resolve_path(&conn, path).unwrap().is_some()
}

/// A deleted folder leaves the index with its own removal, however long the rescan
/// above it still rests, and it costs ONE delete rather than one per file.
#[test]
fn a_folder_deleted_under_a_resting_rescan_leaves_the_index_at_once() {
    let (writer, db_path, _db_dir) = rename_test_setup();
    let doomed = format!("{SCOPE}/doomed");
    let nested = format!("{doomed}/src");
    seed_files_under(&db_path, &nested, 20, &writer);
    seed_files_under(&db_path, &format!("{SCOPE}/kept"), 1, &writer);

    let mut events: HashMap<_, _> = (0..20)
        .map(|i| removed(&format!("{nested}/item{i}.dat"), 100 + i, false))
        .collect();
    events.extend([removed(&nested, 200, true), removed(&doomed, 201, true)]);
    let mut reconciler = resting_on_the_scope();
    let deletes = run_live_batch(&mut events, &mut reconciler, &writer, &db_path);

    assert!(!is_indexed(&db_path, &doomed), "the deleted folder is still listed");
    assert!(
        is_indexed(&db_path, &format!("{SCOPE}/kept/item0.dat")),
        "its sibling stays"
    );
    assert_eq!(deletes, (0, 1), "one subtree delete covers everything below it");
    assert_eq!(
        reconciler.pending_rescans_snapshot(),
        vec![PathBuf::from(SCOPE)],
        "the rescan still owes the scope its walk"
    );
    writer.shutdown();
}

/// Only a folder that's really gone goes: one whose removal event outlived it being
/// made again (a build folder cleared and refilled) keeps its row.
#[test]
fn a_folder_that_is_back_on_disk_keeps_its_row() {
    let (writer, db_path, _db_dir) = rename_test_setup();
    let base = rename_test_tempdir();
    let scope = base.path().to_path_buf();
    let back = scope.join("build");
    std::fs::create_dir(&back).unwrap();
    let back = crate::indexing::paths::app_text::native_text(&back).into_owned();
    seed_files_under(&db_path, &back, 1, &writer);

    let mut reconciler = EventReconciler::new();
    reconciler.switch_to_live();
    reconciler.record_rescan_completion_for_test(&scope, Duration::from_secs(60));
    reconciler.insert_pending_rescan_for_test(scope);
    let mut events = HashMap::from([removed(&back, 300, true)]);
    let deletes = run_live_batch(&mut events, &mut reconciler, &writer, &db_path);

    assert!(is_indexed(&db_path, &back), "a folder that's on disk stays listed");
    assert_eq!(deletes, (0, 0));
    writer.shutdown();
}

/// A walk that's running may have listed the folder before it went, so a delete now
/// could leave its later rows without a parent. The removal waits for the walk that
/// follows, as every removal under a running walk does.
#[test]
fn a_folder_deleted_under_a_running_walk_waits_for_the_next_one() {
    let (writer, db_path, _db_dir) = rename_test_setup();
    let doomed = format!("{SCOPE}/doomed");
    seed_files_under(&db_path, &doomed, 3, &writer);

    let mut reconciler = EventReconciler::new();
    reconciler.switch_to_live();
    reconciler.set_rescan_active_for_test(true);
    reconciler.set_active_rescan_path_for_test(Some(PathBuf::from(SCOPE)));
    let mut events = HashMap::from([removed(&doomed, 400, true)]);
    let deletes = run_live_batch(&mut events, &mut reconciler, &writer, &db_path);

    assert_eq!(deletes, (0, 0), "nothing is deleted under the walk's feet");
    assert_eq!(reconciler.pending_rescans_snapshot(), vec![PathBuf::from(SCOPE)]);
    writer.shutdown();
}

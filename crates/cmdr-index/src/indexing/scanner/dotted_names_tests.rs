//! What the drive index stores for a folder `new.` beside `new`, which Windows tells apart only
//! through a verbatim path (#2225): each folder's own files, and a parent total that counts both.

use std::fs;

use cmdr_fs::testing::test_volume_id;

use super::test_fixtures::{scan_test_tempdir, setup_writer};
use super::*;
use crate::indexing::paths::app_text::native_text;
use crate::indexing::store::{IndexStore, ROOT_ID};

#[test]
fn a_parents_total_counts_a_folder_ending_in_a_dot_and_its_sibling_once_each() {
    let dir = scan_test_tempdir();
    let exact = fs::canonicalize(dir.path()).expect("the exact form");
    for (folder, size) in [("new", 1), ("new.", 20)] {
        fs::create_dir(exact.join(folder)).expect("mkdir");
        fs::write(exact.join(folder).join("same.txt"), vec![0u8; size]).expect("write");
    }
    let (writer, db_path, _db_dir) = setup_writer();
    let config = ScanConfig {
        root: dir.path().to_path_buf(),
        batch_size: 100,
        num_threads: 1,
        space: IndexPathSpace::mount_rooted(native_text(dir.path()).into_owned()),
    };

    let (_handle, scan) = scan_volume(config, &writer, VolumeWork::for_test(&test_volume_id("dotted-names"))).unwrap();
    scan.join().expect("no panic").expect("the scan");
    writer.flush_blocking().unwrap();
    writer
        .send(WriteMessage::ComputeAllAggregates {
            source: AggSource::Maps,
        })
        .unwrap();
    writer.flush_blocking().unwrap();
    writer.shutdown();

    let store = IndexStore::open(&db_path).unwrap();
    let conn = IndexStore::open_read_connection(&db_path).unwrap();
    let total = |id| {
        IndexStore::get_dir_stats_by_id(&conn, id)
            .unwrap()
            .expect("a scanned folder has its total")
            .recursive_logical_size
    };
    let mut folders: Vec<(String, u64)> = store
        .list_children(ROOT_ID)
        .unwrap()
        .into_iter()
        .map(|row| (row.name.clone(), total(row.id)))
        .collect();
    folders.sort();
    assert_eq!(folders, [("new".to_string(), 1), ("new.".to_string(), 20)]);
    assert_eq!(total(ROOT_ID), 21);
    for folder in ["new", "new."] {
        cmdr_fs::dir_read::remove_dir_all(exact.join(folder)).expect("clean up");
    }
}

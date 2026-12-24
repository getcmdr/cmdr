//! A local move or copy whose items meet under two spellings of one name, on whatever disk the test
//! runs: one that ignores capitals (a Mac's, Windows') has one entry for both, and the later item
//! is skipped, as `batch_landing_tests.rs` has it for one name twice. One that doesn't has both.

use super::test_support::{run_cross_fs_move, run_same_fs_move};
use crate::testing::TestOperations;
use crate::types::ConflictResolution;
use cmdr_fs::testing::TestDir;
use std::collections::BTreeSet;
use std::path::Path;

/// What's in the files left anywhere under `dir`, each content once.
fn contents_under(dir: &Path) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(std::fs::read_to_string(&path).unwrap());
            }
        }
    }
    found
}

#[test]
fn a_local_move_keeps_every_item_its_disk_knows_by_another_spelling() {
    for [first, second] in [["notes.txt", "Notes.TXT"], ["album/x.txt", "Album/x.txt"]] {
        for cross_fs in [false, true] {
            let what = format!("{second}, cross_fs: {cross_fs}");
            let engine = TestOperations::new();
            let dir = TestDir::new("own-landing-spelling");
            let mut sources = Vec::new();
            for (from, leaf) in [("a", first), ("b", second)] {
                let file = leaf.split('/').fold(dir.join(from), |path, part| path.join(part));
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, from).unwrap();
                sources.push(dir.join(from).join(leaf.split('/').next().unwrap()));
            }
            let dst = dir.join("dst");
            std::fs::create_dir(&dst).unwrap();
            let run = if cross_fs {
                run_cross_fs_move(&engine, &sources, &dst, ConflictResolution::Overwrite, "op-spelling")
            } else {
                run_same_fs_move(&engine, &sources, &dst, ConflictResolution::Overwrite, "op-spelling")
            };
            let events = run.unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(contents_under(&dir), BTreeSet::from(["a".into(), "b".into()]), "{what}");
            assert!(events.conflicts.lock().unwrap().is_empty(), "{what}: nobody is asked");
        }
    }
}

//! Which `._name` files a merge takes for an item's own, and what becomes of each, on any disk: here no
//! kernel moves one along, so a played drive ([`super::merge_sidecars::played`]) shows the ones left
//! behind. What a real FAT drive does is `fat_merge_hand_run_tests.rs`'s.

use std::collections::VecDeque;
use std::fs;

use super::merge_sidecars::{Followed, Row, Sidecars, followed, played};
use super::test_support::{OnAnnounce, make_state, run_cross_fs_move, run_cross_fs_move_on, run_same_fs_move};
use super::*;
use crate::testing::TestOperations;
use crate::types::ConflictResolution;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until};

/// `names` as files in a folder; one ending in `/` is a folder.
fn folder_of(names: &[&str]) -> TestDir {
    let dir = TestDir::new("merge-sidecars");
    for name in names {
        match name.strip_suffix('/') {
            Some(name) => fs::create_dir(dir.join(name)).unwrap(),
            None => fs::write(dir.join(name), name).unwrap(),
        }
    }
    dir
}

fn names_in(folder: &Path) -> Vec<String> {
    let names = fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = names.map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// What stays a row of `listed`, and which `._name` `item` has.
fn split(listed: &[&str], item: &str) -> (Vec<String>, Option<String>) {
    let dir = folder_of(listed);
    let path = |name: &&str| dir.join(name.trim_end_matches('/'));
    let mut rows: VecDeque<Row> = listed.iter().map(path).map(Row::of).collect();
    let mut sidecars = Sidecars::take_out_of(&mut rows, || true);
    let name = |path: PathBuf| path.file_name().unwrap().to_str().unwrap().to_owned();
    let rows = rows.into_iter().map(|row| name(row.listed.unwrap())).collect();
    (rows, sidecars.take(&dir.join(item)).map(name))
}

#[test]
fn a_sidecar_goes_with_its_item_however_the_two_are_listed() {
    for listed in [["x", "._x"], ["._x", "x"]] {
        assert_eq!(
            split(&listed, "x"),
            (vec!["x".into()], Some("._x".into())),
            "{listed:?}"
        );
    }
    assert_eq!(
        split(&["sub/", "._sub"], "sub"),
        (vec!["sub".into()], Some("._sub".into()))
    );
}

#[test]
fn a_sidecar_pairs_folded_as_the_drive_compares_names() {
    assert_eq!(
        split(&["._Photo.JPG", "photo.jpg"], "photo.jpg").1,
        Some("._Photo.JPG".into())
    );
}

#[test]
fn a_dotted_file_with_no_item_beside_it_is_an_item_of_its_own() {
    for (listed, rows) in [
        (vec!["._alone", "x"], vec!["._alone", "x"]),
        (vec!["._"], vec!["._"]),
        // The kernel moves no `._._x` along with `._x`.
        (vec!["._._x", "._x"], vec!["._._x", "._x"]),
        // Nor a folder.
        (vec!["._x/", "x"], vec!["._x", "x"]),
    ] {
        assert_eq!(
            split(&listed, "x"),
            (rows.iter().map(|name| name.to_string()).collect(), None)
        );
    }
}

#[test]
fn a_disk_that_keeps_tags_itself_has_none() {
    let dir = folder_of(&["x", "._x"]);
    let mut rows: VecDeque<Row> = ["x", "._x"].map(|name| Row::of(dir.join(name))).into();
    assert!(
        Sidecars::take_out_of(&mut rows, || false)
            .take(&dir.join("x"))
            .is_none()
    );
    assert_eq!(rows.len(), 2);
}

#[test]
fn a_disk_is_asked_only_about_a_folder_that_lists_one() {
    let dir = folder_of(&["x"]);
    let mut rows = VecDeque::from([Row::of(dir.join("x"))]);
    Sidecars::take_out_of(&mut rows, || panic!("asked for nothing"));
}

#[test]
fn a_sidecar_followed_only_when_it_left_and_is_beside_its_item() {
    let (from, to) = (folder_of(&["._stayed", "._both"]), folder_of(&["._went (1)", "._both"]));
    let asks = |name: &str, landed: &str| followed(&from.join(name), &to.join(landed));
    assert_eq!(asks("._went", "went (1)"), Followed::Along(to.join("._went (1)")));
    for (name, landed) in [("._stayed", "stayed"), ("._both", "both"), ("._nowhere", "nowhere")] {
        assert_eq!(asks(name, landed), Followed::No(format!("._{landed}").into()), "{name}");
    }
}

/// `from/album` with `x`, `._x`, and `y`, and `to/album` with a `x` of its own.
fn two_albums() -> (TestDir, PathBuf, PathBuf) {
    let dir = TestDir::new("merge-sidecars");
    let (from, to) = (dir.join("from"), dir.join("to"));
    for (at, text) in [
        (from.join("album/x"), "mine"),
        (from.join("album/._x"), "my tags"),
        (from.join("album/y"), "y"),
        (to.join("album/x"), "theirs"),
        (to.join("album/._x"), "their tags"),
    ] {
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, text).unwrap();
    }
    (dir, from, to)
}

fn text(folder: &Path, rel: &str) -> String {
    fs::read_to_string(folder.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// Both engines, where no `._name` follows by itself: a skip keeps the pair, and a pair kept beside
/// the one that's there lands under one new name.
#[test]
fn a_sidecar_that_stayed_behind_ends_where_its_item_does() {
    let _fat = played::on_a_fat_drive();
    for is_staged in [true, false] {
        for answer in [ConflictResolution::Skip, ConflictResolution::Rename] {
            let what = format!("staged {is_staged}, {answer:?}");
            let (_dir, from, to) = two_albums();
            let engine = TestOperations::new();
            let picked = [from.join("album")];

            let events = match is_staged {
                true => run_cross_fs_move(&engine, &picked, &to, answer, "op-stayed-behind"),
                false => run_same_fs_move(&engine, &picked, &to, answer, "op-stayed-behind"),
            }
            .unwrap_or_else(|e| panic!("{what}: {e:?}"));

            assert_eq!(text(&to, "album/x"), "theirs", "{what}");
            assert_eq!(text(&to, "album/._x"), "their tags", "{what}");
            assert_eq!(text(&to, "album/y"), "y", "{what}");
            assert_eq!(names_in(&to), ["album"], "{what}: no staging folder stays");
            let conflicts = events.conflicts.lock_ignore_poison().len();
            assert_eq!(conflicts, 0, "{what}");
            if answer == ConflictResolution::Skip {
                assert_eq!(names_in(&from.join("album")), ["._x", "x"], "{what}");
                assert_eq!(text(&from, "album/._x"), "my tags", "{what}");
                assert_eq!(names_in(&to.join("album")), ["._x", "x", "y"], "{what}");
            } else {
                assert!(!from.join("album").exists(), "{what}");
                assert_eq!(text(&to, "album/x (1)"), "mine", "{what}");
                assert_eq!(text(&to, "album/._x (1)"), "my tags", "{what}");
            }
        }
    }
}

/// A `._name` of a folder that merges is the person's own file when the move copied it, so it's asked
/// about like one: under Skip, both stay.
#[test]
fn a_copied_sidecar_of_a_merging_folder_is_never_lost_with_the_staged_folder() {
    let _fat = played::on_a_fat_drive();
    for theirs in [true, false] {
        let dir = TestDir::new("merge-sidecars-folder");
        let (from, to) = (dir.join("from"), dir.join("to"));
        fs::create_dir_all(from.join("album/sub")).unwrap();
        fs::create_dir_all(to.join("album/sub")).unwrap();
        fs::write(from.join("album/sub/in"), "in").unwrap();
        fs::write(from.join("album/._sub"), "mine").unwrap();
        if theirs {
            fs::write(to.join("album/._sub"), "theirs").unwrap();
        }

        let picked = [from.join("album")];
        run_cross_fs_move(
            &TestOperations::new(),
            &picked,
            &to,
            ConflictResolution::Skip,
            "op-folder",
        )
        .unwrap();

        assert_eq!(text(&to, "album/sub/in"), "in");
        if theirs {
            assert_eq!(text(&to, "album/._sub"), "theirs");
            assert_eq!(text(&from, "album/._sub"), "mine");
        } else {
            assert_eq!(text(&to, "album/._sub"), "mine");
            assert!(!from.join("album").exists());
        }
    }
}

/// A skipped `._` file is an original like any other, also as the last thing in its folder.
#[test]
fn a_skipped_dotted_original_outlives_the_sweep_of_its_folder() {
    let dir = TestDir::new("merge-sidecars-lone");
    let (from, to) = (dir.join("from"), dir.join("to"));
    for (side, text) in [(&from, "mine"), (&to, "theirs")] {
        fs::create_dir_all(side.join("album")).unwrap();
        fs::write(side.join("album/._alone"), text).unwrap();
    }

    let picked = [from.join("album")];
    run_cross_fs_move(
        &TestOperations::new(),
        &picked,
        &to,
        ConflictResolution::Skip,
        "op-lone",
    )
    .unwrap();

    assert_eq!(text(&from, "album/._alone"), "mine");
    assert_eq!(text(&to, "album/._alone"), "theirs");
}

/// A staged item that vanishes ends the move, the originals whole and the staged copies gone: an
/// ordinary one, a `._name` with no item, and one that is nowhere once its item landed.
#[test]
fn any_other_missing_item_still_ends_the_merge() {
    let _fat = played::on_a_fat_drive();
    for missing in ["b", "._alone", "._a"] {
        let dir = TestDir::new("merge-sidecars-missing");
        let (from, to) = (dir.join("from"), dir.join("to"));
        fs::create_dir_all(from.join("album")).unwrap();
        fs::create_dir_all(to.join("album")).unwrap();
        for name in ["a", "._a", "b", "._alone"] {
            fs::write(from.join("album").join(name), name).unwrap();
        }
        let hook = OnAnnounce::new();
        let state = make_state(&TestOperations::with(|b| b.own_writes(hook.clone())), 0);
        let staged = to.join(".cmdr-staging-op-missing").join("album");
        // Right before the rename that carries it: its own, or for an item's `._name` that item's.
        let carried_by = staged.join(if missing == "._a" { "a" } else { missing });
        hook.set(move |path| {
            // The copy phase announces it too, before it stands there.
            if path == carried_by && path.exists() {
                fs::remove_file(staged.join(missing)).unwrap();
            }
        });

        let picked = [from.join("album")];
        let result = run_cross_fs_move_on(&state, &picked, &to, ConflictResolution::Skip, "op-missing");

        assert!(
            matches!(result, Err(WriteOperationError::SourceNotFound { .. })),
            "{missing}: {:?}",
            result.map(drop)
        );
        assert_eq!(names_in(&from.join("album")), ["._a", "._alone", "a", "b"], "{missing}");
        wait_until(std::time::Duration::from_secs(10), "the staged copies to go", || {
            names_in(&to) == ["album"]
        });
    }
}

/// What a move that finished leaves in its staging folder stays there, and the record with it.
#[test]
fn a_folder_with_something_in_it_is_never_removed_as_empty() {
    let dir = folder_of(&["empty/", "full/"]);
    fs::write(dir.join("full").join("._alone"), "the only copy").unwrap();
    cmdr_fs::dir_read::remove_empty_dir(&dir.join("empty")).unwrap();
    let refused = cmdr_fs::dir_read::remove_empty_dir(&dir.join("full")).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::DirectoryNotEmpty);
    assert_eq!(names_in(&dir), ["full"]);
}

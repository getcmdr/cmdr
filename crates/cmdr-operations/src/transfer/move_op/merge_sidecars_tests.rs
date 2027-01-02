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

/// On a drive that tells the two names apart, `._Photo.JPG` is nobody's, and a file like any other.
#[test]
fn a_sidecar_pairs_folded_only_where_the_drive_folds_names() {
    for [sidecar, item, as_sidecar] in [
        ["._Photo.JPG", "photo.jpg", "Photo.JPG"],
        ["._caf\u{e9}", "cafe\u{301}", "caf\u{e9}"],
    ] {
        let drive_folds = folder_of(&[item]).join(as_sidecar).exists();
        assert_eq!(
            split(&[sidecar, item], item).1,
            drive_folds.then(|| sidecar.into()),
            "{sidecar}"
        );
    }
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

/// What the drive does to the staged `._name` of `staged/item` while `item` is copied: puts `item`'s own
/// tags there, or drops it for an `item` that has none. Played right before `item` is there.
fn a_drive_that_writes(hook: &OnAnnounce, staged: &Path, item: &'static str, tags: Option<&'static str>) {
    let (at, sidecar) = (staged.join(item), staged.join(format!("._{item}")));
    hook.set(move |path| {
        if path == at && !path.exists() {
            match tags {
                Some(tags) => fs::write(&sidecar, tags).unwrap(),
                None => drop(fs::remove_file(&sidecar)),
            }
        }
    });
}

/// The Mac's own `._x` is staged, and then `x` takes its place with tags of its own, or drops it. What
/// was in it is nowhere on the drive, so its original stays, merging or not.
#[test]
fn an_original_whose_staged_copy_gave_way_to_its_items_tags_stays() {
    let _fat = played::on_a_fat_drive();
    // `-x` is copied ahead of its `._-x`, and `x` after its `._x`.
    for item in ["x", "-x"] {
        for tags in [Some("its own tags"), None] {
            for merges in [true, false] {
                let what = format!("{item}, {tags:?}, merges {merges}");
                let dir = TestDir::new("merge-sidecars-gave-way");
                let (from, to) = (dir.join("from"), dir.join("to"));
                let sidecar = format!("album/._{item}");
                fs::create_dir_all(from.join("album")).unwrap();
                fs::create_dir_all(if merges { to.join("album") } else { to.clone() }).unwrap();
                fs::write(from.join("album").join(item), "mine").unwrap();
                fs::write(from.join(&sidecar), "the only copy").unwrap();
                let hook = OnAnnounce::new();
                let state = make_state(&TestOperations::with(|b| b.own_writes(hook.clone())), 0);
                a_drive_that_writes(&hook, &to.join(".cmdr-staging-op-gave-way/album"), item, tags);

                let picked = [from.join("album")];
                let events = run_cross_fs_move_on(&state, &picked, &to, ConflictResolution::Overwrite, "op-gave-way")
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));

                assert_eq!(text(&to, &format!("album/{item}")), "mine", "{what}");
                assert!(!from.join("album").join(item).exists(), "{what}");
                assert_eq!(names_in(&to), ["album"], "{what}: no staging folder stays");
                // An item that took nothing away leaves the `._name` copied after it in place.
                if item == "-x" && tags.is_none() {
                    assert_eq!(text(&to, &sidecar), "the only copy", "{what}");
                    assert!(!from.join("album").exists(), "{what}");
                    continue;
                }
                assert_eq!(text(&from, &sidecar), "the only copy", "{what}");
                assert_eq!(to.join(&sidecar).exists(), tags.is_some(), "{what}");
                if let Some(tags) = tags {
                    assert_eq!(text(&to, &sidecar), tags, "{what}");
                }
                assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 1, "{what}");
            }
        }
    }
}

/// An item whose tags are nowhere once it landed ends the move, also one that carries on past what
/// fails: left out like a file, its original would go while its tags never arrived.
#[test]
fn an_item_whose_tags_got_lost_on_the_way_keeps_its_original() {
    let _fat = played::on_a_fat_drive();
    let dir = TestDir::new("merge-sidecars-lost-tags");
    let (from, to) = (dir.join("from"), dir.join("to"));
    fs::create_dir_all(from.join("album")).unwrap();
    fs::create_dir_all(to.join("album")).unwrap();
    for name in ["a", "b"] {
        fs::write(from.join("album").join(name), name).unwrap();
    }
    let hook = OnAnnounce::new();
    let engine = TestOperations::with(|b| b.own_writes(hook.clone()));
    let state = Arc::new(engine.new_operation_state(std::time::Duration::ZERO).carrying_on());
    let staged = to.join(".cmdr-staging-op-lost-tags/album");
    hook.set(move |path| {
        if path == staged.join("b") && !path.exists() {
            fs::write(staged.join("._a"), "the tags of a").unwrap();
        } else if path == staged.join("a") && path.exists() {
            fs::remove_file(staged.join("._a")).unwrap();
        }
    });

    let picked = [from.join("album")];
    let result = run_cross_fs_move_on(&state, &picked, &to, ConflictResolution::Skip, "op-lost-tags");

    assert!(
        matches!(result, Err(WriteOperationError::SourceNotFound { .. })),
        "{:?}",
        result.map(drop)
    );
    assert_eq!(names_in(&from.join("album")), ["a", "b"]);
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

//! An item the person picked is never replaced by another item of the same run (#2454), through
//! every local engine: a copy, a move on one disk, and a staged move between two. And everything
//! that isn't one is replaced as before. `../picked_items.rs` holds the rule.
//!
//! Most cells start as the report did: `up/sel` holds a folder `sel` and files beside it, and both
//! go up a level, where the inner `sel` merges onto the folder the files wait in.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_operation_log::types::SkipReason;

use super::conflict_responder_test_support::ConflictResponderSink;
use super::copy::copy_files_with_progress_inner;
use super::move_op::test_support::run_local_move_engine;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, SkipReasonCount, WriteCompleteEvent, WriteOperationConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    Copy,
    Move,
    /// As between two disks.
    StagedMove,
}

const ENGINES: [Engine; 3] = [Engine::Copy, Engine::Move, Engine::StagedMove];

struct Tree {
    dir: TestDir,
}

/// How a run ended: its completion, and how many questions it asked.
struct Ran {
    complete: WriteCompleteEvent,
    asked: usize,
}

impl Ran {
    #[track_caller]
    fn skipped_for_a_picked_item(&self, count: usize, what: &str) {
        assert_eq!(self.complete.files_skipped, count, "{what}");
        let reason = SkipReason::AlsoPicked;
        let expected: &[SkipReasonCount] = if count == 0 {
            &[]
        } else {
            &[SkipReasonCount { reason, count }]
        };
        assert_eq!(self.complete.skip_reasons, expected, "{what}");
    }
}

impl Tree {
    /// Each path with its text.
    fn of(files: &[(&str, &str)]) -> Self {
        let dir = TestDir::new(&format!("picked_items_{}", uuid::Uuid::new_v4()));
        for (path, text) in files {
            fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            fs::write(dir.join(path), text).unwrap();
        }
        Self { dir }
    }

    /// The folder at `path`, the whole tree's for none.
    fn folder(&self, path: &str) -> PathBuf {
        if path.is_empty() {
            self.dir.to_path_buf()
        } else {
            self.dir.join(path)
        }
    }

    /// Runs `engine` over `picked` into `into`, every question answered `answer`.
    fn run(
        &self,
        engine: Engine,
        picked: &[&str],
        into: &str,
        policy: ConflictResolution,
        answer: (ConflictResolution, bool),
    ) -> Ran {
        let operations = TestOperations::new();
        let state = Arc::new(operations.new_operation_state(Duration::ZERO));
        let events = ConflictResponderSink::new(&state, answer.0, answer.1);
        let config = WriteOperationConfig {
            conflict_resolution: policy,
            ..WriteOperationConfig::default()
        };
        let sources: Vec<PathBuf> = picked.iter().map(|path| self.dir.join(path)).collect();
        let into = self.folder(into);
        match engine {
            Engine::Copy => copy_files_with_progress_inner(&events, "op", &state, &sources, &into, &config),
            _ => {
                let staged = engine == Engine::StagedMove;
                run_local_move_engine(staged, &events, "op", &state, &sources, &into, &config)
            }
        }
        .unwrap_or_else(|e| panic!("{engine:?} of {picked:?} under {policy:?}: {e:?}"));
        Ran {
            complete: events.inner.complete.lock_ignore_poison()[0].clone(),
            asked: events.inner.conflicts.lock_ignore_poison().len(),
        }
    }

    /// Every file under the temp folder with its text, sorted.
    fn files(&self) -> Vec<(String, String)> {
        fn walk(folder: &Path, root: &Path, files: &mut Vec<(String, String)>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, root, files);
                } else {
                    let name = path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
                    files.push((name, fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut files = Vec::new();
        walk(&self.dir, &self.dir, &mut files);
        files.sort();
        files
    }

    #[track_caller]
    fn holds(&self, expected: &[(&str, &str)], what: &str) {
        let mut expected: Vec<_> = expected
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
            .collect();
        expected.sort();
        assert_eq!(self.files(), expected, "{what}");
    }
}

const NOBODY_ASKED: (ConflictResolution, bool) = (ConflictResolution::Overwrite, false);

/// `x.txt` is picked, `plain.txt` isn't, and `new.txt` meets nothing.
const UP_A_LEVEL: [(&str, &str); 5] = [
    ("up/sel/plain.txt", "outer plain"),
    ("up/sel/sel/new.txt", "inner new"),
    ("up/sel/sel/plain.txt", "inner plain"),
    ("up/sel/sel/x.txt", "inner"),
    ("up/sel/x.txt", "outer"),
];

/// What `engine` makes of [`UP_A_LEVEL`] with the picked file kept and the rest overwritten.
fn up_a_level_after(engine: Engine) -> Vec<(&'static str, &'static str)> {
    let mut after = vec![
        ("up/x.txt", "outer"),
        ("up/sel/new.txt", "inner new"),
        ("up/sel/plain.txt", "inner plain"),
        ("up/sel/sel/x.txt", "inner"),
    ];
    if engine == Engine::Copy {
        after.extend([
            ("up/sel/x.txt", "outer"),
            ("up/sel/sel/new.txt", "inner new"),
            ("up/sel/sel/plain.txt", "inner plain"),
        ]);
    }
    after
}

#[test]
fn a_picked_file_is_kept_and_carried_and_the_one_that_wanted_its_place_is_skipped() {
    for engine in ENGINES {
        for policy in [ConflictResolution::Overwrite, ConflictResolution::Stop] {
            let what = format!("{engine:?} under {policy:?}");
            let tree = Tree::of(&UP_A_LEVEL);
            // Stop: the plain file's clash is answered "Overwrite all" before the picked one's comes.
            let answer = (ConflictResolution::Overwrite, true);

            let ran = tree.run(engine, &["up/sel/sel", "up/sel/x.txt"], "up", policy, answer);

            tree.holds(&up_a_level_after(engine), &what);
            ran.skipped_for_a_picked_item(1, &what);
            assert!(ran.asked <= usize::from(policy == ConflictResolution::Stop), "{what}");
        }
    }
}

/// Whether the picked item had its turn already doesn't matter, except that a file which moved on
/// frees its name.
#[test]
fn a_picked_file_is_kept_in_the_other_order_too() {
    for engine in ENGINES {
        let what = format!("{engine:?}");
        let tree = Tree::of(&UP_A_LEVEL);
        let policy = ConflictResolution::Overwrite;

        let ran = tree.run(engine, &["up/sel/x.txt", "up/sel/sel"], "up", policy, NOBODY_ASKED);

        if engine == Engine::Move {
            tree.holds(
                &[
                    ("up/x.txt", "outer"),
                    ("up/sel/new.txt", "inner new"),
                    ("up/sel/plain.txt", "inner plain"),
                    ("up/sel/x.txt", "inner"),
                ],
                &what,
            );
            ran.skipped_for_a_picked_item(0, &what);
        } else {
            tree.holds(&up_a_level_after(engine), &what);
            ran.skipped_for_a_picked_item(1, &what);
        }
    }
}

/// Stop asks about nothing it couldn't do: an Overwrite there isn't on offer.
#[test]
fn nobody_is_asked_about_a_picked_file() {
    for engine in ENGINES {
        let what = format!("{engine:?}");
        let tree = Tree::of(&[("up/sel/sel/x.txt", "inner"), ("up/sel/x.txt", "outer")]);
        let policy = ConflictResolution::Stop;

        let ran = tree.run(engine, &["up/sel/sel", "up/sel/x.txt"], "up", policy, NOBODY_ASKED);

        assert_eq!(ran.asked, 0, "{what}");
        ran.skipped_for_a_picked_item(1, &what);
    }
}

#[test]
fn rename_keeps_both_files() {
    for engine in ENGINES {
        let what = format!("{engine:?}");
        let tree = Tree::of(&[("up/sel/sel/x.txt", "inner"), ("up/sel/x.txt", "outer")]);
        let policy = ConflictResolution::Rename;

        let ran = tree.run(engine, &["up/sel/sel", "up/sel/x.txt"], "up", policy, NOBODY_ASKED);

        let mut after = vec![("up/sel/x (1).txt", "inner"), ("up/x.txt", "outer")];
        if engine == Engine::Copy {
            after.extend([("up/sel/sel/x.txt", "inner"), ("up/sel/x.txt", "outer")]);
        }
        tree.holds(&after, &what);
        ran.skipped_for_a_picked_item(0, &what);
    }
}

/// Items picked in several folders (a search result): one deeper in the folder that takes the merge,
/// and a whole folder in it.
#[test]
fn a_picked_item_deeper_down_and_what_a_picked_folder_holds_are_kept() {
    let files = [
        ("up/sel/deep/x.txt", "outer"),
        ("up/sel/sel/deep/x.txt", "inner"),
        ("up/sel/sel/deep/y.txt", "new"),
    ];
    for engine in ENGINES {
        for picked in [["up/sel/sel", "up/sel/deep/x.txt"], ["up/sel/sel", "up/sel/deep"]] {
            let what = format!("{engine:?} of {picked:?}");
            let tree = Tree::of(&files);

            let ran = tree.run(engine, &picked, "up", ConflictResolution::Overwrite, NOBODY_ASKED);

            let after = tree.files();
            let landed = picked[1].replace("sel/", "");
            let landed = if landed.ends_with(".txt") {
                "up/x.txt".to_owned()
            } else {
                format!("{landed}/x.txt")
            };
            assert!(after.contains(&(landed, "outer".to_owned())), "{what}: {after:?}");
            assert!(
                after.contains(&("up/sel/sel/deep/x.txt".to_owned(), "inner".to_owned())),
                "{what}: {after:?}"
            );
            assert!(after.iter().any(|(_, text)| text == "new"), "{what}: {after:?}");
            ran.skipped_for_a_picked_item(1, &what);
        }
    }
}

/// `foo/foo` and `foo/readme` taken up a level: replacing the folder `foo` would take the readme.
#[test]
fn a_folder_with_a_picked_item_in_it_is_never_replaced() {
    for engine in ENGINES {
        let what = format!("{engine:?}");
        let files = [("foo/foo", "tool"), ("foo/readme", "readme")];
        let tree = Tree::of(&files);
        let policy = ConflictResolution::Stop;

        let ran = tree.run(engine, &["foo/foo", "foo/readme"], "", policy, NOBODY_ASKED);

        let mut after = vec![("foo/foo", "tool"), ("readme", "readme")];
        if engine == Engine::Copy {
            after.push(("foo/readme", "readme"));
        }
        tree.holds(&after, &what);
        assert_eq!(ran.asked, 0, "{what}");
        ran.skipped_for_a_picked_item(1, &what);
    }
}

/// The same file on its own: no OTHER item is in the folder, so the person is asked, and gets what
/// they answer.
#[test]
fn a_file_taken_out_of_a_folder_of_its_own_name_still_asks() {
    for engine in ENGINES {
        for (answer, landed) in [
            (ConflictResolution::Rename, Some("foo (1)")),
            (ConflictResolution::Skip, None),
        ] {
            let what = format!("{engine:?} answered {answer:?}");
            let tree = Tree::of(&[("foo/foo", "tool"), ("foo/readme", "readme")]);

            let ran = tree.run(engine, &["foo/foo"], "", ConflictResolution::Stop, (answer, false));

            assert_eq!(ran.asked, 1, "{what}");
            assert_eq!(ran.complete.skip_reasons, [], "{what}");
            let mut after = vec![("foo/readme", "readme")];
            after.extend(landed.map(|name| (name, "tool")));
            if landed.is_none() || engine == Engine::Copy {
                after.push(("foo/foo", "tool"));
            }
            tree.holds(&after, &what);
        }
    }
    // Replacing the folder is theirs to choose too, where the engine has a copy to put there.
    for engine in [Engine::Copy, Engine::StagedMove] {
        let tree = Tree::of(&[("foo/foo", "tool"), ("foo/readme", "readme")]);
        let ran = tree.run(engine, &["foo/foo"], "", ConflictResolution::Stop, NOBODY_ASKED);
        assert_eq!((ran.asked, ran.complete.files_skipped), (1, 0), "{engine:?}");
        tree.holds(&[("foo", "tool")], &format!("{engine:?}"));
    }
}

/// What nobody picked is replaced as ever, whatever else was picked beside it.
#[test]
fn an_overwrite_of_what_was_not_picked_goes_on() {
    for engine in ENGINES {
        let what = format!("{engine:?}");
        let tree = Tree::of(&[
            ("from/a.txt", "new a"),
            ("from/album/one.txt", "new one"),
            ("to/a.txt", "old a"),
            ("to/album/one.txt", "old one"),
            ("to/album/two.txt", "two"),
            ("to/here.txt", "here"),
        ]);
        // The dispatcher drops what's in place before the staged engine starts.
        let in_place = usize::from(engine != Engine::StagedMove);
        let picked = &["from/a.txt", "from/album", "to/here.txt"][..2 + in_place];

        let ran = tree.run(engine, picked, "to", ConflictResolution::Overwrite, NOBODY_ASKED);

        let mut after = vec![
            ("to/a.txt", "new a"),
            ("to/album/one.txt", "new one"),
            ("to/album/two.txt", "two"),
            ("to/here.txt", "here"),
        ];
        if engine == Engine::Copy {
            after.extend([
                ("from/a.txt", "new a"),
                ("from/album/one.txt", "new one"),
                // Already there, so it's a duplicate.
                ("to/here (1).txt", "here"),
            ]);
        }
        tree.holds(&after, &what);
        ran.skipped_for_a_picked_item(0, &what);
    }
}

/// Two names in other capitals are one file on a disk that ignores case, and two on one that
/// doesn't, where the one nobody picked is replaced.
#[test]
fn a_name_in_other_capitals_is_the_picked_file_only_where_the_disk_says_so() {
    for engine in ENGINES {
        let what = format!("{engine:?}");
        let tree = Tree::of(&[("up/sel/sel/X.TXT", "inner"), ("up/sel/x.txt", "outer")]);
        let ignores_case = fs::symlink_metadata(tree.dir.join("up/sel/X.TXT")).is_ok();
        if !ignores_case {
            fs::write(tree.dir.join("up/sel/X.TXT"), "nobody picked it").unwrap();
        }
        let policy = ConflictResolution::Overwrite;

        let ran = tree.run(engine, &["up/sel/sel", "up/sel/x.txt"], "up", policy, NOBODY_ASKED);

        let after = tree.files();
        assert!(
            after.contains(&("up/x.txt".to_owned(), "outer".to_owned())),
            "{what}: {after:?}"
        );
        assert!(after.iter().any(|(_, text)| text == "inner"), "{what}: {after:?}");
        ran.skipped_for_a_picked_item(usize::from(ignores_case), &what);
        if !ignores_case {
            assert!(!after.iter().any(|(_, text)| text == "nobody picked it"), "{what}");
        }
    }
}

/// A picked item that moved on isn't in the way any more, so its name in other capitals is another
/// item, on a disk that tells the two apart.
#[test]
fn an_item_that_moved_on_holds_nothing_in_other_capitals() {
    let tree = Tree::of(&[("up/sel/A/in.txt", "in"), ("up/sel/sel/a", "new")]);
    if fs::symlink_metadata(tree.dir.join("up/sel/a")).is_ok() {
        return; // This disk ignores case.
    }
    fs::write(tree.dir.join("up/sel/a"), "old").unwrap();
    let policy = ConflictResolution::Overwrite;

    let ran = tree.run(Engine::Move, &["up/sel/A", "up/sel/sel"], "up", policy, NOBODY_ASKED);

    tree.holds(&[("up/A/in.txt", "in"), ("up/sel/a", "new")], "both arrived");
    ran.skipped_for_a_picked_item(0, "both arrived");
}

/// Across kinds too, where an Overwrite takes a whole folder or puts one in a file's place: a folder
/// that meets a picked file, and a file that meets the folder a picked item waits in.
#[test]
fn a_picked_item_is_kept_from_one_of_another_kind_too() {
    let cells: [(&str, [(&str, &str); 2]); 2] = [
        ("up/sel/x", [("up/sel/sel/x/in.txt", "inner"), ("up/sel/x", "outer")]),
        (
            "up/sel/deep/x",
            [("up/sel/sel/deep", "inner"), ("up/sel/deep/x", "outer")],
        ),
    ];
    for engine in ENGINES {
        for (picked, files) in &cells {
            for order in [["up/sel/sel", *picked], [*picked, "up/sel/sel"]] {
                let what = format!("{engine:?} of {order:?}");
                let tree = Tree::of(files);

                tree.run(engine, &order, "up", ConflictResolution::Stop, NOBODY_ASKED);

                let after = tree.files();
                assert!(
                    after.contains(&("up/x".to_owned(), "outer".to_owned())),
                    "{what}: {after:?}"
                );
                assert!(after.iter().any(|(_, text)| text == "inner"), "{what}: {after:?}");
                if engine == Engine::Copy {
                    assert!(
                        after.contains(&((*picked).to_owned(), "outer".to_owned())),
                        "{what}: {after:?}"
                    );
                }
            }
        }
    }
}

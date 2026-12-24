//! An item the person picked is never replaced by another item of the same run (#2454), through the
//! volume engines when one volume is both sides: a copy and a move on one share or phone. The local
//! engines' twin is `../picked_items_tests.rs`, which says how the clash comes about.

use super::super::conflict_responder_test_support::ConflictResponderSink;
use super::copy_volumes_with_progress;
use super::move_same::move_within_same_volume_with_progress;
use crate::testing::{TestOperations, app_path_of, app_paths_of};
use crate::types::{ConflictResolution, SkipReasonCount, VolumeCopyConfig, WriteCompleteEvent};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::Volume;
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::SkipReason;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

/// A volume over a scratch folder, whose files these cells write and read on the disk. The volume
/// engines run on it as on any other (`rename_merge_test_support.rs` says why not in memory).
struct Share {
    dir: TempDir,
}

struct Ran {
    complete: WriteCompleteEvent,
    asked: usize,
    /// Why each picked item stayed, as its own outcome says.
    said: Vec<(String, Option<SkipReason>)>,
}

impl Share {
    fn of(files: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().unwrap();
        for (path, text) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self { dir }
    }

    async fn run(&self, is_move: bool, picked: &[&str], into: &str, policy: ConflictResolution) -> Ran {
        let root = self.dir.path();
        let volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
            "V",
            root.to_path_buf(),
            crate::host::testing::pane_order_host(),
        ));
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        // Any question that does come up is answered with the harmful answer.
        let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false));
        let config = VolumeCopyConfig {
            conflict_resolution: policy,
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        };
        let sources: Vec<PathBuf> = picked.iter().map(|path| root.join(path)).collect();
        // ❌ Never joined empty: that leaves a trailing separator.
        let into = if into.is_empty() {
            root.to_path_buf()
        } else {
            root.join(into)
        };
        let (sources, into) = (app_paths_of(&sources), app_path_of(&into));
        let ended = if is_move {
            move_within_same_volume_with_progress(events.clone(), "op", &state, volume, &sources, &into, &config).await
        } else {
            let (from, to) = (Arc::clone(&volume), volume);
            copy_volumes_with_progress(events.clone(), "op", &state, from, &sources, to, &into, &config)
                .await
                .map_err(|failure| failure.error)
        };
        ended.unwrap_or_else(|e| panic!("{picked:?} under {policy:?}, move: {is_move}: {e:?}"));
        let done = events.inner.source_items_done.lock_ignore_poison();
        let said = done.iter().filter(|done| done.skip_reason.is_some());
        let complete = events.inner.complete.lock_ignore_poison()[0].clone();
        Ran {
            complete,
            asked: events.inner.conflicts.lock_ignore_poison().len(),
            said: said.map(|done| (done.source_path.clone(), done.skip_reason)).collect(),
        }
    }

    fn text(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(path)).ok()
    }

    #[track_caller]
    fn holds(&self, files: &[(&str, Option<&str>)], what: &str) {
        for (path, text) in files {
            assert_eq!(self.text(path).as_deref(), *text, "{what}: {path}");
        }
    }
}

fn picked_skips(count: usize) -> Vec<SkipReasonCount> {
    let reason = SkipReason::AlsoPicked;
    if count == 0 {
        Vec::new()
    } else {
        vec![SkipReasonCount { reason, count }]
    }
}

const UP_A_LEVEL: [(&str, &str); 5] = [
    ("up/sel/plain.txt", "outer plain"),
    ("up/sel/sel/new.txt", "inner new"),
    ("up/sel/sel/plain.txt", "inner plain"),
    ("up/sel/sel/x.txt", "inner"),
    ("up/sel/x.txt", "outer"),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_file_is_kept_and_carried_on_one_volume() {
    for is_move in [false, true] {
        for policy in [
            ConflictResolution::Overwrite,
            ConflictResolution::OverwriteSmaller,
            ConflictResolution::Stop,
        ] {
            let what = format!("move: {is_move}, {policy:?}");
            let share = Share::of(&UP_A_LEVEL);

            let ran = share.run(is_move, &["up/sel/sel", "up/sel/x.txt"], "up", policy).await;

            share.holds(
                &[
                    ("up/x.txt", Some("outer")),
                    ("up/sel/x.txt", (!is_move).then_some("outer")),
                    ("up/sel/sel/x.txt", Some("inner")),
                    ("up/sel/new.txt", Some("inner new")),
                ],
                &what,
            );
            if policy == ConflictResolution::Overwrite {
                share.holds(&[("up/sel/plain.txt", Some("inner plain"))], &what);
                // A folder that merges by renames counts as the one item it is.
                assert_eq!(ran.complete.files_skipped, usize::from(!is_move), "{what}");
            }
            assert_eq!(ran.complete.skip_reasons, picked_skips(1), "{what}");
            // The plain file's clash is the one question.
            assert_eq!(ran.asked, usize::from(policy == ConflictResolution::Stop), "{what}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_other_order_loses_nothing_either_and_rename_keeps_both() {
    for is_move in [false, true] {
        let what = format!("move: {is_move}");
        let share = Share::of(&UP_A_LEVEL);
        let picked = ["up/sel/x.txt", "up/sel/sel"];
        let ran = share.run(is_move, &picked, "up", ConflictResolution::Overwrite).await;
        share.holds(
            &[
                ("up/x.txt", Some("outer")),
                ("up/sel/x.txt", (!is_move).then_some("outer")),
                ("up/sel/sel/x.txt", Some("inner")),
            ],
            &what,
        );
        assert_eq!(ran.complete.skip_reasons, picked_skips(1), "{what}");

        let share = Share::of(&UP_A_LEVEL);
        let picked = ["up/sel/sel", "up/sel/x.txt"];
        let ran = share.run(is_move, &picked, "up", ConflictResolution::Rename).await;
        share.holds(
            &[("up/x.txt", Some("outer")), ("up/sel/x (1).txt", Some("inner"))],
            &what,
        );
        assert_eq!(
            (ran.complete.files_skipped, ran.complete.skip_reasons),
            (0, vec![]),
            "{what}"
        );
    }
}

/// `foo/foo` and `foo/readme` taken up a level. The file says why it stayed, by itself too, which is
/// what a synchronize run and an agent read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_with_a_picked_item_in_it_is_never_replaced_on_one_volume() {
    for is_move in [false, true] {
        let what = format!("move: {is_move}");
        let share = Share::of(&[("foo/foo", "tool"), ("foo/readme", "readme")]);

        let ran = share
            .run(is_move, &["foo/foo", "foo/readme"], "", ConflictResolution::Stop)
            .await;

        share.holds(&[("foo/foo", Some("tool")), ("readme", Some("readme"))], &what);
        assert_eq!((ran.asked, ran.complete.files_skipped), (0, 1), "{what}");
        assert_eq!(ran.complete.skip_reasons, picked_skips(1), "{what}");
        if !ran.said.is_empty() {
            assert_eq!(ran.said.len(), 1, "{what}");
            assert!(ran.said[0].0.ends_with("foo"), "{what}: {:?}", ran.said);
            assert_eq!(ran.said[0].1, Some(SkipReason::AlsoPicked), "{what}");
        }
    }
}

/// On its own it replaces no other item, so the person is asked as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_taken_out_of_a_folder_of_its_own_name_still_asks_on_one_volume() {
    let share = Share::of(&[("foo/foo", "tool"), ("foo/readme", "readme")]);
    let ran = share.run(false, &["foo/foo"], "", ConflictResolution::Rename).await;
    share.holds(&[("foo (1)", Some("tool")), ("foo/foo", Some("tool"))], "copied aside");
    assert_eq!(ran.complete.files_skipped, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overwrite_of_what_was_not_picked_goes_on_on_one_volume() {
    for is_move in [false, true] {
        let what = format!("move: {is_move}");
        let share = Share::of(&[
            ("from/a.txt", "new a"),
            ("from/album/one.txt", "new one"),
            ("to/a.txt", "old a"),
            ("to/album/one.txt", "old one"),
            ("to/album/two.txt", "two"),
            ("to/here.txt", "here"),
        ]);
        let picked = ["from/a.txt", "from/album", "to/here.txt"];

        let ran = share.run(is_move, &picked, "to", ConflictResolution::Overwrite).await;

        share.holds(
            &[
                ("to/a.txt", Some("new a")),
                ("to/album/one.txt", Some("new one")),
                ("to/album/two.txt", Some("two")),
                ("to/here.txt", Some("here")),
                ("to/here (1).txt", (!is_move).then_some("here")),
            ],
            &what,
        );
        assert_eq!(
            (ran.complete.files_skipped, ran.complete.skip_reasons),
            (0, vec![]),
            "{what}"
        );
    }
}

/// A volume that tells `a.txt` from `A.TXT` holds both, and only the picked one is kept from
/// harm. One that doesn't: `merge_case_fold_tests.rs`, `rename_merge_case_fold_tests.rs`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_file_beside_a_picked_one_in_other_capitals_is_replaced_where_both_stand() {
    for is_move in [false, true] {
        let share = Share::of(&[("up/sel/sel/X.TXT", "inner"), ("up/sel/x.txt", "outer")]);
        if share.text("up/sel/X.TXT").is_some() {
            return; // This disk ignores case.
        }
        std::fs::write(share.dir.path().join("up/sel/X.TXT"), "nobody picked it").unwrap();

        let picked = ["up/sel/sel", "up/sel/x.txt"];
        let ran = share.run(is_move, &picked, "up", ConflictResolution::Overwrite).await;

        share.holds(
            &[("up/sel/X.TXT", Some("inner")), ("up/x.txt", Some("outer"))],
            &format!("move: {is_move}"),
        );
        assert_eq!((ran.complete.files_skipped, ran.complete.skip_reasons), (0, vec![]));
    }
}

/// A picked item that moved on isn't in the way any more, so the same name in other capitals is
/// another item where the volume tells the two apart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_that_moved_on_holds_nothing_in_other_capitals_on_one_volume() {
    let share = Share::of(&[("up/sel/A/in.txt", "in"), ("up/sel/sel/a", "new")]);
    if share.dir.path().join("up/sel/a").exists() {
        return; // This disk ignores case.
    }
    std::fs::write(share.dir.path().join("up/sel/a"), "old").unwrap();

    let picked = ["up/sel/A", "up/sel/sel"];
    let ran = share.run(true, &picked, "up", ConflictResolution::Overwrite).await;

    share.holds(
        &[("up/A/in.txt", Some("in")), ("up/sel/a", Some("new"))],
        "both arrived",
    );
    assert_eq!(ran.complete.skip_reasons, []);
}

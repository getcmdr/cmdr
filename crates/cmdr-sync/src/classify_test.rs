//! Classification: pairing, one pair's verdict, and both trees' rows, unreadable
//! folders, hidden names, the filter, and Subfolders off.

use crate::classify::{apply_content, classify, compare_files, pair_names};
use crate::model::{
    CompareBy, CompareOptions, ContentOutcome, NameFilter, NodeKind, PlanAction, SyncMode, SyncNode, SyncSide, Verdict,
};
use crate::plan::plan;
use crate::test_trees::{d, entry, f, hiding, link, locked, row_at, tree, unreached, unreadable_root, verdicts};

use Verdict::{ContentPending, Differs, Equal, LeftNewer, LeftOnly, RightNewer, RightOnly, TypeConflict, Unknown};

fn node(kind: NodeKind, size: Option<u64>, mtime: Option<u64>) -> SyncNode {
    SyncNode {
        name: String::new(),
        kind,
        size,
        mtime,
    }
}

fn file(size: u64, mtime: u64) -> SyncNode {
    node(NodeKind::File, Some(size), Some(mtime))
}

fn with(edit: impl FnOnce(&mut CompareOptions)) -> CompareOptions {
    let mut options = CompareOptions {
        include_hidden: true,
        ..CompareOptions::default()
    };
    edit(&mut options);
    options
}

fn all() -> CompareOptions {
    with(|_| {})
}

fn owned(rows: &[(&str, Verdict)]) -> Vec<(String, Verdict)> {
    rows.iter().map(|(p, v)| (p.to_string(), *v)).collect()
}

// ── Pairing ──────────────────────────────────────────────────────────

#[test]
fn names_pair_exactly_first_then_by_a_fold_unique_on_both_sides() {
    // Decomposed against composed and upper-cased: one name to a case-insensitive Mac.
    assert_eq!(
        pair_names(&["Cafe\u{301}.txt", "b"], &["c", "CAF\u{c9}.txt"]),
        [(Some(0), Some(1)), (Some(1), None), (None, Some(0))]
    );
    // `Report` and `report` against `REPORT`: folding can't say which, so none pair.
    assert_eq!(
        pair_names(&["Report", "report"], &["REPORT"]),
        [(Some(0), None), (Some(1), None), (None, Some(0))]
    );
    // An exact match wins over a fold, and the fold then has nobody left to guess between.
    assert_eq!(
        pair_names(&["report", "Report"], &["Report"]),
        [(Some(0), None), (Some(1), Some(0))]
    );
}

#[test]
fn a_name_listed_twice_pairs_once() {
    assert_eq!(pair_names(&["a", "a"], &["a"]), [(Some(0), Some(0)), (Some(1), None)]);
    assert_eq!(pair_names(&[], &["x"]), [(None, Some(0))]);
}

/// A share and a Linux disk spell a name holding a plane-16 code point as text each their own
/// way (#1244). It's one name, so it pairs: unpaired, a mirror would copy the left's over the
/// right's and then delete it as an extra. A raw byte (`x\u{10FEFF}`) is no text, so it's alone.
#[test]
fn a_name_each_side_spells_in_its_own_alphabet_pairs() {
    use cmdr_fs::app_path::{AppNameBuf, Namer};
    let spelled = |text: &str, namer| {
        let name = AppNameBuf::from_native_text(text, namer).expect("a plain name");
        name.wire().into_owned()
    };
    let (bytes, units) = (
        spelled("Caf\u{e9}\u{10FEFF}", Namer::Bytes),
        spelled("Caf\u{e9}\u{10FEFF}", Namer::Units),
    );
    assert_ne!(bytes, units);
    assert_eq!(
        pair_names(&["a", &bytes], &[&units]),
        [(Some(0), None), (Some(1), Some(0))]
    );
    assert_eq!(
        pair_names(&[&units], &["a", &bytes]),
        [(Some(0), Some(1)), (None, Some(0))]
    );
    // And through the fold, as any other name: decomposed on one side.
    let decomposed = spelled("cafe\u{301}\u{10FEFF}", Namer::Units);
    assert_eq!(pair_names(&[&bytes], &[&decomposed]), [(Some(0), Some(0))]);
    assert_eq!(
        pair_names(&["x\u{10FEFF}"], &[&units]),
        [(Some(0), None), (None, Some(0))]
    );
}

// ── One pair ─────────────────────────────────────────────────────────

#[test]
fn date_and_size_names_the_newer_side_and_tolerates_two_seconds() {
    let options = all();
    assert_eq!(compare_files(&file(1, 1_000), &file(1, 1_000), &options), Equal);
    assert_eq!(compare_files(&file(1, 1_002), &file(1, 1_000), &options), Equal);
    assert_eq!(compare_files(&file(1, 1_003), &file(1, 1_000), &options), LeftNewer);
    assert_eq!(compare_files(&file(1, 1_000), &file(1, 1_003), &options), RightNewer);
    // Same time, different size: different, and neither is newer.
    assert_eq!(compare_files(&file(1, 1_000), &file(2, 1_001), &options), Differs);
    // A newer time stands whatever the sizes.
    assert_eq!(compare_files(&file(1, 9_000), &file(2, 1_000), &options), LeftNewer);
}

#[test]
fn a_missing_time_or_size_is_unknown_but_a_known_newer_time_still_counts() {
    let options = all();
    let no_time = node(NodeKind::File, Some(1), None);
    let no_size = node(NodeKind::File, None, Some(1_000));
    assert_eq!(compare_files(&no_time, &file(1, 1_000), &options), Unknown);
    assert_eq!(compare_files(&no_size, &file(1, 1_000), &options), Unknown);
    assert_eq!(compare_files(&no_size, &file(1, 5_000), &options), RightNewer);
    let size_only = with(|o| o.by = CompareBy::SizeOnly);
    assert_eq!(compare_files(&no_size, &file(1, 1_000), &size_only), Unknown);
}

#[test]
fn an_hour_shift_counts_as_the_same_time_only_when_asked() {
    let shifted = with(|o| o.ignore_hour_shift = true);
    assert_eq!(compare_files(&file(1, 4_600), &file(1, 1_000), &all()), LeftNewer);
    assert_eq!(compare_files(&file(1, 4_600), &file(1, 1_000), &shifted), Equal);
    assert_eq!(compare_files(&file(1, 1_000), &file(1, 4_602), &shifted), Equal);
    assert_eq!(compare_files(&file(1, 4_603), &file(1, 1_000), &shifted), LeftNewer);
    assert_eq!(compare_files(&file(1, 4_600), &file(2, 1_000), &shifted), Differs);
}

#[test]
fn the_time_offset_shifts_the_right_side() {
    let offset = with(|o| o.time_offset_secs = 7_200);
    assert_eq!(compare_files(&file(1, 9_200), &file(1, 2_000), &offset), Equal);
    assert_eq!(compare_files(&file(1, 2_000), &file(1, 2_000), &offset), RightNewer);
    let back = with(|o| o.time_offset_secs = -100);
    assert_eq!(compare_files(&file(1, 900), &file(1, 1_000), &back), Equal);
}

#[test]
fn size_only_ignores_dates_and_content_waits_for_the_bytes() {
    let size_only = with(|o| o.by = CompareBy::SizeOnly);
    assert_eq!(compare_files(&file(5, 1), &file(5, 9_000), &size_only), Equal);
    assert_eq!(compare_files(&file(5, 1), &file(6, 1), &size_only), Differs);
    let content = with(|o| o.by = CompareBy::Content);
    assert_eq!(compare_files(&file(5, 1), &file(5, 9_000), &content), ContentPending);
    assert_eq!(compare_files(&file(5, 1), &file(6, 1), &content), Differs);
    // A symlink's "content" is its target, which the content pass doesn't read.
    let links = node(NodeKind::Symlink, Some(5), Some(1));
    assert_eq!(compare_files(&links, &links, &content), Equal);
}

#[test]
fn kinds_that_differ_conflict_and_two_folders_are_equal() {
    let options = all();
    let dir = node(NodeKind::Dir, None, Some(1));
    let other_dir = node(NodeKind::Dir, None, Some(9_000));
    let symlink = node(NodeKind::Symlink, Some(1), Some(1));
    assert_eq!(compare_files(&dir, &other_dir, &options), Equal);
    assert_eq!(compare_files(&file(1, 1), &dir, &options), TypeConflict);
    assert_eq!(compare_files(&file(1, 1), &symlink, &options), TypeConflict);
    assert_eq!(compare_files(&symlink, &dir, &options), TypeConflict);
}

// ── Both trees ───────────────────────────────────────────────────────

#[test]
fn rows_are_depth_first_with_each_folder_before_its_subtree() {
    let left = tree(vec![
        d("docs", vec![f("a.txt", 1, 100), d("old", vec![f("x", 1, 100)])]),
        f("only-left", 1, 100),
        f("newer", 1, 9_000),
    ]);
    let right = tree(vec![
        f("newer", 1, 100),
        d("docs", vec![f("a.txt", 1, 100), f("b.txt", 1, 100)]),
        d("pics", vec![f("p.jpg", 1, 100)]),
    ]);

    let pairs = classify(&left, &right, &all());

    assert_eq!(
        verdicts(&pairs, &left, &right),
        owned(&[
            ("docs", Equal),
            ("docs/a.txt", Equal),
            ("docs/old", LeftOnly),
            ("docs/old/x", LeftOnly),
            ("docs/b.txt", RightOnly),
            ("only-left", LeftOnly),
            ("newer", LeftNewer),
            ("pics", RightOnly),
            ("pics/p.jpg", RightOnly),
        ])
    );
    assert!(pairs.iter().all(|(_, row)| row.action == PlanAction::Nothing));
}

#[test]
fn a_folder_one_side_could_not_read_is_unknown_and_so_is_everything_under_it() {
    let left = tree(vec![locked("shared"), locked("gone"), f("a", 1, 1)]);
    let right = tree(vec![
        d("shared", vec![f("x", 1, 1), d("deep", vec![f("y", 1, 1)])]),
        f("a", 1, 1),
    ]);

    let pairs = classify(&left, &right, &all());

    assert_eq!(
        verdicts(&pairs, &left, &right),
        owned(&[
            ("shared", Unknown),
            ("shared/x", Unknown),
            ("shared/deep", Unknown),
            ("shared/deep/y", Unknown),
            ("gone", Unknown),
            ("a", Equal),
        ])
    );
}

#[test]
fn an_unreadable_root_makes_every_pair_unknown() {
    let left = unreadable_root();
    let right = tree(vec![f("a", 1, 1), d("b", vec![f("c", 1, 1)])]);

    let pairs = classify(&left, &right, &all());

    assert_eq!(
        verdicts(&pairs, &left, &right),
        owned(&[("a", Unknown), ("b", Unknown), ("b/c", Unknown)])
    );
}

#[test]
fn a_type_conflict_puts_the_folder_sides_subtree_on_its_own_side() {
    let left = tree(vec![f("report", 1, 1), d("notes", vec![f("n1", 1, 1)])]);
    let right = tree(vec![d("report", vec![f("r1", 1, 1)]), link("notes", 1, 1)]);

    let pairs = classify(&left, &right, &all());

    assert_eq!(
        verdicts(&pairs, &left, &right),
        owned(&[
            ("report", TypeConflict),
            ("report/r1", RightOnly),
            ("notes", TypeConflict),
            ("notes/n1", LeftOnly),
        ])
    );
}

#[test]
fn a_type_conflict_over_anything_unseen_is_unknown_with_its_subtree() {
    let left = tree(vec![f("report", 1, 1), f("plain", 1, 1)]);
    let right = tree(vec![
        d("report", vec![f("r1", 1, 1), d("inner", vec![locked("deep")])]),
        d("plain", vec![f("p1", 1, 1), f(".hidden", 1, 1)]),
    ]);

    let pairs = classify(&left, &right, &CompareOptions::default());

    assert_eq!(
        verdicts(&pairs, &left, &right),
        owned(&[
            ("report", Unknown),
            ("report/r1", Unknown),
            ("report/inner", Unknown),
            ("report/inner/deep", Unknown),
            // `.hidden` is left out, so replacing `plain` would delete what nobody saw.
            ("plain", Unknown),
            ("plain/p1", Unknown),
        ])
    );
}

#[test]
fn a_type_conflict_whose_folder_held_entries_the_walk_left_out_is_unknown() {
    let left = tree(vec![f("proj", 1, 1), f("deep", 1, 1)]);
    let right = tree(vec![
        hiding("proj", vec![f("p1", 1, 1)]),
        d("deep", vec![hiding("inner", vec![])]),
    ]);

    let pairs = classify(&left, &right, &CompareOptions::default());

    assert_eq!(
        verdicts(&pairs, &left, &right),
        owned(&[
            ("proj", Unknown),
            ("proj/p1", Unknown),
            ("deep", Unknown),
            ("deep/inner", Unknown),
        ])
    );
}

/// Two rows of one name on a mounted share: the file its name opens pairs, in any Unicode form, and
/// the other is a row of its own that no plan acts on.
#[test]
fn an_item_no_path_reaches_pairs_with_nothing_and_is_never_deleted() {
    let row = "cafe\u{301}.txt";
    let share = tree(vec![d(
        "old",
        vec![f(row, 1, 1), unreached(f(row, 1, 1)), f("plain", 1, 1)],
    )]);
    for other_form in [row, "caf\u{e9}.txt"] {
        let there = tree(vec![d("old", vec![f(other_form, 1, 1), f("plain", 1, 1)])]);
        let mut pairs = classify(&there, &share, &CompareOptions::default());
        assert_eq!(
            verdicts(&pairs, &there, &share),
            owned(&[
                ("old", Equal),
                (&format!("old/{other_form}"), Equal),
                ("old/plain", Equal),
                (&format!("old/{row}"), Unknown),
            ])
        );
        plan(&mut pairs, SyncMode::MirrorRight);
        let writes = |action| !matches!(action, PlanAction::Nothing | PlanAction::Undecided | PlanAction::Skip);
        assert!(
            !pairs.iter().any(|(_, row)| writes(row.action)),
            "a mirror leaves both files alone"
        );
    }
}

/// The other side's file of that name may be the copy of the one no path reaches, so a mirror can't
/// tell it's extra: both stay.
#[test]
fn the_other_sides_copy_of_an_item_no_path_reaches_is_never_deleted() {
    let row = "cafe\u{301}.txt";
    let writes = |action| !matches!(action, PlanAction::Nothing | PlanAction::Undecided | PlanAction::Skip);
    // Alone under its name, beside the one its name opens, and against a folder.
    let cases = [
        (vec![unreached(f(row, 1, 1))], vec![f("caf\u{e9}.txt", 1, 1)]),
        (
            vec![f(row, 1, 1), unreached(f(row, 1, 1))],
            vec![f(row, 1, 1), f("caf\u{e9}.txt", 1, 1)],
        ),
        (
            vec![unreached(f(row, 1, 1))],
            vec![f(row, 1, 1), f("caf\u{e9}.txt", 1, 1)],
        ),
        (vec![unreached(f(row, 1, 1))], vec![d(row, vec![f("inside", 1, 1)])]),
    ];
    for (at, (share, there)) in cases.into_iter().enumerate() {
        let (share, there) = (tree(share), tree(there));
        for (left, right) in [(&share, &there), (&there, &share)] {
            for mode in [SyncMode::BothWays, SyncMode::MirrorRight] {
                let mut pairs = classify(left, right, &CompareOptions::default());
                plan(&mut pairs, mode);
                let written: Vec<_> = pairs.iter().filter(|(_, row)| writes(row.action)).collect();
                assert!(written.is_empty(), "case {at}, {mode:?}: {written:?}");
            }
        }
    }
}

#[test]
fn hidden_names_leave_with_their_subtree_unless_included() {
    let left = tree(vec![f(".env", 1, 1), d(".git", vec![f("HEAD", 1, 1)]), f("a", 1, 1)]);
    let right = tree(vec![f("a", 1, 1)]);

    let hidden_off = classify(&left, &right, &CompareOptions::default());
    assert_eq!(verdicts(&hidden_off, &left, &right), owned(&[("a", Equal)]));

    let hidden_on = classify(&left, &right, &all());
    assert_eq!(
        verdicts(&hidden_on, &left, &right),
        owned(&[
            (".env", LeftOnly),
            (".git", LeftOnly),
            (".git/HEAD", LeftOnly),
            ("a", Equal)
        ])
    );
}

#[test]
fn the_filter_takes_files_while_folders_still_recurse() {
    let left = tree(vec![
        f("notes.TXT", 1, 1),
        f("photo.jpg", 1, 1),
        f("draft.txt.bak", 1, 1),
        d("sub", vec![f("deep.txt", 1, 1), f("deep.png", 1, 1)]),
        d("empty", vec![]),
    ]);
    let right = tree(vec![]);
    let filter = |include: &[&str], exclude: &[&str]| {
        with(|o| {
            o.filter = NameFilter {
                include: include.iter().map(|s| s.to_string()).collect(),
                exclude: exclude.iter().map(|s| s.to_string()).collect(),
            }
        })
    };
    let names = |options: &CompareOptions| -> Vec<String> {
        let pairs = classify(&left, &right, options);
        verdicts(&pairs, &left, &right).into_iter().map(|(p, _)| p).collect()
    };

    assert_eq!(
        names(&filter(&["*.txt"], &[])),
        ["notes.TXT", "sub", "sub/deep.txt", "empty"],
        "case is ignored, and folders stay whatever their names"
    );
    assert_eq!(
        names(&filter(&["*.*"], &["*.bak", "p?oto.*"])),
        ["notes.TXT", "sub", "sub/deep.txt", "sub/deep.png", "empty"]
    );
    assert_eq!(names(&filter(&[" ", ""], &[])).len(), 7, "blank patterns are no filter");
}

#[test]
fn subfolders_off_compares_the_roots_files_only() {
    let left = tree(vec![f("a", 1, 1), d("docs", vec![f("x", 1, 1)]), f("clash", 1, 1)]);
    let right = tree(vec![f("a", 1, 9_000), d("clash", vec![])]);

    let pairs = classify(&left, &right, &with(|o| o.subfolders = false));

    assert_eq!(verdicts(&pairs, &left, &right), owned(&[("a", RightNewer)]));
}

#[test]
fn a_content_answer_settles_a_pending_row_and_its_plan() {
    let left = tree(vec![
        f("same", 5, 1),
        f("changed", 5, 1),
        f("locked", 5, 1),
        f("small", 1, 1),
    ]);
    let right = tree(vec![
        f("same", 5, 9),
        f("changed", 5, 9),
        f("locked", 5, 9),
        f("small", 2, 1),
    ]);
    let mut pairs = classify(&left, &right, &with(|o| o.by = CompareBy::Content));
    plan(&mut pairs, SyncMode::MirrorRight);
    let at = |pairs: &_, name| row_at(pairs, &left, &right, name);

    assert_eq!(pairs.get(at(&pairs, "small")).verdict, Differs);
    let (same, changed, unreadable) = (at(&pairs, "same"), at(&pairs, "changed"), at(&pairs, "locked"));
    assert_eq!(pairs.get(same).action, PlanAction::Undecided);
    assert!(apply_content(
        &mut pairs,
        SyncMode::MirrorRight,
        same,
        ContentOutcome::Same
    ));
    assert!(apply_content(
        &mut pairs,
        SyncMode::MirrorRight,
        changed,
        ContentOutcome::Differs
    ));
    pairs.get_mut(unreadable).action = PlanAction::Skip; // the user's
    assert!(apply_content(
        &mut pairs,
        SyncMode::MirrorRight,
        unreadable,
        ContentOutcome::Unreadable(SyncSide::Right)
    ));

    assert_eq!(
        (pairs.get(same).verdict, pairs.get(same).action),
        (Equal, PlanAction::Nothing)
    );
    assert_eq!(
        (pairs.get(changed).verdict, pairs.get(changed).action),
        (Differs, PlanAction::CopyToRight)
    );
    let locked = pairs.get(unreadable);
    assert_eq!(
        (locked.verdict, locked.default_action, locked.action),
        (Unknown, PlanAction::Skip, PlanAction::Skip)
    );
    assert!(
        !apply_content(&mut pairs, SyncMode::MirrorRight, same, ContentOutcome::Differs),
        "a settled row stays settled"
    );
}

#[test]
fn an_entry_with_no_time_is_unknown_in_the_tree_too() {
    let left = tree(vec![entry("a", NodeKind::File, Some(1), None)]);
    let right = tree(vec![f("a", 1, 1)]);
    assert_eq!(
        verdicts(&classify(&left, &right, &all()), &left, &right),
        owned(&[("a", Unknown)])
    );
}

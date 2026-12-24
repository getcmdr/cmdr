//! The grid: the show filters and their two groups, folders that show for what they
//! hold, opening and closing, the counts, and windows as slices of one list.

use crate::classify::{apply_content, classify};
use crate::model::{CompareBy, CompareOptions, ContentOutcome, PlanAction, SyncMode, SyncPairs, SyncTree, Verdict};
use crate::plan::{plan, set_action};
use crate::test_trees::{cut_off, d, entry, f, hiding, locked, path, row_at, tree, unreached};
use crate::view::{SyncCounts, SyncRowRange, SyncShowFilters, SyncView, UndecidedReason};

fn options() -> CompareOptions {
    CompareOptions {
        include_hidden: true,
        ..CompareOptions::default()
    }
}

struct Fixture {
    left: SyncTree,
    right: SyncTree,
    pairs: SyncPairs,
    mode: SyncMode,
}

impl Fixture {
    fn new(left: SyncTree, right: SyncTree, mode: SyncMode) -> Self {
        let mut pairs = classify(&left, &right, &options());
        plan(&mut pairs, mode);
        Self {
            left,
            right,
            pairs,
            mode,
        }
    }

    fn view(&self, filters: SyncShowFilters) -> SyncView {
        SyncView::new(&self.pairs, &self.left, &self.right, filters)
    }

    /// Every visible row's path, in order.
    fn shown(&self, view: &SyncView) -> Vec<String> {
        view.rows(&self.pairs, &self.left, &self.right, self.mode, 0, usize::MAX)
            .iter()
            .map(|row| {
                let id = view.item(row.item_id).expect("a row's id is valid");
                path(&self.pairs, &self.left, &self.right, id)
            })
            .collect()
    }
}

/// left: docs/{a.txt newer, same.txt}, only-left.txt, empty/ ; right: docs/{a.txt, same.txt, b.txt}, only-right.txt
fn sample() -> Fixture {
    let left = tree(vec![
        d("docs", vec![f("a.txt", 10, 2_000), f("same.txt", 5, 100)]),
        f("only-left.txt", 1, 100),
        d("empty", vec![]),
    ]);
    let right = tree(vec![
        d(
            "docs",
            vec![f("a.txt", 10, 1_000), f("same.txt", 5, 100), f("b.txt", 3, 100)],
        ),
        f("only-right.txt", 1, 100),
    ]);
    Fixture::new(left, right, SyncMode::BothWays)
}

fn only(set: impl FnOnce(&mut SyncShowFilters)) -> SyncShowFilters {
    let mut filters = SyncShowFilters {
        left_to_right: false,
        equal: false,
        differs: false,
        right_to_left: false,
        duplicates: true,
        singles: true,
    };
    set(&mut filters);
    filters
}

#[test]
fn everything_shows_in_depth_first_order_by_default() {
    let fx = sample();
    let view = fx.view(SyncShowFilters::default());
    assert_eq!(
        fx.shown(&view),
        [
            "docs",
            "docs/a.txt",
            "docs/same.txt",
            "docs/b.txt",
            "only-left.txt",
            "empty",
            "only-right.txt"
        ]
    );
    assert_eq!(view.visible_count(), 7);
}

#[test]
fn a_folder_shows_for_what_it_holds_and_hides_with_nothing_to_show() {
    let fx = sample();
    let view = fx.view(only(|f| f.left_to_right = true));
    assert_eq!(fx.shown(&view), ["docs", "docs/a.txt", "only-left.txt", "empty"]);

    let view = fx.view(only(|f| f.right_to_left = true));
    assert_eq!(fx.shown(&view), ["docs", "docs/b.txt", "only-right.txt"]);
}

#[test]
fn a_row_needs_its_direction_and_its_presence() {
    let fx = sample();
    let singles_only = SyncShowFilters {
        duplicates: false,
        ..SyncShowFilters::default()
    };
    assert_eq!(
        fx.shown(&fx.view(singles_only)),
        ["docs", "docs/b.txt", "only-left.txt", "empty", "only-right.txt"],
        "docs shows for b.txt, though docs itself is on both sides"
    );
    let duplicates_only = SyncShowFilters {
        singles: false,
        ..SyncShowFilters::default()
    };
    assert_eq!(
        fx.shown(&fx.view(duplicates_only)),
        ["docs", "docs/a.txt", "docs/same.txt"]
    );
}

#[test]
fn differs_takes_every_verdict_without_a_direction() {
    let left = tree(vec![f("conflict", 1, 1), d("locked", vec![]), f("odd", 1, 100)]);
    let right = tree(vec![d("conflict", vec![]), locked("locked"), f("odd", 2, 100)]);
    let fx = Fixture::new(left, right, SyncMode::BothWays);
    let view = fx.view(only(|f| f.differs = true));
    assert_eq!(fx.shown(&view), ["conflict", "locked", "odd"]);
    let verdicts: Vec<Verdict> = view
        .rows(&fx.pairs, &fx.left, &fx.right, fx.mode, 0, 10)
        .iter()
        .map(|r| r.verdict)
        .collect();
    assert_eq!(verdicts, [Verdict::TypeConflict, Verdict::Unknown, Verdict::Differs]);
}

#[test]
fn the_counts_ignore_the_filters_and_leave_out_folders_both_sides_have() {
    let fx = sample();
    let expected = SyncCounts {
        left_to_right: 3, // a.txt, only-left.txt, empty/
        equal: 1,
        differs: 0,
        right_to_left: 2, // b.txt, only-right.txt
        duplicates: 2,
        singles: 4,
        content_pending: 0,
    };
    assert_eq!(fx.view(SyncShowFilters::default()).counts(), expected);
    assert_eq!(fx.view(only(|f| f.equal = true)).counts(), expected);
}

#[test]
fn closing_a_folder_hides_its_subtree_and_opening_it_brings_it_back() {
    let fx = sample();
    let mut view = fx.view(SyncShowFilters::default());
    let docs = row_at(&fx.pairs, &fx.left, &fx.right, "docs");

    assert!(view.set_expanded(docs, false));
    assert_eq!(fx.shown(&view), ["docs", "only-left.txt", "empty", "only-right.txt"]);
    let docs_row = &view.rows(&fx.pairs, &fx.left, &fx.right, fx.mode, 0, 1)[0];
    assert!(docs_row.is_folder && !docs_row.expanded && docs_row.has_children);
    assert!(
        !view.set_expanded(docs, false),
        "closing a closed folder changes nothing"
    );

    assert!(view.set_expanded(docs, true));
    assert_eq!(view.visible_count(), 7);
}

#[test]
fn a_closed_folder_stays_closed_across_a_filter_change() {
    let fx = sample();
    let mut view = fx.view(SyncShowFilters::default());
    let docs = row_at(&fx.pairs, &fx.left, &fx.right, "docs");
    view.set_expanded(docs, false);
    view.set_filters(&fx.pairs, only(|f| f.right_to_left = true));
    assert_eq!(fx.shown(&view), ["docs", "only-right.txt"]);
}

#[test]
fn an_empty_folder_has_nothing_to_open() {
    let fx = sample();
    let view = fx.view(SyncShowFilters::default());
    let rows = view.rows(&fx.pairs, &fx.left, &fx.right, fx.mode, 0, 10);
    let empty = rows.iter().find(|r| r.name == "empty").expect("empty shows");
    assert!(empty.is_folder && !empty.has_children);
    assert!(empty.right.is_none() && empty.left.is_some());
}

#[test]
fn a_window_is_a_slice_of_the_whole_list() {
    let fx = sample();
    let view = fx.view(SyncShowFilters::default());
    let all = view.rows(&fx.pairs, &fx.left, &fx.right, fx.mode, 0, usize::MAX);
    for from in 0..=all.len() + 1 {
        for count in 0..=3 {
            let window = view.rows(&fx.pairs, &fx.left, &fx.right, fx.mode, from, count);
            let start = from.min(all.len());
            let end = (from + count).min(all.len());
            assert_eq!(window, all[start..end], "rows {from}+{count}");
        }
    }
}

#[test]
fn a_row_carries_its_depth_sides_and_actions() {
    let fx = sample();
    let view = fx.view(SyncShowFilters::default());
    let rows = view.rows(&fx.pairs, &fx.left, &fx.right, fx.mode, 0, 10);
    let a = &rows[1];
    assert_eq!((a.name.as_str(), a.depth), ("a.txt", 1));
    assert_eq!(a.left.as_ref().and_then(|e| e.mtime), Some(2_000));
    assert_eq!(a.right.as_ref().and_then(|e| e.size), Some(10));
    assert_eq!(a.verdict, Verdict::LeftNewer);
    assert_eq!(
        (a.action, a.default_action),
        (PlanAction::CopyToRight, PlanAction::CopyToRight)
    );
    assert!(!a.user_changed && !a.is_undecided);
    assert_eq!(rows[0].depth, 0);
}

#[test]
fn a_changed_action_shows_and_its_span_covers_the_subtree() {
    let mut fx = sample();
    let docs = row_at(&fx.pairs, &fx.left, &fx.right, "docs");
    set_action(&mut fx.pairs, SyncMode::BothWays, docs, PlanAction::Skip).expect("skip is a choice");
    let view = fx.view(SyncShowFilters::default());
    let rows = view.rows(&fx.pairs, &fx.left, &fx.right, fx.mode, 0, 10);
    assert!(rows[1].user_changed, "a.txt took the folder's skip");
    assert_eq!(view.span(docs, docs), SyncRowRange { from: 0, to: 4 });

    let b = row_at(&fx.pairs, &fx.left, &fx.right, "docs/b.txt");
    assert_eq!(view.span(docs, b), SyncRowRange { from: 0, to: 4 });
    assert_eq!(view.span(b, b), SyncRowRange { from: 3, to: 4 });
}

#[test]
fn an_unknown_wire_id_names_no_row() {
    let fx = sample();
    let view = fx.view(SyncShowFilters::default());
    assert!(view.item(0).is_some());
    assert!(view.item(7).is_none());
    assert!(view.item(u32::MAX).is_none());
}

#[test]
fn refresh_reads_settled_verdicts() {
    let mut fx = sample();
    let mut view = fx.view(only(|f| f.equal = true));
    assert_eq!(fx.shown(&view), ["docs", "docs/same.txt"]);
    let a = row_at(&fx.pairs, &fx.left, &fx.right, "docs/a.txt");
    fx.pairs.get_mut(a).verdict = Verdict::Equal;
    view.refresh(&fx.pairs, &fx.left, &fx.right);
    assert_eq!(fx.shown(&view), ["docs", "docs/a.txt", "docs/same.txt"]);
    assert_eq!(view.counts().equal, 2);
}

#[test]
fn a_deep_chain_closes_at_any_level() {
    let left = tree(vec![
        d("a", vec![d("b", vec![d("c", vec![f("x", 1, 1)])])]),
        f("z", 1, 1),
    ]);
    let right = tree(vec![]);
    let fx = Fixture::new(left, right, SyncMode::UpdateRight);
    let mut view = fx.view(SyncShowFilters::default());
    assert_eq!(fx.shown(&view), ["a", "a/b", "a/b/c", "a/b/c/x", "z"]);
    view.set_expanded(row_at(&fx.pairs, &fx.left, &fx.right, "a/b"), false);
    assert_eq!(fx.shown(&view), ["a", "a/b", "z"]);
    view.set_expanded(row_at(&fx.pairs, &fx.left, &fx.right, "a"), false);
    assert_eq!(fx.shown(&view), ["a", "z"]);
    view.set_expanded(row_at(&fx.pairs, &fx.left, &fx.right, "a"), true);
    assert_eq!(fx.shown(&view), ["a", "a/b", "z"], "b stays closed");
}

#[test]
fn the_view_s_wire_words_are_the_frontends() {
    let filters = serde_json::to_value(SyncShowFilters::default()).expect("serializes");
    assert_eq!(
        filters,
        serde_json::json!({
            "leftToRight": true, "equal": true, "differs": true, "rightToLeft": true,
            "duplicates": true, "singles": true
        })
    );
    let fx = sample();
    let view = fx.view(SyncShowFilters::default());
    let row = serde_json::to_value(&view.rows(&fx.pairs, &fx.left, &fx.right, fx.mode, 1, 1)[0]).expect("serializes");
    let mut keys: Vec<&str> = row.as_object().expect("an object").keys().map(String::as_str).collect();
    keys.sort_unstable();
    let mut expected = [
        "itemId",
        "depth",
        "isFolder",
        "expanded",
        "hasChildren",
        "name",
        "left",
        "right",
        "verdict",
        "action",
        "defaultAction",
        "userChanged",
        "isUndecided",
        "choices",
        "undecidedReason",
    ];
    expected.sort_unstable();
    assert_eq!(keys, expected);
    assert_eq!(row["left"]["kind"], "file");
    // `docs/a.txt`, newer on the left, in both ways: its arrow cycles from its plan.
    assert_eq!(
        row["choices"],
        serde_json::json!(["copyToRight", "copyToLeft", "deleteRight", "deleteLeft", "skip"])
    );
    assert_eq!(
        serde_json::to_value(SyncRowRange { from: 1, to: 2 }).expect("serializes"),
        serde_json::json!({"from": 1, "to": 2})
    );
}

#[test]
fn a_folder_holding_entries_the_comparison_doesnt_show_says_so() {
    let fixture = Fixture::new(
        tree(vec![]),
        tree(vec![hiding("proj", vec![f("a", 1, 1)]), d("plain", vec![])]),
        SyncMode::MirrorRight,
    );
    let view = fixture.view(SyncShowFilters::default());
    let rows = view.rows(
        &fixture.pairs,
        &fixture.left,
        &fixture.right,
        fixture.mode,
        0,
        usize::MAX,
    );
    let holds = |name: &str| {
        rows.iter()
            .find(|row| row.name == name)
            .and_then(|row| row.right.as_ref())
            .map(|entry| entry.holds_unlisted)
    };
    assert_eq!(holds("proj"), Some(true), "kept by a run: it holds what nobody saw");
    assert_eq!(holds("plain"), Some(false));
    assert_eq!(holds("a"), Some(false));
}

/// Each row's reason, by name, in `mode`, comparing by `by`.
fn reasons(left: SyncTree, right: SyncTree, mode: SyncMode, by: CompareBy) -> Vec<(String, Option<UndecidedReason>)> {
    let mut pairs = classify(&left, &right, &CompareOptions { by, ..options() });
    plan(&mut pairs, mode);
    let fx = Fixture {
        left,
        right,
        pairs,
        mode,
    };
    let view = fx.view(SyncShowFilters::default());
    view.rows(&fx.pairs, &fx.left, &fx.right, fx.mode, 0, usize::MAX)
        .into_iter()
        .map(|row| {
            let id = view.item(row.item_id).expect("a row's id is valid");
            (path(&fx.pairs, &fx.left, &fx.right, id), row.undecided_reason)
        })
        .collect()
}

fn reason_of(rows: &[(String, Option<UndecidedReason>)], at: &str) -> Option<UndecidedReason> {
    rows.iter()
        .find(|(path, _)| path == at)
        .unwrap_or_else(|| panic!("no row at {at}"))
        .1
}

#[test]
fn an_undecided_row_says_why() {
    use crate::model::NodeKind;
    let left = tree(vec![
        f("same-time", 1, 100),
        f("right-newer", 1, 100),
        f("left-newer", 1, 200),
        f("conflict", 1, 1),
        d("swap", vec![f("inside", 1, 1)]),
        entry("undated", NodeKind::File, Some(1), None),
        locked("shut"),
        f("equal", 1, 1),
    ]);
    let right = tree(vec![
        f("same-time", 2, 100),
        f("right-newer", 2, 200),
        f("left-newer", 2, 100),
        d("conflict", vec![]),
        f("swap", 1, 1),
        f("undated", 1, 1),
        d("shut", vec![f("x", 1, 1)]),
        f("equal", 1, 1),
    ]);
    let both = reasons(left.clone(), right.clone(), SyncMode::BothWays, CompareBy::DateAndSize);
    assert_eq!(reason_of(&both, "same-time"), Some(UndecidedReason::NoClearWinner));
    assert_eq!(reason_of(&both, "left-newer"), None, "a newer side decides");
    assert_eq!(reason_of(&both, "conflict"), Some(UndecidedReason::KindsDiffer));
    assert_eq!(
        reason_of(&both, "swap/inside"),
        Some(UndecidedReason::InsideKindsDiffer)
    );
    assert_eq!(reason_of(&both, "undated"), Some(UndecidedReason::DetailsMissing));
    assert_eq!(reason_of(&both, "shut"), Some(UndecidedReason::FolderNotRead));
    assert_eq!(reason_of(&both, "shut/x"), Some(UndecidedReason::FolderNotRead));
    assert_eq!(reason_of(&both, "equal"), None);

    let update = reasons(left.clone(), right.clone(), SyncMode::UpdateRight, CompareBy::Content);
    assert_eq!(reason_of(&update, "right-newer"), Some(UndecidedReason::RightIsNewer));
    assert_eq!(reason_of(&update, "same-time"), None, "update copies a same-time pair");

    // A mirror skips what it can't see, and says why all the same.
    let mirror = reasons(left, right, SyncMode::MirrorRight, CompareBy::DateAndSize);
    assert_eq!(reason_of(&mirror, "shut/x"), Some(UndecidedReason::FolderNotRead));
    assert_eq!(reason_of(&mirror, "conflict"), None, "a mirror replaces it");
}

/// A file against a folder that holds one nobody could read: the row says that, since a mirror
/// replaces any other folder there. One that only holds left-out items keeps the plain reason.
#[test]
fn a_conflict_over_an_unread_folder_says_so() {
    let left = tree(vec![f("deep", 1, 1), f("hides", 1, 1)]);
    let right = tree(vec![
        d("deep", vec![d("sub", vec![locked("shut")]), f("a", 1, 1)]),
        hiding("hides", vec![f("b", 1, 1)]),
    ]);
    let mirror = reasons(left, right, SyncMode::MirrorRight, CompareBy::DateAndSize);
    for at in ["deep", "deep/sub", "deep/sub/shut", "deep/a"] {
        assert_eq!(reason_of(&mirror, at), Some(UndecidedReason::FolderNotRead), "{at}");
    }
    for at in ["hides", "hides/b"] {
        assert_eq!(reason_of(&mirror, at), Some(UndecidedReason::KindsDiffer), "{at}");
    }
}

/// A cut-off archive lists what came before the cut. What only the other side holds may have come
/// after it, so nothing there goes, and the row says so. What's listed compares as ever, and a
/// folder that lists in part takes no file's place.
#[test]
fn what_a_cut_off_side_lacks_is_left_alone() {
    let left = cut_off(vec![
        d("docs", vec![f("a", 1, 1), f("new", 1, 1)]),
        d("swap", vec![f("x", 1, 1)]),
        f("file", 1, 1),
    ]);
    let right = tree(vec![
        d("docs", vec![f("a", 2, 0), f("b", 1, 1)]),
        d("only-here", vec![f("c", 1, 1)]),
        f("swap", 1, 1),
        d("file", vec![f("in", 1, 1)]),
    ]);
    let mut pairs = classify(&left, &right, &options());
    plan(&mut pairs, SyncMode::MirrorRight);
    let gone: Vec<String> = (pairs.iter())
        .filter(|(_, row)| row.action == PlanAction::DeleteRight)
        .map(|(id, _)| path(&pairs, &left, &right, id))
        .collect();
    assert_eq!(gone, ["file/in"], "a file the archive does list replaces a folder");

    let mirror = reasons(left, right, SyncMode::MirrorRight, CompareBy::DateAndSize);
    for at in ["docs/b", "only-here", "only-here/c", "swap", "swap/x"] {
        assert_eq!(reason_of(&mirror, at), Some(UndecidedReason::FolderNotRead), "{at}");
    }
    for at in ["docs", "docs/a", "docs/new", "file"] {
        assert_eq!(reason_of(&mirror, at), None, "{at}");
    }
}

/// A file no lookup finds, and the other side's file of that name, are left alone for the name's
/// sake. Both once said "a folder here couldn't be read", though every folder was.
#[test]
fn a_row_no_path_reaches_says_its_the_name_not_a_folder() {
    let name = "cafe\u{301}.txt";
    let left = tree(vec![unreached(f(name, 1, 1)), f("plain", 1, 1)]);
    let right = tree(vec![f("caf\u{e9}.txt", 1, 1), f("plain", 1, 1)]);
    for (left, right) in [(left.clone(), right.clone()), (right, left)] {
        let rows = reasons(left, right, SyncMode::MirrorRight, CompareBy::DateAndSize);
        let why: Vec<_> = rows.iter().filter(|(path, _)| path.starts_with("caf")).collect();
        assert_eq!(why.len(), 2, "{rows:?}");
        for (path, reason) in why {
            assert_eq!(*reason, Some(UndecidedReason::NameOutOfReach), "{path:?}");
        }
        assert_eq!(reason_of(&rows, "plain"), None);
    }
}

#[test]
fn a_content_comparison_says_what_it_hasn_t_read_and_what_it_couldn_t() {
    let left = tree(vec![f("a", 1, 1), f("b", 1, 1)]);
    let right = tree(vec![f("a", 1, 1), f("b", 1, 1)]);
    let mut pairs = classify(
        &left,
        &right,
        &CompareOptions {
            by: CompareBy::Content,
            ..options()
        },
    );
    plan(&mut pairs, SyncMode::BothWays);
    let b = row_at(&pairs, &left, &right, "b");
    apply_content(
        &mut pairs,
        SyncMode::BothWays,
        b,
        ContentOutcome::Unreadable(crate::model::SyncSide::Left),
    );
    let fx = Fixture {
        left,
        right,
        pairs,
        mode: SyncMode::BothWays,
    };
    let view = fx.view(SyncShowFilters::default());
    let rows = view.rows(&fx.pairs, &fx.left, &fx.right, fx.mode, 0, usize::MAX);
    assert_eq!(rows[0].undecided_reason, Some(UndecidedReason::NotComparedYet));
    assert_eq!(rows[1].undecided_reason, Some(UndecidedReason::ContentUnreadable));
    assert_eq!(
        serde_json::to_value(UndecidedReason::NotComparedYet).expect("serializes"),
        "notComparedYet"
    );
}

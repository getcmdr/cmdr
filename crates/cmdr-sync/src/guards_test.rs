//! The plan's guards: each refusal and each warning, and when they stay quiet.

use crate::classify::classify;
use crate::guards::{GuardLimits, GuardOutcome, GuardRefusal, SideFacts, SyncRoute, SyncWarning, check};
use crate::model::{CompareOptions, NameFilter, PlanAction, SyncMode, SyncPairs, SyncSide, SyncTree};
use crate::plan::{ModeDeviation, plan, set_action};
use crate::test_trees::{Spec, cut_off, d, f, locked, row_at, tree, unopened, unreadable_root};

const PLAIN: SideFacts = SideFacts {
    read_only: false,
    has_trash: true,
    dates_are_upload_times: false,
    route: None,
    overlaps_other_root: false,
};

fn planned(left: &SyncTree, right: &SyncTree, mode: SyncMode) -> SyncPairs {
    let mut pairs = classify(left, right, &CompareOptions::default());
    plan(&mut pairs, mode);
    pairs
}

fn guard(
    left: &SyncTree,
    right: &SyncTree,
    mode: SyncMode,
    left_facts: SideFacts,
    right_facts: SideFacts,
) -> GuardOutcome {
    let pairs = planned(left, right, mode);
    check(
        &pairs,
        left,
        right,
        mode,
        left_facts,
        right_facts,
        GuardLimits::default(),
    )
}

/// `count` files the other side lacks.
fn extras(count: u64) -> Vec<Spec> {
    (0..count).map(|n| f(&format!("extra{n:02}"), 1, 1)).collect()
}

fn too_many(removing: u64, total: u64) -> GuardRefusal {
    GuardRefusal::TooManyRemovals {
        side: SyncSide::Right,
        removing,
        total,
        limit_percent: 50,
    }
}

#[test]
fn a_plan_that_deletes_more_than_the_limit_is_refused() {
    let left = tree(vec![f("a", 1, 1)]);
    let mut on_right = extras(9);
    on_right.extend([f("a", 1, 1), d("c", vec![f("d", 1, 1)])]);
    let right = tree(on_right);

    let outcome = guard(&left, &right, SyncMode::MirrorRight, PLAIN, PLAIN);

    assert_eq!(outcome.refusals, [too_many(11, 12)]);
    let pairs = planned(&left, &right, SyncMode::MirrorRight);
    let off = GuardLimits {
        max_removal_percent: 100,
    };
    assert!(
        check(&pairs, &left, &right, SyncMode::MirrorRight, PLAIN, PLAIN, off)
            .refusals
            .is_empty()
    );
    let at_limit = GuardLimits {
        max_removal_percent: 92,
    };
    assert!(
        check(&pairs, &left, &right, SyncMode::MirrorRight, PLAIN, PLAIN, at_limit)
            .refusals
            .is_empty()
    );
}

// Two deletes of three files is over 50 % and says nothing about an accident.
#[test]
fn a_side_of_ten_compared_items_skips_the_limit_and_one_of_eleven_does_not() {
    let left = tree(vec![f("a", 1, 1)]);
    for (extra, refusals) in [(9, vec![]), (10, vec![too_many(10, 11)])] {
        let right = tree([f("a", 1, 1)].into_iter().chain(extras(extra)).collect());
        assert_eq!(
            guard(&left, &right, SyncMode::MirrorRight, PLAIN, PLAIN).refusals,
            refusals,
            "{extra} extra"
        );
    }
}

// The size is the losing side's own: a big left says nothing about a small right.
#[test]
fn the_small_side_is_the_one_that_loses_items() {
    let left = tree(
        [f("a", 1, 1)]
            .into_iter()
            .chain((0..40).map(|n| f(&format!("new{n}"), 1, 1)))
            .collect(),
    );
    let right = tree([f("a", 1, 1)].into_iter().chain(extras(9)).collect());
    assert!(
        guard(&left, &right, SyncMode::MirrorRight, PLAIN, PLAIN)
            .refusals
            .is_empty()
    );

    // The other way: a big right losing most of its items to a small left stays refused.
    let left = tree(vec![f("a", 1, 1), f("b", 1, 1)]);
    let right = tree([f("a", 1, 1)].into_iter().chain(extras(20)).collect());
    assert_eq!(
        guard(&left, &right, SyncMode::MirrorRight, PLAIN, PLAIN).refusals,
        [too_many(20, 21)]
    );
}

// A small side is let past the limit only when the other side compares a file or a link: with
// none, "everything goes" is the unplugged drive or a filter that matches nothing, whatever its
// size, and `EmptySideWouldMirror` looks at the trees, so it doesn't see these.
#[test]
fn a_small_side_keeps_the_limit_when_the_other_compares_no_file() {
    let right = || tree(extras(10));
    let refused = |left: &SyncTree, right: &SyncTree, options: &CompareOptions| {
        let mut pairs = classify(left, right, options);
        plan(&mut pairs, SyncMode::MirrorRight);
        check(
            &pairs,
            left,
            right,
            SyncMode::MirrorRight,
            PLAIN,
            PLAIN,
            GuardLimits::default(),
        )
        .refusals
    };

    // A plain empty root keeps both refusals; an unreadable one plans no delete, so its own is all.
    let empty = GuardRefusal::EmptySideWouldMirror { side: SyncSide::Left };
    assert_eq!(
        refused(&tree(vec![]), &right(), &CompareOptions::default()),
        [empty.clone(), too_many(10, 10)]
    );
    assert_eq!(
        refused(&unreadable_root(), &right(), &CompareOptions::default()),
        [empty]
    );

    // A root holding only a hidden entry (an unplugged drive's mount point).
    let hidden_only = tree(vec![f(".DS_Store", 1, 1)]);
    assert_eq!(
        refused(&hidden_only, &right(), &CompareOptions::default()),
        [too_many(10, 10)]
    );

    // A filter that matches nothing on the left. Folders pass any filter, so a folder both sides
    // have is compared and still says nothing about the files.
    let photos = CompareOptions {
        filter: NameFilter {
            include: vec!["*.jpg".to_owned()],
            exclude: Vec::new(),
        },
        ..CompareOptions::default()
    };
    let jpgs = || (0..9).map(|n| f(&format!("p{n}.jpg"), 1, 1)).collect::<Vec<_>>();
    let filtered = tree(vec![f("notes.txt", 1, 1), d("photos", vec![f("read.me", 1, 1)])]);
    assert_eq!(
        refused(&filtered, &tree(vec![d("photos", jpgs())]), &photos),
        [too_many(9, 10)]
    );

    // Folders with nothing in them: an empty mount point one level down.
    let hollow = tree(vec![d("photos", vec![])]);
    assert_eq!(
        refused(&hollow, &tree(vec![d("photos", jpgs())]), &CompareOptions::default()),
        [too_many(9, 10)]
    );
}

/// A mirror's refusals over `left` and `right` as `options` compare them, with every
/// `.cmdr-sync` row left alone, as the app plans it.
fn mirrored(left: &SyncTree, right: &SyncTree, options: &CompareOptions) -> Vec<GuardRefusal> {
    let mut pairs = classify(left, right, options);
    plan(&mut pairs, SyncMode::MirrorRight);
    let ids: Vec<_> = pairs.iter().map(|(id, _)| id).collect();
    let mut reserved = vec![false; ids.len()];
    for id in ids {
        let row = *pairs.get(id);
        reserved[id.index()] = row.parent.is_some_and(|up| reserved[up.index()])
            || row.left.is_some_and(|node| left.node(node).name == ".cmdr-sync")
            || row.right.is_some_and(|node| right.node(node).name == ".cmdr-sync");
        if reserved[id.index()] {
            let row = pairs.get_mut(id);
            row.default_action = PlanAction::Nothing;
            row.action = PlanAction::Nothing;
        }
    }
    check(
        &pairs,
        left,
        right,
        SyncMode::MirrorRight,
        PLAIN,
        PLAIN,
        GuardLimits::default(),
    )
    .refusals
}

fn with_hidden() -> CompareOptions {
    CompareOptions {
        include_hidden: true,
        ..CompareOptions::default()
    }
}

/// What earlier runs set aside: `count` files under `.cmdr-sync/deleted/<stamp>`.
fn set_aside(count: u64) -> Spec {
    d(
        ".cmdr-sync",
        vec![d("deleted", vec![d("2026-12-01 100000", extras(count))])],
    )
}

// Ten jpgs in a folder of fifty files: small is what the folder is, ❌ never what a filter left of it.
#[test]
fn a_filter_never_makes_a_big_side_a_small_one() {
    let jpgs = CompareOptions {
        filter: NameFilter {
            include: vec!["*.jpg".to_owned()],
            exclude: Vec::new(),
        },
        ..CompareOptions::default()
    };
    let left = tree(vec![f("a.jpg", 1, 1)]);
    let right = |others: u64| {
        let photos = (0..5).map(|n| f(&format!("p{n}.jpg"), 1, 1));
        tree(
            [f("a.jpg", 1, 1)]
                .into_iter()
                .chain(photos)
                .chain(extras(others))
                .collect(),
        )
    };
    assert_eq!(mirrored(&left, &right(4), &jpgs), [], "ten items in all");
    assert_eq!(mirrored(&left, &right(5), &jpgs), [too_many(5, 6)], "eleven in all");
}

// With Subfolders off nobody knows what a folder holds, so nobody can call its side very small.
#[test]
fn a_side_with_a_folder_nobody_opened_keeps_the_limit() {
    let flat = CompareOptions {
        subfolders: false,
        ..CompareOptions::default()
    };
    let left = tree(vec![f("a", 1, 1)]);
    let right = |more: Vec<Spec>| tree([f("a", 1, 1)].into_iter().chain(extras(2)).chain(more).collect());
    assert_eq!(mirrored(&left, &right(vec![]), &flat), []);
    assert_eq!(
        mirrored(&left, &right(vec![unopened("photos")]), &flat),
        [too_many(2, 3)]
    );
}

// A folder that didn't list, on either side, is a drive or a share on its way out; a listing cut
// short says nothing about how much there is.
#[test]
fn a_side_that_was_read_in_part_keeps_the_limit_on_both() {
    let options = CompareOptions::default();
    let small = || [f("a", 1, 1)].into_iter().chain(extras(3));
    let left = tree(vec![f("a", 1, 1)]);
    assert_eq!(mirrored(&left, &tree(small().collect()), &options), []);

    let half_read = tree(vec![f("a", 1, 1), locked("docs")]);
    assert_eq!(
        mirrored(&half_read, &tree(small().collect()), &options),
        [too_many(3, 4)],
        "the source"
    );
    let locked_target = tree(small().chain([locked("docs")]).collect());
    assert_eq!(
        mirrored(&left, &locked_target, &options),
        [too_many(3, 5)],
        "the target"
    );
    assert_eq!(
        mirrored(&left, &cut_off(small().collect()), &options),
        [too_many(3, 4)],
        "a target cut short"
    );
}

// What a side set aside in earlier runs is no file of its own: a source with nothing else is the empty
// one, whatever the switch or the limit say.
#[test]
fn a_source_holding_only_its_set_aside_folder_is_empty() {
    let source = tree(vec![set_aside(3)]);
    let empty = GuardRefusal::EmptySideWouldMirror { side: SyncSide::Left };
    assert_eq!(
        mirrored(&source, &tree(extras(9)), &with_hidden()),
        [empty.clone(), too_many(9, 9)]
    );
    assert_eq!(
        mirrored(&source, &tree(extras(12)), &with_hidden()),
        [empty, too_many(12, 12)]
    );
    // One level down it's a folder with no file to compare.
    let deeper = tree(vec![d("photos", vec![set_aside(3)])]);
    assert_eq!(
        mirrored(&deeper, &tree(vec![d("photos", extras(9))]), &with_hidden()),
        [too_many(9, 10)]
    );
    // A target with nothing else has nothing to lose.
    assert_eq!(mirrored(&tree(vec![]), &tree(vec![set_aside(3)]), &with_hidden()), []);
}

// The run never touches them, so counted as "kept" they'd carry any delete under the limit.
#[test]
fn set_aside_files_count_on_neither_side_of_the_limit() {
    let left = tree(vec![f("a", 1, 1)]);
    let right = |own: u64| tree([f("a", 1, 1), set_aside(40)].into_iter().chain(extras(own)).collect());
    assert_eq!(mirrored(&left, &right(12), &with_hidden()), [too_many(12, 13)]);
    // Nor do they make a small folder a big one.
    assert_eq!(mirrored(&left, &right(9), &with_hidden()), []);
}

#[test]
fn a_small_side_keeps_every_other_refusal() {
    let left = tree(vec![f("a", 1, 1)]);
    let right = tree([f("a", 1, 1)].into_iter().chain(extras(9)).collect());
    let locked_zip = SideFacts {
        read_only: true,
        route: Some(SyncRoute::Archive),
        ..PLAIN
    };
    assert_eq!(
        guard(&left, &right, SyncMode::MirrorRight, PLAIN, locked_zip).refusals,
        [
            GuardRefusal::ReadOnlyTarget { side: SyncSide::Right },
            GuardRefusal::RootInsideRoute {
                side: SyncSide::Right,
                route: SyncRoute::Archive
            }
        ]
    );
}

// Regression: the limit once counted the target's whole walked tree, so a filter
// that matched nothing on the left let a mirror delete every matching file on the
// right while staying under the limit (4 of 10 entries is 40 %).
#[test]
fn the_removal_limit_counts_only_what_the_filter_compares() {
    let left = tree(vec![f("keep.txt", 1, 1)]);
    let right = tree(vec![
        f("a.jpg", 1, 1),
        f("b.jpg", 1, 1),
        f("c.jpg", 1, 1),
        f("d.jpg", 1, 1),
        f("e.txt", 1, 1),
        f("f.txt", 1, 1),
        f("g.txt", 1, 1),
        f("h.txt", 1, 1),
        f("i.txt", 1, 1),
        f("keep.txt", 1, 1),
    ]);
    let options = CompareOptions {
        filter: NameFilter {
            include: vec!["*.jpg".to_owned()],
            exclude: Vec::new(),
        },
        ..CompareOptions::default()
    };
    let mut pairs = classify(&left, &right, &options);
    plan(&mut pairs, SyncMode::MirrorRight);

    let outcome = check(
        &pairs,
        &left,
        &right,
        SyncMode::MirrorRight,
        PLAIN,
        PLAIN,
        GuardLimits::default(),
    );

    assert_eq!(
        outcome.refusals,
        [GuardRefusal::TooManyRemovals {
            side: SyncSide::Right,
            removing: 4,
            total: 4,
            limit_percent: 50,
        }]
    );
}

#[test]
fn a_mirror_from_an_empty_or_unreadable_root_is_refused() {
    let right = tree(vec![f("a", 1, 1)]);
    let refusal = GuardRefusal::EmptySideWouldMirror { side: SyncSide::Left };
    let limits_off = GuardLimits {
        max_removal_percent: 100,
    };

    for left in [tree(vec![]), unreadable_root()] {
        let pairs = planned(&left, &right, SyncMode::MirrorRight);
        let outcome = check(&pairs, &left, &right, SyncMode::MirrorRight, PLAIN, PLAIN, limits_off);
        assert_eq!(outcome.refusals, std::slice::from_ref(&refusal));
    }
    // Both empty, or a mode that never deletes: nothing to protect.
    let empty = tree(vec![]);
    assert!(
        guard(&empty, &empty, SyncMode::MirrorRight, PLAIN, PLAIN)
            .refusals
            .is_empty()
    );
    assert!(
        guard(&empty, &right, SyncMode::UpdateRight, PLAIN, PLAIN)
            .refusals
            .is_empty()
    );
}

#[test]
fn writes_to_a_read_only_side_or_into_a_route_are_refused_only_when_planned() {
    let left = tree(vec![f("new", 1, 1)]);
    let right = tree(vec![]);
    let read_only = SideFacts {
        read_only: true,
        ..PLAIN
    };
    let in_zip = SideFacts {
        route: Some(SyncRoute::Archive),
        ..PLAIN
    };

    assert_eq!(
        guard(&left, &right, SyncMode::UpdateRight, PLAIN, read_only).refusals,
        [GuardRefusal::ReadOnlyTarget { side: SyncSide::Right }]
    );
    assert_eq!(
        guard(&left, &right, SyncMode::UpdateRight, PLAIN, in_zip).refusals,
        [GuardRefusal::RootInsideRoute {
            side: SyncSide::Right,
            route: SyncRoute::Archive
        }]
    );
    // The left is read but never written.
    assert!(
        guard(&left, &right, SyncMode::UpdateRight, read_only, PLAIN)
            .refusals
            .is_empty()
    );
    assert!(
        guard(&left, &right, SyncMode::CompareOnly, PLAIN, read_only)
            .refusals
            .is_empty()
    );
}

#[test]
fn the_warnings_come_in_the_confirmations_order() {
    let kept = || (1..=4).map(|n| f(&format!("keep{n}"), 1, 1));
    let left = tree([f("older", 1, 1), locked("locked")].into_iter().chain(kept()).collect());
    let right = tree(
        [
            f("older", 1, 9_000),
            f("gone", 1, 1),
            f("gone2", 1, 1),
            f("gone3", 1, 1),
        ]
        .into_iter()
        .chain(kept())
        .collect(),
    );
    let no_trash_s3 = SideFacts {
        has_trash: false,
        dates_are_upload_times: true,
        ..PLAIN
    };

    let outcome = guard(&left, &right, SyncMode::MirrorRight, PLAIN, no_trash_s3);

    assert!(outcome.refusals.is_empty(), "{:?}", outcome.refusals);
    assert_eq!(
        outcome.warnings,
        [
            SyncWarning::OlderOverwritesNewer { count: 1 },
            SyncWarning::PermanentDeletes {
                side: SyncSide::Right,
                count: 3,
            },
            SyncWarning::UnreadableFolders { count: 1 },
            SyncWarning::S3DatesAreUploadTimes { side: SyncSide::Right },
        ]
    );
}

#[test]
fn s3_dates_warn_only_when_a_date_told_a_pair_apart() {
    let left = tree(vec![f("a", 1, 1)]);
    let right = tree(vec![f("a", 1, 1)]);
    let s3 = SideFacts {
        dates_are_upload_times: true,
        ..PLAIN
    };
    assert_eq!(
        guard(&left, &right, SyncMode::MirrorRight, PLAIN, s3),
        GuardOutcome::default()
    );
}

#[test]
fn a_users_older_over_newer_override_counts() {
    let left = tree(vec![f("a", 1, 1)]);
    let right = tree(vec![f("a", 1, 9_000)]);
    let mut pairs = planned(&left, &right, SyncMode::UpdateRight);
    let a = row_at(&pairs, &left, &right, "a");
    assert_eq!(pairs.get(a).action, PlanAction::Skip);

    set_action(&mut pairs, SyncMode::UpdateRight, a, PlanAction::CopyToRight).unwrap();
    let outcome = check(
        &pairs,
        &left,
        &right,
        SyncMode::UpdateRight,
        PLAIN,
        PLAIN,
        GuardLimits::default(),
    );

    assert_eq!(outcome.warnings, [SyncWarning::OlderOverwritesNewer { count: 1 }]);
}

#[test]
fn roots_that_overlap_are_refused_whatever_the_plan() {
    let left = tree(vec![f("a", 1, 1)]);
    let right = tree(vec![f("a", 1, 1)]);
    let nested = SideFacts {
        overlaps_other_root: true,
        ..PLAIN
    };
    for mode in [SyncMode::CompareOnly, SyncMode::MirrorRight] {
        let outcome = guard(&left, &right, mode, nested, PLAIN);
        assert_eq!(outcome.refusals, [GuardRefusal::RootsOverlap], "{mode:?}");
    }
}

#[test]
fn a_person_s_change_past_the_mode_s_promise_runs_with_a_warning() {
    let left = tree(vec![f("a", 1, 9), f("b", 1, 1)]);
    let right = tree(vec![f("a", 1, 1), f("gone", 1, 1), f("old", 1, 1)]);
    let mut pairs = planned(&left, &right, SyncMode::UpdateRight);
    let limits = GuardLimits {
        max_removal_percent: 100,
    };
    let quiet = check(&pairs, &left, &right, SyncMode::UpdateRight, PLAIN, PLAIN, limits);
    assert!(quiet.refusals.is_empty() && quiet.warnings.is_empty(), "{quiet:?}");

    let gone = row_at(&pairs, &left, &right, "gone");
    set_action(&mut pairs, SyncMode::UpdateRight, gone, PlanAction::DeleteRight).unwrap();
    let old = row_at(&pairs, &left, &right, "old");
    set_action(&mut pairs, SyncMode::UpdateRight, old, PlanAction::CopyToLeft).unwrap();
    let outcome = check(&pairs, &left, &right, SyncMode::UpdateRight, PLAIN, PLAIN, limits);
    assert!(outcome.refusals.is_empty(), "{:?}", outcome.refusals);
    assert_eq!(
        outcome.warnings,
        [SyncWarning::ModeDeviation(ModeDeviation {
            mode: SyncMode::UpdateRight,
            removes: 1,
            copies_to_left: 1,
            unmirrored: 0,
        })]
    );
}

#[test]
fn a_row_the_row_rules_refuse_is_refused_whoever_set_it() {
    let left = tree(vec![locked("shared")]);
    let right = tree(vec![d("shared", vec![f("x", 1, 1)])]);
    let mut pairs = planned(&left, &right, SyncMode::MirrorRight);
    // Changed, but a delete of an unknown entry: no `set_action` makes one.
    pairs.get_mut(row_at(&pairs, &left, &right, "shared/x")).action = PlanAction::DeleteRight;
    let outcome = check(
        &pairs,
        &left,
        &right,
        SyncMode::MirrorRight,
        PLAIN,
        PLAIN,
        GuardLimits::default(),
    );
    assert!(
        outcome.refusals.contains(&GuardRefusal::ActionOutsideMode { count: 1 }),
        "{:?}",
        outcome.refusals
    );
}

#[test]
fn a_default_action_outside_its_mode_is_a_planner_bug_and_refused() {
    let left = tree(vec![f("a", 1, 9), f("b", 1, 1)]);
    let right = tree(vec![f("a", 1, 1), f("gone", 1, 1)]);
    let mut pairs = planned(&left, &right, SyncMode::UpdateRight);
    // What no plan would make: a delete and a write to the left as update's own.
    for (path, action) in [("gone", PlanAction::DeleteRight), ("a", PlanAction::CopyToLeft)] {
        let row = pairs.get_mut(row_at(&pairs, &left, &right, path));
        row.default_action = action;
        row.action = action;
    }
    let outcome = check(
        &pairs,
        &left,
        &right,
        SyncMode::UpdateRight,
        PLAIN,
        PLAIN,
        GuardLimits::default(),
    );
    assert!(
        outcome.refusals.contains(&GuardRefusal::ActionOutsideMode { count: 2 }),
        "{:?}",
        outcome.refusals
    );
}

#[test]
fn a_forced_copy_over_a_newer_file_that_differs_by_content_counts_as_older_over_newer() {
    // Content compare: different sizes are `Differs` whatever the times, and update
    // leaves the newer right undecided.
    let left = tree(vec![f("a", 1, 1)]);
    let right = tree(vec![f("a", 2, 9_000)]);
    let options = CompareOptions {
        by: crate::model::CompareBy::Content,
        ..CompareOptions::default()
    };
    let mut pairs = classify(&left, &right, &options);
    plan(&mut pairs, SyncMode::UpdateRight);
    let a = row_at(&pairs, &left, &right, "a");
    assert_eq!(pairs.get(a).action, PlanAction::Undecided);

    set_action(&mut pairs, SyncMode::UpdateRight, a, PlanAction::CopyToRight).unwrap();
    let s3 = SideFacts {
        dates_are_upload_times: true,
        ..PLAIN
    };
    let outcome = check(
        &pairs,
        &left,
        &right,
        SyncMode::UpdateRight,
        PLAIN,
        s3,
        GuardLimits::default(),
    );
    assert_eq!(
        outcome.warnings,
        [
            SyncWarning::OlderOverwritesNewer { count: 1 },
            SyncWarning::S3DatesAreUploadTimes { side: SyncSide::Right },
        ],
        "the times picked the default, so S3's dates matter"
    );
}

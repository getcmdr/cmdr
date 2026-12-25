//! From plan to steps: a whole folder is one step and a partial one acts per row, a
//! copy onto a file overwrites, a type replacement is a delete then a copy, deletes go
//! per side's route, the set-aside folder is never acted on, and a remote source is
//! bound to the walked node.

use cmdr_operations::{
    RemoteContent, SourceFingerprint, SyncDeleteHow, SyncSide as EngineSide, SyncStep, TargetExpectation,
};
use cmdr_sync::classify::classify;
use cmdr_sync::model::{
    CompareOptions, ItemId, NodeId, NodeKind, PlanAction, SyncMode, SyncNode, SyncPairs, SyncTree, SyncTreeBuilder,
};
use cmdr_sync::plan::{plan, set_action};
use tokio_util::sync::CancellationToken;

use super::facts::Side;
use super::steps::{
    CopyDraft, DeleteDraft, Drafts, bind_sources, draft, is_reserved, reserve_set_aside, set_aside_folder,
    set_aside_stamp,
};
use super::test_support::{Disk, app};
use super::wire::{SyncDeleteRoutes, SyncDeleteVia};

/// One entry of a test tree: a file `(name, size, mtime)` or a folder with children.
enum Spec {
    File(&'static str, u64, u64),
    Dir(&'static str, Vec<Spec>),
}

fn file_spec(name: &'static str, size: u64, mtime: u64) -> Spec {
    Spec::File(name, size, mtime)
}

fn dir_spec(name: &'static str, children: Vec<Spec>) -> Spec {
    Spec::Dir(name, children)
}

fn tree(children: Vec<Spec>) -> SyncTree {
    let mut builder = SyncTreeBuilder::new();
    add(&mut builder, NodeId::ROOT, children);
    builder.build()
}

fn add(builder: &mut SyncTreeBuilder, parent: NodeId, children: Vec<Spec>) {
    let nodes: Vec<SyncNode> = children
        .iter()
        .map(|spec| match spec {
            Spec::File(name, size, mtime) => SyncNode {
                name: (*name).to_string(),
                kind: NodeKind::File,
                size: Some(*size),
                mtime: Some(*mtime),
            },
            Spec::Dir(name, _) => SyncNode {
                name: (*name).to_string(),
                kind: NodeKind::Dir,
                size: None,
                mtime: None,
            },
        })
        .collect();
    let ids: Vec<NodeId> = builder.add_children(parent, nodes).expect("listed once").collect();
    for (id, spec) in ids.into_iter().zip(children) {
        if let Spec::Dir(_, grandchildren) = spec {
            add(builder, id, grandchildren);
        }
    }
}

struct Planned {
    left: SyncTree,
    right: SyncTree,
    pairs: SyncPairs,
    mode: SyncMode,
}

fn planned(left: Vec<Spec>, right: Vec<Spec>, mode: SyncMode) -> Planned {
    let (left, right) = (tree(left), tree(right));
    let options = CompareOptions {
        include_hidden: true,
        ..CompareOptions::default()
    };
    let mut pairs = classify(&left, &right, &options);
    plan(&mut pairs, mode);
    reserve_set_aside(&mut pairs, &left, &right);
    Planned {
        left,
        right,
        pairs,
        mode,
    }
}

impl Planned {
    fn row(&self, path: &str) -> ItemId {
        self.pairs
            .iter()
            .map(|(id, _)| id)
            .find(|&id| self.path(id) == path)
            .unwrap_or_else(|| panic!("no row at {path}"))
    }

    fn path(&self, id: ItemId) -> String {
        let mut names = Vec::new();
        let mut next = Some(id);
        while let Some(at) = next {
            let row = self.pairs.get(at);
            let node = row
                .left
                .map(|n| self.left.node(n))
                .or_else(|| row.right.map(|n| self.right.node(n)))
                .expect("a side");
            names.push(node.name.clone());
            next = row.parent;
        }
        names.reverse();
        names.join("/")
    }

    fn drafts(&self) -> Drafts {
        draft(&self.pairs, &self.left, &self.right, self.mode)
    }
}

fn copies(drafts: &Drafts) -> Vec<(&str, bool)> {
    drafts
        .copies
        .iter()
        .map(|c| (c.rel_path.as_str(), c.overwrite))
        .collect()
}

fn deletes(drafts: &Drafts) -> Vec<&str> {
    drafts.deletes.iter().map(|d| d.rel_path.as_str()).collect()
}

#[test]
fn a_folder_the_target_lacks_copies_as_one_step() {
    let p = planned(
        vec![dir_spec(
            "photos",
            vec![
                file_spec("a.jpg", 1, 10),
                dir_spec("raw", vec![file_spec("b.raw", 2, 10)]),
            ],
        )],
        vec![],
        SyncMode::UpdateRight,
    );
    let drafts = p.drafts();
    assert_eq!(copies(&drafts), [("photos", false)]);
    assert_eq!(drafts.copies[0].target, TargetExpectation::Absent);
    assert_eq!(drafts.copies[0].seen.kind, NodeKind::Dir);
}

/// The run adds these up before its first delete to see whether everything fits, and a folder's own
/// row has no size.
#[test]
fn a_folder_copied_as_one_step_counts_what_is_in_it() {
    let new = || {
        dir_spec(
            "new",
            vec![
                file_spec("a", 5, 1),
                dir_spec("deep", vec![file_spec("b", 7, 1), dir_spec("empty", vec![])]),
            ],
        )
    };
    for (right, what) in [
        (vec![], "a new folder"),
        (vec![file_spec("new", 3, 1)], "one for a file"),
    ] {
        let drafts = planned(vec![new()], right, SyncMode::MirrorRight).drafts();
        assert_eq!(copies(&drafts), [("new", false)], "{what}");
        assert_eq!(drafts.copies[0].size_hint, Some(12), "{what}");
    }
}

#[test]
fn a_skipped_child_breaks_a_folder_into_its_rows() {
    let mut p = planned(
        vec![dir_spec(
            "photos",
            vec![
                file_spec("a.jpg", 1, 10),
                file_spec("b.jpg", 2, 10),
                dir_spec("empty", vec![]),
            ],
        )],
        vec![],
        SyncMode::UpdateRight,
    );
    let b = p.row("photos/b.jpg");
    set_action(&mut p.pairs, SyncMode::UpdateRight, b, PlanAction::Skip).expect("a skip");
    assert_eq!(copies(&p.drafts()), [("photos/a.jpg", false), ("photos/empty", false)]);
}

#[test]
fn a_copy_onto_a_file_overwrites_against_the_walked_target() {
    let p = planned(
        vec![dir_spec("docs", vec![file_spec("a.txt", 5, 2_000)])],
        vec![dir_spec("docs", vec![file_spec("a.txt", 3, 1_000)])],
        SyncMode::UpdateRight,
    );
    let drafts = p.drafts();
    assert_eq!(copies(&drafts), [("docs/a.txt", true)]);
    assert_eq!(
        drafts.copies[0].target,
        TargetExpectation::File {
            size: Some(3),
            modified: Some(1_000)
        }
    );
    assert_eq!(drafts.copies[0].size_hint, Some(5));
}

// Regression: a copy once landed under the SOURCE's spelling of every name, so
// `Photos/new.jpg` against a right side holding `photos/` made a second `Photos/`
// on a case-sensitive target (SFTP, Samba), and the next mirror deleted the first.
#[test]
fn a_copy_lands_under_the_names_the_target_already_has() {
    let p = planned(
        vec![dir_spec(
            "Photos",
            vec![file_spec("new.jpg", 1, 10), file_spec("Old.JPG", 2, 20)],
        )],
        vec![dir_spec("photos", vec![file_spec("old.jpg", 1, 10)])],
        SyncMode::UpdateRight,
    );
    let drafts = p.drafts();
    let mut landings: Vec<(&str, &str)> = drafts
        .copies
        .iter()
        .map(|c| (c.rel_path.as_str(), c.landing_rel_path.as_str()))
        .collect();
    landings.sort_unstable();
    assert_eq!(
        landings,
        [
            ("Photos/Old.JPG", "photos/old.jpg"),
            ("Photos/new.jpg", "photos/new.jpg")
        ]
    );
}

#[test]
fn a_copy_into_a_folder_the_target_lacks_keeps_the_source_names() {
    let p = planned(
        vec![dir_spec("Docs", vec![dir_spec("Raw", vec![file_spec("a.txt", 1, 10)])])],
        vec![dir_spec("docs", vec![])],
        SyncMode::UpdateRight,
    );
    let drafts = p.drafts();
    assert_eq!(drafts.copies.len(), 1);
    assert_eq!(drafts.copies[0].rel_path, "Docs/Raw");
    assert_eq!(drafts.copies[0].landing_rel_path, "docs/Raw");
}

// Regression: only a `.cmdr-sync` at a root was reserved, so syncing the folder
// ABOVE a synced one let a mirror delete the old set-aside folders for good.
#[test]
fn a_set_aside_folder_below_the_roots_is_never_acted_on_either() {
    let p = planned(
        vec![dir_spec("backup", vec![file_spec("a.txt", 1, 10)])],
        vec![dir_spec(
            "backup",
            vec![
                file_spec("a.txt", 1, 10),
                dir_spec(
                    ".cmdr-sync",
                    vec![dir_spec("2026-12-01 10-00-00", vec![file_spec("old.txt", 1, 5)])],
                ),
            ],
        )],
        SyncMode::MirrorRight,
    );
    let drafts = p.drafts();
    assert!(deletes(&drafts).is_empty(), "{:?}", deletes(&drafts));
    assert!(is_reserved(
        &p.pairs,
        &p.left,
        &p.right,
        p.row("backup/.cmdr-sync/2026-12-01 10-00-00/old.txt")
    ));
}

#[test]
fn a_mirror_deletes_each_file_and_a_folder_only_as_itself() {
    let p = planned(
        vec![file_spec("keep.txt", 1, 1)],
        vec![
            file_spec("keep.txt", 1, 1),
            file_spec("stale.txt", 4, 1),
            dir_spec("old", vec![file_spec("x", 1, 1)]),
        ],
        SyncMode::MirrorRight,
    );
    let drafts = p.drafts();
    // Never one recursive delete: the folder's file goes on its own, and the
    // folder (removed only once empty) is a step of its own.
    assert_eq!(deletes(&drafts), ["stale.txt", "old", "old/x"]);
    assert_eq!(drafts.deletes[1].target, TargetExpectation::Directory);
    assert!(
        drafts
            .deletes
            .iter()
            .all(|d| d.side == cmdr_sync::model::SyncSide::Right && d.replacement.is_none())
    );
}

#[test]
fn a_type_replacement_is_one_unit_of_removals_and_copies() {
    let p = planned(
        vec![file_spec("report", 1, 1)],
        vec![dir_spec("report", vec![file_spec("r1", 1, 1)])],
        SyncMode::MirrorRight,
    );
    let drafts = p.drafts();
    assert_eq!(copies(&drafts), [("report", false)]);
    let copy = &drafts.copies[0];
    assert_eq!(copy.target, TargetExpectation::Absent);
    assert_eq!(copy.replacement.as_deref(), Some("report"));
    assert_eq!(deletes(&drafts), ["report", "report/r1"]);
    assert_eq!(drafts.deletes[0].target, TargetExpectation::Directory);
    assert!(
        drafts
            .deletes
            .iter()
            .all(|d| d.replacement.as_deref() == Some("report"))
    );
}

#[test]
fn a_folder_onto_a_file_removes_the_file_and_lands_its_rows_in_its_place() {
    let mut p = planned(
        vec![dir_spec("d", vec![file_spec("a", 1, 1), file_spec("b", 1, 1)])],
        vec![file_spec("d", 1, 1)],
        SyncMode::MirrorRight,
    );
    let b = p.row("d/b");
    set_action(&mut p.pairs, SyncMode::MirrorRight, b, PlanAction::Skip).expect("a skip");
    let drafts = p.drafts();
    assert_eq!(deletes(&drafts), ["d"]);
    assert_eq!(copies(&drafts), [("d/a", false)]);
    assert_eq!(drafts.copies[0].replacement.as_deref(), Some("d"));
    assert_eq!(drafts.deletes[0].replacement.as_deref(), Some("d"));

    // Deleting the file side by hand keeps the copies beneath it, in one unit.
    let d_row = p.row("d");
    set_action(&mut p.pairs, SyncMode::MirrorRight, d_row, PlanAction::DeleteRight).expect("a delete");
    let drafts = p.drafts();
    assert_eq!(deletes(&drafts), ["d"]);
    assert_eq!(copies(&drafts), [("d/a", false)]);
    assert!(drafts.copies.iter().all(|c| c.replacement.as_deref() == Some("d")));
}

#[test]
fn a_plain_delete_of_a_conflict_carries_no_unit() {
    let mut p = planned(
        vec![file_spec("x", 1, 1)],
        vec![dir_spec("x", vec![file_spec("r1", 1, 1)])],
        SyncMode::MirrorRight,
    );
    let x = p.row("x");
    set_action(&mut p.pairs, SyncMode::MirrorRight, x, PlanAction::DeleteRight).expect("a delete");
    let drafts = p.drafts();
    assert!(drafts.copies.is_empty());
    assert_eq!(deletes(&drafts), ["x", "x/r1"]);
    assert!(drafts.deletes.iter().all(|d| d.replacement.is_none()));
}

#[test]
fn a_default_action_the_mode_never_takes_emits_no_step() {
    let mut p = planned(
        vec![file_spec("a", 1, 9)],
        vec![file_spec("a", 1, 1), file_spec("gone", 1, 1)],
        SyncMode::UpdateRight,
    );
    // A planner bug: update's own plan deleting, and writing the left.
    for (path, action) in [("gone", PlanAction::DeleteRight), ("a", PlanAction::CopyToLeft)] {
        let row = p.row(path);
        let row = p.pairs.get_mut(row);
        row.default_action = action;
        row.action = action;
    }
    let drafts = p.drafts();
    assert_eq!(drafts.outside_mode, 2);
    assert!(drafts.deletes.is_empty() && drafts.copies.is_empty());
}

#[test]
fn a_person_s_change_past_the_mode_s_promise_emits_its_step() {
    let mut p = planned(
        vec![file_spec("a", 1, 9)],
        vec![file_spec("a", 1, 1), file_spec("gone", 1, 1)],
        SyncMode::UpdateRight,
    );
    let gone = p.row("gone");
    set_action(&mut p.pairs, SyncMode::UpdateRight, gone, PlanAction::DeleteRight).expect("a person's delete");
    let drafts = p.drafts();
    assert_eq!(drafts.outside_mode, 0);
    assert_eq!(deletes(&drafts), ["gone"]);
}

#[test]
fn a_file_onto_a_folder_kept_in_part_is_held_back() {
    let mut p = planned(
        vec![file_spec("report", 1, 1)],
        vec![dir_spec("report", vec![file_spec("r1", 1, 1), file_spec("r2", 1, 1)])],
        SyncMode::MirrorRight,
    );
    let r2 = p.row("report/r2");
    set_action(&mut p.pairs, SyncMode::MirrorRight, r2, PlanAction::Skip).expect("a skip");
    let drafts = p.drafts();
    assert!(drafts.copies.is_empty());
    assert!(
        drafts.deletes.is_empty(),
        "a replacement that can't complete removes nothing: {:?}",
        deletes(&drafts)
    );
    assert_eq!(drafts.held_back, 1);
}

#[test]
fn the_set_aside_folder_is_never_acted_on() {
    let p = planned(
        vec![file_spec("a", 1, 1)],
        vec![dir_spec(
            ".cmdr-sync",
            vec![dir_spec("deleted", vec![file_spec("old", 1, 1)])],
        )],
        SyncMode::MirrorRight,
    );
    let reserved = p.row(".cmdr-sync/deleted/old");
    assert!(is_reserved(&p.pairs, &p.left, &p.right, reserved));
    assert_eq!(p.pairs.get(reserved).action, PlanAction::Nothing);
    let drafts = p.drafts();
    assert!(drafts.deletes.is_empty());
    assert_eq!(copies(&drafts), [("a", false)]);
}

#[test]
fn a_both_ways_plan_copies_each_way() {
    let p = planned(
        vec![file_spec("left-only", 1, 1), file_spec("newer-left", 1, 200)],
        vec![file_spec("right-only", 1, 1), file_spec("newer-left", 1, 100)],
        SyncMode::BothWays,
    );
    let drafts = p.drafts();
    let froms: Vec<(&str, cmdr_sync::model::SyncSide)> =
        drafts.copies.iter().map(|c| (c.rel_path.as_str(), c.from)).collect();
    assert_eq!(
        froms,
        [
            ("left-only", cmdr_sync::model::SyncSide::Left),
            ("newer-left", cmdr_sync::model::SyncSide::Left),
            ("right-only", cmdr_sync::model::SyncSide::Right)
        ]
    );
}

#[test]
fn the_set_aside_folder_is_dated_and_filesystem_safe() {
    let at: jiff::Timestamp = "2026-12-05T14:30:07Z".parse().expect("an instant");
    let stamp = set_aside_stamp(at, jiff::tz::Offset::constant(1));
    assert_eq!(stamp, "2026-12-05 153007");
    assert_eq!(set_aside_folder(&stamp), ".cmdr-sync/deleted/2026-12-05 153007");
}

fn side_on(disk: &Disk, root: &str) -> Side {
    Side {
        volume_id: disk.id.clone(),
        root: app(root),
        volume: disk.volume.clone(),
        route: None,
    }
}

#[tokio::test]
async fn deletes_take_each_side_s_route_and_remote_sources_bind_to_the_walked_node() {
    let (left, right) = (Disk::new("steps-left"), Disk::new("steps-right"));
    let drafts = Drafts {
        copies: vec![CopyDraft {
            from: cmdr_sync::model::SyncSide::Left,
            rel_path: "docs/a.txt".to_string(),
            landing_rel_path: "docs/a.txt".to_string(),
            overwrite: false,
            seen: super::steps::Seen {
                kind: NodeKind::File,
                size: Some(5),
                mtime: Some(1_000),
            },
            target: TargetExpectation::Absent,
            size_hint: Some(5),
            replacement: None,
        }],
        deletes: vec![
            DeleteDraft {
                side: cmdr_sync::model::SyncSide::Right,
                rel_path: "old.txt".to_string(),
                target: TargetExpectation::File {
                    size: Some(1),
                    modified: Some(1),
                },
                size_hint: Some(1),
                replacement: None,
            },
            DeleteDraft {
                side: cmdr_sync::model::SyncSide::Left,
                rel_path: "gone.txt".to_string(),
                target: TargetExpectation::File {
                    size: Some(1),
                    modified: Some(1),
                },
                size_hint: Some(1),
                replacement: None,
            },
        ],
        held_back: 0,
        outside_mode: 0,
    };
    let routes = SyncDeleteRoutes {
        left: SyncDeleteVia::Permanent,
        right: SyncDeleteVia::KeepInDatedFolder,
    };
    #[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
    let runtime = tokio::runtime::Handle::current();
    let (steps, left_out) = bind_sources(
        drafts,
        &side_on(&left, "/L"),
        &side_on(&right, "/R"),
        routes,
        ".cmdr-sync/deleted/2026-12-05 153007",
        &runtime,
        &CancellationToken::new(),
    )
    .await
    .expect("not cancelled");
    assert_eq!(left_out, 0);
    let hows: Vec<(&str, &SyncDeleteHow)> = steps
        .iter()
        .filter_map(|s| match s {
            SyncStep::Delete { rel_path, how, .. } => Some((rel_path.as_str(), how)),
            SyncStep::Copy { .. } => None,
        })
        .collect();
    assert_eq!(
        hows,
        [
            (
                "old.txt",
                &SyncDeleteHow::MoveAside {
                    folder_rel_path: ".cmdr-sync/deleted/2026-12-05 153007".to_string()
                }
            ),
            ("gone.txt", &SyncDeleteHow::Permanent),
        ]
    );
    let copy = steps
        .iter()
        .find_map(|s| match s {
            SyncStep::Copy { from, source, .. } => Some((from, source)),
            SyncStep::Delete { .. } => None,
        })
        .expect("the copy");
    assert_eq!(*copy.0, EngineSide::Left);
    assert_eq!(
        copy.1,
        &SourceFingerprint::Remote {
            normalized_path: cmdr_fs::name_fold::normalize_for_comparison("/L/docs/a.txt"),
            content: RemoteContent::File {
                size: Some(5),
                modified: Some(1_000)
            },
        }
    );
}

#[tokio::test]
async fn a_cancel_before_the_source_check_binds_nothing() {
    let dir = crate::test_support::TestDir::new("sync-steps-cancel");
    let volume = cmdr_local::LocalVolume::local_folder(
        "Disk",
        dir.to_str().expect("utf-8"),
        cmdr_fs::volume::host::VolumeHost::detached(),
    );
    let local = Side {
        volume_id: "sync-steps-local".to_string(),
        root: crate::test_support::native_app_path(&dir),
        volume: std::sync::Arc::new(volume),
        route: None,
    };
    let drafts = Drafts {
        copies: vec![CopyDraft {
            from: cmdr_sync::model::SyncSide::Left,
            rel_path: "a".to_string(),
            landing_rel_path: "a".to_string(),
            overwrite: false,
            seen: super::steps::Seen {
                kind: NodeKind::File,
                size: Some(1),
                mtime: None,
            },
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: None,
        }],
        ..Drafts::default()
    };
    let cancel = CancellationToken::new();
    cancel.cancel();
    #[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
    let runtime = tokio::runtime::Handle::current();
    let routes = SyncDeleteRoutes {
        left: SyncDeleteVia::Permanent,
        right: SyncDeleteVia::Permanent,
    };
    let bound = bind_sources(drafts, &local, &local.clone(), routes, "x", &runtime, &cancel).await;
    assert!(bound.is_none());
}

/// One source of a replacement changed since the comparison: the whole replacement is left out,
/// and so is the removal of the entry it would have replaced. Everything else runs.
#[tokio::test]
async fn a_replacement_with_a_changed_source_keeps_the_old_entry() {
    let dir = crate::test_support::TestDir::new("sync-steps-changed-source");
    for name in ["d/same", "d/changed", "beside"] {
        let file = dir.join(name);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("mkdir");
        std::fs::write(file, b"now").expect("a source");
    }
    let volume = cmdr_local::LocalVolume::local_folder(
        "Disk",
        dir.to_str().expect("utf-8"),
        cmdr_fs::volume::host::VolumeHost::detached(),
    );
    let local = Side {
        volume_id: "sync-steps-local".to_string(),
        root: crate::test_support::native_app_path(&dir),
        volume: std::sync::Arc::new(volume),
        route: None,
    };
    let copy = |rel_path: &str, size: u64, replacement: Option<&str>| CopyDraft {
        from: cmdr_sync::model::SyncSide::Left,
        rel_path: rel_path.to_string(),
        landing_rel_path: rel_path.to_string(),
        overwrite: false,
        seen: super::steps::Seen {
            kind: NodeKind::File,
            size: Some(size),
            mtime: None,
        },
        target: TargetExpectation::Absent,
        size_hint: None,
        replacement: replacement.map(str::to_string),
    };
    let drafts = Drafts {
        // The comparison saw another size for one of the two.
        copies: vec![
            copy("d/same", 3, Some("d")),
            copy("d/changed", 9, Some("d")),
            copy("beside", 3, None),
        ],
        deletes: vec![DeleteDraft {
            side: cmdr_sync::model::SyncSide::Right,
            rel_path: "d".to_string(),
            target: TargetExpectation::File {
                size: Some(1),
                modified: None,
            },
            size_hint: None,
            replacement: Some("d".to_string()),
        }],
        ..Drafts::default()
    };
    let routes = SyncDeleteRoutes {
        left: SyncDeleteVia::Permanent,
        right: SyncDeleteVia::Permanent,
    };
    #[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
    let runtime = tokio::runtime::Handle::current();
    let cancel = CancellationToken::new();

    let bound = bind_sources(drafts, &local, &local.clone(), routes, "x", &runtime, &cancel).await;

    let (steps, left_out) = bound.expect("not cancelled");
    let kept: Vec<&str> = steps.iter().map(SyncStep::rel_path).collect();
    assert_eq!(kept, ["beside"]);
    assert_eq!(left_out, 2);
}

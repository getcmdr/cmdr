//! A session's life on in-memory volumes: open, the grid, actions and refusals,
//! options that re-plan, re-classify, or re-walk, the content pass, the review and
//! its guards, cancel, close, and the cap.

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::volume::InMemoryVolume;
use cmdr_sync::guards::{GuardRefusal, SyncWarning};
use cmdr_sync::model::{CompareBy, PlanAction, SyncMode, SyncSide, Verdict};
use cmdr_sync::plan::{ActionRefusal, ModeDeviation};
use cmdr_sync::view::SyncShowFilters;

use super::error::SyncError;
use super::session::{StartConsent, SyncSessions, resolve_side, resolve_sides};
use super::test_support::{Disk, Heard, generation, opened, options, store};
use super::wire::{SyncDeleteVia, SyncEvent};
use crate::settings::{NoTrashTarget, SyncSettings};
use crate::test_support::wait_until_async;

/// left: /L/{docs/a.txt (newer), same.txt, only-left.txt}; right: /R/{docs/a.txt, same.txt, only-right.txt}
async fn pair() -> (Disk, Disk) {
    let (left, right) = (Disk::new("left"), Disk::new("right"));
    left.file("/L/docs/a.txt", b"new!", 2_000).await;
    left.file("/L/same.txt", b"same", 100).await;
    left.file("/L/only-left.txt", b"l", 100).await;
    right.file("/R/docs/a.txt", b"old", 1_000).await;
    right.file("/R/same.txt", b"same", 100).await;
    right.file("/R/only-right.txt", b"r", 100).await;
    (left, right)
}

fn names(sessions: &SyncSessions, id: &str) -> Vec<String> {
    sessions
        .rows(id, 0, 100)
        .expect("rows")
        .rows
        .into_iter()
        .map(|r| r.name)
        .collect()
}

#[tokio::test]
async fn an_open_session_answers_its_grid_and_review() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::UpdateRight,
        options(),
    )
    .await;
    let ready = ready.expect("the walk lands");

    assert_eq!(ready.total_rows, 5);
    assert_eq!(
        (
            ready.counts.left_to_right,
            ready.counts.equal,
            ready.counts.right_to_left
        ),
        (2, 1, 1)
    );
    assert_eq!(ready.review.summary.copies_to_right.files, 1);
    assert_eq!(ready.review.summary.overwrites.files, 1);
    assert!(ready.review.guards.refusals.is_empty());

    let page = sessions.rows(&id, 1, 2).expect("a window");
    assert_eq!(page.total_rows, 5);
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.rows[0].name, "a.txt");
    assert_eq!(page.rows[0].verdict, Verdict::LeftNewer);
    assert_eq!(page.rows[0].action, PlanAction::CopyToRight);
}

#[tokio::test]
async fn filters_and_folders_change_what_shows() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::UpdateRight,
        options(),
    )
    .await;
    ready.expect("ready");

    let only_right = SyncShowFilters {
        left_to_right: false,
        equal: false,
        differs: false,
        ..SyncShowFilters::default()
    };
    let changed = sessions.set_filters(&id, only_right).expect("filters");
    assert_eq!(changed.total_rows, 1);
    assert_eq!(names(&sessions, &id), ["only-right.txt"]);

    sessions.set_filters(&id, SyncShowFilters::default()).expect("filters");
    let docs = sessions.rows(&id, 0, 1).expect("rows").rows[0].item_id;
    let closed = sessions
        .set_expanded(&id, generation(&sessions, &id), docs, false)
        .expect("closes");
    assert_eq!(closed.total_rows, 4);
    assert!(matches!(
        sessions.set_expanded(&id, generation(&sessions, &id), 999, true),
        Err(SyncError::UnknownItem)
    ));
}

#[tokio::test]
async fn an_action_change_answers_its_rows_and_a_refusal_is_typed() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::UpdateRight,
        options(),
    )
    .await;
    ready.expect("ready");
    let rows = sessions.rows(&id, 0, 10).expect("rows").rows;
    let docs = rows[0].item_id;
    let only_right = rows.iter().find(|r| r.name == "only-right.txt").expect("a row").item_id;

    let changed = sessions
        .set_action(&id, generation(&sessions, &id), docs, Some(PlanAction::Skip))
        .expect("a skip");
    assert_eq!((changed.changed.from, changed.changed.to), (0, 2));
    let a = &sessions.rows(&id, 1, 1).expect("rows").rows[0];
    assert!(a.user_changed && a.action == PlanAction::Skip);

    sessions
        .set_action(&id, generation(&sessions, &id), docs, None)
        .expect("a reset");
    assert!(!sessions.rows(&id, 1, 1).expect("rows").rows[0].user_changed);

    // The left has no entry there to delete: the row's own rule.
    let refused = sessions.set_action(
        &id,
        generation(&sessions, &id),
        only_right,
        Some(PlanAction::DeleteLeft),
    );
    assert!(matches!(
        refused,
        Err(SyncError::ActionRefused {
            refusal: ActionRefusal::NoEntry { side: SyncSide::Left }
        })
    ));
}

#[tokio::test]
async fn a_mode_change_re_plans_and_an_option_change_re_classifies() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::CompareOnly,
        options(),
    )
    .await;
    assert_eq!(ready.expect("ready").review.summary.copies_to_right.files, 0);

    let mirrored = sessions
        .set_options(&id, SyncMode::MirrorRight, options(), SyncSettings::default())
        .await
        .expect("re-planned");
    assert_eq!(mirrored.review.summary.permanent_right.files, 1, "only-right.txt goes");

    let by_size = cmdr_sync::model::CompareOptions {
        by: CompareBy::SizeOnly,
        ..options()
    };
    let resized = sessions
        .set_options(&id, SyncMode::MirrorRight, by_size, SyncSettings::default())
        .await
        .expect("re-classified");
    // a.txt is 4 bytes against 3: differs, no newer side.
    assert_eq!(resized.counts.differs, 1);
    assert_eq!(resized.counts.left_to_right, 1);
}

#[tokio::test]
async fn showing_hidden_files_re_walks() {
    let (left, right) = pair().await;
    left.file("/L/.secret", b"s", 100).await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::UpdateRight,
        options(),
    )
    .await;
    assert_eq!(ready.expect("ready").counts.singles, 2);
    let hidden = cmdr_sync::model::CompareOptions {
        include_hidden: true,
        ..options()
    };
    let rewalked = sessions
        .set_options(&id, SyncMode::UpdateRight, hidden, SyncSettings::default())
        .await
        .expect("re-walked");
    assert_eq!(rewalked.counts.singles, 3);
    assert!(names(&sessions, &id).contains(&".secret".to_string()));
}

#[tokio::test]
async fn compare_by_content_settles_the_pending_pairs() {
    let (left, right) = (Disk::new("content-left"), Disk::new("content-right"));
    left.file("/L/same.bin", b"abcd", 1).await;
    right.file("/R/same.bin", b"abcd", 9_999).await;
    left.file("/L/odd.bin", b"abcd", 1).await;
    right.file("/R/odd.bin", b"abzd", 1).await;
    let sessions = store();
    let by_content = cmdr_sync::model::CompareOptions {
        by: CompareBy::Content,
        ..options()
    };
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::CompareOnly,
        by_content,
    )
    .await;
    assert_eq!(ready.expect("ready").counts.content_pending, 2);

    let settled = sessions
        .compare_contents(&id, SyncSettings::default())
        .await
        .expect("compared");
    assert_eq!(settled.counts.content_pending, 0);
    assert_eq!((settled.counts.equal, settled.counts.differs), (1, 1));
    let verdicts: Vec<(String, Verdict)> = sessions
        .rows(&id, 0, 10)
        .expect("rows")
        .rows
        .into_iter()
        .map(|r| (r.name, r.verdict))
        .collect();
    assert!(verdicts.contains(&("same.bin".to_string(), Verdict::Equal)));
    assert!(verdicts.contains(&("odd.bin".to_string(), Verdict::Differs)));
}

#[tokio::test]
async fn a_cancelled_content_pass_answers_cancelled_and_keeps_its_rows() {
    let left = Disk::of(
        "slow-left",
        InMemoryVolume::new("slow-left")
            .with_held_folders_only()
            .with_read_chunk_delay(Duration::from_millis(200)),
    );
    let right = Disk::new("slow-right");
    left.file("/L/big.bin", &[7u8; 64], 1).await;
    right.file("/R/big.bin", &[7u8; 64], 1).await;
    let sessions = Arc::new(store());
    let by_content = cmdr_sync::model::CompareOptions {
        by: CompareBy::Content,
        ..options()
    };
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::CompareOnly,
        by_content,
    )
    .await;
    ready.expect("ready");

    let canceller = {
        let sessions = Arc::clone(&sessions);
        let id = id.clone();
        tokio::spawn(async move {
            wait_until_async(Duration::from_secs(5), "the content pass to start", || {
                sessions.cancel(&id).unwrap_or(false)
            })
            .await;
        })
    };
    let answer = sessions.compare_contents(&id, SyncSettings::default()).await;
    canceller.await.expect("the canceller ran");
    assert!(matches!(answer, Err(SyncError::Cancelled)));
    assert_eq!(
        sessions.rows(&id, 0, 10).expect("the grid stays").rows[0].verdict,
        Verdict::ContentPending
    );
    // A later call isn't answered with the earlier Cancel.
    assert!(sessions.wait_ready(&id, SyncSettings::default()).await.is_ok());
}

#[tokio::test]
async fn a_missing_root_is_typed_per_side() {
    let (left, right) = pair().await;
    let sessions = store();
    let (_, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/nowhere"),
        SyncMode::UpdateRight,
        options(),
    )
    .await;
    assert!(
        matches!(
            ready,
            Err(SyncError::RootUnreadable {
                side: SyncSide::Right,
                ..
            })
        ),
        "{ready:?}"
    );
}

#[tokio::test]
async fn an_unknown_volume_is_refused_before_a_session_opens() {
    let missing = cmdr_sync::presets::SyncLocation {
        volume_id: test_volume_id("sync-test-no-such-volume"),
        path: "/x".to_string(),
    };
    assert!(matches!(
        resolve_side(&missing, SyncSide::Left).await,
        Err(SyncError::VolumeNotFound { side: SyncSide::Left })
    ));
}

#[tokio::test]
async fn a_mirror_from_an_empty_folder_is_refused_and_won_t_start() {
    let (left, right) = (Disk::new("empty-left"), Disk::new("full-right"));
    left.dir("/L").await;
    right.file("/R/precious.txt", b"p", 1).await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    let ready = ready.expect("ready");
    assert!(
        ready
            .review
            .guards
            .refusals
            .contains(&GuardRefusal::EmptySideWouldMirror { side: SyncSide::Left })
    );

    let events = Arc::new(cmdr_operations::testing::CollectorEventSink::new());
    let started = sessions
        .start(
            &id,
            SyncSettings::default(),
            crate::operations_host::app_engine(),
            events,
            500,
            StartConsent::default(),
        )
        .await;
    assert!(matches!(started, Err(SyncError::GuardRefused { .. })));
    assert!(right.has("/R/precious.txt").await);
}

#[tokio::test]
async fn the_review_follows_the_no_trash_setting() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    let permanent = ready.expect("ready").review;
    assert_eq!(permanent.deletes.right, SyncDeleteVia::Permanent);
    assert!(permanent.guards.warnings.contains(&SyncWarning::PermanentDeletes {
        side: SyncSide::Right,
        count: 1
    }));

    let keep = SyncSettings {
        no_trash_target: NoTrashTarget::KeepInDatedFolder,
        ..SyncSettings::default()
    };
    let kept = sessions.review(&id, keep).await.expect("a review");
    assert_eq!(kept.deletes.right, SyncDeleteVia::KeepInDatedFolder);
    assert!(kept.guards.warnings.is_empty(), "{:?}", kept.guards.warnings);
    assert_eq!(kept.summary.trash_right.files, 1);
}

#[tokio::test]
async fn the_removal_limit_comes_from_the_settings() {
    let (left, right) = pair().await;
    // Past a small side's ten items, which no percentage holds.
    for n in 0..8 {
        let same = format!("same{n}.txt");
        left.file(&format!("/L/{same}"), b"same", 100).await;
        right.file(&format!("/R/{same}"), b"same", 100).await;
    }
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");
    let strict = SyncSettings {
        max_removal_percent: 1,
        ..SyncSettings::default()
    };
    let review = sessions.review(&id, strict).await.expect("a review");
    assert!(matches!(
        review.guards.refusals.as_slice(),
        [GuardRefusal::TooManyRemovals {
            side: SyncSide::Right,
            limit_percent: 1,
            ..
        }]
    ));
}

#[tokio::test]
async fn the_walk_reports_each_side() {
    let (left, right) = pair().await;
    let sessions = store();
    let heard = Arc::new(Heard::default());
    let id = sessions.open(
        resolve_side(&left.at("/L"), SyncSide::Left).await.expect("left"),
        resolve_side(&right.at("/R"), SyncSide::Right).await.expect("right"),
        SyncMode::CompareOnly,
        options(),
        None,
        heard.emit(),
    );
    sessions.wait_ready(&id, SyncSettings::default()).await.expect("ready");
    let sides: Vec<(SyncSide, u64)> = heard
        .sync_events()
        .into_iter()
        .filter_map(|e| match e {
            SyncEvent::Walk(p) if p.session_id == id => Some((p.side, p.files)),
            _ => None,
        })
        .collect();
    assert!(sides.contains(&(SyncSide::Left, 3)), "{sides:?}");
    assert!(sides.contains(&(SyncSide::Right, 3)), "{sides:?}");
}

#[tokio::test]
async fn close_ends_a_session_and_the_oldest_makes_room() {
    let (left, right) = pair().await;
    #[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
    let sessions = SyncSessions::new(tokio::runtime::Handle::current(), 2);
    let (first, _) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::CompareOnly,
        options(),
    )
    .await;
    let (second, _) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::CompareOnly,
        options(),
    )
    .await;
    let (third, _) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::CompareOnly,
        options(),
    )
    .await;
    assert_eq!(sessions.len(), 2);
    assert!(matches!(sessions.rows(&first, 0, 1), Err(SyncError::SessionNotFound)));

    assert!(sessions.close(&second));
    assert!(!sessions.close(&second), "closing twice is a no-op");
    assert!(matches!(sessions.rows(&second, 0, 1), Err(SyncError::SessionNotFound)));
    sessions.close_all();
    assert_eq!(sessions.len(), 0);
    assert!(matches!(sessions.cancel(&third), Err(SyncError::SessionNotFound)));
}

#[tokio::test]
async fn row_ids_from_before_a_re_compare_are_refused_as_stale() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(&sessions, left.at("/L"), right.at("/R"), SyncMode::BothWays, options()).await;
    let ready = ready.expect("ready");
    let page = sessions.rows(&id, 0, 10).expect("rows");
    assert_eq!(page.generation, ready.generation);
    let docs = page.rows[0].item_id;

    // A new tolerance re-classifies: new rows, a new generation.
    let tolerant = cmdr_sync::model::CompareOptions {
        tolerance_secs: 5,
        ..options()
    };
    sessions
        .set_options(&id, SyncMode::BothWays, tolerant.clone(), SyncSettings::default())
        .await
        .expect("re-compared");
    assert!(matches!(
        sessions.set_action(&id, page.generation, docs, Some(PlanAction::Skip)),
        Err(SyncError::StaleRows)
    ));
    assert!(matches!(
        sessions.set_expanded(&id, page.generation, docs, false),
        Err(SyncError::StaleRows)
    ));
    // A mode change re-plans the rows: a new generation too.
    let before_mode = generation(&sessions, &id);
    sessions
        .set_options(&id, SyncMode::UpdateRight, tolerant, SyncSettings::default())
        .await
        .expect("re-planned");
    let fresh = sessions.rows(&id, 0, 10).expect("rows");
    assert_ne!(fresh.generation, before_mode);
    sessions
        .set_action(&id, fresh.generation, fresh.rows[0].item_id, Some(PlanAction::Skip))
        .expect("a fresh id is taken");
}

#[tokio::test]
async fn roots_where_one_holds_the_other_are_refused_at_open() {
    let disk = Disk::new("nested");
    disk.file("/L/inner/a", b"a", 1).await;
    disk.dir("/L2").await;
    for (l, r) in [("/L", "/L/inner"), ("/L/inner", "/L"), ("/L", "/l/INNER"), ("/L", "/L")] {
        assert!(
            matches!(
                resolve_sides(&disk.at(l), &disk.at(r)).await,
                Err(SyncError::RootsOverlap)
            ),
            "{l} and {r}"
        );
    }
    assert!(resolve_sides(&disk.at("/L"), &disk.at("/L2")).await.is_ok(), "siblings");
    let other = Disk::new("nested-other");
    other.dir("/L/inner").await;
    assert!(
        resolve_sides(&disk.at("/L"), &other.at("/L/inner")).await.is_ok(),
        "the same path on another volume"
    );
    // A phone's folder is `/DCIM` in its rows and `mtp://…/DCIM` from its root.
    let phone = InMemoryVolume::new("phone")
        .with_root("mtp://phone/1")
        .with_rows_from_slash();
    let phone = Disk::of("nested-phone", phone);
    phone.dir("/L/inner").await;
    phone.dir("/L2").await;
    for (l, r) in [
        ("/L", "mtp://phone/1/L/inner"),
        ("mtp://phone/1", "/L"),
        ("/L", "mtp://phone/1/L"),
    ] {
        assert!(
            matches!(
                resolve_sides(&phone.at(l), &phone.at(r)).await,
                Err(SyncError::RootsOverlap)
            ),
            "{l} and {r}"
        );
    }
    let siblings = resolve_sides(&phone.at("/L"), &phone.at("mtp://phone/1/L2")).await;
    assert!(siblings.is_ok(), "siblings on a phone");
}

#[tokio::test]
async fn a_start_after_the_delete_route_changed_answers_the_new_review_instead() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    let shown = ready.expect("ready").review;
    assert_eq!(shown.deletes.right, SyncDeleteVia::Permanent);
    // The setting for a side with no trash changed since the review was shown.
    let keep = SyncSettings {
        no_trash_target: NoTrashTarget::KeepInDatedFolder,
        max_removal_percent: 100,
    };
    let events: Arc<dyn cmdr_operations::OperationEventSink> =
        Arc::new(cmdr_operations::testing::CollectorEventSink::new());
    let start = || {
        sessions.start(
            &id,
            keep,
            crate::operations_host::app_engine(),
            Arc::clone(&events),
            100,
            StartConsent::default(),
        )
    };
    match start().await {
        Err(SyncError::ReviewChanged { review }) => {
            assert_eq!(review.deletes.right, SyncDeleteVia::KeepInDatedFolder);
        }
        other => panic!("expected the new review, got {other:?}"),
    }
    assert!(right.has("/R/only-right.txt").await, "nothing ran");
    // Shown now: the start goes ahead.
    start().await.expect("the run starts");
}

/// The row named `name` in the first window.
fn row_named(sessions: &SyncSessions, id: &str, name: &str) -> cmdr_sync::view::SyncRow {
    let rows = sessions.rows(id, 0, 100).expect("rows").rows;
    rows.into_iter().find(|r| r.name == name).expect("a row")
}

#[tokio::test]
async fn a_pick_past_the_mode_s_promise_keeps_the_mode_and_the_review_warns() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::UpdateRight,
        options(),
    )
    .await;
    let before = ready.expect("ready").generation;
    let only_right = row_named(&sessions, &id, "only-right.txt");
    assert_eq!(
        only_right.choices,
        [
            PlanAction::Nothing,
            PlanAction::CopyToLeft,
            PlanAction::DeleteRight,
            PlanAction::Skip
        ]
    );

    let changed = sessions
        .set_action(&id, before, only_right.item_id, Some(PlanAction::DeleteRight))
        .expect("a person's delete");
    assert_eq!(generation(&sessions, &id), before, "a pick never re-plans");
    assert_eq!((changed.changed.from, changed.changed.to), (4, 5), "the row alone");
    assert_eq!(
        row_named(&sessions, &id, "only-right.txt").action,
        PlanAction::DeleteRight
    );

    let review = sessions.review(&id, SyncSettings::default()).await.expect("a review");
    assert!(review.guards.refusals.is_empty(), "{:?}", review.guards.refusals);
    assert_eq!(
        review.guards.warnings.first(),
        Some(&SyncWarning::ModeDeviation(ModeDeviation {
            mode: SyncMode::UpdateRight,
            removes: 1,
            copies_to_left: 0,
            unmirrored: 0,
        }))
    );
}

#[tokio::test]
async fn compare_only_refuses_a_pick() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::CompareOnly,
        options(),
    )
    .await;
    let generation = ready.expect("ready").generation;
    let only_left = row_named(&sessions, &id, "only-left.txt");
    assert_eq!(only_left.choices, [PlanAction::Nothing]);
    assert!(matches!(
        sessions.set_action(&id, generation, only_left.item_id, Some(PlanAction::CopyToRight)),
        Err(SyncError::ActionRefused {
            refusal: ActionRefusal::CompareOnly
        })
    ));
}

#[tokio::test]
async fn a_mode_change_keeps_the_person_s_changes() {
    let (left, right) = pair().await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::UpdateRight,
        options(),
    )
    .await;
    let before = ready.expect("ready").generation;
    let a = row_named(&sessions, &id, "a.txt");
    sessions
        .set_action(&id, before, a.item_id, Some(PlanAction::Skip))
        .expect("a skip");

    let both = sessions
        .set_options(&id, SyncMode::BothWays, options(), SyncSettings::default())
        .await
        .expect("re-planned");
    assert_ne!(both.generation, before, "a re-plan bumps the generation");
    let a = row_named(&sessions, &id, "a.txt");
    assert!(a.user_changed && a.action == PlanAction::Skip, "kept: {a:?}");
    assert_eq!(
        row_named(&sessions, &id, "only-right.txt").action,
        PlanAction::CopyToLeft,
        "the new mode's plan for the rest"
    );
}

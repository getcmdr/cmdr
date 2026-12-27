//! The person's word for deletes past the limit: it lets one start of the plan it names
//! through, and nothing else. In-memory disks; what a refused start left is read off the disk.

use std::sync::Arc;
use std::time::Duration;

use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_sync::guards::GuardRefusal;
use cmdr_sync::model::{CompareBy, CompareOptions, NameFilter, PlanAction, SyncMode, SyncSide};
use cmdr_sync::view::SyncShowFilters;

use super::error::SyncError;
use super::session::{NamedKeys, Proposal, StartConsent, SyncSessions, resolve_side};
use super::test_support::{Disk, generation, opened, opened_as, options, store};
use super::wire::{SyncReview, SyncStartedAnswer};
use crate::ignore_poison::IgnorePoison;
use crate::settings::SyncSettings;
use crate::test_support::wait_until_async;

/// The extras the left lacks: with the shared files, past both the limit and a small side's ten items.
const EXTRAS: u64 = 12;

/// left: /L/{a.txt, b.txt}; right: the same two and `extra00`..`extra11`, which a mirror deletes.
async fn over_the_limit() -> (Disk, Disk) {
    let (left, right) = (Disk::new("accept-left"), Disk::new("accept-right"));
    for name in ["a.txt", "b.txt"] {
        left.file(&format!("/L/{name}"), b"same", 100).await;
        right.file(&format!("/R/{name}"), b"same", 100).await;
    }
    for n in 0..EXTRAS {
        right.file(&format!("/R/extra{n:02}"), b"x", 100).await;
    }
    (left, right)
}

async fn mirror(sessions: &SyncSessions, left: &Disk, right: &Disk) -> (String, SyncReview) {
    let (id, ready) = opened(
        sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    (id, ready.expect("ready").review)
}

fn accepting(review: &SyncReview) -> StartConsent {
    StartConsent {
        removals_of_plan: Some(review.plan_revision),
        ..StartConsent::default()
    }
}

async fn start(
    sessions: &SyncSessions,
    id: &str,
    settings: SyncSettings,
    consent: StartConsent,
) -> Result<SyncStartedAnswer, SyncError> {
    let events = Arc::new(CollectorEventSink::new());
    let started = sessions
        .start(
            id,
            settings,
            crate::operations_host::app_engine(),
            Arc::clone(&events) as Arc<dyn cmdr_operations::OperationEventSink>,
            100,
            consent,
        )
        .await;
    if started.is_ok() {
        wait_until_async(Duration::from_secs(20), "the run to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
    }
    started
}

async fn plainly(sessions: &SyncSessions, id: &str, consent: StartConsent) -> Result<SyncStartedAnswer, SyncError> {
    start(sessions, id, SyncSettings::default(), consent).await
}

async fn review(sessions: &SyncSessions, id: &str) -> SyncReview {
    sessions.review(id, SyncSettings::default()).await.expect("a review")
}

/// Whether both say the same to a person, whichever plan each is of.
fn reads_the_same(a: &SyncReview, b: &SyncReview) -> bool {
    let of_one_plan = |review: &SyncReview| SyncReview {
        plan_revision: 0,
        ..review.clone()
    };
    of_one_plan(a) == of_one_plan(b)
}

async fn extras_left(right: &Disk) -> usize {
    let mut left = 0;
    for n in 0..EXTRAS {
        left += usize::from(right.has(&format!("/R/extra{n:02}")).await);
    }
    left
}

fn pick(sessions: &SyncSessions, id: &str, name: &str, action: Option<PlanAction>) {
    let rows = sessions.rows(id, 0, 100).expect("rows").rows;
    let row = rows.iter().find(|row| row.name == name).expect("the row");
    sessions
        .set_action(id, generation(sessions, id), row.item_id, action)
        .expect("a pick");
}

fn assert_only_the_limit(refusals: &[GuardRefusal], removing: u64) {
    assert!(
        matches!(
            refusals,
            [GuardRefusal::TooManyRemovals { side: SyncSide::Right, removing: found, .. }] if *found == removing
        ),
        "{refusals:?}"
    );
}

#[tokio::test]
async fn without_the_person_s_word_a_plan_past_the_limit_never_starts() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let (id, shown) = mirror(&sessions, &left, &right).await;
    assert_only_the_limit(&shown.guards.refusals, EXTRAS);

    match plainly(&sessions, &id, StartConsent::default()).await {
        Err(SyncError::GuardRefused { refusals }) => assert_only_the_limit(&refusals, EXTRAS),
        other => panic!("expected the guards' refusal, got {other:?}"),
    }
    // Their word on the other question isn't this one.
    let links = StartConsent {
        hidden_links: true,
        ..StartConsent::default()
    };
    assert!(matches!(
        plainly(&sessions, &id, links).await,
        Err(SyncError::GuardRefused { .. })
    ));
    assert_eq!(extras_left(&right).await, 12);
}

#[tokio::test]
async fn the_person_s_word_for_the_plan_shown_lets_it_run() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let (id, shown) = mirror(&sessions, &left, &right).await;

    plainly(&sessions, &id, accepting(&shown))
        .await
        .expect("the run starts");
    assert_eq!(extras_left(&right).await, 0);
    assert!(right.has("/R/a.txt").await, "only what the plan deletes goes");
}

// The review reads the same (one delete fewer either way), and it's another file that goes.
#[tokio::test]
async fn accepting_one_plan_never_starts_another_with_the_same_counts() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let (id, _) = mirror(&sessions, &left, &right).await;
    pick(&sessions, &id, "extra01", Some(PlanAction::Skip));
    let accepted = review(&sessions, &id).await;

    pick(&sessions, &id, "extra01", None);
    pick(&sessions, &id, "extra02", Some(PlanAction::Skip));

    let new = match plainly(&sessions, &id, accepting(&accepted)).await {
        Err(SyncError::ReviewChanged { review }) => *review,
        other => panic!("expected the new review, got {other:?}"),
    };
    assert!(reads_the_same(&new, &accepted), "the case this is about: equal reviews");
    assert_ne!(new.plan_revision, accepted.plan_revision);
    assert_eq!(extras_left(&right).await, 12);

    // The new one is theirs to accept, and it's the plan that runs.
    plainly(&sessions, &id, accepting(&new)).await.expect("the run starts");
    assert!(right.has("/R/extra02").await && !right.has("/R/extra01").await);
}

#[tokio::test]
async fn a_raised_count_shows_the_new_review_and_needs_a_new_word() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let (id, _) = mirror(&sessions, &left, &right).await;
    pick(&sessions, &id, "extra01", Some(PlanAction::Skip));
    let accepted = review(&sessions, &id).await;
    assert_only_the_limit(&accepted.guards.refusals, 11);
    pick(&sessions, &id, "extra01", None);

    match plainly(&sessions, &id, accepting(&accepted)).await {
        Err(SyncError::ReviewChanged { review }) => assert_only_the_limit(&review.guards.refusals, 12),
        other => panic!("expected the new review, got {other:?}"),
    }
    // The session kept nothing: the old word is stale, and none is a refusal.
    assert!(matches!(
        plainly(&sessions, &id, accepting(&accepted)).await,
        Err(SyncError::ReviewChanged { .. })
    ));
    assert!(matches!(
        plainly(&sessions, &id, StartConsent::default()).await,
        Err(SyncError::GuardRefused { .. })
    ));
    assert_eq!(extras_left(&right).await, 12);
}

#[tokio::test]
async fn every_change_makes_another_plan_to_accept() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let (id, first) = mirror(&sessions, &left, &right).await;
    let settings = SyncSettings::default();
    let mut last = first.plan_revision;
    let mut moved = |what: &str, review: &SyncReview| {
        assert_ne!(review.plan_revision, last, "{what}");
        last = review.plan_revision;
    };

    pick(&sessions, &id, "extra01", Some(PlanAction::Skip));
    moved("a pick", &review(&sessions, &id).await);
    pick(&sessions, &id, "extra01", None);
    moved("a reset", &review(&sessions, &id).await);

    let set = |mode, options| sessions.set_options(&id, mode, options, settings);
    let ready = set(SyncMode::UpdateRight, options()).await.expect("a re-plan");
    moved("another mode", &ready.review);
    let ready = set(SyncMode::MirrorRight, options()).await.expect("a re-plan");
    moved("the mode back", &ready.review);
    let filtered = CompareOptions {
        filter: NameFilter {
            include: Vec::new(),
            exclude: vec!["*.tmp".to_owned()],
        },
        ..options()
    };
    let ready = set(SyncMode::MirrorRight, filtered).await.expect("a re-classify");
    moved("the name filter", &ready.review);
    let hidden = CompareOptions {
        include_hidden: true,
        ..options()
    };
    let ready = set(SyncMode::MirrorRight, hidden).await.expect("a re-walk");
    moved("a re-walk", &ready.review);
    let by_content = CompareOptions {
        by: CompareBy::Content,
        ..options()
    };
    let ready = set(SyncMode::MirrorRight, by_content).await.expect("a re-walk");
    moved("another way to compare", &ready.review);
    let ready = sessions
        .compare_contents(&id, settings)
        .await
        .expect("the content pass");
    moved("the content pass", &ready.review);

    let fewer = SyncShowFilters {
        equal: false,
        ..SyncShowFilters::default()
    };
    sessions.set_filters(&id, fewer).expect("filters");
    let settled = review(&sessions, &id).await;
    moved("the show filters", &settled);
    assert_eq!(
        review(&sessions, &id).await,
        settled,
        "reading the review again changes nothing"
    );

    assert!(matches!(
        plainly(&sessions, &id, accepting(&first)).await,
        Err(SyncError::ReviewChanged { .. })
    ));
    assert_eq!(extras_left(&right).await, 12);
}

#[tokio::test]
async fn a_word_given_in_another_session_names_no_plan_here() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let (_, elsewhere) = mirror(&sessions, &left, &right).await;
    let (id, here) = mirror(&sessions, &left, &right).await;
    assert!(reads_the_same(&here, &elsewhere));

    assert!(matches!(
        plainly(&sessions, &id, accepting(&elsewhere)).await,
        Err(SyncError::ReviewChanged { .. })
    ));
    assert_eq!(extras_left(&right).await, 12);
}

#[tokio::test]
async fn a_word_for_the_deletes_leaves_every_other_refusal() {
    let (left, right) = over_the_limit().await;
    left.dir("/empty").await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/empty"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    let shown = ready.expect("ready").review;
    assert!(
        matches!(
            shown.guards.refusals.as_slice(),
            [
                GuardRefusal::EmptySideWouldMirror { .. },
                GuardRefusal::TooManyRemovals { .. }
            ]
        ),
        "{:?}",
        shown.guards.refusals
    );

    match plainly(&sessions, &id, accepting(&shown)).await {
        Err(SyncError::GuardRefused { refusals }) => assert_eq!(refusals, shown.guards.refusals),
        other => panic!("expected the guards' refusal, got {other:?}"),
    }
    assert_eq!(extras_left(&right).await, 12);
}

// The limit is part of what they read: a stricter one since is a new review.
#[tokio::test]
async fn a_setting_changed_since_needs_a_new_word() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let (id, shown) = mirror(&sessions, &left, &right).await;
    let stricter = SyncSettings {
        max_removal_percent: 10,
        ..SyncSettings::default()
    };
    assert!(matches!(
        start(&sessions, &id, stricter, accepting(&shown)).await,
        Err(SyncError::ReviewChanged { .. })
    ));
    assert_eq!(extras_left(&right).await, 12);
}

// Inside the limit nobody asks, so the review is all the person has: a plan that reads the same and
// takes another file is one they never saw.
#[tokio::test]
async fn a_plan_that_only_reads_like_the_reviewed_one_never_starts() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let (id, _) = mirror(&sessions, &left, &right).await;
    for n in 0..9 {
        pick(&sessions, &id, &format!("extra{n:02}"), Some(PlanAction::Skip));
    }
    let shown = review(&sessions, &id).await;
    assert!(shown.guards.refusals.is_empty(), "{:?}", shown.guards.refusals);
    pick(&sessions, &id, "extra00", None);
    pick(&sessions, &id, "extra11", Some(PlanAction::Skip));

    match plainly(&sessions, &id, StartConsent::default()).await {
        Err(SyncError::ReviewChanged { review }) => assert!(reads_the_same(&review, &shown)),
        other => panic!("expected the new review, got {other:?}"),
    }
    assert_eq!(extras_left(&right).await, 12);

    // Shown now, it's theirs to start.
    plainly(&sessions, &id, StartConsent::default())
        .await
        .expect("the run starts");
    assert!(right.has("/R/extra11").await && !right.has("/R/extra00").await);
}

// A start asks both drives first, and the plan can move meanwhile: a pick, a re-plan, a re-walk that
// lands. The guards then read the plan as it is, and what they read is what runs.
#[tokio::test]
async fn a_plan_that_moves_while_a_start_asks_the_drives_never_runs() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    for word in [true, false] {
        let (id, _) = mirror(&sessions, &left, &right).await;
        let skipped = if word { 1 } else { 9 };
        for n in 0..skipped {
            pick(&sessions, &id, &format!("extra{n:02}"), Some(PlanAction::Skip));
        }
        let shown = review(&sessions, &id).await;
        assert_eq!(shown.guards.refusals.is_empty(), !word);
        let consent = if word {
            accepting(&shown)
        } else {
            StartConsent::default()
        };

        let mut starting = std::pin::pin!(plainly(&sessions, &id, consent));
        assert!(
            futures_util::poll!(starting.as_mut()).is_pending(),
            "the drives haven't answered yet"
        );
        pick(&sessions, &id, "extra00", None);
        pick(&sessions, &id, "extra11", Some(PlanAction::Skip));

        assert!(
            matches!(starting.await, Err(SyncError::ReviewChanged { .. })),
            "with a word: {word}"
        );
    }
    assert_eq!(extras_left(&right).await, 12);
}

// The word is for the count alone: a source with nothing but its own set-aside deletes is the empty one.
#[tokio::test]
async fn a_source_holding_only_its_set_aside_folder_never_empties_the_other_side() {
    let (left, right) = over_the_limit().await;
    left.file("/bare/.cmdr-sync/deleted/2026-12-01 100000/old.txt", b"o", 1)
        .await;
    let sessions = store();
    let hidden = CompareOptions {
        include_hidden: true,
        ..options()
    };
    let (id, ready) = opened(
        &sessions,
        left.at("/bare"),
        right.at("/R"),
        SyncMode::MirrorRight,
        hidden,
    )
    .await;
    let shown = ready.expect("ready").review;
    match plainly(&sessions, &id, accepting(&shown)).await {
        Err(SyncError::GuardRefused { refusals }) => assert!(
            refusals.contains(&GuardRefusal::EmptySideWouldMirror { side: SyncSide::Left }),
            "{refusals:?}"
        ),
        other => panic!("expected the guards' refusal, got {other:?}"),
    }
    assert_eq!(extras_left(&right).await, 12);
}

#[tokio::test]
async fn a_word_never_starts_a_run_from_a_drive_that_left() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let (id, shown) = mirror(&sessions, &left, &right).await;
    drop(left);
    assert!(matches!(
        plainly(&sessions, &id, accepting(&shown)).await,
        Err(SyncError::CouldntStart { .. })
    ));
    assert_eq!(extras_left(&right).await, 12);
}

// The folder holds 14 files; the filter leaves ten of them.
#[tokio::test]
async fn a_filter_never_makes_the_folder_a_small_one() {
    let (left, right) = over_the_limit().await;
    left.file("/L/extra99", b"x", 100).await;
    let sessions = store();
    let few = CompareOptions {
        filter: NameFilter {
            include: vec!["extra*".to_owned()],
            exclude: vec!["extra0?".to_owned()],
        },
        ..options()
    };
    let (id, ready) = opened(&sessions, left.at("/L"), right.at("/R"), SyncMode::MirrorRight, few).await;
    assert_only_the_limit(&ready.expect("ready").review.guards.refusals, 2);
    assert!(matches!(
        plainly(&sessions, &id, StartConsent::default()).await,
        Err(SyncError::GuardRefused { .. })
    ));
    assert_eq!(extras_left(&right).await, 12);
}

#[tokio::test]
async fn an_agent_s_proposal_past_the_limit_waits_for_the_person_s_word() {
    let (left, right) = over_the_limit().await;
    let sessions = store();
    let side = async |disk: &Disk, path: &str, side| {
        let resolved = resolve_side(&disk.at(path), side).await.expect("a side resolves");
        (resolved.volume_id, resolved.root)
    };
    for proposer in [Initiator::Agent, Initiator::AiClient] {
        let proposal = sessions.propose(Proposal::new(
            proposer,
            side(&left, "/L", SyncSide::Left).await,
            side(&right, "/R", SyncSide::Right).await,
            SyncMode::MirrorRight,
            options(),
            NamedKeys::default(),
        ));
        let (id, ready) = opened_as(
            &sessions,
            left.at("/L"),
            right.at("/R"),
            SyncMode::MirrorRight,
            options(),
            Some(&proposal),
        )
        .await;
        assert_only_the_limit(&ready.expect("ready").review.guards.refusals, EXTRAS);
        assert!(matches!(
            plainly(&sessions, &id, StartConsent::default()).await,
            Err(SyncError::GuardRefused { .. })
        ));
    }
    assert_eq!(extras_left(&right).await, 12);
}

// Ten items on the right is a small side, and a source that compares nothing still keeps the limit:
// an unplugged drive's mount point with its leftover, or a filter that takes none of the left's files.
#[tokio::test]
async fn a_small_side_starts_unasked_unless_the_source_compares_nothing() {
    let (left, right) = (Disk::new("small-left"), Disk::new("small-right"));
    left.file("/L/a.txt", b"same", 100).await;
    left.file("/unplugged/.leftover", b"d", 1).await;
    left.file("/other/notes.md", b"n", 1).await;
    let only_extras = CompareOptions {
        filter: NameFilter {
            include: vec!["extra*".to_owned()],
            exclude: Vec::new(),
        },
        ..options()
    };
    right.file("/R/a.txt", b"same", 100).await;
    for n in 0..9 {
        right.file(&format!("/R/extra{n:02}"), b"x", 100).await;
    }
    let sessions = store();
    for (source, options, removing) in [("/unplugged", options(), 10), ("/other", only_extras, 9)] {
        let (id, ready) = opened(
            &sessions,
            left.at(source),
            right.at("/R"),
            SyncMode::MirrorRight,
            options,
        )
        .await;
        let refusals = ready.expect("ready").review.guards.refusals;
        // `EmptySideWouldMirror` stands beside it for the first, whose tree is empty.
        assert_only_the_limit(&refusals[refusals.len() - 1..], removing);
        assert!(matches!(
            plainly(&sessions, &id, StartConsent::default()).await,
            Err(SyncError::GuardRefused { .. })
        ));
    }
    assert_eq!(extras_left(&right).await, 9);

    let (id, shown) = mirror(&sessions, &left, &right).await;
    assert!(shown.guards.refusals.is_empty(), "{:?}", shown.guards.refusals);
    plainly(&sessions, &id, StartConsent::default())
        .await
        .expect("the run starts");
    assert_eq!(extras_left(&right).await, 0);
}

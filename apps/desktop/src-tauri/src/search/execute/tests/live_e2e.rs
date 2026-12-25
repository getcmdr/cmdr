//! A live search, end to end, over a drive the index has never seen.
//!
//! Nothing is faked below the search: a real `Index`, a real read of a real
//! `Volume`, and the real arena loaded off disk where there is one. What the volume
//! is made of is the only fiction — an `InMemoryVolume`, so the test needs no disk,
//! no share, and no permissions.
//!
//! It pins the properties that fail SILENTLY:
//!
//! 1. **A search has what the one before it found.** The second search over the same
//!    folder reads nothing and returns the same files.
//! 2. **A search never returns FEWER results than the one before** (Decision 12). The
//!    arena is a snapshot; once the index has listed a folder a search went beyond it
//!    for, the next query trusts the index there, and an arena that predates the
//!    folder's rows would answer with nothing.
//! 3. **The index is as it was.** No search leaves a row, or an index, behind.

use std::sync::Arc;

use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::Volume;
use cmdr_index::testing::host::{FakeVolumeProvider, test_lock};
use cmdr_index::{CoverageDimension, Index, NoopEventSink};

use super::super::coverage::{arena_for_coverage, coverage_of};
use super::live_drive::*;
use super::*;
use crate::search::live::events::CollectorSearchEventSink;
use crate::search::live::{self, CoverageKind, RunOrigin, SearchPhase, WalkEnding};

// ── How many arenas one coverage answer costs (Decision 12) ──────────

#[test]
fn a_cold_arena_is_built_once_even_though_the_index_moved_while_it_loaded() {
    // A coverage answer needs an arena holding every row it calls covered, and
    // there are two ways to have one: the same rows (equal tokens), or an arena
    // built AFTER the answer was taken. `ensure_volume` on a cold volume gives the
    // second — it reads the database once the answer is already in hand — so the
    // arena it hands back is honorable on arrival.
    //
    // The token can't see that. It's a watermark, and any write between the answer
    // and the load moves it, so a cold load whose own seconds overlapped a walk
    // read as "out of step" and was thrown away for a second, identical build. On
    // a drive being indexed for the first time the token moves several times a
    // second, so that was every first search of a session, paying twice.
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let (index, _installed, root) = drive_with_a_covered(data.path());

    // Nothing warm, and the answer is taken before anything loads it.
    volumes::forget_volume_for_test(VOLUME_ID);
    let question = coverage_of(VOLUME_ID, std::slice::from_ref(&root));

    // Then a walk writes rows and moves the token, exactly as a first index does
    // while the arena underneath it is still loading.
    cover_to_completion(&index, &format!("{root}/b"));
    volumes::mark_shown_beyond(VOLUME_ID, &[format!("{root}/b")]);

    let before = volumes::arenas_built_for_test();
    let load = arena_for_coverage(VOLUME_ID, false, &question);
    assert_eq!(
        volumes::arenas_built_for_test() - before,
        1,
        "one arena, not two: the one a cold load builds is already newer than the answer"
    );

    let VolumeLoad::Loaded(loaded) = load else {
        panic!("the volume has an index to load");
    };
    assert_eq!(
        loaded.coverage_token,
        index.coverage_token(&test_volume_id(VOLUME_ID)),
        "and it is the current state of the index, so nothing the answer calls covered is missing from it"
    );

    volumes::forget_volume_for_test(VOLUME_ID);
    let _ = index.forget_volume(&test_volume_id(VOLUME_ID));
}

#[test]
fn a_warm_arena_a_walk_wrote_behind_catches_up_in_place_before_it_answers() {
    // The other half of Decision 12, and the reason the check can't simply go: a
    // WARM arena predates its answer, so nothing about when it was built says it
    // holds the rows the answer calls covered. Here a walk writes behind it, and
    // the rows it created have to be in the arena before the answer may be
    // honored against it.
    //
    // Without a rebuild, though. A walk's rows are a handful against millions, and
    // rebuilding for them cost a full read of the drive and an arena-sized peak on
    // every search after a walk (`search-arena-reload-2026-09-27.md`). The rows it
    // created are exactly the ones past the arena's highest id, so the arena reads
    // those and appends them, into its own spare capacity.
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let (index, _installed, root) = drive_with_a_covered(data.path());

    volumes::forget_volume_for_test(VOLUME_ID);
    let VolumeLoad::Loaded(warm) = volumes::ensure_volume(VOLUME_ID) else {
        panic!("the volume has an index to load");
    };
    let warm_token = warm.coverage_token;
    let warm_rows = warm.index.len();
    let warm_rows_at = warm.index.rows_address();
    // Nobody else is reading this arena, so it may be extended where it stands.
    drop(warm);

    // A walk writes behind that arena, and only THEN is the answer taken.
    cover_to_completion(&index, &format!("{root}/b"));
    volumes::mark_shown_beyond(VOLUME_ID, &[format!("{root}/b")]);
    let question = coverage_of(VOLUME_ID, &[format!("{root}/b")]);

    let before = volumes::arenas_built_for_test();
    let load = arena_for_coverage(VOLUME_ID, false, &question);
    assert_eq!(
        volumes::arenas_built_for_test() - before,
        0,
        "the stale arena catches up rather than being rebuilt"
    );

    let VolumeLoad::Loaded(loaded) = load else {
        panic!("the volume still has an index to load");
    };
    let names: Vec<&str> = (0..loaded.index.len()).map(|i| loaded.index.name(i)).collect();
    assert!(
        names.contains(&"three.txt"),
        "it holds the rows the walk created: {names:?}"
    );
    assert!(loaded.index.len() > warm_rows, "appended, not replaced");
    assert!(
        (1..loaded.index.len()).all(|i| loaded.index.id(i - 1) < loaded.index.id(i)),
        "and still sorted by id, which every lookup binary-searches"
    );
    assert_eq!(
        loaded.index.rows_address(),
        warm_rows_at,
        "into the arena's own spare capacity, with no second copy of it"
    );
    assert_ne!(
        loaded.coverage_token, warm_token,
        "and it no longer claims to be the arena the walk wrote behind"
    );
    assert_eq!(
        loaded.coverage_token,
        index.coverage_token(&test_volume_id(VOLUME_ID)),
        "it is the state the answer describes"
    );

    volumes::forget_volume_for_test(VOLUME_ID);
    let _ = index.forget_volume(&test_volume_id(VOLUME_ID));
}

/// A search in a folder has the files made since the arena was read, whichever way it
/// runs (#2481). Nothing had shown the new folder before, so nothing but the scope asks
/// for them. A search of the whole drive answers from the arena as it is.
#[test]
fn a_search_in_a_folder_has_the_rows_written_since_the_arena_was_read() {
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let (index, _installed, root) = drive_with_a_covered(data.path());
    let folder = format!("{root}/b");
    let new_file = format!("{root}/b/three.txt");

    /// One way a search runs: over a scope, answering with the paths it found.
    type Way<'a> = (&'a str, &'a dyn Fn(&str) -> Vec<String>);
    let ways: [Way<'_>; 3] = [
        ("typing", &|scope| {
            let answer = run_blocking(query_for(scope)).expect("the search runs");
            answer.entries.into_iter().map(|entry| entry.path).collect()
        }),
        ("Enter", &|scope| search("fresh-enter", scope).paths),
        ("a granted agent", &|scope| {
            let budget = std::time::Duration::from_secs(30);
            let (answer, _) = run_granted_collected(query_for(scope), None, budget, Arc::new(|_: &str| true))
                .expect("routing resolves to the one fake volume");
            answer.entries.into_iter().map(|entry| entry.path).collect()
        }),
    ];
    let whole_drive = || {
        let query = SearchQuery {
            include_paths: None,
            ..query_for(&folder)
        };
        let answer = run_live_collected(query, Some(VOLUME_ID), std::time::Duration::from_secs(30))
            .expect("placed on the one fake volume");
        answer.entries.into_iter().map(|entry| entry.path).collect::<Vec<_>>()
    };

    // An arena from before the new folder was listed, for each of them to find.
    volumes::forget_volume_for_test(VOLUME_ID);
    let VolumeLoad::Loaded(old) = volumes::ensure_volume(VOLUME_ID) else {
        panic!("the volume has an index to load");
    };
    // The root as well, so a search of it finds nothing left to read off the disk.
    cover_to_completion(&index, &root);

    // Each finds the old arena, and no trace of the search before it.
    let start_over = || {
        volumes::forget_volume_for_test(VOLUME_ID);
        volumes::put_back_for_test(VOLUME_ID, Arc::clone(&old));
    };
    for (way, run) in ways {
        start_over();
        assert_eq!(
            run(&folder),
            std::slice::from_ref(&new_file),
            "{way}: the new file is there"
        );
        // "This volume" in the dialog, and a volume an agent names without a folder, are
        // the drive's root as a scope: a search of the whole drive all the same.
        start_over();
        assert!(
            !run(&root).contains(&new_file),
            "{way}: the drive's root is no folder to be limited to"
        );
    }
    start_over();
    assert!(
        !whole_drive().contains(&new_file),
        "a search of the whole drive answers from the arena it finds"
    );

    volumes::forget_volume_for_test(VOLUME_ID);
    let _ = index.forget_volume(&test_volume_id(VOLUME_ID));
}

/// Recreating an index restarts its row-id sequence, so the old arena cannot be
/// caught up against the replacement database: rows whose reused ids are below
/// the old high-water mark would stay invisible. Forgetting the database must
/// therefore forget the arena in the same operation.
#[test]
fn forgetting_a_drive_index_also_forgets_its_warm_search_arena() {
    let _serialized = test_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let (_index, _installed, _root) = drive_with_a_covered(data.path());

    volumes::forget_volume_for_test(VOLUME_ID);
    assert!(
        matches!(volumes::ensure_volume(VOLUME_ID), VolumeLoad::Loaded(_)),
        "the arena is warm before the destructive forget"
    );

    tauri::async_runtime::block_on(crate::commands::indexing::forget_drive_index(VOLUME_ID.to_string()))
        .expect("forget the drive index");

    assert!(
        volumes::get_loaded(VOLUME_ID).is_none(),
        "the deleted database cannot leave its old arena warm"
    );
}

#[test]
fn an_agent_search_walks_the_same_ground_and_gets_the_same_union() {
    // Decision 10: the MCP tools are a thin wrapper on the same path, so an
    // agent's search walks exactly like a person's. The transport is the only
    // difference — one reply instead of a stream — and this is what says the
    // ANSWER is the same one, over a volume where half the ground is indexed and
    // half is not.
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let root = format!("{MOUNT_PREFIX}/{VOLUME_ID}");

    let volumes = FakeVolumeProvider::shared();
    volumes
        .register(&test_volume_id(VOLUME_ID), drive(&root))
        .mark_network(&root);
    let (index, _installed) = Index::builder()
        .data_dir(data.path())
        .volumes(Arc::clone(&volumes) as Arc<_>)
        .events(NoopEventSink::shared())
        .install_for_test();

    // Half the drive indexed, by a person's search.
    let dialog = search("agent-e2e-dialog", &format!("{root}/a"));
    assert_eq!(dialog.walk, WalkEnding::Completed);

    // Now the agent asks for the whole drive: the arena answers for `a`, the walk
    // covers `b`, and the reply carries the union.
    let whole = agent_search(&root, std::time::Duration::from_secs(30));
    assert_eq!(
        whole.paths,
        vec![
            format!("{root}/a/nested/two.txt"),
            format!("{root}/a/one.txt"),
            format!("{root}/b/three.txt"),
        ],
        "every file once, from whichever half found it"
    );
    assert_eq!(whole.match_count, 3, "and counted once each");
    let coverage = settled(&whole.ending);
    assert_eq!(coverage.walk, WalkEnding::Completed);
    assert!(whole.dirs_found > 0, "the agent's search really walked");
    // The typed coverage signal MCP renders, carried through the fold: the
    // declined list reaches an agent exactly as it reaches the dialog.
    assert_eq!(coverage.declined, vec![format!("{root}/b/@eaDir")]);
    assert!(coverage.permission_denied.is_empty());
    assert!(coverage.unresolved_scopes.is_empty());

    // And the agent's walk converged like a person's: the same search again has
    // nothing left to walk.
    let again = agent_search(&root, std::time::Duration::from_secs(30));
    assert_eq!(settled(&again.ending).walk, WalkEnding::NothingToWalk);
    assert_eq!(again.paths, whole.paths);
    assert_eq!(again.dirs_found, 0, "an index-served answer walked nothing");

    volumes::forget_volume_for_test(VOLUME_ID);
    let _ = index.forget_volume(&test_volume_id(VOLUME_ID));
}

#[test]
fn a_scoped_search_answers_with_its_own_folder_whether_or_not_the_drive_is_indexed() {
    let volume_id = test_volume_id(VOLUME_ID);
    // The definition of done, on the folder the user pointed at: the same result
    // set indexed or not. A scope root matches its own query as readily as
    // anything under it, and the index has always answered with it — the walk
    // writes its row (`ensure_walkable`) and used to emit every entry BUT that
    // one, so the same search answered "1 result" over an indexed drive and "no
    // files found" over an unindexed one, then "1 result" again once its own walk
    // had been through. Three answers to one question, one search apart.
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let root = format!("{MOUNT_PREFIX}/{VOLUME_ID}");
    let scope = format!("{root}/a/nested");

    let volumes = FakeVolumeProvider::shared();
    volumes.register(&volume_id, drive(&root)).mark_network(&root);
    let (index, _installed) = Index::builder()
        .data_dir(data.path())
        .volumes(Arc::clone(&volumes) as Arc<_>)
        .events(NoopEventSink::shared())
        .install_for_test();

    // 1. Indexed. One search covers the branch, so the next one reads `nested`
    //    out of the arena like any other row.
    let covering = search("scope-root-covering", &format!("{root}/a"));
    assert_eq!(covering.walk, WalkEnding::Completed);
    let indexed = search_for("scope-root-indexed", &scope, "nested");
    assert_eq!(indexed.walk, WalkEnding::NothingToWalk, "the branch is covered");
    assert_eq!(
        indexed.paths,
        vec![scope.clone()],
        "the scope root matches its own query"
    );
    assert_eq!(indexed.match_count, 1);

    // 2. Unindexed. The drive forgets everything it learned, so the same search
    //    runs over ground nothing has ever listed.
    volumes::forget_volume_for_test(VOLUME_ID);
    index.forget_volume(&volume_id).expect("the drive forgets its index");
    let unindexed = search_for("scope-root-unindexed", &scope, "nested");
    assert_eq!(unindexed.walk, WalkEnding::Completed, "and it walked to the end");
    assert_eq!(
        unindexed.paths, indexed.paths,
        "an unindexed drive answers the same question the same way"
    );
    assert_eq!(unindexed.match_count, indexed.match_count);

    // 3. And again, now that walk has covered the ground: the third answer to one
    //    question, which is what makes a difference look like a bug in whatever
    //    the user did in between.
    let converged = search_for("scope-root-converged", &scope, "nested");
    assert_eq!(converged.walk, WalkEnding::NothingToWalk);
    assert_eq!(converged.paths, indexed.paths, "and it stays the same answer");
    assert_eq!(converged.match_count, indexed.match_count);

    volumes::forget_volume_for_test(VOLUME_ID);
    let _ = index.forget_volume(&volume_id);
}

#[test]
fn a_second_search_joins_the_read_the_first_one_is_in() {
    // The next letter typed, or an agent asking for the folder a person is searching. The second search
    // is shown what the read has found so far and then what it goes on to find: nothing twice, nothing
    // missed, and the folder read once.
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let root = format!("{MOUNT_PREFIX}/{VOLUME_ID}");
    let scope = format!("{root}/a");
    let gated = Arc::new(GatedDrive::new(&root, &format!("{root}/a/nested")));
    let volumes = FakeVolumeProvider::shared();
    volumes
        .register(&test_volume_id(VOLUME_ID), Arc::clone(&gated) as Arc<dyn Volume>)
        .mark_network(&root);
    let (_index, _installed) = Index::builder()
        .data_dir(data.path())
        .volumes(Arc::clone(&volumes) as Arc<_>)
        .events(NoopEventSink::shared())
        .install_for_test();

    // The first search parks half way: `one.txt` is found and `nested` isn't listed.
    let first_scope = scope.clone();
    let first = std::thread::spawn(move || search_for("joined-first", &first_scope, "txt"));
    gated.wait_until_reached();

    let second_scope = scope.clone();
    let watched = Arc::new(CollectorSearchEventSink::default());
    let sink = Arc::clone(&watched);
    let second =
        std::thread::spawn(move || search_watched_as("joined-second", RunOrigin::Agent, &second_scope, "o", &sink));
    cmdr_fs::testing::wait_until(
        std::time::Duration::from_secs(7),
        "the second search to show what the read found before it came",
        || watched.rows().iter().any(|row| row.name == "one.txt"),
    );

    gated.release();
    let first = first.join().expect("the first search finishes");
    let second = second.join().expect("the second search finishes");
    let files = [format!("{root}/a/nested/two.txt"), format!("{root}/a/one.txt")];
    assert_eq!(first.paths, files);
    assert_eq!(second.paths, files, "each with its own question's answer");
    assert_eq!(
        (first.walk, second.walk),
        (WalkEnding::Completed, WalkEnding::Completed)
    );
    assert_eq!(second.match_count, 2, "and counted once each");
    assert_eq!(gated.times_reached(), 1, "the folder was listed once");

    volumes::forget_volume_for_test(VOLUME_ID);
}

#[test]
fn a_drive_with_no_index_is_read_live_then_answered_from_memory_and_never_indexed() {
    let volume_id = test_volume_id(VOLUME_ID);
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let root = format!("{MOUNT_PREFIX}/{VOLUME_ID}");

    let volumes = FakeVolumeProvider::shared();
    volumes.register(&volume_id, drive(&root)).mark_network(&root);
    let (index, _installed) = Index::builder()
        .data_dir(data.path())
        .volumes(Arc::clone(&volumes) as Arc<_>)
        .events(NoopEventSink::shared())
        .install_for_test();

    // 1. Nothing is indexed, so the whole scope is frontier and every result
    //    comes off the walk.
    let first = search("e2e-1", &format!("{root}/a"));
    assert_eq!(
        first.paths,
        vec![format!("{root}/a/nested/two.txt"), format!("{root}/a/one.txt")],
        "the walk found both files under the scope"
    );
    assert_eq!(first.walk, WalkEnding::Completed);
    assert_eq!(
        first.kind,
        CoverageKind::Live,
        "the scope root was itself frontier, so every row came off the walk"
    );
    assert_eq!(first.match_count, 2);
    assert!(
        first.phases.contains(&SearchPhase::ResolvingCoverage) && first.phases.contains(&SearchPhase::Walking),
        "and said which phase it was in: {:?}",
        first.phases
    );

    // 2. The same search again has nothing left to read: memory answers for what the
    //    first one found, the way an index would.
    let second = search("e2e-2", &format!("{root}/a"));
    assert_eq!(second.walk, WalkEnding::NothingToWalk, "the frontier is gone");
    assert_eq!(second.kind, CoverageKind::Covered, "and all of it was at hand");
    assert_eq!(second.paths, first.paths, "and the answer is the same one");
    assert!(
        !second.phases.contains(&SearchPhase::Walking),
        "with no walk at all: {:?}",
        second.phases
    );

    // 3. A different branch, never read.
    let third = search("e2e-3", &format!("{root}/b"));
    assert_eq!(third.paths, vec![format!("{root}/b/three.txt")]);
    assert_eq!(third.walk, WalkEnding::Completed);
    // The scope had no row at all — the index couldn't resolve it — and the walk
    // has now been there. ❌ Not reported as "Cmdr doesn't cover this folder": the
    // walk IS the probe, and it just answered, which is the whole point of the
    // milestone.
    assert!(
        third.unresolved.is_empty(),
        "a folder the walk covered is not an unresolved scope: {:?}",
        third.unresolved
    );
    // And the walk says what it won't read, in the same breath it says it
    // finished: the snapshot tree it just stamped, not silence. Read back AFTER
    // the walk, because nothing had tried before it.
    assert_eq!(
        third.declined,
        vec![format!("{root}/b/@eaDir")],
        "a directory nothing is coming for is reported, never swallowed"
    );
    assert!(
        third.permission_denied.is_empty() && third.off_limits.is_empty(),
        "and as ground Cmdr declines to read, never as a refusal: {:?} {:?}",
        third.permission_denied,
        third.off_limits
    );

    // 4. THE anchor: one keystroke after showing the file, it's still there.
    let fourth = search("e2e-4", &format!("{root}/b"));
    assert_eq!(fourth.walk, WalkEnding::NothingToWalk);
    assert_eq!(
        fourth.paths,
        vec![format!("{root}/b/three.txt")],
        "the second search after a walk must not return fewer results than the first"
    );

    // 5. The whole drive, two branches of which are in memory from two reads: each
    //    file exactly once, counted once.
    let whole = search("e2e-5", &root);
    assert_eq!(
        whole.paths,
        vec![
            format!("{root}/a/nested/two.txt"),
            format!("{root}/a/one.txt"),
            format!("{root}/b/three.txt"),
        ],
        "every file once, from whichever half found it"
    );
    assert_eq!(whole.match_count, 3, "and counted once each");

    // 6. And now the whole drive is in memory, so a search of it reads nothing.
    let settled = search("e2e-6", &root);
    assert_eq!(settled.walk, WalkEnding::NothingToWalk);
    assert_eq!(settled.paths, whole.paths);

    // 7. And in memory alone. Six searches, and the drive has no index and no row anywhere.
    assert!(
        !data.path().join(format!("index-{VOLUME_ID}.db")).exists(),
        "searching a drive must not index it"
    );
    assert!(!index.volume_ids().contains(&volume_id));
    assert_eq!(
        index
            .coverage(&volume_id, &root, CoverageDimension::Listing)
            .expect("the drive answers for its own coverage")
            .frontier,
        std::slice::from_ref(&root),
        "it's as uncovered as before the first one"
    );

    volumes::forget_volume_for_test(VOLUME_ID);
}

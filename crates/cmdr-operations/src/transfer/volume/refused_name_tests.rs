//! A name the destination refuses asks Skip / Skip all / Stop per item instead
//! of ending the transfer (cmdr-reports#83: a 1,000-file move onto an encrypted
//! Synology share stopped at the first long name, refused at the final rename).
//!
//! The share here refuses any name over 143 bytes at the landing rename, the
//! way eCryptfs does: the staged temp fits, the final name doesn't. Each cell
//! runs a driver over a mix of short names (which land) and long ones (which
//! the person skips), and checks what the data-safety contract asks of a skip:
//! nothing of it at the destination, its source still there after a MOVE, and
//! the skip counted.

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic as _};
use cmdr_operation_log::types::OperationId;

use std::sync::Arc;
use std::time::Duration;

use super::super::conflict_responder_test_support::ConflictResponderSink;
use super::faulty_volume::FaultyVolume;
use super::{copy_volumes_with_progress, move_volumes_with_progress};
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, RefusedNameReason, SourceItemOutcome, VolumeCopyConfig, WriteOperationError};
use cmdr_fs::copy_filter::CopyFilter;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_filter::NameFilter;
use cmdr_fs::staging::MAX_SCRATCH_NAME_BYTES;
use cmdr_fs::volume::{InMemoryVolume, LeftOutFiles, Volume};
use cmdr_operation_log::types::SkipReason;

/// A name the share refuses: 150-odd bytes, over its 143.
fn long_name(tag: &str) -> String {
    format!("{tag} – {}.flac", "a live recording with a very long title ".repeat(4))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Driver {
    /// One source folder: `copy.rs` takes the serial driver.
    SerialCopy,
    /// Three sources: the concurrent driver.
    ConcurrentCopy,
    /// `move_cross.rs`.
    CrossVolumeMove,
}

struct Seeded {
    source: Arc<InMemoryVolume>,
    paths: Vec<AppPathBuf>,
    /// Every source file, and whether it lands (its name, and every folder
    /// above it, fit the share).
    files: Vec<(AppPathBuf, bool)>,
    /// How many names the share refuses, each one prompt: every long filename
    /// outside a refused folder, plus the refused folder itself.
    refusals: usize,
}

/// `/album/{short,long}` per source, plus a folder deep in it whose own name is
/// too long (two files and a nested folder under it, all skipped with it),
/// and, for the multi-source drivers, a top-level long FILE and a top-level
/// short one.
async fn seeded(driver: Driver) -> Seeded {
    let source = Arc::new(InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000));
    let mut paths = Vec::new();
    let mut files = Vec::new();
    let album = app_path!("/album");
    source.create_directory(album).await.unwrap();
    for (name, fits) in [
        ("01 intro.flac".to_string(), true),
        (long_name("02"), false),
        ("03 outro.flac".to_string(), true),
        (long_name("04"), false),
    ] {
        let path = child(album, &name);
        source.create_file(&path, b"the user's bytes").await.unwrap();
        files.push((path, fits));
    }
    let refused_folder = child(album, long_name("bonus disc").trim_end_matches(".flac"));
    let live = child(&refused_folder, "live");
    source.create_directory(&refused_folder).await.unwrap();
    source.create_directory(&live).await.unwrap();
    for path in [
        child(&refused_folder, "a.flac"),
        child(&refused_folder, "b.flac"),
        child(&live, "c.flac"),
    ] {
        source.create_file(&path, b"inside a refused folder").await.unwrap();
        files.push((path, false));
    }
    let mut refusals = 3;
    paths.push(album.to_owned());
    if driver != Driver::SerialCopy {
        for (name, fits) in [(long_name("single"), false), ("short single.flac".to_string(), true)] {
            let path = child(app_path!("/"), &name);
            source.create_file(&path, b"a top-level file").await.unwrap();
            files.push((path.clone(), fits));
            paths.push(path);
        }
        refusals += 1;
    }
    Seeded {
        source,
        paths,
        files,
        refusals,
    }
}

async fn capped_dest() -> Arc<FaultyVolume<InMemoryVolume>> {
    capped_dest_refusing(Refuses::OnTheWrite).await
}

/// When the share refuses a name it can't hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refuses {
    /// At the landing or the folder's create, as eCryptfs does under a server that looks first.
    OnTheWrite,
    /// On a lookup already, as Samba and a local disk do.
    OnTheLookupToo,
}

async fn capped_dest_refusing(when: Refuses) -> Arc<FaultyVolume<InMemoryVolume>> {
    let dest = Arc::new(InMemoryVolume::new("Share").with_space_info(10_000_000, 10_000_000));
    dest.create_directory(app_path!("/inbox")).await.unwrap();
    let dest = FaultyVolume::wrapping(dest).refusing_names_longer_than(MAX_SCRATCH_NAME_BYTES);
    match when {
        Refuses::OnTheWrite => dest.arc(),
        Refuses::OnTheLookupToo => dest.refusing_them_on_lookup().arc(),
    }
}

async fn run(
    driver: Driver,
    state: &Arc<WriteOperationState>,
    events: Arc<ConflictResponderSink>,
    seeded: &Seeded,
    dest: &Arc<FaultyVolume<InMemoryVolume>>,
) -> Result<(), WriteOperationError> {
    let source = Arc::clone(&seeded.source) as Arc<dyn Volume>;
    let dest = Arc::clone(dest) as Arc<dyn Volume>;
    let config = VolumeCopyConfig::default();
    let result = match driver {
        Driver::SerialCopy | Driver::ConcurrentCopy => {
            copy_volumes_with_progress(
                events,
                &OperationId::from_wire("op-refused"),
                state,
                source,
                &seeded.paths,
                dest,
                app_path!("/inbox"),
                &config,
            )
            .await
        }
        Driver::CrossVolumeMove => {
            move_volumes_with_progress(
                events,
                &OperationId::from_wire("op-refused"),
                state,
                source,
                &seeded.paths,
                dest,
                app_path!("/inbox"),
                &config,
            )
            .await
        }
    };
    result.map(|_| ()).map_err(|failure| failure.error)
}

/// `name` in `dir`, by the app path's own join: a `std::path` join puts Windows' `\` into
/// the app path, one name on the double.
fn child(dir: &AppPath, name: &str) -> AppPathBuf {
    dir.join(AppName::from_app_spelling(name).expect("one name"))
        .expect("joins")
}

fn at_dest(source: &AppPath) -> AppPathBuf {
    app_path!("/inbox")
        .join_relative(&source.strip_prefix(app_path!("/")).expect("under the root"))
        .expect("joins")
}

/// Every long name is asked about, skipped, and kept out of the destination;
/// every short one lands; a move keeps exactly the skipped sources.
async fn assert_skips_each_refused_name(driver: Driver) {
    for when in [Refuses::OnTheWrite, Refuses::OnTheLookupToo] {
        assert_skips_each_name_refused(driver, when).await;
    }
}

async fn assert_skips_each_name_refused(driver: Driver, when: Refuses) {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, false));
    let seeded = seeded(driver).await;
    let dest = capped_dest_refusing(when).await;

    let result = run(driver, &state, Arc::clone(&events), &seeded, &dest).await;

    result.unwrap_or_else(|e| panic!("{driver:?}: a skipped name must not fail the transfer, got {e:?}"));
    let refused: Vec<_> = seeded.files.iter().filter(|(_, fits)| !fits).collect();
    if when == Refuses::OnTheWrite {
        assert_eq!(
            dest.names_refused(),
            seeded.refusals,
            "{driver:?}: the share refused each long name once"
        );
    }
    let prompts = events.inner.conflicts.lock_ignore_poison().clone();
    assert_eq!(
        prompts.len(),
        seeded.refusals,
        "{driver:?}: one prompt per refused name"
    );
    assert_eq!(
        prompts.iter().filter(|p| p.source_is_directory).count(),
        1,
        "{driver:?}: the refused folder is asked about once, as a folder: {prompts:?}"
    );
    // A file's landing proves its length is what the share refused (its temp
    // fit); a folder's refused `create_directory` proves only that the name
    // can't be stored.
    assert!(
        prompts.iter().all(|p| p.refused_name
            == Some(if p.source_is_directory {
                RefusedNameReason::NotAllowed
            } else {
                RefusedNameReason::TooLong
            })),
        "{driver:?}: each prompt says the name is too long: {prompts:?}"
    );
    for (source, fits) in &seeded.files {
        let landed = dest.exists(&at_dest(source)).await;
        assert_eq!(landed, *fits, "{driver:?}: {} landed={landed}", source.as_str());
        let kept = seeded.source.exists(source).await;
        let moved = driver == Driver::CrossVolumeMove;
        // ❗ The data-safety half: a move never deletes the source of an item
        // it skipped, whose only copy is still there.
        assert_eq!(kept, !moved || !fits, "{driver:?}: {} kept={kept}", source.as_str());
    }
    // Nothing of a skipped item is left at the destination: no temp, no partial.
    let leftovers: Vec<_> = dest
        .inner()
        .list_directory(app_path!("/inbox/album"), None)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.name.wire().contains(".cmdr-tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "{driver:?}: temps left behind: {leftovers:?}");
    let complete = events.inner.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "{driver:?}: the transfer completes");
    assert_eq!(
        complete[0].files_skipped,
        refused.len(),
        "{driver:?}: every file left out counts as skipped, a refused folder's whole subtree included"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_serial_copy_skips_each_refused_name() {
    assert_skips_each_refused_name(Driver::SerialCopy).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_concurrent_copy_skips_each_refused_name() {
    assert_skips_each_refused_name(Driver::ConcurrentCopy).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cross_volume_move_skips_each_refused_name_and_keeps_its_source() {
    assert_skips_each_refused_name(Driver::CrossVolumeMove).await;
}

/// A server refuses a name it can't hold on a lookup too, and the landing is looked up before
/// anything is written. Still one question about a selected file or folder, ❌ never the end of
/// the whole transfer; and a move keeps its source.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_refused_on_the_lookup_is_asked_about_too() {
    for driver in [Driver::SerialCopy, Driver::ConcurrentCopy, Driver::CrossVolumeMove] {
        for folder in [false, true] {
            let engine = TestOperations::new();
            let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
            let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, false));
            let mut seeded = seeded(driver).await;
            let long = child(app_path!("/"), &long_name("alone"));
            let file = if folder {
                seeded.source.create_directory(&long).await.unwrap();
                child(&long, "inside.flac")
            } else {
                long.clone()
            };
            seeded.source.create_file(&file, b"stays").await.unwrap();
            if driver == Driver::SerialCopy {
                // One source only, or it's the concurrent driver.
                seeded.paths.clear();
            }
            seeded.paths.push(long.clone());
            let dest = capped_dest_refusing(Refuses::OnTheLookupToo).await;

            run(driver, &state, Arc::clone(&events), &seeded, &dest)
                .await
                .unwrap_or_else(|e| panic!("{driver:?}: a skipped name must not fail the transfer, got {e:?}"));

            assert_eq!(
                verdict(&events, &long),
                Some((SourceItemOutcome::Skipped, Some(SkipReason::NameRefused))),
                "{driver:?}, folder={folder}"
            );
            assert!(
                seeded.source.exists(&file).await,
                "{driver:?}, folder={folder}: the source stays"
            );
        }
    }
}

/// An agent's transfer has nobody to ask, so a name refused on the lookup is left out, with no
/// question, and named in its skip list.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_refused_on_the_lookup_is_never_asked_about_with_nobody_there() {
    for driver in [Driver::SerialCopy, Driver::ConcurrentCopy, Driver::CrossVolumeMove] {
        let engine = TestOperations::new();
        let state = Arc::new(
            engine
                .new_operation_state(Duration::from_millis(50))
                .answering(Some(crate::types::StartAnswers::skipping_clashes())),
        );
        let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Stop, false));
        let seeded = seeded(driver).await;
        let dest = capped_dest_refusing(Refuses::OnTheLookupToo).await;

        run(driver, &state, Arc::clone(&events), &seeded, &dest).await.unwrap();

        assert!(events.inner.conflicts.lock_ignore_poison().is_empty(), "{driver:?}");
        for (source, fits) in &seeded.files {
            assert_eq!(
                dest.exists(&at_dest(source)).await,
                *fits,
                "{driver:?}: {}",
                source.as_str()
            );
            if !fits {
                assert!(
                    seeded.source.exists(source).await,
                    "{driver:?}: {} stays",
                    source.as_str()
                );
            }
        }
    }
}

/// The LAST verdict each top-level source got, with its skip reason.
fn verdict(events: &ConflictResponderSink, source: &AppPath) -> Option<(SourceItemOutcome, Option<SkipReason>)> {
    let path = super::failed_path_text(source);
    let done = events.inner.source_items_done.lock_ignore_poison();
    done.iter()
        .rev()
        .find(|event| event.source_path == path)
        .map(|event| (event.outcome, event.skip_reason))
}

/// A source left out for its name says so on its `source_item_done`, whichever driver ran
/// it: a file by its own name, a folder when that's why everything in it stayed. A folder
/// something landed from isn't skipped, so it has no reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_source_left_out_for_its_name_carries_the_reason() {
    for driver in [Driver::SerialCopy, Driver::ConcurrentCopy, Driver::CrossVolumeMove] {
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, false));
        let mut seeded = seeded(driver).await;
        let hollow = app_path!("/hollow");
        seeded.source.create_directory(hollow).await.unwrap();
        for tag in ["one", "two"] {
            let path = child(hollow, &long_name(tag));
            seeded.source.create_file(&path, b"stays").await.unwrap();
        }
        if driver == Driver::SerialCopy {
            // One source only, or it's the concurrent driver.
            seeded.paths.clear();
        }
        seeded.paths.push(hollow.to_owned());
        let dest = capped_dest().await;

        run(driver, &state, Arc::clone(&events), &seeded, &dest).await.unwrap();

        let refused = Some((SourceItemOutcome::Skipped, Some(SkipReason::NameRefused)));
        assert_eq!(verdict(&events, hollow), refused, "{driver:?}: the folder");
        if driver != Driver::SerialCopy {
            let single = child(app_path!("/"), &long_name("single"));
            assert_eq!(verdict(&events, &single), refused, "{driver:?}: the file");
            assert_eq!(
                verdict(&events, app_path!("/album")),
                Some((SourceItemOutcome::Done, None)),
                "{driver:?}: a folder that landed in part"
            );
        }
    }
}

/// A folder holding nothing but an empty folder with a refused name was left out too, though
/// no FILE stayed behind: every driver says so, and none calls the source landed clean (a
/// move out of an archive deletes what is).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_left_with_only_an_empty_refused_folder_is_left_out_for_its_name() {
    for driver in [Driver::SerialCopy, Driver::ConcurrentCopy, Driver::CrossVolumeMove] {
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, false));
        let source = Arc::new(InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000));
        let shell = app_path!("/shell").to_owned();
        source.create_directory(&shell).await.unwrap();
        source
            .create_directory(&child(&shell, &long_name("empty")))
            .await
            .unwrap();
        let mut paths = vec![shell.clone()];
        if driver != Driver::SerialCopy {
            for name in ["a.txt", "b.txt"] {
                let path = child(app_path!("/"), name);
                source.create_file(&path, b"lands").await.unwrap();
                paths.push(path);
            }
        }
        let seeded = Seeded {
            source,
            paths,
            files: Vec::new(),
            refusals: 1,
        };

        run(driver, &state, Arc::clone(&events), &seeded, &capped_dest().await)
            .await
            .unwrap();

        assert_eq!(
            verdict(&events, &shell),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::NameRefused))),
            "{driver:?}"
        );
        let clean = events.inner.landed_clean.lock_ignore_poison().clone();
        assert!(!clean.contains(&shell), "{driver:?}: {clean:?}");
    }
}

/// What a copy of only some files leaves out was never part of it, so a folder the person skips counts
/// only the files the copy would have taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_skipped_folder_counts_only_what_the_copy_would_have_taken() {
    for driver in [Driver::SerialCopy, Driver::ConcurrentCopy] {
        let engine = TestOperations::new();
        let songs = NameFilter {
            include: Vec::new(),
            exclude: vec!["a.flac".to_owned()],
        };
        let leaves_out = LeftOutFiles {
            filter: CopyFilter::of(&songs),
            ..LeftOutFiles::default()
        };
        let state = engine.new_operation_state(Duration::from_millis(50));
        let state = Arc::new(state.leaving_out(leaves_out));
        let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, false));
        let seeded = seeded(driver).await;

        run(driver, &state, Arc::clone(&events), &seeded, &capped_dest().await)
            .await
            .unwrap();

        // All that don't fit, but for the one in the refused folder that the filter leaves out.
        let skipped = seeded.files.iter().filter(|(_, fits)| !fits).count() - 1;
        let complete = events.inner.complete.lock_ignore_poison();
        assert_eq!(complete[0].files_skipped, skipped, "{driver:?}");
    }
}

/// A folder's skips share one reason or it reports none: a refused name beside a child
/// left out for something else isn't the whole answer.
#[test]
fn a_folder_left_out_for_several_reasons_names_none() {
    let created = super::merge_ctx::CreatedPaths::default();
    assert_eq!(created.skip_reason(), None, "nothing skipped");

    let refused = super::refused_item::NAME_REFUSED;
    created.record_skipped_subtree(app_path!("/album/long.flac").to_owned(), 1, refused);
    created.record_skipped_subtree(app_path!("/album/long folder").to_owned(), 0, refused);
    assert_eq!(created.skip_reason(), Some(SkipReason::NameRefused));

    created.record_skip(
        app_path!("/album/clash").to_owned(),
        crate::endings::NotLanded::ALREADY_THERE,
    );
    assert_eq!(created.skip_reason(), None);
}

/// "Skip all" asks once, then skips every later refused name on its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skip_all_asks_once() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, true));
    let seeded = seeded(Driver::CrossVolumeMove).await;
    let dest = capped_dest().await;

    run(Driver::CrossVolumeMove, &state, Arc::clone(&events), &seeded, &dest)
        .await
        .unwrap();

    assert_eq!(events.inner.conflicts.lock_ignore_poison().len(), 1);
    for (source, fits) in &seeded.files {
        assert_eq!(seeded.source.exists(source).await, !fits, "{}", source.as_str());
    }
}

/// An answer that can't store the name stops the transfer with the refusal it
/// was asked about, and a move keeps every source it didn't carry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn any_other_answer_stops_with_the_refusal() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false));
    let seeded = seeded(Driver::CrossVolumeMove).await;
    let dest = capped_dest().await;

    let error = run(Driver::CrossVolumeMove, &state, Arc::clone(&events), &seeded, &dest)
        .await
        .expect_err("a Stop ends the transfer");

    let prompts = events.inner.conflicts.lock_ignore_poison().clone();
    assert_eq!(prompts.len(), 1, "the first answer stops it: {prompts:?}");
    let asked_about = prompts[0].destination_path.clone();
    assert!(
        matches!(
            &error,
            WriteOperationError::NameTooLong { path } | WriteOperationError::InvalidName { path, .. }
                if *path == asked_about
        ),
        "got {error:?}"
    );
    for (source, fits) in &seeded.files {
        if !fits {
            assert!(seeded.source.exists(source).await, "{} must stay", source.as_str());
        }
    }
}

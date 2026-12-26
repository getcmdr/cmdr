//! What an operation does to two files a server holds under one listed name, over the real thing:
//! macOS's `smbfs` and a Samba server (#2229). macOS lists `café` composed and decomposed under
//! one decomposed name, and every lookup reaches the composed file. Without the refusal
//! (`twin_names.rs`) a delete, move, rename, or copy of either row took the composed one and
//! reported done. Two levels down, where no start refuses, the operation leaves the unreachable
//! file where it is, does the rest, and names it (`out_of_reach.rs`, #2283); each engine's own cell
//! over a played mount is `deep_twins_tests.rs`.
//!
//! ❗ HAND-RUN: only a Mac with a share mounted can answer it, and no lane mounts one. Each door's
//! own cell is `twin_names_tests.rs`. Use a container of your own, ❌ never a real server, seed it
//! afresh for each run, and unmount after:
//!
//! ```sh
//! docker run -d --rm --name twins -p 127.0.0.1:21229:445 smb-consumer-smb-consumer-guest
//! docker exec twins sh -c 'umask 0; cd /shares/public && rm -rf twins && mkdir twins && cd twins &&
//!   for d in delete move rename copy undo; do mkdir $d; echo composed > "$(printf "$d/caf\303\251.txt")";
//!   echo decomposed-one > "$(printf "$d/cafe\314\201.txt")"; done;
//!   mkdir alone out; echo decomposed-one > "$(printf "alone/cafe\314\201.txt")";
//!   for d in delete move merge server copy zip sync; do o=deep/$d/letters/old; mkdir -p $o; echo plain > $o/plain.txt;
//!   echo composed > "$(printf "$o/caf\303\251.txt")"; echo decomposed-one > "$(printf "$o/cafe\314\201.txt")"; done;
//!   mkdir -p deep/into/letters/old deep/out; echo decomposed-one > "$(printf "deep/into/letters/old/cafe\314\201.txt")";
//!   o=deep/lone/letters/old; mkdir -p $o; echo plain > $o/plain.txt; echo decomposed-one > "$(printf "$o/cafe\314\201.txt")";
//!   o=deep/folders/letters/old; for n in "caf\303\251" "cafe\314\201"; do mkdir -p "$(printf "$o/$n")";
//!   echo inside > "$(printf "$o/$n")/inside.txt"; done; mkdir deep/zips; echo old > "$(printf "deep/zips/cafe\314\201.zip")"'
//! mkdir /tmp/twins && mount_smbfs -N -o nobrowse //guest@127.0.0.1:21229/public /tmp/twins
//! CMDR_MOUNTED_SHARE=/private/tmp/twins cargo nextest run -p cmdr-operations --run-ignored ignored-only \
//!   -E 'test(mounted_twins_test::)'
//! umount /tmp/twins && docker stop twins
//! ```

use std::os::unix::fs::{DirEntryExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume as _};
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::event_sinks::CollectorEventSink;
use crate::mutation_error::MutationError;
use crate::source_binding::SourceFingerprint;
use crate::synchronize::{SyncDeleteHow, SyncRun, SyncSide, SyncStep};
use crate::target_binding::TargetExpectation;
use crate::testing::{TestOperationLog, TestOperations, app_path_of, rename_target};
use crate::types::{
    ConflictResolution, SpaceShortfall, VolumeCopyConfig, WriteCompleteEvent, WriteOperationConfig, WriteOperationError,
};

const ROW: &str = "cafe\u{301}.txt";
const TYPED: &str = "caf\u{e9}.txt";

fn folder(name: &str) -> PathBuf {
    let share = std::env::var("CMDR_MOUNTED_SHARE").expect("CMDR_MOUNTED_SHARE names the mounted share");
    PathBuf::from(share).join("twins").join(name)
}

fn row(folder_name: &str) -> AppPathBuf {
    app_path_of(&folder(folder_name).join(ROW))
}

/// The server's own number for each file `folder` lists, which a listing gives and a `stat` can't:
/// a `stat` of either row answers for the composed file. Without the `._` companions macOS writes.
#[allow(
    clippy::disallowed_methods,
    reason = "a hand-run probe needs the raw inode of each listed entry"
)]
fn files_in(folder_name: &str) -> Vec<u64> {
    let mut files: Vec<u64> = std::fs::read_dir(folder(folder_name))
        .expect("the folder lists")
        .map(|entry| entry.expect("an entry"))
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with("._"))
        .map(|entry| entry.ino())
        .collect();
    files.sort_unstable();
    files
}

fn engine() -> TestOperations {
    let engine = TestOperations::new();
    engine.register_local_root();
    engine
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn neither_twin_can_be_deleted_moved_renamed_or_copied() {
    let engine = engine();
    let events = || Arc::new(CollectorEventSink::new());
    for name in ["delete", "move", "rename", "copy"] {
        let before = files_in(name);
        assert_eq!(before.len(), 2, "{name}: seed the share first");
        assert_ne!(before[0], before[1], "{name}: two files on the server");
        let reached = std::fs::symlink_metadata(folder(name).join(ROW))
            .expect("one opens")
            .ino();
        assert!(before.contains(&reached), "{name}: one name reaches one of them");

        let out = folder("out").to_string_lossy().into_owned();
        let (root, config) = ("root".to_string(), VolumeCopyConfig::default());
        let refused = match name {
            "delete" => (engine)
                .delete_files_start(
                    events(),
                    vec![row(name)],
                    WriteOperationConfig::default(),
                    None,
                    Initiator::User,
                    None,
                )
                .await
                .err(),
            "move" => (engine)
                .start_volume_move(
                    events(),
                    root.clone(),
                    vec![row(name)],
                    root,
                    out,
                    config,
                    Initiator::User,
                    None,
                )
                .await
                .err(),
            "copy" => (engine)
                .start_volume_copy(
                    events(),
                    root.clone(),
                    vec![row(name)],
                    root,
                    out,
                    config,
                    Initiator::User,
                    None,
                )
                .await
                .err(),
            _ => {
                let to = rename_target(&app_path_of(&folder(name).join("renamed.txt")));
                let renamed = engine.rename_managed(row(name), to, false, root, Initiator::User).await;
                assert!(
                    matches!(renamed, Err(MutationError::SharesItsName { .. })),
                    "{renamed:?}"
                );
                assert_eq!(files_in(name), before);
                continue;
            }
        };
        assert!(
            matches!(refused, Some(WriteOperationError::SharesItsName { .. })),
            "{name}: {refused:?}"
        );
        assert_eq!(files_in(name), before, "{name}: both are still there");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn nothing_lands_beside_a_file_the_mount_cannot_open() {
    let engine = engine();
    let before = files_in("alone");
    assert_eq!(before.len(), 1, "seed the share first");
    let from = TestDir::new("mounted-twins-source");
    std::fs::write(from.join(TYPED), b"incoming").expect("a file to bring");
    let root = "root".to_string();
    let copied = (engine)
        .start_volume_copy(
            Arc::new(CollectorEventSink::new()),
            root.clone(),
            vec![app_path_of(&from.join(TYPED))],
            root.clone(),
            folder("alone").to_string_lossy().into_owned(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await;
    assert!(
        matches!(copied, Err(WriteOperationError::NameOutOfReach { .. })),
        "{copied:?}"
    );
    let created = (engine)
        .create_file_managed(Some(root), app_path_of(&folder("alone")), TYPED.into(), Initiator::User)
        .await;
    assert!(
        matches!(created, Err(MutationError::NameOutOfReach { .. })),
        "{created:?}"
    );
    assert_eq!(files_in("alone"), before);
}

/// An undo goes through the same lookup its operation did, so it takes back that very file: here
/// one moved out of the folder before its twin arrived, which the refusal never saw.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn an_undo_puts_back_the_file_its_operation_took() {
    let before = files_in("undo");
    assert_eq!(before.len(), 2, "seed the share first");
    let log = TestOperationLog::opened("mounted-twins-undo");
    let engine = TestOperations::journaling_into(&log);
    engine.register_local_root();
    // The engine body moves it, one layer below the start that would refuse, as an operation from
    // before the refusal did.
    let taken = std::fs::symlink_metadata(folder("undo").join(ROW))
        .expect("one opens")
        .ino();
    let events = Arc::new(CollectorEventSink::new());
    let state = engine.new_state();
    let id = OperationId::from_wire("undo-me");
    crate::journal::open_local_op(
        state.scope(),
        &id,
        cmdr_operation_log::types::OpKind::Move,
        Initiator::User,
        1,
        Some("root"),
    );
    crate::transfer::move_op::move_files_with_progress_inner(
        &*events,
        "undo-me",
        &state,
        &[folder("undo").join(ROW)],
        &folder("out"),
        &WriteOperationConfig::default(),
    )
    .expect("the engine itself moves it");
    crate::journal::finalize_op_recorded(
        state.scope(),
        cmdr_operation_log::types::OpKind::Move,
        cmdr_operation_log::types::ExecutionStatus::Done,
        &state.endings,
    );
    assert_eq!(files_in("undo").len(), 1);

    log.writer().flush_blocking().expect("the journal flushes");
    let report = engine
        .undo_operations(&[id], Initiator::User, Arc::new(CollectorEventSink::new()))
        .await;
    assert_eq!((report.restored, report.skipped), (1, 0), "{report:?}");
    assert_eq!(files_in("undo"), before, "both are there again");
    let back = std::fs::symlink_metadata(folder("undo").join(ROW))
        .expect("one opens")
        .ino();
    assert_eq!(back, taken, "the one that went came back");
}

// Two levels down (#2283).

const FOLDER_ROW: &str = "cafe\u{301}";
/// A cap on a hung share, ❌ never a measure.
const PATIENCE: Duration = Duration::from_secs(120);

/// What a case's picked folder holds two levels down.
fn old(case: &str) -> String {
    format!("deep/{case}/letters/old")
}

fn picked(case: &str) -> AppPathBuf {
    app_path_of(&folder("deep").join(case).join("letters"))
}

/// The number of the file a lookup of the row reaches in `folder_name`.
fn reached(folder_name: &str, row: &str) -> u64 {
    std::fs::symlink_metadata(folder(folder_name).join(row))
        .expect("one opens")
        .ino()
}

/// The number of the one no lookup reaches, beside the one that opens.
fn unreached(folder_name: &str, row: &str) -> u64 {
    let reached = reached(folder_name, row);
    let plain = std::fs::symlink_metadata(folder(folder_name).join("plain.txt")).map(|found| found.ino());
    let mut others: Vec<u64> = files_in(folder_name)
        .into_iter()
        .filter(|file| *file != reached && plain.as_ref().ok() != Some(file))
        .collect();
    assert_eq!(others.len(), 1, "{folder_name}: seed the share first");
    others.remove(0)
}

/// Waits for the operation's end, and answers what it said, which names `row` once.
async fn said(events: &Arc<CollectorEventSink>, row: &str, taken: bool) -> WriteCompleteEvent {
    let waiting = Arc::clone(events);
    wait_until_async(PATIENCE, "the operation settles", move || {
        !waiting.settled.lock_ignore_poison().is_empty()
    })
    .await;
    if let Some(error) = events.errors.lock_ignore_poison().first() {
        panic!("it stopped: {:?}", error.error);
    }
    assert_eq!(events.conflicts.lock_ignore_poison().len(), 0, "nothing to ask about");
    let complete = events
        .complete
        .lock_ignore_poison()
        .first()
        .cloned()
        .expect("it completes");
    let report = complete.out_of_reach.clone().expect("it says what stayed");
    let items = if taken { report.names_taken } else { report.unreached }.expect("of this kind");
    assert_eq!((items.item_count, items.named[0].name.as_str()), (1, row));
    complete
}

async fn moved(engine: &TestOperations, case: &str, to: &str, into: String) -> Arc<CollectorEventSink> {
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Rename,
        ..VolumeCopyConfig::default()
    };
    (engine)
        .start_volume_move(
            Arc::clone(&events) as _,
            "root".into(),
            vec![picked(case)],
            to.into(),
            into,
            config,
            Initiator::User,
            None,
        )
        .await
        .expect("it starts");
    events
}

async fn copied(engine: &TestOperations, source: AppPathBuf, into: &Path) -> Arc<CollectorEventSink> {
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Overwrite,
        ..VolumeCopyConfig::default()
    };
    (engine)
        .start_volume_copy(
            Arc::clone(&events) as _,
            "root".into(),
            vec![source],
            "root".into(),
            into.to_string_lossy().into_owned(),
            config,
            Initiator::User,
            None,
        )
        .await
        .expect("it starts");
    events
}

/// The names `dir`, on this Mac's own disk, holds, sorted.
#[allow(clippy::disallowed_methods, reason = "a test's own folder")]
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("the folder")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// To this Mac's own disk, to another server, and into a folder of the same share that merges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn a_deep_move_takes_the_twin_that_opens_and_leaves_the_other() {
    let engine = engine();
    let server = Arc::new(InMemoryVolume::new("server").with_space_info(10_000_000, 10_000_000));
    engine.volumes().register("server", Arc::clone(&server) as _);
    let disk = TestDir::new("mounted-deep-twins-move");
    let merges = folder("deep/out");
    std::fs::create_dir_all(merges.join("letters/old")).expect("a folder to merge into");
    for (case, to, into) in [
        ("move", "root", disk.to_path_buf()),
        ("server", "server", PathBuf::from("/")),
        ("merge", "root", merges.clone()),
    ] {
        let other = unreached(&old(case), ROW);
        let events = moved(&engine, case, to, into.to_string_lossy().into_owned()).await;
        let complete = said(&events, ROW, false).await;
        assert_eq!(complete.out_of_reach.expect("said").folders_kept, 1, "{case}");
        assert_eq!(files_in(&old(case)), [other], "{case}: it alone stayed, itself");
    }
    assert_eq!(names_in(&disk.join("letters/old")), [ROW, "plain.txt"], "each once");
    assert_eq!(files_in("deep/out/letters/old").len(), 2, "each once");
    let there = server
        .list_directory(&crate::testing::app_path_buf("/letters/old"), None)
        .await
        .expect("it arrived");
    assert_eq!(there.len(), 2, "each once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn a_deep_delete_leaves_what_no_lookup_finds_and_says_so() {
    let engine = engine();
    let lone = files_in(&old("lone"));
    let plain = reached(&old("lone"), "plain.txt");
    let lone: Vec<u64> = lone.into_iter().filter(|file| *file != plain).collect();
    for (case, row, stays) in [
        ("delete", ROW, vec![unreached(&old("delete"), ROW)]),
        ("folders", FOLDER_ROW, vec![unreached(&old("folders"), FOLDER_ROW)]),
        ("lone", ROW, lone),
    ] {
        let events = Arc::new(CollectorEventSink::new());
        (engine)
            .delete_files_start(
                Arc::clone(&events) as _,
                vec![picked(case)],
                WriteOperationConfig::default(),
                None,
                Initiator::User,
                None,
            )
            .await
            .expect("it starts");
        said(&events, row, false).await;
        assert_eq!(files_in(&old(case)), stays, "{case}: it alone stayed, itself");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn a_deep_copy_and_a_compress_say_what_they_left_out() {
    let engine = engine();
    let disk = TestDir::new("mounted-deep-twins-copy");
    let before = files_in(&old("copy"));
    said(&copied(&engine, picked("copy"), &disk).await, ROW, false).await;
    assert_eq!(names_in(&disk.join("letters/old")), [ROW, "plain.txt"], "each once");
    assert_eq!(files_in(&old("copy")), before);

    let compress = |to: PathBuf, events: Arc<CollectorEventSink>| {
        engine.start_volume_compress(
            events,
            "root".into(),
            vec![picked("zip")],
            "root".into(),
            app_path_of(&to).wire().into_owned(),
            VolumeCopyConfig::default(),
            None,
            Initiator::User,
        )
    };
    let events = Arc::new(CollectorEventSink::new());
    (compress(disk.join("letters.zip"), Arc::clone(&events)).await).expect("it starts");
    said(&events, ROW, false).await;

    let zips = files_in("deep/zips");
    let refused = compress(
        folder("deep/zips").join("caf\u{e9}.zip"),
        Arc::new(CollectorEventSink::new()),
    );
    let refused = refused.await;
    assert!(
        matches!(refused, Err(WriteOperationError::NameOutOfReach { .. })),
        "{refused:?}"
    );
    assert_eq!(files_in("deep/zips"), zips, "no second archive that looks the same");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn a_merge_adds_no_look_alike() {
    let engine = engine();
    let disk = TestDir::new("mounted-deep-twins-merge");
    std::fs::create_dir_all(disk.join("letters/old")).expect("a folder to bring");
    std::fs::write(disk.join("letters/old").join(TYPED), b"incoming").expect("a file to bring");
    let before = files_in("deep/into/letters/old");
    assert_eq!(before.len(), 1, "seed the share first");
    let events = copied(&engine, app_path_of(&disk.join("letters")), &folder("deep/into")).await;
    said(&events, TYPED, true).await;
    assert_eq!(files_in("deep/into/letters/old"), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn a_sync_leaves_the_pair_and_does_the_rest() {
    let engine = engine();
    let disk = TestDir::new("mounted-deep-twins-sync");
    let shared = folder(&old("sync"));
    let before = files_in(&old("sync"));
    let plain = reached(&old("sync"), "plain.txt");
    let delete = |rel_path: &str| SyncStep::Delete {
        side: SyncSide::Left,
        rel_path: rel_path.into(),
        how: SyncDeleteHow::Permanent,
        target: TargetExpectation::File {
            size: None,
            modified: None,
        },
        size_hint: None,
        replacement: None,
    };
    let copy = SyncStep::Copy {
        from: SyncSide::Left,
        rel_path: ROW.into(),
        landing_rel_path: None,
        overwrite: false,
        source: SourceFingerprint::capture_local(&shared.join(ROW)).expect("one opens"),
        target: TargetExpectation::Absent,
        size_hint: None,
        replacement: None,
    };
    let run = SyncRun {
        left_volume_id: "root".into(),
        left_root: app_path_of(&shared),
        right_volume_id: "root".into(),
        right_root: app_path_of(&disk),
        steps: vec![delete(ROW), delete("plain.txt"), copy],
        progress_interval_ms: 50,
        space_shortfall: SpaceShortfall::Refuse,
        accept_hidden_links: false,
    };
    let events = Arc::new(CollectorEventSink::new());
    (engine.start_sync(Arc::clone(&events) as _, run, Initiator::User).await).expect("it starts");
    said(&events, ROW, false).await;
    let both: Vec<u64> = before.into_iter().filter(|file| *file != plain).collect();
    assert_eq!(files_in(&old("sync")), both, "neither of the pair went");
    assert_eq!(std::fs::read(disk.join(ROW)).expect("copied"), b"composed\n");
}

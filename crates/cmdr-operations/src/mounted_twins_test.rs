//! What an operation does to two files a server holds under one listed name, over the real thing:
//! macOS's `smbfs` and a Samba server (#2229). macOS lists `café` composed and decomposed under
//! one decomposed name, and every lookup reaches the composed file. Without the refusal
//! (`twin_names.rs`) a delete, move, rename, or copy of either row took the composed one and
//! reported done.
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
//!   mkdir alone out; echo decomposed-one > "$(printf "alone/cafe\314\201.txt")"'
//! mkdir /tmp/twins && mount_smbfs -N -o nobrowse //guest@127.0.0.1:21229/public /tmp/twins
//! CMDR_MOUNTED_SHARE=/private/tmp/twins cargo nextest run -p cmdr-operations --run-ignored ignored-only \
//!   -E 'test(mounted_twins_test::)'
//! umount /tmp/twins && docker stop twins
//! ```

use std::os::unix::fs::{DirEntryExt, MetadataExt};
use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::TestDir;
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::event_sinks::CollectorEventSink;
use crate::mutation_error::MutationError;
use crate::testing::{TestOperationLog, TestOperations, app_path_of, rename_target};
use crate::types::{VolumeCopyConfig, WriteOperationConfig, WriteOperationError};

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
        matches!(copied, Err(WriteOperationError::DestinationExists { .. })),
        "{copied:?}"
    );
    let created = (engine)
        .create_file_managed(Some(root), app_path_of(&folder("alone")), TYPED.into(), Initiator::User)
        .await;
    assert!(
        matches!(created, Err(MutationError::AlreadyExists { .. })),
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
    crate::journal::finalize_op(
        state.scope(),
        cmdr_operation_log::types::OpKind::Move,
        cmdr_operation_log::types::ExecutionStatus::Done,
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

//! A move over an existing file inside one share is one rename (`#445`): what's at the name while
//! the server has the request, and who the file there belongs to once a cut-off one is settled.
//!
//! No Docker: `cmdr-smb`'s in-memory server stops at the rename, on either side of it. What a real
//! server makes of the same frames is the `smb_integration_*` cells' to say.

use super::network_semantics_test_support::a_same_server_move_replaces_the_clashing_files;
use super::suite_host;

use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::testing::{
    CollectorEventSink, TestOperations, app_path_of, move_within_same_volume_with_progress, new_operation_state,
};
use cmdr_operations::{ConflictResolution, VolumeCopyConfig, WriteOperationError};
use cmdr_smb::volume::testing::memory_server::{HeldRequest, Hold, HoldAt, MemorySmbServer, Rule};
use cmdr_smb::volume::{MountAnchor, SmbConnectionParams, connect_smb_volume};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;

const DOCS: &str = "docs";
const OLD: &[u8] = b"the old file";
const NEW: &[u8] = b"the moved file's bytes";
/// The file that moves, and the one it replaces.
const FROM: &str = "note.txt";
const TO: &str = "inbox/note.txt";
/// Just inside the 8 s nextest gives a test, so a cell says which moment never came.
const WAIT: Duration = Duration::from_secs(7);

struct Share {
    server: Arc<MemorySmbServer>,
    volume: Arc<dyn Volume>,
}

impl Share {
    async fn with_a_clash() -> Self {
        let server = Arc::new(MemorySmbServer::start(&[DOCS]).await);
        server.put_file(DOCS, FROM, NEW);
        server.put_file(DOCS, TO, OLD);
        let volume = connect_smb_volume(
            DOCS,
            MountAnchor::at_share_root("/Volumes/docs"),
            &cmdr_fs::testing::test_volume_id(&format!("smb-same-share-move-{}", server.port())),
            SmbConnectionParams::new("127.0.0.1", DOCS, server.port(), None, None),
            suite_host::volume_host(),
        )
        .await
        .expect("a guest gets in");
        Self {
            server,
            volume: Arc::new(volume),
        }
    }

    /// Moves [`FROM`] over [`TO`].
    fn overwrite(&self) -> JoinHandle<Result<(), WriteOperationError>> {
        let volume = Arc::clone(&self.volume);
        tokio::spawn(async move {
            let engine = TestOperations::new();
            let state = Arc::new(new_operation_state(&engine, Duration::from_millis(50)));
            let _op = engine.register_state("smb-same-share-move", Arc::clone(&state));
            move_within_same_volume_with_progress(
                Arc::new(CollectorEventSink::new()),
                &OperationId::from_wire("smb-same-share-move"),
                &state,
                volume,
                &[app_path_of(&Path::new("/Volumes/docs").join(FROM))],
                &app_path_of(Path::new("/Volumes/docs/inbox")),
                &VolumeCopyConfig {
                    conflict_resolution: ConflictResolution::Overwrite,
                    ..VolumeCopyConfig::default()
                },
            )
            .await
        })
    }

    fn at_the_name(&self) -> Option<Vec<u8>> {
        self.server.file(DOCS, TO)
    }

    /// The moved file is at the name, and nothing of Cmdr's is anywhere.
    fn assert_moved(&self) {
        assert_eq!(self.at_the_name().as_deref(), Some(NEW));
        assert_eq!(self.server.paths(DOCS), ["inbox", TO]);
    }
}

async fn reached(hold: &Hold) {
    tokio::time::timeout(WAIT, hold.reached())
        .await
        .expect("the move gets to its rename");
}

async fn ends(moving: JoinHandle<Result<(), WriteOperationError>>) -> Result<(), WriteOperationError> {
    tokio::time::timeout(WAIT, moving)
        .await
        .expect("the move ends")
        .expect("the move doesn't panic")
}

/// The cell the real servers run too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_and_a_merge_replace_the_clashing_files() {
    let share = Share::with_a_clash().await;
    a_same_server_move_replaces_the_clashing_files(Arc::clone(&share.volume), PathBuf::from("/Volumes/docs/cell"))
        .await;
}

/// The first rename out is the one that replaces, and on either side of it a whole file is at the
/// name, with no third name beside it. The server then goes away with the answer unsaid.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replace_the_server_never_answered_lands_once() {
    for (at, there) in [(HoldAt::BeforeItHappens, OLD), (HoldAt::BeforeTheAnswer, NEW)] {
        let share = Share::with_a_clash().await;
        let hold = share.server.hold(HeldRequest::Rename, "", 0, at);
        let moving = share.overwrite();
        reached(&hold).await;
        assert_eq!(share.at_the_name().as_deref(), Some(there), "{at:?}");
        assert!(
            share.server.paths(DOCS).iter().all(|path| !path.contains(".cmdr-")),
            "{at:?}"
        );

        share.server.restart().await;
        drop(hold);
        ends(moving)
            .await
            .unwrap_or_else(|e| panic!("{at:?}: the share came back: {e:?}"));
        share.assert_moved();
    }
}

/// Somebody saved a new file at the name while the share was away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_strangers_file_at_the_name_after_the_drop_stays() {
    let share = Share::with_a_clash().await;
    let hold = share.server.hold(HeldRequest::Rename, "", 0, HoldAt::BeforeItHappens);
    let moving = share.overwrite();
    reached(&hold).await;
    share.server.put_file(DOCS, TO, b"theirs");
    share.server.restart().await;
    drop(hold);

    let clash = ends(moving).await.expect_err("the name is taken");
    assert!(
        matches!(clash, WriteOperationError::DestinationExists { .. }),
        "{clash:?}"
    );
    assert_eq!(share.at_the_name().as_deref(), Some(&b"theirs"[..]));
    assert_eq!(share.server.file(DOCS, FROM).as_deref(), Some(NEW));
}

/// A server that numbers every file 0 can't prove two files are two, so the old one goes aside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_numbers_no_files_takes_two_steps() {
    let share = Share::with_a_clash().await;
    share.server.now(Rule::NumbersNoFiles);
    assert_eq!(
        share
            .volume
            .reached_node(&app_path_of(&Path::new("/Volumes/docs").join(TO)))
            .await,
        None
    );

    let hold = share.server.hold(HeldRequest::Rename, "", 0, HoldAt::BeforeTheAnswer);
    let moving = share.overwrite();
    reached(&hold).await;
    assert_eq!(share.at_the_name(), None, "the old file went aside first");
    hold.release();
    ends(moving).await.expect("it lands");
    share.assert_moved();
}

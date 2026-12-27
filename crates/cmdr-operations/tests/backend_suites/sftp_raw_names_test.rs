//! Files on an SFTP server whose names aren't UTF-8, through the whole engine (#193): copied
//! off, copied back, moved, deleted, and undone out of the operation log. Two of them differ
//! in one invalid byte and read alike, and a third holds the name a lossy spelling of either
//! would give, so an operation that lost a byte anywhere touches a file it wasn't asked to.
//!
//! Everything here is named by app path, ❌ not through the suite's `std::path` helpers: those
//! read a name's text, where an escape would come out as the file literally named with it.
//! The backend's own requests, byte for byte: `cmdr-sftp`'s `raw_names_test.rs`.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppName, AppNameBuf, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume};
use cmdr_operation_log::rollback::{execute_rollback, rollback_operation};
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::testing::{
    CollectorEventSink, Reversal, TestOperationLog, delete_volume_files_for_test, new_operation_state,
};
use cmdr_operations::{Operations, VolumeCopyConfig, WriteOperationConfig};

use super::network_transfer_test_support::budget;
use super::sftp_test_support::{SftpFixture, fixture_on};
use super::suite_host::{engine_journaling_into, suite_engine, volume_lookup, volumes};

/// The folder everything sits in: `día` in latin-1.
const FOLDER: &[u8] = b"d\xEDa";
const E_ACUTE: &[u8] = b"caf\xE9.txt";
const E_GRAVE: &[u8] = b"caf\xE8.txt";
/// What a lossy spelling of either would name.
const LOSSY: &[u8] = "caf\u{FFFD}.txt".as_bytes();

fn name(bytes: &[u8]) -> AppNameBuf {
    AppNameBuf::from_native_bytes(bytes).expect("a name")
}

fn under(dir: &AppPath, bytes: &[u8]) -> AppPathBuf {
    dir.join(&name(bytes)).expect("joins")
}

/// What `dir` holds: every entry's own bytes, and a file's contents.
async fn holds(volume: &dyn Volume, dir: &AppPath) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut found = Vec::new();
    for row in volume.list_directory(dir, None).await.expect("lists") {
        let mut contents = Vec::new();
        if !row.is_directory {
            let mut stream = volume.open_read_stream(&row.path).await.expect("opens");
            while let Some(chunk) = stream.next_chunk().await {
                contents.extend(chunk.expect("a chunk"));
            }
        }
        let row_name: &AppName = &row.name;
        found.push((row_name.to_native_bytes().expect("bytes").into_owned(), contents));
    }
    found.sort();
    found
}

fn all_three() -> Vec<(Vec<u8>, Vec<u8>)> {
    vec![
        (E_GRAVE.to_vec(), b"grave".to_vec()),
        (E_ACUTE.to_vec(), b"acute".to_vec()),
        (LOSSY.to_vec(), b"literal".to_vec()),
    ]
}

async fn seed(volume: &dyn Volume, parent: &AppPath) -> AppPathBuf {
    let folder = under(parent, FOLDER);
    volume.create_directory(&folder).await.expect("the folder");
    for (file, contents) in all_three() {
        volume
            .create_file(&under(&folder, &file), &contents)
            .await
            .expect("a file");
    }
    assert_eq!(holds(volume, &folder).await, sorted(all_three()));
    folder
}

fn sorted(mut files: Vec<(Vec<u8>, Vec<u8>)>) -> Vec<(Vec<u8>, Vec<u8>)> {
    files.sort();
    files
}

async fn empty_out(volume: &dyn Volume, dir: &AppPath) {
    for row in volume.list_directory(dir, None).await.unwrap_or_default() {
        if row.is_directory {
            Box::pin(empty_out(volume, &row.path)).await;
        } else {
            let _ = volume.delete(&row.path).await;
        }
    }
    let _ = volume.delete(dir).await;
}

/// A scratch folder on the server `what` names, as an app path.
async fn server(on: SftpFixture, what: &str) -> (Arc<dyn Volume>, AppPathBuf) {
    let (remote, dir) = fixture_on(on, what).await;
    let dir = super::network_transfer_test_support::place_on(remote.as_ref(), &dir);
    (remote, dir)
}

/// An engine with a log of its own, and the volumes it finds by id.
struct Rig {
    engine: Operations,
    log: TestOperationLog,
    label: String,
}

impl Rig {
    fn new(label: &str) -> Self {
        let label = format!("{label}-{}", std::process::id());
        let log = TestOperationLog::new(&label);
        Self {
            engine: engine_journaling_into(&log),
            log,
            label,
        }
    }

    fn register(&self, end: &str, volume: &Arc<dyn Volume>) -> String {
        let id = format!("{}-{end}", self.label);
        volumes().register(&test_volume_id(&id), Arc::clone(volume));
        id
    }

    /// Copies or moves `sources` into `dest` to the end, and gives the operation's id.
    async fn run(&self, moving: bool, (from, to): (&str, &str), sources: Vec<AppPathBuf>, dest: &AppPath) -> String {
        let collector = Arc::new(CollectorEventSink::new());
        let config = VolumeCopyConfig::default();
        let dest = dest.wire().into_owned();
        let (from, to) = (test_volume_id(from), test_volume_id(to));
        let started = if moving {
            let start = self.engine.start_volume_move(
                collector.clone(),
                from,
                sources,
                to,
                dest,
                config,
                Initiator::User,
                None,
            );
            start.await
        } else {
            let start = self.engine.start_volume_copy(
                collector.clone(),
                from,
                sources,
                to,
                dest,
                config,
                Initiator::User,
                None,
            );
            start.await
        };
        let started = started.expect("starts");
        wait_until_async(budget(Duration::from_secs(6)), "the transfer to settle", || {
            !collector.settled.lock_ignore_poison().is_empty()
        })
        .await;
        let errors = collector.errors.lock_ignore_poison().clone();
        assert!(errors.is_empty(), "{errors:?}");
        started.operation_id
    }

    async fn undo(&self, operation: &str) {
        let writer = self.log.writer();
        writer.flush_blocking().expect("the journal flushes");
        let plan = rollback_operation(volume_lookup(), writer, &OperationId::from_wire(operation), |_| Ok(()))
            .unwrap_or_else(|refusal| panic!("it must reverse: {refusal:?}"));
        let reversal = Reversal::on(&self.engine, &self.label);
        let report = execute_rollback(
            volume_lookup(),
            writer,
            &plan.original,
            &plan.inverse_op_id,
            Initiator::User,
            reversal.runner(),
        )
        .await;
        assert_eq!(report.skipped, 0, "{report:?}");
    }
}

async fn copied_off_and_back_then_undone(on: SftpFixture, what: &str) {
    let (remote, dir) = server(on, what).await;
    let folder = seed(remote.as_ref(), &dir).await;
    let back = under(&dir, b"back");
    remote.create_directory(&back).await.expect("a folder to copy into");
    let elsewhere: Arc<dyn Volume> = Arc::new(
        InMemoryVolume::new("elsewhere")
            .with_space_info(10_000_000, 10_000_000)
            .with_backend_kind(BackendKind::Sftp)
            .with_own_alphabet_only(),
    );
    let away = AppPathBuf::from_text("/away").expect("a path");
    elsewhere.create_directory(&away).await.expect("a folder to copy into");
    let rig = Rig::new(what);
    let (here, there) = (rig.register("server", &remote), rig.register("elsewhere", &elsewhere));

    rig.run(false, (&here, &there), vec![folder.clone()], &away).await;
    let off = under(&away, FOLDER);
    assert_eq!(holds(elsewhere.as_ref(), &off).await, sorted(all_three()), "copied off");

    let copy = rig.run(false, (&there, &here), vec![off], &back).await;
    assert_eq!(
        holds(remote.as_ref(), &under(&back, FOLDER)).await,
        sorted(all_three()),
        "copied back"
    );

    rig.undo(&copy).await;
    assert_eq!(
        holds(remote.as_ref(), &back).await,
        vec![],
        "the undo took its copies away"
    );
    assert_eq!(
        holds(remote.as_ref(), &folder).await,
        sorted(all_three()),
        "and nothing of the originals"
    );

    empty_out(remote.as_ref(), &dir).await;
    volumes().unregister(&here);
    volumes().unregister(&there);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_names_that_arent_utf8_copy_off_and_back_and_undo() {
    copied_off_and_back_then_undone(SftpFixture::Stock, "raw-names-copy").await;
}

/// The same on the server without `posix-rename@openssh.com`, where a landing is a plain rename.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_names_that_arent_utf8_copy_off_and_back_without_posix_rename() {
    copied_off_and_back_then_undone(SftpFixture::NoPosixRename, "raw-names-copy-plain").await;
}

/// Two of them move in beside the third's look-alike without a clash, and the undo puts each
/// home under its own bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_name_that_isnt_utf8_moves_within_the_server_and_undoes() {
    let (remote, dir) = server(SftpFixture::Stock, "raw-names-move").await;
    let folder = seed(remote.as_ref(), &dir).await;
    let into = under(&dir, b"into");
    remote.create_directory(&into).await.expect("a folder to move into");
    remote
        .create_file(&under(&into, E_GRAVE), b"theirs")
        .await
        .expect("a look-alike");
    let rig = Rig::new("raw-names-move");
    let id = rig.register("server", &remote);

    let picked = vec![under(&folder, E_ACUTE), under(&folder, LOSSY)];
    let moved = rig.run(true, (&id, &id), picked, &into).await;
    assert_eq!(
        holds(remote.as_ref(), &into).await,
        vec![
            (E_GRAVE.to_vec(), b"theirs".to_vec()),
            (E_ACUTE.to_vec(), b"acute".to_vec()),
            (LOSSY.to_vec(), b"literal".to_vec())
        ],
        "no clash with the look-alike, which keeps its bytes"
    );

    rig.undo(&moved).await;
    assert_eq!(holds(remote.as_ref(), &folder).await, sorted(all_three()));
    assert_eq!(
        holds(remote.as_ref(), &into).await,
        vec![(E_GRAVE.to_vec(), b"theirs".to_vec())]
    );

    empty_out(remote.as_ref(), &dir).await;
    volumes().unregister(&id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_deleting_a_name_that_isnt_utf8_spares_its_look_alikes() {
    let (remote, dir) = server(SftpFixture::Stock, "raw-names-delete").await;
    let folder = seed(remote.as_ref(), &dir).await;
    let rig = Rig::new("raw-names-delete");
    let id = rig.register("server", &remote);

    let delete = async |path: AppPathBuf, label: &str| {
        delete_volume_files_for_test(
            Arc::clone(&remote),
            &test_volume_id(&id),
            &CollectorEventSink::new(),
            &OperationId::from_wire(label),
            &Arc::new(new_operation_state(suite_engine(), Duration::ZERO)),
            &[path],
            &WriteOperationConfig::default(),
        )
        .await
        .expect("deletes");
    };
    delete(under(&folder, E_ACUTE), "raw-names-delete-one").await;
    assert_eq!(
        holds(remote.as_ref(), &folder).await,
        vec![
            (E_GRAVE.to_vec(), b"grave".to_vec()),
            (LOSSY.to_vec(), b"literal".to_vec())
        ]
    );

    // And the folder, whose own name isn't UTF-8 either.
    delete(folder, "raw-names-delete-folder").await;
    assert_eq!(holds(remote.as_ref(), &dir).await, vec![]);

    empty_out(remote.as_ref(), &dir).await;
    volumes().unregister(&id);
}

/// A Mac's disk refuses a name that isn't UTF-8. The copy asks about that file, says it's its
/// NAME, and takes the rest; nothing lands under a look-alike. No server needed: any source
/// with such a name will do.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mac_disk_refuses_a_name_that_isnt_utf8_and_says_so() {
    use super::suite_host::volume_host;
    use cmdr_fs::testing::TestDir;
    use cmdr_local::LocalVolume;
    use cmdr_operations::ConflictResolution;

    let source: Arc<dyn Volume> = Arc::new(
        InMemoryVolume::new("server")
            .with_space_info(10_000_000, 10_000_000)
            .with_backend_kind(BackendKind::Sftp),
    );
    let from = AppPathBuf::from_text("/from").expect("a path");
    source.create_directory(&from).await.expect("a folder");
    let (refused, fine) = (under(&from, E_ACUTE), under(&from, b"plain.txt"));
    source.create_file(&refused, b"acute").await.expect("a file");
    source.create_file(&fine, b"plain").await.expect("a file");
    let disk = TestDir::new("raw_names_mac");
    let local: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder("Local", &*disk, volume_host()));
    let rig = Rig::new("raw-names-mac");
    let (here, there) = (rig.register("server", &source), rig.register("disk", &local));

    let collector = Arc::new(CollectorEventSink::new());
    let started = rig
        .engine
        .start_volume_copy(
            collector.clone(),
            test_volume_id(&here),
            vec![refused, fine],
            test_volume_id(&there),
            local.root().wire().into_owned(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("starts");
    wait_until_async(budget(Duration::from_secs(6)), "the question about the name", || {
        !collector.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    let question = collector.conflicts.lock_ignore_poison()[0].clone();
    assert!(question.refused_name.is_some(), "it asks about the NAME: {question:?}");
    rig.engine.resolve_write_conflict(
        &OperationId::from_wire(&started.operation_id),
        question.conflict_id,
        ConflictResolution::Skip,
        false,
    );
    wait_until_async(budget(Duration::from_secs(6)), "the copy to settle", || {
        !collector.settled.lock_ignore_poison().is_empty()
    })
    .await;

    let landed: Vec<_> = std::fs::read_dir(&*disk)
        .expect("the disk")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(landed, ["plain.txt"]);
    volumes().unregister(&here);
    volumes().unregister(&there);
}

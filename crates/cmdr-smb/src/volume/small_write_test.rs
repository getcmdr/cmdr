//! What a one-frame write that failed leaves at a real name, for each answer smb2 gives
//! about the file it made (`smb2::Leftover`): Cmdr deletes by name only on `Kept`. Against
//! the in-memory server. A whole copy over the same server is
//! `crates/cmdr-operations/tests/backend_suites/smb_small_upload_test.rs`.

use super::super::test_support::*;
use super::super::testing::memory_server::{HeldRequest, HoldAt, MemorySmbServer, Rule};
use super::super::{SmbConnectionParams, SmbVolume, build_session, connect_smb_volume};
use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use cmdr_fs::volume::{LandedWrite, StreamLength, StreamWritten, WriteMode};

const NAME: &str = "note.txt";
const BYTES: &[u8] = b"a note of some length";

fn at(path: &str) -> AppPathBuf {
    AppPathBuf::parse(&format!("/Volumes/docs/{path}"), PathFlavor::Posix).expect("a test path")
}

async fn docs() -> (MemorySmbServer, Arc<SmbVolume>) {
    let server = MemorySmbServer::start(&["docs"]).await;
    let share = connect_smb_volume(
        "docs",
        MountAnchor::at_share_root("/Volumes/docs"),
        &cmdr_fs::testing::test_volume_id(&format!("small-write-{}", server.port())),
        SmbConnectionParams::new("127.0.0.1", "docs", server.port(), None, None),
        VolumeHost::detached(),
    )
    .await
    .expect("a guest gets in");
    (server, Arc::new(share))
}

/// Writes the note straight to its real name, as a caller that doesn't stage does.
async fn write_at_the_name(share: &SmbVolume, mode: WriteMode) -> Result<StreamWritten, VolumeError> {
    let length = StreamLength::Known(BYTES.len() as u64);
    assert!(share.write_is_single_shot(length).await, "one frame");
    share
        .write_from_stream(&at(NAME), mode, length, inline_read_stream(BYTES.to_vec()), &|_| {
            std::ops::ControlFlow::Continue(())
        })
        .await
}

/// Starts a write of a new file that's going to fail.
fn failing_write(share: &Arc<SmbVolume>) -> tokio::task::JoinHandle<Result<StreamWritten, VolumeError>> {
    let share = Arc::clone(share);
    tokio::spawn(async move { write_at_the_name(&share, WriteMode::CreateNew).await })
}

/// What staging a small file costs: its two frames, and the stat every SMB write ends
/// with. No more than writing it straight at its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_small_upload_lands_in_two_frames() {
    let server = MemorySmbServer::start(&["docs"]).await;
    let params = SmbConnectionParams::new("127.0.0.1", "docs", server.port(), None, None);
    let (client, tree) = build_session(&params, None).await.expect("a guest gets in");
    // No watcher, whose stats would land in the count.
    let share = SmbVolume::new(
        "docs",
        MountAnchor::at_share_root("/Volumes/docs"),
        &cmdr_fs::testing::test_volume_id(&format!("small-write-{}", server.port())),
        params,
        client,
        tree,
        VolumeHost::detached(),
    );
    let length = StreamLength::Known(BYTES.len() as u64);
    let go_on = |_: cmdr_fs::volume::StreamWriteProgress| std::ops::ControlFlow::Continue(());

    let (requests, frames) = request_counts(&share).await;
    let source = inline_read_stream(BYTES.to_vec());
    let landed = share
        .write_and_land(&at("note.txt.cmdr-tmp-cost"), &at(NAME), length, source, &go_on)
        .await;
    let (requests_after, frames_after) = request_counts(&share).await;

    assert!(matches!(landed, Ok(LandedWrite::Landed(_))), "{landed:?}");
    assert_eq!(server.paths("docs"), [NAME]);
    assert_eq!((frames_after - frames, requests_after - requests), (3, 10));
}

/// A folder people may only add files to (a drop folder) says nothing about the folder beside
/// it, whose small files keep the staging that protects them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_refuses_staging_doesnt_end_it_next_door() {
    let (server, share) = docs().await;
    server.put_folder("docs", "drop");
    server.put_folder("docs", "mine");
    let go_on = |_: cmdr_fs::volume::StreamWriteProgress| std::ops::ControlFlow::Continue(());
    let send = async |name: &str| {
        let (temp, to) = (at(&format!("{name}.cmdr-tmp-x")), at(name));
        let length = StreamLength::Known(BYTES.len() as u64);
        let landed = share
            .write_and_land(&temp, &to, length, inline_read_stream(BYTES.to_vec()), &go_on)
            .await;
        assert_eq!(server.file("docs", name).as_deref(), Some(BYTES), "{name}: {landed:?}");
        matches!(landed, Ok(LandedWrite::Unstaged(_)))
    };

    server.now(Rule::NoDeleteRights);
    assert!(send("drop/one.txt").await, "it can't be staged there");
    server.no_longer(Rule::NoDeleteRights);

    assert!(send("drop/two.txt").await, "the folder is remembered");
    assert!(!send("mine/three.txt").await, "the one beside it isn't");
    assert!(!send("top.txt").await, "nor is the one above");
}

/// Only a server that won't open a file with the right to delete it, or won't rename it, may
/// send a small file straight to its name. A full disk, a quota, a lock, a temp name that's too
/// long, or a refused WRITE never does.
#[test]
fn only_missing_rights_at_the_create_or_the_rename_refuse_staging() {
    use super::refuses_staging;
    use smb2::WriteThenRenameOutcome::{BeforeRename, NameTaken, RenameRefused, RenameUnanswered};
    use smb2::types::Command::{self, Create, Flush, SetInfo, Write};
    use smb2::types::status::NtStatus;

    let answers =
        |outcome, command: Command, status| refuses_staging(outcome, &smb2::Error::Protocol { status, command });
    assert!(answers(BeforeRename, Create, NtStatus::ACCESS_DENIED));
    assert!(answers(RenameRefused, SetInfo, NtStatus::ACCESS_DENIED));

    for command in [Write, Flush] {
        assert!(!answers(BeforeRename, command, NtStatus::ACCESS_DENIED), "{command:?}");
    }
    for outcome in [NameTaken, RenameUnanswered] {
        assert!(!answers(outcome, SetInfo, NtStatus::ACCESS_DENIED), "{outcome:?}");
    }
    for status in [
        NtStatus::DISK_FULL,
        NtStatus::SHARING_VIOLATION,
        NtStatus::FILE_LOCK_CONFLICT,
        NtStatus::DELETE_PENDING,
        NtStatus::CANNOT_DELETE,
        NtStatus::OBJECT_NAME_INVALID,
        NtStatus::OBJECT_NAME_COLLISION,
        NtStatus::OBJECT_PATH_NOT_FOUND,
        NtStatus::LOGON_FAILURE,
    ] {
        assert!(!answers(BeforeRename, Create, status), "{status:?} at the CREATE");
        assert!(!answers(RenameRefused, SetInfo, status), "{status:?} at the rename");
    }
}

/// An upload called off between its frames closes its temp on the server, also when the runtime
/// that called it (an Ask Cmdr turn's) is gone by the time the server answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_called_off_between_its_frames_still_closes_its_temp() {
    const TEMP: &str = "note.txt.cmdr-tmp-off";
    let (server, share) = docs().await;
    let written = server.hold(HeldRequest::Write, TEMP, 0, HoldAt::BeforeTheAnswer);
    let closing = server.hold(HeldRequest::Close, TEMP, 0, HoldAt::BeforeItHappens);
    let (call_off, called_off) = tokio::sync::oneshot::channel::<()>();
    let turn = tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime of its own");
        runtime.block_on(async {
            let (temp, to) = (at(TEMP), at(NAME));
            let length = StreamLength::Known(BYTES.len() as u64);
            let source = inline_read_stream(BYTES.to_vec());
            let go_on = |_: cmdr_fs::volume::StreamWriteProgress| std::ops::ControlFlow::Continue(());
            tokio::select! {
                landed = share.write_and_land(&temp, &to, length, source, &go_on) => panic!("{landed:?}"),
                _ = called_off => {}
            }
        });
        share
    });
    written.reached().await;
    call_off.send(()).expect("the upload is on its way");
    let _share = turn.await.expect("no panic");
    written.release();

    tokio::time::timeout(Duration::from_secs(5), closing.reached())
        .await
        .expect("the server hears a CLOSE");
    assert_eq!(server.paths("docs"), [TEMP], "nothing at its name");
}

/// `Removed`: smb2 took the file back, so what's at the name a moment later is someone else's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_removed_whatever_is_at_the_name_stays() {
    let (server, share) = docs().await;
    server.now(Rule::CutsWritesShort);
    let removed = server.hold(HeldRequest::Delete, NAME, 0, HoldAt::BeforeTheAnswer);
    let write = failing_write(&share);
    removed.reached().await;
    assert_eq!(server.file("docs", NAME), None);
    server.put_file("docs", NAME, b"theirs");
    removed.release();

    let failed = write.await.expect("no panic");
    assert!(matches!(failed, Err(VolumeError::IoError { .. })), "{failed:?}");
    assert_eq!(server.file("docs", NAME).as_deref(), Some(&b"theirs"[..]));
}

/// `Kept`: the server wouldn't let smb2 take it back, so the half file is ours to delete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_kept_the_half_file_goes_by_name() {
    let (server, share) = docs().await;
    server.now(Rule::CutsWritesShort);
    server.now(Rule::KeepsFailedFiles);
    let closing = server.hold(HeldRequest::Close, NAME, 0, HoldAt::BeforeItHappens);
    let write = failing_write(&share);
    closing.reached().await;
    assert!(server.file("docs", NAME).is_some(), "smb2's own delete was refused");
    // Whatever held it lets go, so the delete by name gets through.
    server.no_longer(Rule::KeepsFailedFiles);
    closing.release();

    let failed = write.await.expect("no panic");
    assert!(matches!(failed, Err(VolumeError::IoError { .. })), "{failed:?}");
    assert_eq!(server.file("docs", NAME), None);
}

/// `Unknown`: the delete was taken and its CLOSE refused. Nobody can say whose file that is
/// by now, so it stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_unknown_the_file_stays() {
    let (server, share) = docs().await;
    server.refuse_flushes();
    server.now(Rule::RefusesToCloseADelete);
    // smb2 closes a second time, once the first is refused.
    let closing = server.hold(HeldRequest::Delete, NAME, 1, HoldAt::BeforeTheAnswer);
    let write = failing_write(&share);
    closing.reached().await;
    server.put_file("docs", NAME, b"theirs");
    // A delete by name would get through from here on.
    server.no_longer(Rule::RefusesToCloseADelete);
    closing.release();

    let failed = write.await.expect("no panic");
    assert!(matches!(failed, Err(VolumeError::StorageFull { .. })), "{failed:?}");
    assert_eq!(server.file("docs", NAME).as_deref(), Some(&b"theirs"[..]));
}

/// A write that may replace says nothing about whose file is left, so it's never deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_replacing_write_deletes_nothing() {
    let (server, share) = docs().await;
    server.put_file("docs", NAME, b"the original");
    server.refuse_flushes();

    let failed = write_at_the_name(&share, WriteMode::CreateOrReplace).await;
    assert!(matches!(failed, Err(VolumeError::StorageFull { .. })), "{failed:?}");
    assert_eq!(server.file("docs", NAME).as_deref(), Some(BYTES));
}

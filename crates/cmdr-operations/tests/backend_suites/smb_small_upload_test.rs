//! A small upload to a share never leaves part of a file at its final name (`#2117`): the
//! bytes go to a `.cmdr-tmp-*` in one frame, and the next one renames it.
//!
//! No Docker: `cmdr-smb`'s in-memory server stops at the request a cell picks, which is what
//! puts a cut between the two frames, or between the rename and its answer. What a real
//! server makes of the same frames is the `smb_integration_*` cells' to say.

use super::suite_host;

use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::Volume;
use cmdr_operations::testing::{
    CollectorEventSink, TestOperations, app_path_of, copy_volumes_with_progress, new_operation_state,
};
use cmdr_operations::{OperationEventSink, VolumeCopyConfig, WriteOperationError};
use cmdr_smb::volume::testing::memory_server::{HeldRequest, Hold, HoldAt, MemorySmbServer, Rule};
use cmdr_smb::volume::{MountAnchor, SmbConnectionParams, connect_smb_volume};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::task::JoinHandle;

const DOCS: &str = "docs";
const NAME: &str = "note.txt";
/// 2021-03-04T05:06:07Z, a date no server gives by itself.
const WRITTEN_AT: u64 = 1_614_834_367;
/// Just inside the 8 s nextest gives a test, so a cell says which moment never came.
const WAIT: Duration = Duration::from_secs(7);

fn note() -> Vec<u8> {
    (0..40_000_u32).map(|at| (at % 251) as u8).collect()
}

/// A local folder of small files, on its way to an empty share.
struct Upload {
    server: Arc<MemorySmbServer>,
    share: Arc<dyn Volume>,
    local: tempfile::TempDir,
}

impl Upload {
    async fn onto_an_empty_share() -> Self {
        let server = Arc::new(MemorySmbServer::start(&[DOCS]).await);
        let share = connect_smb_volume(
            DOCS,
            MountAnchor::at_share_root("/Volumes/docs"),
            &cmdr_fs::testing::test_volume_id(&format!("smb-small-upload-{}", server.port())),
            SmbConnectionParams::new("127.0.0.1", DOCS, server.port(), None, None),
            suite_host::volume_host(),
        )
        .await
        .expect("a guest gets in");
        let upload = Self {
            server,
            share: Arc::new(share),
            local: tempfile::tempdir().expect("a local folder"),
        };
        upload.save_locally(NAME, &note());
        upload
    }

    fn save_locally(&self, name: &str, bytes: &[u8]) {
        let path = self.local.path().join(name);
        std::fs::write(&path, bytes).expect("a source file");
        let file = std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("the source file");
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(WRITTEN_AT))
            .expect("its date");
    }

    /// Copies the local files named `names` to the top of the share.
    fn start(&self, names: &[&str]) -> JoinHandle<Result<(), WriteOperationError>> {
        let source = self.local_folder();
        let sources = names
            .iter()
            .map(|name| cmdr_operations::testing::under_root(source.as_ref(), name))
            .collect();
        self.start_from(source, sources)
    }

    /// Copies the note out of a `.tar.gz`, which is read in one pass and can't be asked
    /// for a file twice.
    fn start_unpacking(&self) -> JoinHandle<Result<(), WriteOperationError>> {
        let packed = self.local.path().join("pack.tar.gz");
        let bytes = note();
        let mut header = tar::Header::new_ustar();
        header.set_mtime(WRITTEN_AT);
        header.set_mode(0o644);
        header.set_size(bytes.len() as u64);
        header.set_entry_type(tar::EntryType::Regular);
        let zipped = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut builder = tar::Builder::new(zipped);
        builder
            .append_data(&mut header, NAME, &bytes[..])
            .expect("the note packs");
        let zipped = builder
            .into_inner()
            .expect("the tar ends")
            .finish()
            .expect("so does the gzip");
        std::fs::write(&packed, zipped).expect("a local archive");
        let archive = ArchiveVolume::new_at(
            self.local_folder(),
            app_path_of(&packed),
            ArchiveFormat::Tar(TarCodec::Gzip),
            suite_host::volume_host(),
        );
        self.start_from(Arc::new(archive), vec![app_path_of(&packed.join(NAME))])
    }

    fn local_folder(&self) -> Arc<dyn Volume> {
        Arc::new(cmdr_local::LocalVolume::local_folder(
            "src",
            self.local.path().to_path_buf(),
            suite_host::volume_host(),
        ))
    }

    fn start_from(
        &self,
        source: Arc<dyn Volume>,
        sources: Vec<AppPathBuf>,
    ) -> JoinHandle<Result<(), WriteOperationError>> {
        let share = Arc::clone(&self.share);
        tokio::spawn(async move {
            let engine = TestOperations::new();
            let state = Arc::new(new_operation_state(&engine, Duration::from_millis(50)));
            let op = engine.register_state("smb-small-upload", Arc::clone(&state));
            let id = op.id().to_owned();
            let events = Arc::new(CollectorEventSink::new()) as Arc<dyn OperationEventSink>;
            let dest = app_path_of(Path::new("/Volumes/docs"));
            let config = VolumeCopyConfig::default();
            copy_volumes_with_progress(events, &id, &state, source, &sources, share, &dest, &config)
                .await
                .map(|_| ())
                .map_err(|failure| failure.error)
        })
    }

    async fn copies(&self, names: &[&str]) -> Result<(), WriteOperationError> {
        tokio::time::timeout(WAIT, self.start(names))
            .await
            .expect("the copy ends")
            .expect("the copy doesn't panic")
    }

    fn on_the_share(&self) -> Vec<String> {
        self.server.paths(DOCS)
    }

    /// The note is on the share whole, with its own date and nothing of ours beside it.
    fn has_the_note_and_nothing_else(&self) {
        assert_eq!(self.on_the_share(), [NAME]);
        assert_eq!(self.server.file(DOCS, NAME), Some(note()));
        assert_eq!(self.server.modified_secs(DOCS, NAME), Some(WRITTEN_AT), "its own date");
    }
}

async fn reached(hold: &Hold, what: &str) {
    tokio::time::timeout(WAIT, hold.reached())
        .await
        .unwrap_or_else(|_| panic!("the upload never got to {what}"));
}

async fn ends(copy: JoinHandle<Result<(), WriteOperationError>>) -> Result<(), WriteOperationError> {
    tokio::time::timeout(WAIT, copy)
        .await
        .expect("the copy ends")
        .expect("the copy doesn't panic")
}

/// The moment a server that stops mid-frame would leave a short file behind: the CREATE has
/// happened, and the bytes haven't.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_inside_the_first_frame_leaves_nothing_at_the_name() {
    let upload = Upload::onto_an_empty_share().await;
    let hold = upload.server.hold(HeldRequest::Write, NAME, 0, HoldAt::BeforeItHappens);
    let copy = upload.start(&[NAME]);
    reached(&hold, "the WRITE").await;

    assert_eq!(upload.server.file(DOCS, NAME), None, "an empty file at the final name");

    upload.server.restart().await;
    drop(hold);
    ends(copy).await.expect("the share came back");
    upload.has_the_note_and_nothing_else();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_after_the_first_frame_leaves_nothing_at_the_name() {
    let upload = Upload::onto_an_empty_share().await;
    let hold = upload
        .server
        .hold(HeldRequest::Rename, NAME, 0, HoldAt::BeforeItHappens);
    let copy = upload.start(&[NAME]);
    reached(&hold, "its rename").await;

    assert_eq!(upload.server.file(DOCS, NAME), None);

    upload.server.restart().await;
    drop(hold);
    ends(copy).await.expect("the share came back");
    upload.has_the_note_and_nothing_else();
}

/// The server had given nothing up yet when the client came back: the lost session still has the
/// temp open, and a rename by path is told it's in use. That passes, so the copy asks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_temp_the_lost_session_still_holds_open_lands_once_its_let_go() {
    let upload = Upload::onto_an_empty_share().await;
    let hold = upload
        .server
        .hold(HeldRequest::Rename, NAME, 0, HoldAt::BeforeItHappens);
    let copy = upload.start(&[NAME]);
    reached(&hold, "its rename").await;
    upload.server.now(Rule::KeepsLostFilesOpen);
    upload.server.restart().await;
    drop(hold);
    cmdr_fs::testing::wait_until_async(WAIT, "a rename the server turns down", || {
        upload.server.refused_opens() > 0
    })
    .await;
    upload.server.no_longer(Rule::KeepsLostFilesOpen);

    ends(copy).await.expect("the temp was whole all along");
    upload.has_the_note_and_nothing_else();
}

/// The file is whole at its name and nobody heard. The copy finds that out, and puts the
/// date on, which goes on after the rename.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_whose_answer_got_lost_counts_and_gets_its_date() {
    let upload = Upload::onto_an_empty_share().await;
    let hold = upload
        .server
        .hold(HeldRequest::Rename, NAME, 0, HoldAt::BeforeTheAnswer);
    let copy = upload.start(&[NAME]);
    reached(&hold, "its rename").await;

    assert_eq!(upload.server.file(DOCS, NAME), Some(note()));
    assert_ne!(upload.server.modified_secs(DOCS, NAME), Some(WRITTEN_AT));

    upload.server.restart().await;
    drop(hold);
    ends(copy).await.expect("it had landed");
    upload.has_the_note_and_nothing_else();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_taken_between_the_two_frames_stays_theirs() {
    let upload = Upload::onto_an_empty_share().await;
    let hold = upload
        .server
        .hold(HeldRequest::Rename, NAME, 0, HoldAt::BeforeItHappens);
    let copy = upload.start(&[NAME]);
    reached(&hold, "its rename").await;
    upload.server.put_file(DOCS, NAME, b"theirs");
    hold.release();

    let clash = ends(copy).await.expect_err("the name is taken");
    assert!(
        matches!(clash, WriteOperationError::DestinationExists { .. }),
        "{clash:?}"
    );
    assert_eq!(upload.server.file(DOCS, NAME).as_deref(), Some(&b"theirs"[..]));
    assert_eq!(upload.on_the_share(), [NAME], "our temp is gone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_the_server_cuts_short_leaves_nothing() {
    let upload = Upload::onto_an_empty_share().await;
    upload.server.now(Rule::CutsWritesShort);

    upload.copies(&[NAME]).await.expect_err("half a file isn't one");
    assert_eq!(upload.on_the_share(), Vec::<String>::new());
}

/// People may add files there and not delete or rename them, so a file can't be staged. It
/// arrives all the same, and the share is asked only once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_without_delete_rights_still_gets_its_small_files() {
    let upload = Upload::onto_an_empty_share().await;
    upload.save_locally("two.txt", b"two");
    upload.server.now(Rule::NoDeleteRights);

    upload.copies(&[NAME]).await.expect("it may add files");
    upload.has_the_note_and_nothing_else();
    let refused = upload.server.refused_opens();

    upload.copies(&["two.txt"]).await.expect("it may add files");
    assert_eq!(upload.server.file(DOCS, "two.txt").as_deref(), Some(&b"two"[..]));
    assert_eq!(upload.on_the_share(), [NAME, "two.txt"]);
    assert_eq!(
        upload.server.refused_opens() - refused,
        1,
        "only smb2's own first try at the final name, none for a temp"
    );
}

/// The same share, where the name is taken once the write gets there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_without_delete_rights_never_replaces_a_name_taken_meanwhile() {
    let upload = Upload::onto_an_empty_share().await;
    upload.server.now(Rule::NoDeleteRights);
    let hold = upload.server.hold(HeldRequest::Open, NAME, 0, HoldAt::BeforeTheAnswer);
    let copy = upload.start(&[NAME]);
    reached(&hold, "its first open").await;
    upload.server.put_file(DOCS, NAME, b"theirs");
    hold.release();

    let clash = ends(copy).await.expect_err("the name is taken");
    assert!(
        matches!(clash, WriteOperationError::DestinationExists { .. }),
        "{clash:?}"
    );
    assert_eq!(upload.server.file(DOCS, NAME).as_deref(), Some(&b"theirs"[..]));
    assert_eq!(upload.on_the_share(), [NAME]);
}

/// It lets us create the temp and then won't rename it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_that_refuses_the_rename_still_gets_its_small_files() {
    let upload = Upload::onto_an_empty_share().await;
    upload.server.now(Rule::RefusesRenames);

    upload.copies(&[NAME]).await.expect("it may add files");
    upload.has_the_note_and_nothing_else();
}

/// A folder nobody may write to refuses the same way. That says nothing about staging, so
/// once it lets us in, the files are staged.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_only_share_doesnt_end_the_staging() {
    let upload = Upload::onto_an_empty_share().await;
    upload.server.now(Rule::ReadOnly);
    let refused = upload.copies(&[NAME]).await.expect_err("nobody may write there");
    assert!(
        matches!(refused, WriteOperationError::PermissionDenied { .. }),
        "{refused:?}"
    );
    upload.server.no_longer(Rule::ReadOnly);

    let hold = upload
        .server
        .hold(HeldRequest::Rename, NAME, 0, HoldAt::BeforeItHappens);
    let copy = upload.start(&[NAME]);
    reached(&hold, "its rename").await;
    hold.release();
    ends(copy).await.expect("it may write now");
    upload.has_the_note_and_nothing_else();
}

/// An add-only share, and the answer to the write at the final name got lost: the copy
/// compares the bytes there and finds its own file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_answer_on_a_share_without_delete_rights_is_settled_by_the_bytes() {
    let upload = Upload::onto_an_empty_share().await;
    upload.server.now(Rule::NoDeleteRights);
    let hold = upload.server.hold(HeldRequest::Write, NAME, 0, HoldAt::BeforeTheAnswer);
    let copy = upload.start(&[NAME]);
    reached(&hold, "the WRITE").await;
    upload.server.restart().await;
    drop(hold);

    ends(copy).await.expect("it had landed");
    upload.has_the_note_and_nothing_else();
}

/// A file out of a one-pass archive can't be sent again, so its cut-off rename is settled
/// from what's there, on either side of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unpacked_file_whose_rename_was_cut_off_lands_once_with_its_date() {
    for at in [HoldAt::BeforeItHappens, HoldAt::BeforeTheAnswer] {
        let upload = Upload::onto_an_empty_share().await;
        let hold = upload.server.hold(HeldRequest::Rename, NAME, 0, at);
        let copy = upload.start_unpacking();
        reached(&hold, "its rename").await;
        upload.server.restart().await;
        drop(hold);

        ends(copy).await.expect("the share came back");
        upload.has_the_note_and_nothing_else();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unpacked_file_still_arrives_on_a_share_without_delete_rights() {
    let upload = Upload::onto_an_empty_share().await;
    upload.server.now(Rule::NoDeleteRights);

    ends(upload.start_unpacking()).await.expect("it may add files");
    upload.has_the_note_and_nothing_else();
}

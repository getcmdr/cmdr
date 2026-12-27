//! What each answer of `Volume::write_and_land` ends in, one cell an answer, and
//! which writes ask for it at all. The answers of a real share's client are
//! `tests/backend_suites/smb_small_upload_test.rs`'s.

use super::*;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::transfer::staged_write::{Resumed, WriteStaging};
use crate::transfer::volume::forward_volume_methods;
use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{InMemoryVolume, WriteMode};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const NAME: &str = "/notes.txt";
const BYTES: &[u8] = b"THE NEW BYTES";
const THEIRS: &[u8] = b"theirs";

type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What the destination does with a file it's asked to write and land.
#[derive(Clone, Copy, Debug)]
enum Does {
    LandsIt,
    LeavesItOnTheTemp,
    FindsTheNameTaken,
    /// Loses its answer to the rename, which went through or didn't.
    LosesTheAnswer {
        renamed: bool,
    },
    LandsItUnstaged {
        temp_left: bool,
    },
    LosesTheAnswerUnstaged,
}

/// A destination that plays one [`Does`] on an in-memory volume.
struct Plays {
    inner: Arc<InMemoryVolume>,
    does: Does,
    /// The error a lost answer comes as.
    lost: VolumeError,
    asked: AtomicUsize,
    renames: AtomicUsize,
}

impl Plays {
    fn new(does: Does) -> Arc<Self> {
        Self::losing_with(does, VolumeError::ConnectionTimeout("no answer".into()))
    }

    fn losing_with(does: Does, lost: VolumeError) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(InMemoryVolume::new("dest")),
            does,
            lost,
            asked: AtomicUsize::new(0),
            renames: AtomicUsize::new(0),
        })
    }

    async fn put(&self, path: &AppPath, bytes: &[u8]) {
        self.inner.create_file(path, bytes).await.expect("a free name");
    }

    async fn content(&self, path: &AppPath) -> Option<Vec<u8>> {
        let mut stream = self.inner.open_read_stream(path).await.ok()?;
        let mut all = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            all.extend(chunk.expect("an in-memory read"));
        }
        Some(all)
    }

    async fn everything_there(&self) -> Vec<String> {
        let listed = self.inner.list_directory(app_path!("/"), None).await;
        listed
            .expect("the root lists")
            .into_iter()
            .map(|entry| entry.name.wire().into_owned())
            .collect()
    }
}

impl Volume for Plays {
    forward_volume_methods!(
        inner => name, root, get_metadata, exists, delete, list_directory, open_read_stream, delete_directory,
        resolved_path, backend_kind, links_land_last, listings_end_early, node_identity, reached_node,
        supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files, write_from_stream,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn rename<'a>(&'a self, from: &'a AppPath, to: &'a AppPath, force: bool) -> Fut<'a, Result<(), VolumeError>> {
        self.renames.fetch_add(1, Ordering::SeqCst);
        self.inner.rename(from, to, force)
    }

    fn write_and_land<'a>(
        &'a self,
        temp: &'a AppPath,
        final_path: &'a AppPath,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Fut<'a, Result<LandedWrite, VolumeError>> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let at = match self.does {
                Does::LandsItUnstaged { .. } | Does::LosesTheAnswerUnstaged => final_path,
                _ => temp,
            };
            let mode = WriteMode::CreateNew;
            let written = self
                .inner
                .write_from_stream(at, mode, length, stream, on_progress)
                .await?;
            Ok(match self.does {
                Does::LeavesItOnTheTemp => LandedWrite::OnTemp(written),
                Does::LandsIt => {
                    self.inner.rename(temp, final_path, false).await?;
                    LandedWrite::Landed(written)
                }
                Does::FindsTheNameTaken => {
                    self.put(final_path, THEIRS).await;
                    LandedWrite::RenameRefused(VolumeError::AlreadyExists(NAME.into()))
                }
                Does::LosesTheAnswer { renamed } => {
                    if renamed {
                        self.inner.rename(temp, final_path, false).await?;
                    }
                    LandedWrite::CutOff(self.lost.clone())
                }
                Does::LandsItUnstaged { temp_left } => {
                    if temp_left {
                        self.put(temp, BYTES).await;
                    }
                    LandedWrite::Unstaged(UnstagedWrite::Landed { written, temp_left })
                }
                Does::LosesTheAnswerUnstaged => LandedWrite::Unstaged(UnstagedWrite::Unanswered(self.lost.clone())),
            })
        })
    }
}

/// One operation, and what it still tracks.
struct Op {
    _engine: TestOperations,
    state: Arc<WriteOperationState>,
}

impl Op {
    fn new() -> Self {
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        Self { _engine: engine, state }
    }

    fn tracks(&self) -> usize {
        self.state.in_flight_volume_temps.lock_ignore_poison().len()
    }

    fn staged(&self, staging: WriteStaging) -> StagedWrite {
        StagedWrite::begin_unannounced(&self.state, app_path!("/notes.txt"), staging)
    }
}

async fn write(dest: &Arc<Plays>, staged: &StagedWrite, in_one_request: bool) -> Result<Arrived, WriteFailure> {
    let source = InMemoryVolume::new("source");
    source.create_file(app_path!("/notes.txt"), BYTES).await.unwrap();
    let stream = source.open_read_stream(app_path!("/notes.txt")).await.unwrap();
    let length = StreamLength::Known(BYTES.len() as u64);
    staged
        .write(&**dest, in_one_request, length, stream, &|_| ControlFlow::Continue(()))
        .await
}

/// Writes a small file to a free name and takes it as far as `dest` lets it go.
async fn write_and_arrive(dest: &Arc<Plays>, op: &Op) -> Result<(), LandingError> {
    let staged = op.staged(WriteStaging::Stage);
    let arrived = write(dest, &staged, true).await.expect("the bytes arrive");
    let volume = Arc::clone(dest) as Arc<dyn Volume>;
    staged.arrive(arrived.arrival, &volume, arrived.written.bytes).await
}

#[tokio::test]
async fn a_file_the_destination_landed_needs_no_rename() {
    let (dest, op) = (Plays::new(Does::LandsIt), Op::new());

    write_and_arrive(&dest, &op).await.map_err(LandingError::ended).unwrap();

    assert_eq!(dest.content(app_path!("/notes.txt")).await.as_deref(), Some(BYTES));
    assert_eq!(dest.renames.load(Ordering::SeqCst), 0);
    assert_eq!(op.tracks(), 0, "its temp is gone, so nobody looks for it");
}

#[tokio::test]
async fn a_file_left_on_its_temp_is_landed_here() {
    let (dest, op) = (Plays::new(Does::LeavesItOnTheTemp), Op::new());

    write_and_arrive(&dest, &op).await.map_err(LandingError::ended).unwrap();

    assert_eq!(dest.everything_there().await, ["notes.txt"]);
    assert_eq!(dest.renames.load(Ordering::SeqCst), 1);
    assert_eq!(op.tracks(), 0);
}

#[tokio::test]
async fn a_name_taken_meanwhile_stays_theirs_and_our_temp_goes() {
    let (dest, op) = (Plays::new(Does::FindsTheNameTaken), Op::new());

    let failure = write_and_arrive(&dest, &op).await.map_err(LandingError::ended);

    let error = failure.expect_err("the name is theirs").error;
    assert!(matches!(error, VolumeError::AlreadyExists(_)), "{error:?}");
    assert_eq!(dest.everything_there().await, ["notes.txt"]);
    assert_eq!(dest.content(app_path!("/notes.txt")).await.as_deref(), Some(THEIRS));
    assert_eq!(op.tracks(), 0);
}

/// Whichever side of the rename the answer got lost on, the file counts once, and until
/// then its temp stays on the record.
#[tokio::test]
async fn a_lost_answer_is_settled_by_looking_at_both_names() {
    for renamed in [true, false] {
        let (dest, op) = (Plays::new(Does::LosesTheAnswer { renamed }), Op::new());

        let landing = write_and_arrive(&dest, &op).await;

        let Err(LandingError::CutOff(cut_off)) = landing else {
            panic!("renamed: {renamed}: nobody knows yet");
        };
        assert!(!cut_off.can_be_settled_now(), "there's a connection to wait for");
        assert_eq!(op.tracks(), 1, "renamed: {renamed}");
        let volume = Arc::clone(&dest) as Arc<dyn Volume>;
        let resumed = cut_off.resume(&volume, None).await;
        assert!(matches!(resumed, Resumed::Landed), "renamed: {renamed}");
        assert_eq!(dest.everything_there().await, ["notes.txt"], "renamed: {renamed}");
        assert_eq!(dest.content(app_path!("/notes.txt")).await.as_deref(), Some(BYTES));
        assert_eq!(op.tracks(), 0, "renamed: {renamed}");
    }
}

/// An answer that made no sense came over a live connection, so there's nothing to wait
/// for. ❌ A wrong signature isn't one of those.
#[tokio::test]
async fn only_an_unreadable_answer_is_settled_without_a_wait() {
    let unreadable = VolumeError::IoError {
        message: "a reply cut in half".into(),
        raw_os_error: None,
    };
    let answers = [
        (unreadable, true),
        (VolumeError::SignatureInvalid("tampered with".into()), false),
        (VolumeError::DeviceDisconnected("gone".into()), false),
    ];
    for (lost, now) in answers {
        let said = format!("{lost:?}");
        let dest = Plays::losing_with(Does::LosesTheAnswer { renamed: false }, lost);
        let Err(LandingError::CutOff(cut_off)) = write_and_arrive(&dest, &Op::new()).await else {
            panic!("{said}: nobody knows yet");
        };
        assert_eq!(cut_off.can_be_settled_now(), now, "{said}");
    }
}

/// What the write couldn't put on its file yet comes along, for whoever settles it.
#[tokio::test]
async fn only_a_lost_answer_leaves_a_stamp_to_put_on() {
    for does in [Does::LandsIt, Does::LosesTheAnswer { renamed: true }] {
        let op = Op::new();
        let staged = op.staged(WriteStaging::Stage);
        let arrived = write(&Plays::new(does), &staged, true).await.expect("it arrives");
        let lost = matches!(does, Does::LosesTheAnswer { .. });
        assert_eq!(arrived.restamp.is_some(), lost, "{does:?}");
    }
}

/// A server that wouldn't rename the temp may keep it too, so it's asked to delete it.
#[tokio::test]
async fn a_file_landed_unstaged_takes_the_temp_beside_it_away() {
    for temp_left in [true, false] {
        let (dest, op) = (Plays::new(Does::LandsItUnstaged { temp_left }), Op::new());

        write_and_arrive(&dest, &op).await.map_err(LandingError::ended).unwrap();

        assert_eq!(dest.everything_there().await, ["notes.txt"], "temp left: {temp_left}");
        assert_eq!(op.tracks(), 0, "temp left: {temp_left}");
    }
}

/// ❗ Only this one may find its own file at the final name, so only this one is settled
/// by its bytes.
#[tokio::test]
async fn an_unstaged_create_nobody_answered_says_so() {
    let (dest, op) = (Plays::new(Does::LosesTheAnswerUnstaged), Op::new());
    let staged = op.staged(WriteStaging::Stage);

    let Err(failure) = write(&dest, &staged, true).await else {
        panic!("nobody answered");
    };

    assert!(failure.create_unanswered);
    assert!(matches!(failure.error, VolumeError::ConnectionTimeout(_)));
}

/// An original, a name the caller holds with a placeholder, and a file too big for one
/// request all go to the temp, and land in a step of their own.
#[tokio::test]
async fn only_a_small_file_for_a_free_name_asks_to_be_landed() {
    let asks = [
        (WriteStaging::Stage, true, 1),
        (WriteStaging::StageInFreshFolder, true, 1),
        (WriteStaging::Stage, false, 0),
        (WriteStaging::StageOverOriginal, true, 0),
        (WriteStaging::StageOntoClaimedName, true, 0),
    ];
    for (staging, in_one_request, asked) in asks {
        let (dest, op) = (Plays::new(Does::LandsIt), Op::new());
        let staged = op.staged(staging);

        let arrived = write(&dest, &staged, in_one_request).await.expect("it arrives");

        assert_eq!(
            dest.asked.load(Ordering::SeqCst),
            asked,
            "{staging:?}, {in_one_request}"
        );
        assert_eq!(arrived.is_landed(), asked == 1, "{staging:?}, {in_one_request}");
        assert_eq!(
            dest.inner.exists(app_path!("/notes.txt")).await,
            asked == 1,
            "{staging:?}: nothing else touches the name"
        );
    }
}

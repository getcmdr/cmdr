//! How a staged write's landing the transport cut off settles
//! (`staged_write_landing_cut_off.rs`): a give-up that finds the rename went
//! through, and a Cancel during the settle's byte compare.

use super::*;
use cmdr_fs::app_path;

/// A destination whose rename onto `/notes.txt` goes through and then loses
/// its reply on the transport.
struct RenamesThenLosesTheReply {
    inner: Arc<InMemoryVolume>,
}

impl Volume for RenamesThenLosesTheReply {
    forward_volume_methods!(inner => name, root, get_metadata, exists, delete, list_directory, open_read_stream);

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.inner.rename(from, to, force).await?;
            if to == app_path!("/notes.txt") {
                return Err(VolumeError::ConnectionTimeout("the rename's reply never came".into()));
            }
            Ok(())
        })
    }
}

/// A rename onto the cleared name that the server performed before its reply
/// was lost, given up at once: the temp is gone and the name holds our bytes,
/// so it landed. ❌ Never a rescue that names a temp no longer there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_given_up_rename_onto_a_cleared_name_that_went_through_counts_as_landed() {
    let inner = Arc::new(InMemoryVolume::new("dest"));
    let dest: Arc<dyn Volume> = Arc::new(RenamesThenLosesTheReply {
        inner: Arc::clone(&inner),
    });
    // A `Rename` pick's placeholder: the name this write claimed.
    inner.create_file(app_path!("/notes.txt"), b"").await.unwrap();
    inner
        .create_file(app_path!("/notes.txt.cmdr-tmp-abc"), b"THE NEW BYTES")
        .await
        .unwrap();

    land_unrecorded(
        &dest,
        cmdr_fs::app_path!("/notes.txt.cmdr-tmp-abc"),
        cmdr_fs::app_path!("/notes.txt"),
        LandingName::ClaimedByTheCaller,
    )
    .await
    .expect("the rename went through, so the file landed");

    assert_eq!(size_of(&inner, "/notes.txt").await, Some(13));
    assert!(!inner.exists(app_path!("/notes (recovered).txt")).await);
}

/// A destination that takes longer over a rename than its caller waits: the first
/// one times out, and goes through as the second one arrives, which then finds the
/// name taken.
struct RenamesLate {
    inner: Arc<InMemoryVolume>,
    renames: std::sync::atomic::AtomicUsize,
}

impl Volume for RenamesLate {
    forward_volume_methods!(inner => name, root, get_metadata, exists, delete, list_directory, open_read_stream);

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if self.renames.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                return Err(VolumeError::ConnectionTimeout("the server is still at it".into()));
            }
            self.inner.rename(from, to, force).await?;
            Err(VolumeError::AlreadyExists("/notes.txt".into()))
        })
    }
}

/// The rename that timed out goes through right before it's asked for again, and the
/// second one meets our own file. ❌ Never reported as somebody else's in the way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_that_goes_through_late_is_not_mistaken_for_someone_elses_file() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let inner = Arc::new(InMemoryVolume::new("dest"));
    let dest: Arc<dyn Volume> = Arc::new(RenamesLate {
        inner: Arc::clone(&inner),
        renames: std::sync::atomic::AtomicUsize::new(0),
    });
    let staged = StagedWrite::begin_unannounced(&state, app_path!("/notes.txt"), WriteStaging::Stage);
    inner.create_file(staged.target_app(), b"THE NEW BYTES").await.unwrap();
    let Err(LandingError::CutOff(cut_off)) = staged.commit(&dest, 13).await else {
        panic!("the first rename timed out, so the landing is cut off");
    };

    let resumed = cut_off.resume(&dest, None).await;

    assert!(matches!(resumed, Resumed::Landed));
    assert_eq!(size_of(&inner, "/notes.txt").await, Some(13));
}

/// A server whose first rename times out and goes through as the original's name is looked at
/// again, with a stat of the new state: between two questions of one settle.
struct RenamesAsYouLook {
    inner: Arc<InMemoryVolume>,
    in_one_step: bool,
    asked_once: std::sync::atomic::AtomicBool,
    under_way: Mutex<Option<(AppPathBuf, AppPathBuf, bool)>>,
}

impl Volume for RenamesAsYouLook {
    forward_volume_methods!(inner => name, root, exists, delete, list_directory, open_read_stream);

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn supports_atomic_replace_rename(&self) -> bool {
        self.in_one_step
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<cmdr_fs::entry::FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if *path == *app_path!("/album.zip") {
                let under_way = self.under_way.lock_ignore_poison().take();
                if let Some((from, to, force)) = under_way {
                    self.inner.rename(&from, &to, force).await?;
                }
            }
            self.inner.get_metadata(path).await
        })
    }

    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if self.asked_once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return self.inner.rename(from, to, force).await;
            }
            *self.under_way.lock_ignore_poison() = Some((from.to_owned(), to.to_owned(), force));
            Err(VolumeError::ConnectionTimeout("the server is still at it".into()))
        })
    }
}

/// A zip edit asks whether the zip at the name is still the one it read, on every try (#2437). A
/// swap's own rename that goes through late changes what's there too: ❌ never read as another
/// app's save, which left the edit unreported, or the original under a scratch name nothing knew.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swaps_own_late_rename_is_not_mistaken_for_another_apps_save() {
    for in_one_step in [true, false] {
        let what = format!("in one step: {in_one_step}");
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        let inner = Arc::new(InMemoryVolume::new("dest"));
        let zip = app_path!("/album.zip");
        inner.create_file(zip, b"THE ZIP THAT WAS READ").await.unwrap();
        let read = OriginalLook::of(&inner.get_metadata(zip).await.unwrap());
        let dest: Arc<dyn Volume> = Arc::new(RenamesAsYouLook {
            inner: Arc::clone(&inner),
            in_one_step,
            asked_once: false.into(),
            under_way: Mutex::new(None),
        });
        let target = announce_app_on(state.scope().host(), dest.as_ref(), zip);
        let staged = StagedWrite::begin_over_original(&state, dest.as_ref(), target, "nas").only_over(read);
        inner.create_file(staged.target_app(), b"THE EDITED ZIP").await.unwrap();
        let Err(LandingError::CutOff(cut_off)) = staged.commit(&dest, 14).await else {
            panic!("{what}: the first rename timed out, so the landing is cut off");
        };

        let resumed = cut_off.resume(&dest, None).await;

        assert!(matches!(resumed, Resumed::Landed), "{what}");
        assert_eq!(size_of(&inner, "/album.zip").await, Some(14), "{what}");
        let left = inner.list_directory(app_path!("/"), None).await.unwrap();
        assert_eq!(left.len(), 1, "{what}: nothing else is there: {left:?}");
    }
}

/// A source whose file opens and then never answers a read: what comparing a
/// multi-GB file looks like from the Cancel button. `reading` says the compare
/// got to it.
struct ReadsForever {
    inner: Arc<InMemoryVolume>,
    reading: Arc<std::sync::atomic::AtomicBool>,
}

struct NeverAnswers(Arc<std::sync::atomic::AtomicBool>);

impl cmdr_fs::volume::VolumeReadStream for NeverAnswers {
    fn next_chunk(
        &mut self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        Box::pin(std::future::pending())
    }
    fn total_size(&self) -> cmdr_fs::volume::StreamLength {
        cmdr_fs::volume::StreamLength::Known(13)
    }
    fn bytes_read(&self) -> u64 {
        0
    }
    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }
}

impl Volume for ReadsForever {
    forward_volume_methods!(inner => name, root, get_metadata, exists, list_directory);
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn open_read_stream<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<Box<dyn cmdr_fs::volume::VolumeReadStream>, VolumeError>> + Send + 'a>,
    > {
        let stream = NeverAnswers(Arc::clone(&self.reading));
        Box::pin(async { Ok(Box::new(stream) as Box<dyn cmdr_fs::volume::VolumeReadStream>) })
    }
}

/// ❗ A Cancel while a cut-off landing's settle compares the name against the
/// source ends the compare at once (#577), and a compare cut short proves
/// nothing: ❌ never counted as landed, ❌ never discarded. The landing stays
/// recorded for the volume's next arrival, which settles it, and the stop
/// names the file it was on its way to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_during_a_cut_off_landings_byte_compare_stops_it_and_keeps_the_landing_recorded() {
    let dir = cmdr_fs::testing::TestDir::new("staged-write-compare-stopped");
    let data_dir = dir.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let ledger = Ledger::recording_in(&data_dir);
    let engine = TestOperations::new();
    let state = state_recording_into(&engine, &ledger);
    let inner = Arc::new(InMemoryVolume::new("dest"));
    // A `Rename` pick's placeholder, so the landing clears the way and its
    // settle must compare bytes.
    inner.create_file(app_path!("/notes.txt"), b"").await.unwrap();
    let dest: Arc<dyn Volume> = Arc::new(RenamesThenLosesTheReply {
        inner: Arc::clone(&inner),
    });
    let staged = StagedWrite::begin_unannounced(
        &state,
        cmdr_fs::app_path!("/notes.txt"),
        WriteStaging::StageOntoClaimedName,
    );
    let temp = staged.target_app().to_owned();
    inner.create_file(staged.target_app(), b"THE NEW BYTES").await.unwrap();
    let Err(LandingError::CutOff(cut_off)) = staged.commit(&dest, 13).await else {
        panic!("the rename onto the cleared name lost its reply, so the landing is cut off");
    };

    let reading = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let source: Arc<dyn Volume> = Arc::new(ReadsForever {
        inner: Arc::new(InMemoryVolume::new("source")),
        reading: Arc::clone(&reading),
    });
    let stopper = Arc::clone(&state);
    tokio::spawn(async move {
        cmdr_fs::testing::wait_until_async(Duration::from_secs(5), "the compare to read the source", || {
            reading.load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
        stopper.stop_work.cancel();
    });
    let resumed = tokio::time::timeout(
        Duration::from_secs(5),
        cut_off.resume(
            &dest,
            Some(LandingSource {
                volume: &source,
                path: cmdr_fs::app_path!("/notes.txt"),
            }),
        ),
    )
    .await
    .expect("❗ the Cancel ends the compare, ❌ never waits for both files to be read");

    assert!(
        matches!(resumed, Resumed::Stopped),
        "a compare cut short is no proof, and the work stopped"
    );
    assert_eq!(
        size_of(&inner, "/notes.txt").await,
        Some(13),
        "what's at the name stays"
    );
    assert!(
        records_landing(&Ledger::replay_log(&data_dir), &temp, 13),
        "the landing stays recorded for the sweep"
    );
    assert_eq!(
        *state.kept_landings.lock_ignore_poison(),
        vec![cmdr_fs::app_path!("/notes.txt").to_owned()],
        "and the stop names the file it was on its way to"
    );
    drop(engine);
}

/// A share whose connection drops as the landing asks what sits at the name.
struct DropsAtTheQuestion {
    inner: Arc<InMemoryVolume>,
}

impl Volume for DropsAtTheQuestion {
    forward_volume_methods!(inner => name, root, get_metadata, exists, delete, list_directory, open_read_stream, rename);

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn backend_kind(&self) -> cmdr_fs::volume::BackendKind {
        cmdr_fs::volume::BackendKind::Smb
    }

    fn supports_atomic_replace_rename(&self) -> bool {
        true
    }

    fn entry_kind<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::EntryKind, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::ConnectionTimeout("no answer".into())) })
    }
}

/// Whether a link sits at the name wasn't answered, so nothing is moved: the landing waits like
/// any other the transport cut off, and here, with no wait, it ends with the original in place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drop_while_asking_about_a_link_touches_nothing() {
    let inner = Arc::new(InMemoryVolume::new("dest"));
    let dest: Arc<dyn Volume> = Arc::new(DropsAtTheQuestion {
        inner: Arc::clone(&inner),
    });
    inner
        .create_file(app_path!("/notes.txt"), b"the original")
        .await
        .unwrap();
    inner
        .create_file(app_path!("/notes.txt.cmdr-tmp-abc"), b"THE NEW BYTES")
        .await
        .unwrap();

    land_unrecorded(
        &dest,
        cmdr_fs::app_path!("/notes.txt.cmdr-tmp-abc"),
        cmdr_fs::app_path!("/notes.txt"),
        LandingName::ReplacesOriginal,
    )
    .await
    .expect_err("nobody could say what the name holds");

    assert_eq!(size_of(&inner, "/notes.txt").await, Some(12), "the original stays");
    let listed = inner.list_directory(app_path!("/"), None).await.unwrap();
    assert_eq!(listed.len(), 2, "nothing was set aside: {listed:?}");
}

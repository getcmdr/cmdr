//! What a safe-replace's landing does when it can't simply swap the new bytes
//! over the original (`WriteStaging::StageOverOriginal`, through an aside).
//!
//! The original moves aside, the temp takes its name, and the aside goes last.
//! When the temp can't take the name and the original can't go back to it, the
//! new bytes must leave `.cmdr-tmp-*` space, because
//! `cleanup.rs::reap_stale_transfer_temps` matches on that marker plus an age
//! and runs at the start of every transfer into the directory. And a move
//! aside the destination refused must never cost the user their original.

use super::cleanup::reap_stale_transfer_temps;
use super::faulty_volume::forward_volume_methods;
use super::strategy::WriteStaging;
use crate::event_sinks::CollectorEventSink;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::transfer::recovered_name::{FinalizeFailure, LandingAftermath};
use crate::transfer::staged_write::StagedWrite;
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationError};
use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

/// A destination whose `rename` refuses to land anything at `fails_onto`, and
/// forwards everything else. Models a name that takes nothing once the swap
/// moved the original aside: neither the temp nor, putting it back, the
/// original.
struct RenameRefusesOne {
    inner: Arc<InMemoryVolume>,
    fails_onto: PathBuf,
}

impl Volume for RenameRefusesOne {
    forward_volume_methods!(inner =>
        name, root, list_directory, get_metadata, exists, is_directory, create_file,
        create_directory, delete, get_space_info, supports_streaming, open_read_stream,
        supports_unknown_length_writes, write_from_stream,
    );
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let to_app = to;
        let to_std = crate::testing::std_view(to);
        let to: &Path = &to_std;
        if to != self.fails_onto {
            return self.inner.rename(from, to_app, force);
        }
        Box::pin(async {
            Err(VolumeError::IoError {
                message: "simulated disconnect during the swap's rename".into(),
                raw_os_error: None,
            })
        })
    }
}

/// `/notes.txt` holds the user's old file, as every cell starts.
async fn dest_holding_the_original(inner: InMemoryVolume) -> Arc<InMemoryVolume> {
    let inner = Arc::new(inner.with_space_info(10_000_000, 10_000_000));
    inner.create_file(app_path!("/notes.txt"), b"OLD").await.unwrap();
    inner
}

/// Stages a write over `/notes.txt`, puts the complete new bytes on its temp
/// exactly as the streaming write leaves them, and lands it. Answers the temp
/// and the landing's outcome.
async fn swap_over_the_original(
    engine: &TestOperations,
    inner: &InMemoryVolume,
    dest: &Arc<dyn Volume>,
) -> (AppPathBuf, Result<(), FinalizeFailure>) {
    swap_over_the_original_on(&Arc::new(unwatched_state(engine)), inner, dest).await
}

/// [`swap_over_the_original`] on `state`, for a cell that reads it afterwards.
async fn swap_over_the_original_on(
    state: &Arc<WriteOperationState>,
    inner: &InMemoryVolume,
    dest: &Arc<dyn Volume>,
) -> (AppPathBuf, Result<(), FinalizeFailure>) {
    let state = Arc::clone(state);
    let original =
        crate::transfer::staged_write::announce_app_on(state.scope().host(), &**dest, cmdr_fs::app_path!("/notes.txt"));
    let staged = StagedWrite::begin(&state, &**dest, original, WriteStaging::StageOverOriginal);
    let temp = staged.target_app().to_owned();
    inner.create_file(&temp, b"NEW").await.unwrap();
    (temp, staged.commit_without_a_wait(dest, 3).await)
}

/// What `path` holds right now, or `None` if it isn't there.
async fn contents(volume: &InMemoryVolume, path: &Path) -> Option<Vec<u8>> {
    let mut stream = volume.open_read_stream(&crate::testing::app_path_of(path)).await.ok()?;
    let mut buf = Vec::new();
    while let Some(Ok(chunk)) = stream.next_chunk().await {
        buf.extend_from_slice(&chunk);
    }
    Some(buf)
}

async fn names_in_root(volume: &InMemoryVolume) -> Vec<String> {
    volume
        .list_directory(app_path!("/"), None)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name.wire().into_owned())
        .collect()
}

/// A destination whose rename onto `/notes.txt` fails after the delete went
/// through.
async fn dest_refusing_the_rename() -> (Arc<InMemoryVolume>, Arc<dyn Volume>) {
    let inner = dest_holding_the_original(InMemoryVolume::new("Dest")).await;
    let dest: Arc<dyn Volume> = Arc::new(RenameRefusesOne {
        inner: Arc::clone(&inner),
        fails_onto: PathBuf::from("/notes.txt"),
    });
    (inner, dest)
}

/// The rescue: the complete new bytes take a real filename next to where they
/// were meant to land, and nothing is left wearing a temp name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swap_whose_rename_fails_moves_the_new_data_out_of_temp_space() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_refusing_the_rename().await;

    let (_, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    let failure = landed.expect_err("the swap's rename is rigged to fail");

    assert_eq!(
        failure.aftermath,
        Some(LandingAftermath::NewDataKeptAt(
            cmdr_fs::app_path!("/notes (recovered).txt").to_owned()
        )),
        "the failure has to name where the user's new file actually is"
    );
    assert_eq!(
        contents(&inner, Path::new("/notes (recovered).txt")).await.as_deref(),
        Some(&b"NEW"[..]),
        "and that path has to hold the complete new bytes"
    );
    let names = names_in_root(&inner).await;
    assert!(
        !names.iter().any(|n| n.contains(".cmdr-tmp-")),
        "nothing may still wear a temp name; found {names:?}"
    );
    let aside = names
        .iter()
        .find(|n| n.contains(".cmdr-temp-"))
        .expect("❗ the original couldn't go back, so it stays at its aside for the next sweep");
    assert_eq!(
        contents(&inner, &Path::new("/").join(aside)).await.as_deref(),
        Some(&b"OLD"[..])
    );
}

/// The point of the rescue: the hourly stale-temp reap can't touch the rescued
/// file, however long it sits there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stale_temp_reap_cannot_touch_rescued_data() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_refusing_the_rename().await;
    let (_, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    landed.expect_err("the swap's rename is rigged to fail");

    // A day later, the next transfer into the same folder runs the reap.
    for name in names_in_root(&inner).await {
        inner.set_modified_at(&PathBuf::from("/").join(&name), Some(1));
    }
    reap_stale_transfer_temps(&unwatched_state(&engine), &dest, cmdr_fs::app_path!("/")).await;

    assert_eq!(
        contents(&inner, Path::new("/notes (recovered).txt")).await.as_deref(),
        Some(&b"NEW"[..]),
        "the only copy of the user's new file must survive the reap"
    );
}

/// A ` (recovered)` name already in use continues the house ` (N)` series rather
/// than replacing whatever is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_recovered_name_continues_the_house_series() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_refusing_the_rename().await;
    inner
        .create_file(app_path!("/notes (recovered).txt"), b"AN EARLIER RESCUE")
        .await
        .unwrap();

    let (_, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    let failure = landed.expect_err("the swap's rename is rigged to fail");

    assert_eq!(
        failure.aftermath,
        Some(LandingAftermath::NewDataKeptAt(
            cmdr_fs::app_path!("/notes (recovered) (1).txt").to_owned()
        ))
    );
    assert_eq!(
        contents(&inner, Path::new("/notes (recovered).txt")).await.as_deref(),
        Some(&b"AN EARLIER RESCUE"[..]),
        "the earlier rescue is somebody's file too"
    );
}

/// When the name takes neither the new bytes, the original going back, nor a
/// ` (recovered)` name, the new bytes stay under the temp name and the failure
/// says so: reporting a recovered path we never created would send the user to
/// a file that isn't there. ❗ That temp is then all that holds the new bytes,
/// so it's recorded as a landing, out of every in-operation sweep's reach, and
/// the original stays at its aside, recorded too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rescue_that_cannot_rename_reports_the_temp_it_left() {
    let engine = TestOperations::new();
    let inner = dest_holding_the_original(InMemoryVolume::new("Dest")).await;
    inner.set_rename_to_failing(Path::new("/notes.txt"));
    inner.set_rename_to_failing(Path::new("/notes (recovered).txt"));
    let dest: Arc<dyn Volume> = Arc::clone(&inner) as Arc<dyn Volume>;
    let state = Arc::new(unwatched_state(&engine));

    let (temp, landed) = swap_over_the_original_on(&state, &inner, &dest).await;
    let failure = landed.expect_err("every rename onto a real name fails here");

    assert_eq!(failure.aftermath, Some(LandingAftermath::NewDataKeptAt(temp.clone())));
    assert_eq!(
        contents(&inner, &crate::testing::std_view(&temp)).await.as_deref(),
        Some(&b"NEW"[..])
    );
    assert!(
        !state
            .in_flight_temps
            .lock()
            .unwrap()
            .contains(&crate::testing::std_view(&temp)),
        "❗ the only copy of the new bytes is no temp the abandoned-write sweep may delete"
    );
    let aside = names_in_root(&inner)
        .await
        .into_iter()
        .find(|n| n.contains(".cmdr-temp-"))
        .expect("the original stays at its aside");
    assert_eq!(
        contents(&inner, &Path::new("/").join(aside)).await.as_deref(),
        Some(&b"OLD"[..])
    );
}

/// A destination whose `rename` FROM `refuses` answers `PermissionDenied`, and
/// forwards everything else: a server that won't let the original move. With
/// `goes_through`, the rename HAPPENS and the answer still says it didn't: a
/// transport that dropped the response after the server acted.
struct AsideRefused {
    inner: Arc<InMemoryVolume>,
    refuses: PathBuf,
    goes_through: bool,
}

impl Volume for AsideRefused {
    forward_volume_methods!(inner =>
        name, root, lane_key, list_directory, get_metadata, exists, is_directory, create_file,
        create_directory, create_directory_all, delete, get_space_info, local_path, supports_streaming,
        supports_export, supports_local_fs_access, operations_are_local, max_concurrent_ops,
        create_directory_errors_on_existing_dir, scan_for_copy, scan_for_copy_batch, scan_for_conflicts,
        open_read_stream, supports_unknown_length_writes, write_from_stream, write_is_single_shot,
    );
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let from_app = from;
            let from_std = crate::testing::std_view(from);
            let from: &Path = &from_std;
            if from != self.refuses {
                return self.inner.rename(from_app, to, force).await;
            }
            if self.goes_through {
                self.inner.rename(from_app, to, force).await?;
            }
            Err(VolumeError::PermissionDenied {
                path: from.display().to_string(),
                raw_os_error: None,
            })
        })
    }
}

/// The destination refuses to move `/notes.txt`.
async fn dest_refusing_the_aside(inner: InMemoryVolume, goes_through: bool) -> (Arc<InMemoryVolume>, Arc<dyn Volume>) {
    let inner = dest_holding_the_original(inner).await;
    let dest: Arc<dyn Volume> = Arc::new(AsideRefused {
        inner: Arc::clone(&inner),
        refuses: PathBuf::from("/notes.txt"),
        goes_through,
    });
    (inner, dest)
}

/// The server wouldn't let the original move, so the swap can't happen: the
/// original stays exactly as it was, the refusal reaches the caller typed, and
/// the complete-but-unplaced temp goes at once rather than sitting in the
/// user's folder until an hourly reap. The source still holds those bytes, so
/// removing them loses nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_move_aside_keeps_the_original_and_takes_its_own_temp_away() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_refusing_the_aside(InMemoryVolume::new("Dest"), false).await;

    let (_, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    let failure = landed.expect_err("the move aside is rigged to be refused");

    assert!(
        matches!(failure.error, VolumeError::PermissionDenied { .. }),
        "the refusal must arrive typed, got {:?}",
        failure.error
    );
    assert!(
        failure.aftermath.is_none(),
        "nothing was cleared, so nothing was rescued"
    );
    assert_eq!(
        contents(&inner, Path::new("/notes.txt")).await.as_deref(),
        Some(&b"OLD"[..]),
        "❗ the user's file must be exactly as it was"
    );
    assert_eq!(
        names_in_root(&inner).await,
        vec!["notes.txt".to_string()],
        "no `.cmdr-tmp-*` and no aside may be left beside it"
    );
}

/// A move aside that ANSWERED with a refusal but went through anyway (the
/// response lost on the way back) leaves the name empty and the original whole
/// at its aside: landing the new bytes is what the user asked for, and the
/// aside goes once they're in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_aside_that_went_through_despite_its_answer_still_lands_the_new_bytes() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_refusing_the_aside(InMemoryVolume::new("Dest"), true).await;

    let (_, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    landed.expect("the original moved, so the swap completes");

    assert_eq!(
        contents(&inner, Path::new("/notes.txt")).await.as_deref(),
        Some(&b"NEW"[..])
    );
    assert_eq!(names_in_root(&inner).await, vec!["notes.txt".to_string()]);
}

/// When the destination can't even say whether the original moved, the temp
/// stays, and so does the aside's record: the original is whole wherever it is,
/// and the volume's next sweep puts it back if it's aside. Not the moment to
/// guess.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_move_aside_nobody_can_confirm_keeps_the_temp() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_refusing_the_aside(InMemoryVolume::new("Dest"), false).await;
    inner.set_stat_failing(Path::new("/notes.txt"));

    let (temp, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    let failure = landed.expect_err("the move aside is rigged to be refused");

    assert!(matches!(failure.error, VolumeError::PermissionDenied { .. }));
    assert_eq!(
        contents(&inner, &crate::testing::std_view(&temp)).await.as_deref(),
        Some(&b"NEW"[..])
    );
}

/// A refused replace through the whole copy pipeline, on both drivers: the
/// user's file stays, the copy fails typed, and no staging is left behind.
async fn copy_over_a_file_the_server_wont_let_go(engine: &TestOperations, names: &[&str]) {
    let source = Arc::new(InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000));
    for name in names {
        source
            .create_file(
                &crate::testing::app_path_of(&Path::new("/").join(name)),
                format!("SRC-{name}").as_bytes(),
            )
            .await
            .unwrap();
    }
    let inner = Arc::new(InMemoryVolume::new("Dest").with_space_info(10_000_000, 10_000_000));
    inner.create_directory(app_path!("/dest")).await.unwrap();
    inner
        .create_file(app_path!("/dest/notes.txt"), b"THE USER'S FILE")
        .await
        .unwrap();
    let dest: Arc<dyn Volume> = Arc::new(AsideRefused {
        inner: Arc::clone(&inner),
        refuses: PathBuf::from("/dest/notes.txt"),
        goes_through: false,
    });

    let sources: Vec<PathBuf> = names.iter().map(|n| Path::new("/").join(n)).collect();
    let result = super::copy::copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "test-op-refused-replace",
        &Arc::new(engine.new_operation_state(std::time::Duration::from_millis(50))),
        source as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&sources),
        dest,
        &crate::testing::app_path_of(Path::new("/dest")),
        &VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
    let Err(failure) = result else {
        panic!("a replace the destination refused must not report success");
    };
    assert!(
        matches!(failure.error, WriteOperationError::PermissionDenied { .. }),
        "got {:?}",
        failure.error
    );
    assert_eq!(
        contents(&inner, Path::new("/dest/notes.txt")).await.as_deref(),
        Some(&b"THE USER'S FILE"[..]),
        "❗ the user's file must be exactly as it was"
    );
    let leftovers: Vec<String> = inner
        .list_directory(app_path!("/dest"), None)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name.wire().into_owned())
        .filter(|n| n.contains(".cmdr-tmp-") || n.contains(".cmdr-temp-"))
        .collect();
    assert!(leftovers.is_empty(), "no staging may be left behind: {leftovers:?}");
}

/// One source, so the SERIAL driver runs it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serial_a_refused_replace_leaves_no_staging() {
    let engine = TestOperations::new();
    copy_over_a_file_the_server_wont_let_go(&engine, &["notes.txt"]).await;
}

/// Three sources, so the CONCURRENT driver runs them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_a_refused_replace_leaves_no_staging() {
    let engine = TestOperations::new();
    copy_over_a_file_the_server_wont_let_go(&engine, &["a.txt", "notes.txt", "z.txt"]).await;
}

/// A swap whose move aside was refused rescued nothing and lost nothing: the
/// destination still holds the user's file. Here the destination refuses EVERY
/// delete, so the temp can't be taken away either; it stays, recorded as a
/// temp, for the sweeps, which is safe because the source still holds its
/// bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swap_that_never_moved_the_original_reports_no_rescue() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_refusing_the_aside(InMemoryVolume::new("Dest").with_delete_failing(), false).await;

    let (temp, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    let failure = landed.expect_err("the move aside is rigged to fail");

    assert!(
        failure.aftermath.is_none(),
        "nothing was rescued, because nothing was lost"
    );
    assert_eq!(
        contents(&inner, Path::new("/notes.txt")).await.as_deref(),
        Some(&b"OLD"[..])
    );
    assert_eq!(
        contents(&inner, &crate::testing::std_view(&temp)).await.as_deref(),
        Some(&b"NEW"[..]),
        "a temp the destination won't delete stays, whole, for the sweeps"
    );
}

/// The swap landed but the destination won't delete the aside: the new bytes
/// are at the name, and the original stays beside them under the aside's
/// scratch name, recorded, for the volume's next sweep to remove once it sees
/// the replacement whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_aside_the_destination_wont_delete_stays_beside_the_landed_file() {
    let engine = TestOperations::new();
    let inner = dest_holding_the_original(InMemoryVolume::new("Dest").with_delete_failing()).await;
    let dest: Arc<dyn Volume> = Arc::clone(&inner) as Arc<dyn Volume>;

    let (_, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    landed.expect("the new bytes took the name");

    assert_eq!(
        contents(&inner, Path::new("/notes.txt")).await.as_deref(),
        Some(&b"NEW"[..])
    );
    let aside = names_in_root(&inner)
        .await
        .into_iter()
        .find(|n| n.contains(".cmdr-temp-"))
        .expect("the old version stays beside it");
    assert_eq!(
        contents(&inner, &Path::new("/").join(aside)).await.as_deref(),
        Some(&b"OLD"[..])
    );
}

/// The unused import guard: `FileEntry` is what `list_directory` answers with,
/// and the forwarding macro names the type in its expansion.
#[allow(dead_code, reason = "the macro expansion names the type")]
type ListingRow = FileEntry;

/// A state no operation is watching: no journal, no persisted ledger, so the
/// landing is all that happens.
fn unwatched_state(engine: &TestOperations) -> WriteOperationState {
    engine.new_operation_state(std::time::Duration::ZERO)
}

/// A destination whose rename of a temp onto `/notes.txt` HAPPENS and still
/// answers a refusal (the reply lost after the server acted), and which can't
/// stat a temp at all. Optionally the rename doesn't happen either, so a test
/// can tell "landed, unprovable from the temp" from "never landed".
struct LandsThenCantSayAboutTheTemp {
    inner: Arc<InMemoryVolume>,
    goes_through: bool,
}

fn is_a_temp(path: &AppPath) -> bool {
    path.to_text().contains(".cmdr-tmp-")
}

impl Volume for LandsThenCantSayAboutTheTemp {
    forward_volume_methods!(inner =>
        name, root, list_directory, exists, is_directory, create_file,
        create_directory, delete, get_space_info, supports_streaming, open_read_stream,
        supports_unknown_length_writes, write_from_stream,
    );
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        if is_a_temp(path) {
            return Box::pin(async {
                Err(VolumeError::IoError {
                    message: "simulated: the server can't say".into(),
                    raw_os_error: None,
                })
            });
        }
        self.inner.get_metadata(path)
    }
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if !(is_a_temp(from) && to == app_path!("/notes.txt")) {
                return self.inner.rename(from, to, force).await;
            }
            if self.goes_through {
                self.inner.rename(from, to, force).await?;
            }
            Err(VolumeError::IoError {
                message: "simulated: the reply never came back".into(),
                raw_os_error: None,
            })
        })
    }
}

async fn dest_that_cant_stat_the_temp(goes_through: bool) -> (Arc<InMemoryVolume>, Arc<dyn Volume>) {
    let inner = dest_holding_the_original(InMemoryVolume::new("Dest")).await;
    let dest: Arc<dyn Volume> = Arc::new(LandsThenCantSayAboutTheTemp {
        inner: Arc::clone(&inner),
        goes_through,
    });
    (inner, dest)
}

/// ❗ The rename onto the vacated name went through, its answer said it
/// didn't, and the temp's stat can't settle it. The name holds exactly what we
/// wrote, which is proof enough (nothing else could fill a name the swap
/// emptied with our bytes), so the swap landed: no put-back over the new data,
/// and no `NewDataKeptAt` naming a temp that's gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_landing_that_answered_a_refusal_with_an_unstatable_temp_reads_the_name() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_that_cant_stat_the_temp(true).await;

    let (_, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    landed.expect("the new bytes are at the name, so the swap landed");

    assert_eq!(
        contents(&inner, Path::new("/notes.txt")).await.as_deref(),
        Some(&b"NEW"[..])
    );
    assert_eq!(
        names_in_root(&inner).await,
        vec!["notes.txt".to_string()],
        "the original's aside goes once the edit is whole at the name"
    );
}

/// The same unstatable temp, but the rename really didn't happen: the name is
/// provably empty, so the original goes back to it and the temp is a spare
/// copy. Nothing is reported as rescued.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_landing_with_an_unstatable_temp_and_an_empty_name_puts_the_original_back() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_that_cant_stat_the_temp(false).await;

    let (_, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    let failure = landed.expect_err("the rename never happened");

    assert!(
        failure.aftermath.is_none(),
        "nothing was rescued: {:?}",
        failure.aftermath
    );
    assert_eq!(
        contents(&inner, Path::new("/notes.txt")).await.as_deref(),
        Some(&b"OLD"[..]),
        "❗ the user's original is back at its name"
    );
}

/// Neither the temp nor the name can say whether the rename happened: nothing
/// is put back, nothing is claimed as rescued, and both the original (at its
/// aside) and the edit (on its temp, now a recorded landing, so no sweep takes
/// it as garbage) wait for the volume's next sweep, which settles them from
/// what the share shows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_landing_nobody_can_settle_keeps_both_for_the_sweep() {
    let engine = TestOperations::new();
    let (inner, dest) = dest_that_cant_stat_the_temp(false).await;
    inner.set_stat_failing(Path::new("/notes.txt"));

    let (temp, landed) = swap_over_the_original(&engine, &inner, &dest).await;
    let failure = landed.expect_err("nothing proves the rename happened");

    assert!(
        failure.aftermath.is_none(),
        "no rescue path is claimed: {:?}",
        failure.aftermath
    );
    assert_eq!(
        contents(&inner, &crate::testing::std_view(&temp)).await.as_deref(),
        Some(&b"NEW"[..]),
        "the edit stays"
    );
    let aside = names_in_root(&inner)
        .await
        .into_iter()
        .find(|n| n.contains(".cmdr-temp-"))
        .expect("the original stays at its aside");
    assert_eq!(
        contents(&inner, &Path::new("/").join(aside)).await.as_deref(),
        Some(&b"OLD"[..])
    );
}

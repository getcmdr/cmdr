//! The routes a plain `InMemoryVolume` reaches through its server knobs
//! (`cmdr-fs`'s `in_memory/server.rs`), with no wrapper in between: a
//! file→file Overwrite onto a one-step-replace backend, a copy the server makes
//! inside one volume, and a transport's window. Each cell has its control: the
//! same copy on a double without the knob takes the other route.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::staging::is_cmdr_scratch_name;
use cmdr_fs::volume::{InMemoryVolume, Volume};

use super::copy::transfer_concurrency;
use crate::event_sinks::CollectorEventSink;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, VolumeCopyConfig};

const OLD: &[u8] = b"the user's notes, before";
const NEW: &[u8] = b"the new notes from the source";

fn make_state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::ZERO))
}

async fn read(volume: &InMemoryVolume, path: &AppPath) -> Vec<u8> {
    let mut stream = volume.open_read_stream(path).await.expect("the file is there");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.expect("an in-memory read"));
    }
    bytes
}

/// Every name `/dest` lists, sorted.
async fn names_in_dest(volume: &InMemoryVolume) -> Vec<String> {
    let mut names: Vec<String> = volume
        .list_directory(app_path!("/dest"), None)
        .await
        .expect("the folder lists")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    names.sort();
    names
}

/// Copies `/notes.txt` over the user's `/dest/notes.txt` under Overwrite,
/// onto `dest`, which refuses every delete: a swap through an aside then
/// leaves its aside behind, where a one-step replace never deletes at all.
async fn overwrite_notes_onto(dest: InMemoryVolume) -> Arc<InMemoryVolume> {
    let engine = TestOperations::new();
    let source = Arc::new(InMemoryVolume::new("source"));
    source.create_file(app_path!("/notes.txt"), NEW).await.unwrap();
    let dest = Arc::new(dest.with_delete_failing());
    dest.create_directory(app_path!("/dest")).await.unwrap();
    dest.create_file(app_path!("/dest/notes.txt"), OLD).await.unwrap();

    super::copy::copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "op-double-overwrite",
        &make_state(&engine),
        source as Arc<dyn Volume>,
        &[app_path!("/notes.txt").to_owned()],
        Arc::clone(&dest) as Arc<dyn Volume>,
        app_path!("/dest"),
        &VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        },
    )
    .await
    .expect("the Overwrite lands");
    assert_eq!(read(&dest, app_path!("/dest/notes.txt")).await, NEW);
    dest
}

/// ❗ On a double that replaces in one step, the landing is one forced rename:
/// nothing moves aside, so nothing is left to delete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overwrite_onto_an_atomic_replace_double_lands_in_one_replacing_rename() {
    let dest = overwrite_notes_onto(InMemoryVolume::new("dest").with_atomic_replace_rename()).await;
    assert_eq!(names_in_dest(&dest).await, ["notes.txt"]);
}

/// The control: without the knob, the swap moves the original aside, and the
/// refused delete of that aside shows it was there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overwrite_onto_a_plain_double_swaps_through_an_aside() {
    let dest = overwrite_notes_onto(InMemoryVolume::new("dest")).await;
    let names = names_in_dest(&dest).await;
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names.iter().any(|name| is_cmdr_scratch_name(name)), "{names:?}");
}

/// Copies `/notes.txt` into `/backup` on `volume`, which is both sides.
async fn copy_within_one(volume: InMemoryVolume) -> Arc<InMemoryVolume> {
    let engine = TestOperations::new();
    let volume = Arc::new(volume);
    volume.create_file(app_path!("/notes.txt"), NEW).await.unwrap();
    volume.create_directory(app_path!("/backup")).await.unwrap();

    super::copy::copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "op-double-copy-within",
        &make_state(&engine),
        Arc::clone(&volume) as Arc<dyn Volume>,
        &[app_path!("/notes.txt").to_owned()],
        Arc::clone(&volume) as Arc<dyn Volume>,
        app_path!("/backup"),
        &VolumeCopyConfig::default(),
    )
    .await
    .expect("the copy lands");
    assert_eq!(read(&volume, app_path!("/backup/notes.txt")).await, NEW);
    assert_eq!(read(&volume, app_path!("/notes.txt")).await, NEW, "the source stays");
    volume
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_inside_a_copy_within_double_lets_its_server_do_it() {
    let volume = copy_within_one(InMemoryVolume::new("share").with_copy_within()).await;
    assert_eq!(volume.server_copies(), 1);
}

/// The control: a plain double streams the same copy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_inside_a_plain_double_streams() {
    let volume = copy_within_one(InMemoryVolume::new("store")).await;
    assert_eq!(volume.server_copies(), 0);
}

/// `transfer_concurrency` is the one width both serial decisions read: the
/// concurrent driver runs only past a width of one, and the `FileWindow` is
/// serial at one. So a remote window of one puts a copy on the serial window
/// from either side, as a phone does.
#[test]
fn a_remote_window_of_one_runs_the_serial_window() {
    let disk = InMemoryVolume::new("disk");
    let phone = InMemoryVolume::new("phone").with_remote_window(1);
    let share = InMemoryVolume::new("share").with_remote_window(10);
    let narrow_share = InMemoryVolume::new("narrow share").with_remote_window(4);

    assert_eq!(transfer_concurrency(&disk, &phone), 1);
    assert_eq!(transfer_concurrency(&phone, &disk), 1);
    assert_eq!(
        transfer_concurrency(&disk, &share),
        10,
        "a local cap never bounds a remote peer"
    );
    assert_eq!(transfer_concurrency(&narrow_share, &share), 4);
    assert_eq!(transfer_concurrency(&disk, &disk), 32, "the control: two local stores");
}

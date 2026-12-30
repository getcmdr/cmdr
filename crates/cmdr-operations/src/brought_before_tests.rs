//! "Copy the rest" and "Move the rest" of a stopped job: what the first run brought over and nobody changed
//! since stays as it is, whatever the policy, and one that changed on either side is a clash like any other.
//!
//! ❗ Each cell puts other bytes of the same size and date in a file that landed, so one that's copied again
//! shows.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::types::OperationId;

use super::is_date_of_copy;
use crate::carry_on_retry_tests::{Drive, put, stands};
use crate::testing::{app_path_buf, app_path_of};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::{Brought, ConflictResolution, LifecycleStatus};
use crate::undo_test_support::{Journaled, Route};

const EVERY_POLICY: [ConflictResolution; 3] = [
    ConflictResolution::Overwrite,
    ConflictResolution::Stop,
    ConflictResolution::Rename,
];

/// 2025-01-01, and a while later.
const BEFORE: u64 = 1_735_689_600;
const LATER: u64 = BEFORE + 500;

/// `/f/a.txt`, `/f/b.txt`, and `/f/c.txt` on their way from `src` to `dst`, one at a time. Reading `b` goes
/// wrong once, then `c` does, each with `why`, and that stops the job.
struct Stopped {
    journaled: Journaled,
    src: Arc<InMemoryVolume>,
    dst: Arc<InMemoryVolume>,
}

impl Stopped {
    async fn staging(why: VolumeError) -> Self {
        let journaled = Journaled::with(|engine| engine);
        let make = |name: &str| Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000));
        let (src, dst) = (make("src"), make("dst"));
        for file in ["/f/a.txt", "/f/b.txt", "/f/c.txt"] {
            put(&src, file).await;
            src.set_modified_at(&app_path_buf(file), Some(BEFORE));
        }
        dst.create_directory(&app_path_buf("/to")).await.expect("a folder");
        let faulty = FaultyVolume::wrapping(Arc::clone(&src)).with_max_concurrent_ops(1);
        let faulty = faulty.failing_call_at(FaultyOp::OpenReadStream, "/f/b.txt", 1, why.clone());
        let faulty = FaultyVolume::wrapping(faulty.arc()).with_max_concurrent_ops(1);
        let faulty = faulty.failing_call_at(FaultyOp::OpenReadStream, "/f/c.txt", 1, why);
        let volumes = journaled.engine.volumes();
        volumes.register(&test_volume_id("src"), faulty.arc() as Arc<dyn Volume>);
        volumes.register(&test_volume_id("dst"), Arc::clone(&dst) as Arc<dyn Volume>);
        Self { journaled, src, dst }
    }

    /// Runs the job until `b` stops it, and leaves other bytes in the `a` that landed at `landed`.
    async fn stops(&self, is_move: bool, policy: ConflictResolution, landed: &str) -> OperationId {
        let route = Route {
            is_move,
            from: "src",
            to: "dst",
        };
        let (into, sink) = (app_path_buf("/to"), self.journaled.keeping_rows());
        let picked = vec![app_path_buf("/f")];
        let id = self.journaled.transfer(route, picked, &into, policy, sink).await;
        let row = self.journaled.row_of(&id).expect("its row stays");
        assert_eq!(row.status, LifecycleStatus::Failed, "{row:?}");
        assert!(stands(&self.dst, landed).await && !stands(&self.dst, "/to/f/b.txt").await);
        self.marks(landed).await;
        id
    }

    /// Clicks Retry on the row of `id`, and waits for that run to end, however it does.
    async fn goes_on(&self, id: &OperationId) {
        self.journaled.events.settled.lock_ignore_poison().clear();
        self.journaled
            .engine
            .retry_failed_operation(id)
            .await
            .expect("it starts");
        wait_until_async(Duration::from_secs(5), "the Retry settles", || {
            !self.journaled.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
    }

    /// Other bytes, of the same size and date.
    async fn marks(&self, path: &str) {
        let entry = self.dst.get_metadata(&app_path_buf(path)).await.expect("it landed");
        assert_eq!(entry.modified_at, Some(BEFORE), "a copy keeps the date");
        let size = usize::try_from(entry.size.expect("a size")).expect("a small one");
        let marked = vec![b'#'; size];
        self.dst.replace_file_from_outside(&app_path_buf(path), marked, BEFORE);
    }

    async fn is_marked(&self, path: &str) -> bool {
        let mut stream = self.dst.open_read_stream(&app_path_buf(path)).await.expect("it opens");
        let chunk = stream.next_chunk().await.expect("bytes").expect("a chunk");
        chunk.iter().all(|byte| *byte == b'#')
    }
}

fn denied() -> VolumeError {
    VolumeError::PermissionDenied {
        path: "/f/b.txt".to_owned(),
        raw_os_error: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rest_leaves_what_the_first_run_landed_alone_and_asks_nothing() {
    for policy in EVERY_POLICY {
        for is_move in [false, true] {
            let cell = format!("{policy:?}, move: {is_move}");
            let rig = Stopped::staging(denied()).await;
            let first = rig.stops(is_move, policy, "/to/f/a.txt").await;
            // The first Retry stops in turn, at `c`.
            rig.goes_on(&first).await;
            assert!(!stands(&rig.dst, "/to/f/c.txt").await, "{cell}");
            rig.marks("/to/f/b.txt").await;
            let second = rig.journaled.engine.list_operations().remove(0).operation_id;

            rig.journaled.retry(&OperationId::from_wire(second)).await;

            assert!(stands(&rig.dst, "/to/f/c.txt").await, "{cell}");
            for landed in ["/to/f/a.txt", "/to/f/b.txt"] {
                assert!(rig.is_marked(landed).await, "❗ {cell}: {landed} was copied again");
            }
            let all = rig
                .dst
                .list_directory(&app_path_buf("/to/f"), None)
                .await
                .expect("lists");
            assert_eq!(all.len(), 3, "❗ {cell}: no second copy");
            let asked = rig.journaled.events.conflicts.lock_ignore_poison().len();
            assert_eq!(asked, 0, "❗ {cell}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_changed_on_either_side_is_a_clash_like_any_other() {
    for at_the_source in [true, false] {
        let rig = Stopped::staging(denied()).await;
        let id = rig.stops(false, ConflictResolution::Overwrite, "/to/f/a.txt").await;
        let (volume, path) = match at_the_source {
            true => (&rig.src, "/f/a.txt"),
            false => (&rig.dst, "/to/f/a.txt"),
        };
        volume.set_modified_at(&app_path_buf(path), Some(LATER));
        // `c` stops this one too, once `a` is settled.
        rig.goes_on(&id).await;

        assert!(
            !rig.is_marked("/to/f/a.txt").await,
            "❗ changed at the source: {at_the_source}, so it's replaced"
        );
    }
}

/// ❗ A drive that was pulled out may have kept a name and lost the bytes, so its files get the policy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_pulled_out_drive_took_is_not_trusted() {
    let why = VolumeError::DeviceDisconnected("pulled out".into());
    let rig = Stopped::staging(why).await;
    let id = rig.stops(false, ConflictResolution::Overwrite, "/to/f/a.txt").await;

    rig.goes_on(&id).await;

    assert!(!rig.is_marked("/to/f/a.txt").await, "❗ it's replaced");
}

/// A file both runs kept beside one that was there before isn't kept a third time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_landed_under_another_name_is_known_by_it() {
    let rig = Stopped::staging(denied()).await;
    put(&rig.dst, "/to/f/a.txt").await;
    let id = rig.stops(false, ConflictResolution::Rename, "/to/f/a (1).txt").await;

    rig.goes_on(&id).await;

    assert!(rig.is_marked("/to/f/a (1).txt").await);
    assert!(!stands(&rig.dst, "/to/f/a (2).txt").await, "❗ one more copy of it");
}

/// ❗ Of two picked files with one name, size, and date, only the one that landed is there already.
#[test]
fn another_file_of_the_same_name_is_not_the_one_that_landed() {
    let mut before = Brought::default();
    let place = Path::new("/to/x.txt");
    before.note(Path::new("/two/x.txt"), place);
    before.note_app(&app_path_buf("/two/x.txt"), &app_path_buf("/to/x.txt"));

    assert_eq!(before.place_of(Path::new("/two/x.txt"), place), Some(place));
    assert_eq!(before.place_of(Path::new("/one/x.txt"), place), None, "❗");
    let other = before
        .app_place_of(&app_path_buf("/one/x.txt"), &app_path_buf("/to/x.txt"))
        .is_some();
    assert!(!other, "❗");
}

/// The local engines, where a policy that asks would wait for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_the_disk_the_rest_leaves_what_landed_alone() {
    for policy in EVERY_POLICY {
        for changed in [None, Some("from/a.txt"), Some("to/a.txt")] {
            if changed.is_some() && policy != ConflictResolution::Overwrite {
                continue;
            }
            let cell = format!("{policy:?}, changed: {changed:?}");
            let dir = TestDir::new("copy-the-rest");
            for folder in ["from", "to"] {
                std::fs::create_dir(dir.join(folder)).expect("mkdir");
            }
            let names = ["a.txt", "b.txt"];
            for name in names {
                std::fs::write(dir.join("from").join(name), "photo").expect("write");
            }
            let bad = HashSet::from([dir.join("from/b.txt")]);
            let drive = Arc::new(Drive(Mutex::new(bad)));
            let journaled = Journaled::with(|engine| engine.own_writes(drive.clone()));
            let picked: Vec<AppPathBuf> = names.map(|name| app_path_of(&dir.join("from").join(name))).to_vec();
            let (into, sink) = (app_path_of(&dir.join("to")), journaled.keeping_rows());
            let route = Route::on_the_disk(false);
            let id = journaled.transfer(route, picked, &into, policy, sink).await;
            assert!(!dir.join("to/b.txt").exists(), "{cell}");
            drive.0.lock_ignore_poison().clear();
            let landed = dir.join("to/a.txt");
            let date = std::fs::metadata(&landed)
                .expect("it landed")
                .modified()
                .expect("a date");
            std::fs::write(&landed, "#####").expect("write");
            set_date(&landed, date);
            if let Some(changed) = changed {
                set_date(&dir.join(changed), date + Duration::from_secs(500));
            }

            journaled.retry(&id).await;

            let text = std::fs::read_to_string(&landed).expect("it reads");
            assert_eq!(text == "#####", changed.is_none(), "❗ {cell}: {text}");
            assert!(dir.join("to/b.txt").exists(), "{cell}");
            assert_eq!(std::fs::read_dir(dir.join("to")).expect("lists").count(), 2, "{cell}");
        }
    }
}

fn set_date(path: &Path, date: SystemTime) {
    let file = std::fs::File::options().write(true).open(path).expect("it opens");
    file.set_modified(date).expect("a date");
}

#[test]
fn a_date_matches_as_near_as_the_disk_keeps_it() {
    let at = |secs, nanos| SystemTime::UNIX_EPOCH + Duration::new(BEFORE + secs, nanos);
    let matches = [
        (at(1, 500_000_000), at(1, 500_000_000)),
        (at(1, 500_000_000), at(1, 0)),
        (at(1, 999_999_999), at(0, 0)),
        (at(1, 123_456_789), at(1, 120_000_000)),
    ];
    for (original, landed) in matches {
        assert!(is_date_of_copy(original, landed), "{original:?}, {landed:?}");
    }
    let changed = [
        (at(2, 0), at(0, 0)),
        (at(2, 0), at(1, 0)),
        (at(1, 500_000_000), at(1, 400_000_000)),
        (at(0, 0), at(500, 0)),
    ];
    for (original, landed) in changed {
        assert!(!is_date_of_copy(original, landed), "❗ {original:?}, {landed:?}");
    }
}

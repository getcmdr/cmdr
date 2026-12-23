//! A batch rename on a real drive (macOS): an APFS disk image that's pulled while an item is on
//! its private name, and comes back at another mount point.
//!
//! `#[ignore]`d: each attaches a real disk image. Hand-run with
//! `cargo nextest run -p cmdr-operations --run-ignored only -E 'test(rename::real_image::)'`,
//! or through `pnpm check disk-images`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX;
use cmdr_fs::testing::disk_images::{DiskImage, DiskImageSession, ImageSpec};
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::Initiator;

use super::bulk::BulkRenameRow;
use crate::event_sinks::CollectorEventSink;
use crate::host::testing::pane_order_host;
use crate::testing::{TestOperations, app_path_of};

const WAIT: Duration = Duration::from_secs(20);
const DRIVE: &str = "vol-pulled-drive";

/// Pulls the drive at the `left`th announcement, two per step.
struct PullsTheDrive {
    left: AtomicUsize,
    image: Arc<Mutex<DiskImage>>,
}

impl crate::host::OwnWrites for PullsTheDrive {
    fn announce(&self, _path: &Path) {
        if self.left.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.image.lock_ignore_poison().force_detach().expect("the drive goes");
        }
    }
}

fn drive_at(root: &Path) -> Arc<dyn Volume> {
    Arc::new(cmdr_local::LocalVolume::local_folder("Stick", root, pane_order_host()))
}

/// `name` in the native folder `dir`.
fn in_dir(dir: &Path, name: &str) -> PathBuf {
    dir.join(name) // allowed-std-join: a real disk image's native mount
}

fn rows(dir: &Path, renames: &[(&str, &str)]) -> Vec<BulkRenameRow> {
    (renames.iter().enumerate())
        .map(|(index, (from, to))| BulkRenameRow {
            row_id: index.to_string(),
            expected_fingerprint: crate::SourceFingerprint::capture_local(&in_dir(dir, from)).expect("a fingerprint"),
            source: app_path_of(&in_dir(dir, from)),
            destination: app_path_of(&in_dir(dir, to)),
        })
        .collect()
}

async fn run(engine: &TestOperations, volume_id: &str, rows: Vec<BulkRenameRow>) -> Arc<CollectorEventSink> {
    let events = Arc::new(CollectorEventSink::new());
    engine
        .start_renames(events.clone(), volume_id.to_string(), rows, Initiator::User, None)
        .await
        .expect("the batch starts");
    wait_until_async(WAIT, "the batch to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    events
}

fn names_in(dir: &Path) -> Vec<String> {
    (cmdr_fs::dir_read::read_dir(dir).expect("it lists"))
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect()
}

fn hides_one(dir: &Path) -> bool {
    names_in(dir)
        .iter()
        .any(|name| name.starts_with(BULK_RENAME_TEMP_PREFIX))
}

/// What's in `dir`, as `name=content`.
fn held(dir: &Path) -> Vec<String> {
    let mut held: Vec<String> = names_in(dir)
        .into_iter()
        .map(|name| {
            format!(
                "{name}={}",
                std::fs::read_to_string(in_dir(dir, &name)).expect("it reads")
            )
        })
        .collect();
    held.sort();
    held
}

/// ❗ Pulled right after the first step of a swap: the batch ends, the item is hidden on the drive,
/// and it has its name again once the drive is back, wherever it's mounted then. In the same run,
/// and after a relaunch.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "attaches a real disk image"]
async fn a_drive_pulled_in_the_middle_of_a_swap_hides_nothing_once_its_back_elsewhere() {
    let session = DiskImageSession::acquire();
    for relaunches in [false, true] {
        // Declared first, so the image is ejected before its mount folder goes.
        let elsewhere = TestDir::new("pulled-drive-elsewhere");
        let image = DiskImage::attach(&session, ImageSpec::Apfs).expect("attach");
        let first_root = image.volumes()[0].mount_point.clone();
        let image = Arc::new(Mutex::new(image));
        let dir = in_dir(&first_root, "d");
        std::fs::create_dir(&dir).expect("seed");
        for name in ["a", "b"] {
            std::fs::write(in_dir(&dir, name), name).expect("seed");
        }
        // On disk before the drive goes, as a file made a while ago is.
        // SAFETY: a plain syscall with no arguments.
        unsafe { libc::sync() };

        let data = TestDir::new("pulled-drive-data");
        let writes = Arc::new(PullsTheDrive {
            left: 3.into(),
            image: Arc::clone(&image),
        });
        let engine = TestOperations::with(|builder| builder.own_writes(writes));
        engine.claim_ledger(Some(&data)).expect("the first claim").wait();
        engine.volumes().register(DRIVE, drive_at(&first_root));
        run(&engine, DRIVE, rows(&dir, &[("a", "b"), ("b", "a")])).await;
        engine.volumes().unregister(DRIVE);
        assert!(!dir.exists(), "the drive is gone");

        let root = {
            let mut image = image.lock_ignore_poison();
            image.reattach().expect("the drive is back");
            let back = image.remount_volume_at(0, &elsewhere).expect("mounted elsewhere");
            back.mount_point.clone()
        };
        let dir = in_dir(&root, "d");
        // A pulled APFS drive may have lost its last rename: then there's nothing to put back.
        let was_hidden = hides_one(&dir);

        let next = match relaunches {
            true => {
                drop(engine);
                let next = TestOperations::new();
                next.claim_ledger(Some(&data)).expect("the claim").wait();
                next
            }
            false => engine,
        };
        assert_eq!(hides_one(&dir), was_hidden, "it waits for its drive");
        next.volumes().register(DRIVE, drive_at(&root));
        wait_until_async(WAIT, "every leftover to be settled", || {
            next.stores().ledger().live_paths().is_empty()
        })
        .await;
        assert_eq!(held(&dir), ["a=a", "b=b"], "relaunched: {relaunches}");
        assert_eq!(
            next.events().renamed_items_back.lock_ignore_poison().len(),
            usize::from(was_hidden)
        );
    }
}

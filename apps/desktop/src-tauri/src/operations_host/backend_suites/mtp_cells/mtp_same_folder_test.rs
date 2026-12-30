//! A phone's file or folder moved into the folder it's already in, over a virtual MTP
//! device and through the start the app uses.
//!
//! One phone folder has two spellings: a row says `/Documents`, and a pane opened from the volume
//! switcher or the anchored destination says `mtp://{device}/{storage}/Documents`. Whichever ones
//! meet, the item lands on itself: a move leaves it alone, with no clash, whatever the policy says.
//! The copies are `cmdr-operations`' `two_spellings_tests.rs`: a file's copy within one phone waits
//! for the device it's reading from, whichever folder it goes to.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::deadline::Deadline;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::VolumeId;
use cmdr_mtp::virtual_device::rescan_virtual_device;
use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{ConflictResolution, OperationEventSink, SourceItemInput, VolumeCopyConfig, WriteOperationError};

use crate::mtp::test_support::{ConnectedDevice, connect_virtual_device, device_lock, teardown, volume_for};
use crate::operations_host::app_engine;
use crate::volume_registry::get_volume_manager;

const POLICIES: [ConflictResolution; 3] = [
    ConflictResolution::Overwrite,
    ConflictResolution::Rename,
    ConflictResolution::Skip,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verb {
    Copy,
    Move,
}

/// Every pair of spellings, a source's and a destination's (`Phone::spellings`).
const SPELLINGS: [(usize, usize); 4] = [(0, 0), (0, 1), (1, 0), (1, 1)];

/// A phone whose `/Documents` holds one folder per case, each with `report.txt` and
/// `album/{a,b}.jpg`. One phone for them all: connecting one is most of a cell's time.
struct Phone {
    device: ConnectedDevice,
    id: VolumeId,
}

impl Phone {
    async fn with_folders(folders: &[String]) -> Self {
        let device = connect_virtual_device().await;
        for folder in folders {
            let dir = device.root().join("internal/Documents").join(folder);
            std::fs::create_dir_all(dir.join("album")).expect("the album");
            std::fs::write(dir.join("report.txt"), b"the only report").expect("report.txt");
            std::fs::write(dir.join("album/a.jpg"), b"the only a").expect("a.jpg");
            std::fs::write(dir.join("album/b.jpg"), b"the only b").expect("b.jpg");
        }
        rescan_virtual_device();
        let id = cmdr_fs::volume::mtp_ids::mtp_volume_id(&device.id, device.storage_id);
        get_volume_manager().register(&id, Arc::new(volume_for(&device, None).await));
        Self { device, id }
    }

    /// `inner` (`/Documents`) as a row spells it, and as the storage's URL does.
    fn spellings(&self, inner: &str) -> [String; 2] {
        let url = format!("mtp://{}/{}{inner}", self.device.id, self.device.storage_id);
        [inner.to_owned(), url]
    }

    /// Every file under `/Documents/{folder}` on the phone's own storage, with its bytes.
    fn files(&self, folder: &str) -> BTreeMap<String, Vec<u8>> {
        fn walk(dir: &Path, base: &Path, found: &mut BTreeMap<String, Vec<u8>>) {
            for entry in std::fs::read_dir(dir)
                .expect("lists")
                .map(|entry| entry.expect("an entry"))
            {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, base, found);
                } else {
                    let name = path
                        .strip_prefix(base)
                        .expect("under it")
                        .to_string_lossy()
                        .into_owned();
                    found.insert(name, std::fs::read(&path).expect("reads"));
                }
            }
        }
        let base = self.device.root().join("internal/Documents").join(folder);
        let mut found = BTreeMap::new();
        walk(&base, &base, &mut found);
        found
    }

    async fn run(&self, verb: Verb, source: &str, dest: &str, policy: ConflictResolution) -> Arc<CollectorEventSink> {
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
        let sources = vec![AppPathBuf::from_wire(source).expect("an app path")];
        let config = VolumeCopyConfig {
            conflict_resolution: policy,
            ..VolumeCopyConfig::default()
        };
        let (id, dest, by) = (self.id.clone(), dest.to_owned(), Initiator::User);
        let started = match verb {
            Verb::Copy => {
                app_engine()
                    .start_volume_copy(sink, id.clone(), sources, id, dest, config, by, None)
                    .await
            }
            Verb::Move => {
                app_engine()
                    .start_volume_move(sink, id.clone(), sources, id, dest, config, by, None)
                    .await
            }
        };
        if started.is_ok() {
            wait_until_async(Duration::from_secs(20), "the operation settles", || {
                !events.settled.lock_ignore_poison().is_empty()
            })
            .await;
        }
        events
    }

    async fn unplugged(self) {
        get_volume_manager().unregister(&self.id);
        teardown(self.device).await;
    }
}

/// Moves `item` (`report.txt`) into its own folder in every spelling, under every policy.
async fn stays_whole(item: &str) {
    let _guard = device_lock().await;
    let mut cases = Vec::new();
    for policy in POLICIES {
        for (from, to) in SPELLINGS {
            cases.push((format!("{policy:?}-{from}{to}"), policy, from, to));
        }
    }
    let folders: Vec<String> = cases.iter().map(|(folder, ..)| folder.clone()).collect();
    let phone = Phone::with_folders(&folders).await;

    let mut wrong = Vec::new();
    for (folder, policy, from, to) in cases {
        let source = &phone.spellings(&format!("/Documents/{folder}/{item}"))[from];
        let dest = &phone.spellings(&format!("/Documents/{folder}"))[to];
        let expected = phone.files(&folder);

        let events = phone.run(Verb::Move, source, dest, policy).await;

        let found = phone.files(&folder);
        let errors = events.errors.lock_ignore_poison();
        if found != expected || !errors.is_empty() {
            let names: Vec<_> = found.keys().collect();
            wrong.push(format!(
                "{source} into {dest}, {policy:?}: {names:?}, errors: {}",
                errors.len()
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    phone.unplugged().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_file_moved_into_its_own_folder_stays_whole() {
    stays_whole("report.txt").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_folder_moved_into_its_own_folder_stays_whole() {
    stays_whole("album").await;
}

/// ❗ A folder never goes into itself, whichever spellings name the two: it refuses, and makes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_folder_never_goes_into_itself() {
    let _guard = device_lock().await;
    let phone = Phone::with_folders(&["own".to_owned()]).await;
    let before = phone.files("own");
    for verb in [Verb::Copy, Verb::Move] {
        for (from, to) in SPELLINGS {
            let source = &phone.spellings("/Documents/own/album")[from];
            let dest = &phone.spellings("/Documents/own/album/inner")[to];
            let events = phone.run(verb, source, dest, ConflictResolution::Overwrite).await;
            let what = format!("{verb:?} {source} into {dest}");
            assert_eq!(phone.files("own"), before, "{what}");
            let errors = events.errors.lock_ignore_poison();
            assert!(
                matches!(
                    errors.as_slice(),
                    [event] if matches!(event.error, WriteOperationError::DestinationInsideSource { .. })
                ),
                "{what}: {errors:?}"
            );
            let inner = phone.device.root().join("internal/Documents/own/album/inner");
            assert!(!inner.exists(), "{what}");
        }
    }
    phone.unplugged().await;
}

/// The dialog's check says what the engine will do: no clash with the item itself, and one with
/// another item of that name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_the_conflict_check_sees_an_item_isnt_its_own_clash() {
    let _guard = device_lock().await;
    let phone = Phone::with_folders(&[]).await;
    std::fs::write(phone.device.root().join("internal/Music/report.txt"), b"another").expect("written");
    rescan_virtual_device();
    for (from, clashes) in [("/Documents/report.txt", 0), ("/Music/report.txt", 1)] {
        for source in phone.spellings(from) {
            for dest in phone.spellings("/Documents") {
                let found = app_engine()
                    .scan_volume_for_conflicts_within(
                        Deadline::new(Duration::from_secs(20)),
                        format!("check {source} {dest}"),
                        phone.id.clone(),
                        vec![SourceItemInput {
                            name: "report.txt".to_owned(),
                            size: 7,
                            modified: None,
                            is_directory: false,
                        }],
                        dest.clone(),
                        Some(phone.id.clone()),
                        Some(vec![AppPathBuf::from_wire(&source).expect("an app path")]),
                    )
                    .await
                    .expect("answers");
                assert_eq!(found.len(), clashes, "{source} into {dest}");
            }
        }
    }
    phone.unplugged().await;
}

//! A phone's folder has two spellings (`/Documents` in its rows, `mtp://phone/1/Documents` from its
//! root), and a transfer that stays on the phone meets both: a row's source, an anchored
//! destination. Through the starts, over a store that takes either.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::test_fixtures::{build_zip, stored};
use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume, VolumeId};
use cmdr_operation_log::types::Initiator;

use super::OperationEventSink;
use super::event_sinks::CollectorEventSink;
use super::source_binding::{ExpectedSources, SourceFingerprint};
use super::testing::TestOperations;
use super::types::{ConflictResolution, ExtractLanding, TransferLeaves, VolumeCopyConfig, WriteOperationError};

const ROOT: &str = "mtp://phone/1";
const POLICIES: [ConflictResolution; 4] = [
    ConflictResolution::Stop,
    ConflictResolution::Overwrite,
    ConflictResolution::Rename,
    ConflictResolution::Skip,
];

fn at(text: &str) -> AppPathBuf {
    AppPathBuf::from_wire(text).expect("an app path")
}

/// `inner` as a row spells it, and as the root does.
fn spellings(inner: &str) -> [String; 2] {
    [inner.to_owned(), format!("{ROOT}{inner}")]
}

#[derive(Clone, Copy, Debug)]
enum Verb {
    Copy,
    Move,
}

struct Phone {
    engine: TestOperations,
    id: VolumeId,
    volume: Arc<InMemoryVolume>,
}

impl Phone {
    /// Holds `/Documents/report.txt`, `/Documents/album/{a,b}.jpg`, and an empty `/Music`.
    async fn new() -> Self {
        let volume = InMemoryVolume::new("Phone").with_root(ROOT).with_rows_from_slash();
        let volume = Arc::new(volume);
        for folder in ["/Documents", "/Documents/album", "/Music"] {
            volume.create_directory(&at(folder)).await.expect("a folder");
        }
        for file in [
            "/Documents/report.txt",
            "/Documents/album/a.jpg",
            "/Documents/album/b.jpg",
        ] {
            volume.create_file(&at(file), file.as_bytes()).await.expect("a file");
        }
        let engine = TestOperations::new();
        let id = test_volume_id("phone");
        engine.volumes().register(&id, Arc::clone(&volume) as Arc<dyn Volume>);
        Self { engine, id, volume }
    }

    /// Every entry below the root, a file with its bytes.
    async fn entries(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        let mut found = BTreeMap::new();
        let mut folders = vec![at("/")];
        while let Some(folder) = folders.pop() {
            for entry in self.volume.list_directory(&folder, None).await.expect("lists") {
                let path = entry.path.as_app_path().to_owned();
                let bytes = if entry.is_directory {
                    folders.push(path.clone());
                    None
                } else {
                    let mut stream = self.volume.open_read_stream(&path).await.expect("opens");
                    let mut bytes = Vec::new();
                    while let Some(chunk) = stream.next_chunk().await {
                        bytes.extend_from_slice(&chunk.expect("reads"));
                    }
                    Some(bytes)
                };
                found.insert(path.wire().into_owned(), bytes);
            }
        }
        found
    }

    async fn run(
        &self,
        verb: Verb,
        source: &str,
        dest: &str,
        policy: ConflictResolution,
        expected: Option<ExpectedSources>,
    ) -> Arc<CollectorEventSink> {
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
        let config = VolumeCopyConfig {
            conflict_resolution: policy,
            ..VolumeCopyConfig::default()
        };
        let (id, sources, dest, by) = (self.id.clone(), vec![at(source)], dest.to_owned(), Initiator::User);
        let engine = &self.engine;
        match verb {
            Verb::Copy => {
                engine
                    .start_volume_copy(sink, id.clone(), sources, id, dest, config, by, expected)
                    .await
            }
            Verb::Move => {
                engine
                    .start_volume_move(sink, id.clone(), sources, id, dest, config, by, expected)
                    .await
            }
        }
        .expect("starts");
        // A question nobody answers parks it for good.
        wait_until_async(Duration::from_secs(5), "the operation settles or asks", || {
            !events.settled.lock_ignore_poison().is_empty() || !events.conflicts.lock_ignore_poison().is_empty()
        })
        .await;
        events
    }
}

/// Runs `item` into `/Documents`, where it already is, under every policy and in every spelling.
/// `added` is what a copy leaves beside it: each entry, and the original it holds the bytes of.
async fn lands_on_itself(verb: Verb, item: &str, added: &[(&str, &str)]) {
    let mut wrong = Vec::new();
    for policy in POLICIES {
        for source in spellings(item) {
            for dest in spellings("/Documents") {
                let phone = Phone::new().await;
                let mut expected = phone.entries().await;
                for (new, original) in added {
                    expected.insert((*new).to_owned(), expected[*original].clone());
                }
                let events = phone.run(verb, &source, &dest, policy, None).await;
                let found = phone.entries().await;
                let (errors, asked) = (
                    events.errors.lock_ignore_poison().len(),
                    events.conflicts.lock_ignore_poison().len(),
                );
                if found != expected || errors + asked > 0 {
                    let names: Vec<_> = found.keys().collect();
                    wrong.push(format!(
                        "{source} into {dest}, {policy:?}: {names:?}, errors {errors}, asked {asked}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{verb:?}:\n{}", wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_copied_into_its_own_folder_is_duplicated() {
    let added = [("/Documents/report (1).txt", "/Documents/report.txt")];
    lands_on_itself(Verb::Copy, "/Documents/report.txt", &added).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_copied_into_its_own_folder_is_duplicated() {
    let added = [
        ("/Documents/album (1)", "/Documents/album"),
        ("/Documents/album (1)/a.jpg", "/Documents/album/a.jpg"),
        ("/Documents/album (1)/b.jpg", "/Documents/album/b.jpg"),
    ];
    lands_on_itself(Verb::Copy, "/Documents/album", &added).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_moved_into_its_own_folder_stays() {
    lands_on_itself(Verb::Move, "/Documents/report.txt", &[]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_moved_into_its_own_folder_stays() {
    lands_on_itself(Verb::Move, "/Documents/album", &[]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_never_goes_into_itself() {
    for verb in [Verb::Copy, Verb::Move] {
        for source in spellings("/Documents/album") {
            for dest in spellings("/Documents/album/inner") {
                let phone = Phone::new().await;
                let before = phone.entries().await;
                let events = phone
                    .run(verb, &source, &dest, ConflictResolution::Overwrite, None)
                    .await;
                let what = format!("{verb:?} {source} into {dest}");
                assert_eq!(phone.entries().await, before, "{what}");
                let errors = events.errors.lock_ignore_poison();
                assert!(
                    matches!(
                        errors.as_slice(),
                        [event] if matches!(event.error, WriteOperationError::DestinationInsideSource { .. })
                    ),
                    "{what}: {errors:?}"
                );
            }
        }
    }
}

/// ❗ Two different items never count as one: the same name in another folder still moves, and a
/// file in the way there is still replaced only because the policy says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_of_that_name_elsewhere_still_moves() {
    for source in spellings("/Documents/report.txt") {
        for dest in spellings("/Music") {
            for (policy, moves) in [(ConflictResolution::Overwrite, true), (ConflictResolution::Skip, false)] {
                let phone = Phone::new().await;
                let other = at("/Music/report.txt");
                phone.volume.create_file(&other, b"another").await.expect("in the way");
                let mut expected = phone.entries().await;
                if moves {
                    let bytes = expected.remove("/Documents/report.txt").expect("there");
                    expected.insert("/Music/report.txt".to_owned(), bytes);
                }
                phone.run(Verb::Move, &source, &dest, policy, None).await;
                assert_eq!(phone.entries().await, expected, "{source} into {dest}, {policy:?}");
            }
        }
    }
}

/// An agent's transfer is held to what the source looked like when it was reviewed, in whichever
/// spelling it was: a re-spelled source is still that one, and a changed one is still refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reviewed_source_is_still_known_and_a_changed_one_still_isnt() {
    for source in spellings("/Documents/report.txt") {
        for changed in [false, true] {
            let phone = Phone::new().await;
            let path = at(&source);
            let print = SourceFingerprint::capture_remote(&*phone.volume, &path)
                .await
                .expect("a print");
            if changed {
                phone.volume.delete(&path).await.expect("gone");
                phone.volume.create_file(&path, b"other").await.expect("back, changed");
            }
            let expected = ExpectedSources::new([(path, print)]);
            phone
                .run(Verb::Move, &source, "/Music", ConflictResolution::Skip, Some(expected))
                .await;
            let entries = phone.entries().await;
            assert_eq!(entries.contains_key("/Music/report.txt"), !changed, "{source}");
            assert_eq!(entries.contains_key("/Documents/report.txt"), changed, "{source}");
        }
    }
}

/// An archive written onto one of its own sources, or into a folder it packs, would take that
/// source's place, and deleting the originals after would take the archive with them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_never_replaces_or_lands_in_what_it_packs() {
    for (item, archive) in [
        ("/Documents/box.zip", "/Documents/box.zip"),
        ("/Documents/album", "/Documents/album/album.zip"),
    ] {
        for source in spellings(item) {
            for dest in spellings(archive) {
                let phone = Phone::new().await;
                let packed = at("/Documents/box.zip");
                phone.volume.create_file(&packed, b"packed").await.expect("a file");
                let before = phone.entries().await;
                let config = VolumeCopyConfig {
                    conflict_resolution: ConflictResolution::Overwrite,
                    ..VolumeCopyConfig::default()
                };
                let started = phone
                    .engine
                    .start_volume_compress(
                        Arc::new(CollectorEventSink::new()),
                        phone.id.clone(),
                        vec![at(&source)],
                        phone.id.clone(),
                        dest.clone(),
                        config,
                        None,
                        Initiator::User,
                    )
                    .await;
                let what = format!("{source} into {dest}");
                assert!(
                    matches!(started, Err(WriteOperationError::DestinationInsideSource { .. })),
                    "{what}: {started:?}"
                );
                assert_eq!(phone.entries().await, before, "{what}");
            }
        }
    }
}

/// ❗ `report.txt` and `Report.txt` are two files on a phone: naming one as the other, in the folder
/// that holds both, leaves each with its own bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_in_other_capitals_is_never_replaced() {
    for source in spellings("/Documents/report.txt") {
        for dest in spellings("/Documents") {
            let phone = Phone::new().await;
            let other = at("/Documents/Report.txt");
            phone.volume.create_file(&other, b"another").await.expect("a file");
            let before = phone.entries().await;
            let events = Arc::new(CollectorEventSink::new());
            let config = VolumeCopyConfig {
                conflict_resolution: ConflictResolution::Overwrite,
                leaves: TransferLeaves::single("Report.txt"),
                ..VolumeCopyConfig::default()
            };
            let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
            let (from, to) = (phone.id.clone(), phone.id.clone());
            phone
                .engine
                .start_volume_move(
                    sink,
                    from,
                    vec![at(&source)],
                    to,
                    dest.clone(),
                    config,
                    Initiator::User,
                    None,
                )
                .await
                .expect("starts");
            wait_until_async(Duration::from_secs(5), "the move settles", || {
                !events.settled.lock_ignore_poison().is_empty()
            })
            .await;
            assert_eq!(phone.entries().await, before, "{source} into {dest}");
        }
    }
}

/// Two storages of one phone each have a `/Documents`: packing one onto the other isn't a clash.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_packs_onto_another_storage_of_its_phone() {
    let phone = Phone::new().await;
    let card = InMemoryVolume::new("Card")
        .with_root("mtp://phone/2")
        .with_rows_from_slash();
    let card = Arc::new(card.with_lane_key(phone.volume.lane_key().as_str()));
    card.create_directory(&at("/Documents")).await.expect("a folder");
    let card_id = test_volume_id("card");
    phone
        .engine
        .volumes()
        .register(&card_id, Arc::clone(&card) as Arc<dyn Volume>);
    let events = Arc::new(CollectorEventSink::new());
    phone
        .engine
        .start_volume_compress(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            phone.id.clone(),
            vec![at("/Documents")],
            card_id,
            "/Documents/all.zip".to_owned(),
            VolumeCopyConfig::default(),
            None,
            Initiator::User,
        )
        .await
        .expect("starts");
    wait_until_async(Duration::from_secs(5), "the compress settles", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(card.exists(&at("/Documents/all.zip")).await);
}

/// ❗ An archive holding an entry of its own name, unpacked where it lies: the entry would replace
/// the archive it's read from.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_never_lands_on_its_own_archive() {
    let zip = build_zip(&[stored("box.zip", b"inner".to_vec())]);
    for archive in spellings("/Documents/box.zip") {
        for dest in spellings("/Documents") {
            for whole in [true, false] {
                let phone = Phone::new().await;
                let file = at("/Documents/box.zip");
                phone.volume.create_file(&file, &zip).await.expect("a file");
                let drive = Arc::clone(&phone.volume) as Arc<dyn Volume>;
                let inside = ArchiveVolume::new_at(drive, file.clone(), ArchiveFormat::Zip, VolumeHost::detached());
                (phone.engine.volumes()).route(&file, RoutedKind::Archive, Arc::new(inside));
                let before = phone.entries().await;
                let events = Arc::new(CollectorEventSink::new());
                let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
                let config = VolumeCopyConfig {
                    conflict_resolution: ConflictResolution::Overwrite,
                    ..VolumeCopyConfig::default()
                };
                let (from, to, by) = (phone.id.clone(), phone.id.clone(), Initiator::User);
                let (dest, engine) = (dest.clone(), &phone.engine);
                let started = if whole {
                    let landing = ExtractLanding::Loose;
                    engine
                        .start_extract(sink, from, at(&archive), to, dest.clone(), landing, config, by)
                        .await
                } else {
                    let entry = vec![at(&format!("{archive}/box.zip"))];
                    engine
                        .start_volume_copy(sink, from, entry, to, dest.clone(), config, by, None)
                        .await
                };
                let what = format!("{archive} into {dest}, whole: {whole}");
                let refusal = match started {
                    Err(refusal) => refusal,
                    Ok(_) => {
                        wait_until_async(Duration::from_secs(5), "the extract settles", || {
                            !events.settled.lock_ignore_poison().is_empty()
                        })
                        .await;
                        let errors = events.errors.lock_ignore_poison();
                        errors
                            .first()
                            .unwrap_or_else(|| panic!("{what}: went through"))
                            .error
                            .clone()
                    }
                };
                assert!(
                    matches!(refusal, WriteOperationError::LandsOnItsOwnArchive { .. }),
                    "{what}: {refusal:?}"
                );
                assert_eq!(phone.entries().await, before, "{what}");
            }
        }
    }
}

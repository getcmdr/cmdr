//! A phone's folder has two spellings (`/Documents` in its rows, `mtp://phone/1/Documents` from its
//! root), and a transfer that stays on the phone meets both: a row's source, an anchored
//! destination. Through the starts, over a store that takes either.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeId};
use cmdr_operation_log::types::Initiator;

use super::OperationEventSink;
use super::event_sinks::CollectorEventSink;
use super::source_binding::{ExpectedSources, SourceFingerprint};
use super::testing::TestOperations;
use super::types::{ConflictResolution, VolumeCopyConfig, WriteOperationError};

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

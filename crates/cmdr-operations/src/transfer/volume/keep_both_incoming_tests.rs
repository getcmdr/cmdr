//! "Keep both" when another incoming file already has the name it would pick
//! (#2397): `a.txt` clashes, and `a (1).txt` is on its way to the same folder.
//!
//! ❗ Regression anchor: the pick only looked at the destination and at the names
//! the operation had handed out, so `a.txt` got `a (1).txt`. Both writes expect a
//! free name, so the later one was refused and the whole copy or move ended with
//! "already exists", over a file the operation had put there itself.
//!
//! Each cell compares everything in `/inbox` afterwards, name by name: the file
//! that was there is untouched, every incoming file landed with its own bytes, and
//! the one that already had a number kept its name. The same batches run onto a
//! folder with a local path (the pick reserves its name on disk) and onto a volume
//! without one (it only looks). A file somebody ELSE puts at the picked name still
//! stops the operation: `copy_landing_race_tests.rs`.
//! `DETAILS.md`, "A pick steps past the numbers the other incoming items have".

use super::super::conflict_responder_test_support::{ConflictResponderSink, file_conflict_count};
use super::rename_merge_test_support::make_state;
use super::{copy_volumes_with_progress, move_volumes_with_progress};
use crate::state::WriteOperationState;
use crate::testing::{TestOperations, app_path_bufs};
use crate::types::{ConflictResolution, VolumeCopyConfig};
use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::metadata::MetadataAsk;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError, VolumeReadStream};
use cmdr_local::LocalVolume;
use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::watch;

const THE_USERS: &str = "THE USER'S FILE";

fn app(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical path")
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Copy,
    MoveAcross,
}

/// Where the batch lands.
#[derive(Clone, Copy, Debug)]
enum Onto {
    /// The pick holds its name with an empty file.
    ALocalPath,
    /// The pick only looks whether its name is free.
    NoLocalPath,
}

/// Every way a batch runs.
const RUNS: [(Kind, Onto); 4] = [
    (Kind::Copy, Onto::ALocalPath),
    (Kind::Copy, Onto::NoLocalPath),
    (Kind::MoveAcross, Onto::ALocalPath),
    (Kind::MoveAcross, Onto::NoLocalPath),
];

/// The copies alone, for what only happens while several picked items run at once.
const COPIES: [(Kind, Onto); 2] = [(Kind::Copy, Onto::ALocalPath), (Kind::Copy, Onto::NoLocalPath)];

/// A source whose reads and folder listings wait for each other, so two files meet
/// in one fixed order whatever the scheduler does.
struct OrderedSource {
    inner: Arc<InMemoryVolume>,
    /// `(path, after)`: opening or listing `path` waits until `after` was asked for.
    waits: Vec<(&'static str, &'static str)>,
    /// A path with nothing to read, as a fifo or a link the source can't follow has.
    without_content: Option<&'static str>,
    asked_for: watch::Sender<HashSet<String>>,
}

impl OrderedSource {
    async fn take_turn(&self, path: &AppPath) {
        self.asked_for.send_modify(|asked_for| {
            asked_for.insert(path.wire().into_owned());
        });
        for (_, after) in self.waits.iter().filter(|(held, _)| path.wire() == *held) {
            let mut asked_for = self.asked_for.subscribe();
            // Bounded, so an order that never comes about ends the wait, ❌ never hangs the cell.
            let turn = asked_for.wait_for(|asked_for| asked_for.contains(*after));
            let _ = tokio::time::timeout(Duration::from_secs(3), turn).await;
        }
    }
}

crate::forward_volume_methods!(impl Volume for OrderedSource, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory_as_source<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.take_turn(path).await;
            self.inner.list_directory_as_source(path).await
        })
    }
    fn open_read_stream_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
        size_hint: Option<u64>,
        ask: MetadataAsk,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.take_turn(path).await;
            if self.without_content.is_some_and(|empty| path.wire() == empty) {
                return Err(VolumeError::NoContent(path.wire().into_owned()));
            }
            self.inner.open_read_stream_for_copy(path, size_hint, ask).await
        })
    }
});

/// One batch: what's picked, what else there is, and in which order it's read.
struct Batch<'a> {
    /// Every incoming file. Its content is its own path, so a landed file says which it is.
    files: &'a [&'a str],
    picked: &'a [&'a str],
    waits: &'a [(&'static str, &'static str)],
    without_content: Option<&'static str>,
    /// What `/inbox` holds before the batch, all [`THE_USERS`].
    there: &'a [&'a str],
    policy: ConflictResolution,
}

const KEEP_BOTH: Batch<'static> = Batch {
    files: &[],
    picked: &["/album"],
    waits: &[],
    without_content: None,
    there: &[],
    policy: ConflictResolution::Rename,
};

async fn put(volume: &dyn Volume, path: &str, content: &str) {
    let folder = app(path).parent().expect("a file sits in a folder");
    if !volume.exists(folder).await {
        volume.create_directory_all(folder).await.unwrap();
    }
    volume.create_file(app(path), content.as_bytes()).await.unwrap();
}

/// Every file under `dir`, by its path from there.
async fn files_under(volume: &dyn Volume, dir: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        let at = |name: &str| format!("{}/{folder}{name}", dir.trim_end_matches('/'));
        let listed = match at("").trim_end_matches('/') {
            "" => volume.list_directory(app("/"), None).await,
            path => volume.list_directory(app(path), None).await,
        };
        for entry in listed.expect("a listing") {
            let name = entry.name.wire();
            if entry.is_directory {
                folders.push(format!("{folder}{name}/"));
                continue;
            }
            let mut stream = volume.open_read_stream(app(&at(&name))).await.unwrap();
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next_chunk().await {
                bytes.extend_from_slice(&chunk.unwrap());
            }
            found.insert(format!("{folder}{name}"), String::from_utf8(bytes).unwrap());
        }
    }
    found
}

/// Runs `batch` and answers what `/inbox` holds afterwards, plus how often the person
/// was asked. The first question is answered "Keep both", for that one file.
async fn run(run_as: (Kind, Onto), batch: &Batch<'_>) -> (BTreeMap<String, String>, usize) {
    let (landed, asked, _) = run_and_look_back(run_as, batch).await;
    (landed, asked)
}

/// [`run`], with the operation's state as it ended.
async fn run_and_look_back(
    (kind, onto): (Kind, Onto),
    batch: &Batch<'_>,
) -> (BTreeMap<String, String>, usize, Arc<WriteOperationState>) {
    let engine = TestOperations::new();
    let state = make_state(&engine);
    let inner = Arc::new(InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000));
    for path in batch.files {
        put(&*inner, path, path).await;
    }
    let source = Arc::new(OrderedSource {
        inner: Arc::clone(&inner),
        waits: batch.waits.to_vec(),
        without_content: batch.without_content,
        asked_for: watch::channel(HashSet::new()).0,
    });
    let folder = TempDir::new().unwrap();
    let dest: Arc<dyn Volume> = match onto {
        Onto::ALocalPath => Arc::new(LocalVolume::local_folder(
            "Dest",
            folder.path().to_path_buf(),
            crate::host::testing::pane_order_host(),
        )),
        Onto::NoLocalPath => Arc::new(InMemoryVolume::new("Dest").with_space_info(10_000_000, 10_000_000)),
    };
    dest.create_directory(app("/inbox")).await.unwrap();
    for name in batch.there {
        put(&*dest, &format!("/inbox/{name}"), THE_USERS).await;
    }

    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Rename, false));
    let picked = app_path_bufs(batch.picked);
    let config = VolumeCopyConfig {
        conflict_resolution: batch.policy,
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    };
    let (from, to) = (Arc::clone(&source) as Arc<dyn Volume>, Arc::clone(&dest));
    let (sink, id, into) = (events.clone(), "op-keep-both", app("/inbox"));
    let failure = match kind {
        Kind::Copy => copy_volumes_with_progress(sink, id, &state, from, &picked, to, into, &config)
            .await
            .err(),
        Kind::MoveAcross => move_volumes_with_progress(sink, id, &state, from, &picked, to, into, &config)
            .await
            .err(),
    };
    let landed = files_under(&*dest, "/inbox").await;
    if let Some(failure) = failure {
        panic!("{kind:?} onto {onto:?} ended early: {:?}\n{landed:#?}", failure.error);
    }
    if kind == Kind::MoveAcross && batch.policy == ConflictResolution::Rename && batch.without_content.is_none() {
        let left = files_under(&*inner, "/").await;
        assert!(left.is_empty(), "{onto:?}: a move leaves nothing behind, got {left:?}");
    }
    (landed, file_conflict_count(&events.inner), state)
}

/// `batch` ends with exactly `expected` in `/inbox`, however it runs.
async fn lands(runs: &[(Kind, Onto)], batch: Batch<'_>, expected: &[(&str, &str)]) {
    let expected: BTreeMap<String, String> = expected
        .iter()
        .map(|(name, content)| (name.to_string(), content.to_string()))
        .collect();
    for run_as in runs {
        let (landed, _) = run(*run_as, &batch).await;
        assert_eq!(landed, expected, "{run_as:?}");
    }
}

// ── Inside a merged folder ───────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_merge_the_clashing_file_skips_a_number_that_comes_after_it() {
    lands(
        &RUNS,
        Batch {
            files: &["/album/notes", "/album/notes (1)"],
            there: &["album/notes"],
            ..KEEP_BOTH
        },
        &[
            ("album/notes", THE_USERS),
            ("album/notes (1)", "/album/notes (1)"),
            ("album/notes (2)", "/album/notes"),
        ],
    )
    .await;
}

/// `a (1).txt` sorts first and is still on its way when `a.txt` takes its number.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_merge_the_clashing_file_skips_a_number_still_on_its_way() {
    lands(
        &RUNS,
        Batch {
            files: &["/album/a (1).txt", "/album/a.txt"],
            waits: &[("/album/a (1).txt", "/album/a.txt")],
            there: &["album/a.txt"],
            ..KEEP_BOTH
        },
        &[
            ("album/a.txt", THE_USERS),
            ("album/a (1).txt", "/album/a (1).txt"),
            ("album/a (2).txt", "/album/a.txt"),
        ],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_merge_the_clashing_file_goes_past_a_whole_series() {
    lands(
        &RUNS,
        Batch {
            files: &[
                "/album/a.txt",
                "/album/a (1).txt",
                "/album/a (2).txt",
                "/album/a (3).txt",
            ],
            there: &["album/a.txt", "album/a (2).txt"],
            ..KEEP_BOTH
        },
        &[
            ("album/a.txt", THE_USERS),
            ("album/a (1).txt", "/album/a (1).txt"),
            ("album/a (2).txt", THE_USERS),
            ("album/a (4).txt", "/album/a (2).txt"),
            ("album/a (3).txt", "/album/a (3).txt"),
            ("album/a (5).txt", "/album/a.txt"),
        ],
    )
    .await;
}

/// The tree puts folders first, so this one is there by the time `a.txt` clashes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_merge_the_clashing_file_skips_an_incoming_folders_name() {
    lands(
        &RUNS,
        Batch {
            files: &["/album/a.txt", "/album/a (1).txt/inside.txt"],
            there: &["album/a.txt"],
            ..KEEP_BOTH
        },
        &[
            ("album/a.txt", THE_USERS),
            ("album/a (1).txt/inside.txt", "/album/a (1).txt/inside.txt"),
            ("album/a (2).txt", "/album/a.txt"),
        ],
    )
    .await;
}

/// The other way round: a FOLDER clashes with a file, and takes its number.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_merge_a_clashing_folder_skips_an_incoming_files_name() {
    lands(
        &RUNS,
        Batch {
            files: &["/album/v1.2/inside.txt", "/album/v1.2 (1)"],
            there: &["album/v1.2"],
            ..KEEP_BOTH
        },
        &[
            ("album/v1.2", THE_USERS),
            ("album/v1.2 (1)", "/album/v1.2 (1)"),
            ("album/v1.2 (2)/inside.txt", "/album/v1.2/inside.txt"),
        ],
    )
    .await;
}

/// Capitals and the two spellings of an accent count as one name, as
/// `DestNameIndex` reads them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_merge_a_number_differing_in_capitals_or_accent_form_counts_as_taken() {
    lands(
        &RUNS,
        Batch {
            files: &[
                "/album/a.txt",
                "/album/A (1).TXT",
                "/album/caf\u{e9}.txt",
                "/album/cafe\u{301} (1).txt",
            ],
            there: &["album/a.txt", "album/caf\u{e9}.txt"],
            ..KEEP_BOTH
        },
        &[
            ("album/a.txt", THE_USERS),
            ("album/A (1).TXT", "/album/A (1).TXT"),
            ("album/a (2).txt", "/album/a.txt"),
            ("album/caf\u{e9}.txt", THE_USERS),
            ("album/cafe\u{301} (1).txt", "/album/cafe\u{301} (1).txt"),
            ("album/caf\u{e9} (2).txt", "/album/caf\u{e9}.txt"),
        ],
    )
    .await;
}

// ── Among the picked items ───────────────────────────────────────────

/// Three picked items, so a copy runs them at once; a move takes one at a time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_file_skips_a_number_that_comes_after_it() {
    lands(
        &RUNS,
        Batch {
            files: &["/notes", "/notes (1)", "/other"],
            picked: &["/notes", "/notes (1)", "/other"],
            there: &["notes"],
            ..KEEP_BOTH
        },
        &[
            ("notes", THE_USERS),
            ("notes (1)", "/notes (1)"),
            ("notes (2)", "/notes"),
            ("other", "/other"),
        ],
    )
    .await;
}

/// A move reads one item at a time, so there the numbered file has landed by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_file_skips_a_number_still_on_its_way() {
    lands(
        &COPIES,
        Batch {
            files: &["/a (1).txt", "/a.txt", "/z.txt"],
            picked: &["/a (1).txt", "/a.txt", "/z.txt"],
            waits: &[("/a (1).txt", "/a.txt")],
            there: &["a.txt"],
            ..KEEP_BOTH
        },
        &[
            ("a.txt", THE_USERS),
            ("a (1).txt", "/a (1).txt"),
            ("a (2).txt", "/a.txt"),
            ("z.txt", "/z.txt"),
        ],
    )
    .await;
}

/// A picked folder's name counts too, and so does a name in other capitals.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_file_skips_a_picked_folders_name() {
    lands(
        &RUNS,
        Batch {
            files: &["/a.txt", "/A (1).txt/inside.txt", "/z.txt"],
            picked: &["/a.txt", "/A (1).txt", "/z.txt"],
            there: &["a.txt"],
            ..KEEP_BOTH
        },
        &[
            ("a.txt", THE_USERS),
            ("A (1).txt/inside.txt", "/A (1).txt/inside.txt"),
            ("a (2).txt", "/a.txt"),
            ("z.txt", "/z.txt"),
        ],
    )
    .await;
}

// ── Two picked folders merging into one ──────────────────────────────

/// `/x/album` and `/y/album` both land in `/inbox/album`. `a.txt` takes its number
/// before anybody has listed the second folder, and is still on its way when that
/// folder's own `a (1).txt` comes up (`b.txt` is read right after it).
const TWO_FOLDERS: Batch<'static> = Batch {
    files: &["/x/album/a.txt", "/y/album/a (1).txt", "/y/album/b.txt", "/z.txt"],
    picked: &["/x/album", "/y/album", "/z.txt"],
    waits: &[("/y/album", "/x/album/a.txt"), ("/x/album/a.txt", "/y/album/b.txt")],
    without_content: None,
    there: &["album/a.txt"],
    policy: ConflictResolution::Rename,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_folders_file_steps_past_a_number_handed_out_before_its_folder_was_listed() {
    lands(
        &COPIES,
        TWO_FOLDERS,
        &[
            ("album/a.txt", THE_USERS),
            ("album/a (1).txt", "/x/album/a.txt"),
            ("album/a (2).txt", "/y/album/a (1).txt"),
            ("album/b.txt", "/y/album/b.txt"),
            ("z.txt", "/z.txt"),
        ],
    )
    .await;
}

/// Runs `batch`, asked per file and answered "Keep both" for the first one alone, and expects
/// `expected` in `/inbox` with nothing but `a.txt` asked about.
async fn lands_asking_once(run_as: (Kind, Onto), batch: Batch<'_>, expected: &[(&str, &str)]) {
    let batch = Batch {
        policy: ConflictResolution::Stop,
        ..batch
    };
    let (landed, asked) = run(run_as, &batch).await;
    let landed: Vec<(&str, &str)> = landed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(landed, expected, "{run_as:?}");
    assert_eq!(asked, 1, "{run_as:?}: only `a.txt` meets a file of the person's");
}

/// The second folder's file meets one this copy is putting there, so it's skipped without a
/// question, as any item landing on the batch's own (#1691), ❌ never written over it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_folders_file_at_a_handed_out_number_is_skipped_when_nobody_said_keep_both() {
    for run_as in COPIES {
        lands_asking_once(
            run_as,
            TWO_FOLDERS,
            &[
                ("album/a (1).txt", "/x/album/a.txt"),
                ("album/a.txt", THE_USERS),
                ("album/b.txt", "/y/album/b.txt"),
                ("z.txt", "/z.txt"),
            ],
        )
        .await;
    }
}

/// ❗ But one whose name only differs in capitals has room of its own on a case-sensitive
/// destination, so it lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_folders_file_differing_in_capitals_from_a_handed_out_number_lands() {
    lands_asking_once(
        (Kind::Copy, Onto::NoLocalPath),
        Batch {
            files: &["/x/album/a.txt", "/y/album/A (1).txt", "/y/album/b.txt", "/z.txt"],
            ..TWO_FOLDERS
        },
        &[
            ("album/A (1).txt", "/y/album/A (1).txt"),
            ("album/a (1).txt", "/x/album/a.txt"),
            ("album/a.txt", THE_USERS),
            ("album/b.txt", "/y/album/b.txt"),
            ("z.txt", "/z.txt"),
        ],
    )
    .await;
}

/// The first folder's `a.txt` had nothing to read, so its number is free again. Two picked
/// items, so one folder is done before the next is listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_folders_file_takes_a_number_whose_file_never_landed() {
    for run_as in RUNS {
        lands_asking_once(
            run_as,
            Batch {
                files: &["/x/album/a.txt", "/y/album/a (1).txt"],
                picked: &["/x/album", "/y/album"],
                without_content: Some("/x/album/a.txt"),
                there: &["album/a.txt"],
                ..KEEP_BOTH
            },
            &[("album/a (1).txt", "/y/album/a (1).txt"), ("album/a.txt", THE_USERS)],
        )
        .await;
    }
}

/// ❗ Two folders whose names differ only in capitals are two folders on a case-sensitive
/// destination: a number handed out in one says nothing about the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_number_handed_out_in_a_folder_of_other_capitals_is_not_met() {
    lands(
        &[(Kind::Copy, Onto::NoLocalPath), (Kind::MoveAcross, Onto::NoLocalPath)],
        Batch {
            files: &["/album/sub/x.txt", "/album/Sub/x (1).txt"],
            there: &["album/sub/x.txt", "album/Sub/other.txt"],
            ..KEEP_BOTH
        },
        &[
            ("album/sub/x.txt", THE_USERS),
            ("album/sub/x (1).txt", "/album/sub/x.txt"),
            ("album/Sub/other.txt", THE_USERS),
            ("album/Sub/x (1).txt", "/album/Sub/x (1).txt"),
        ],
    )
    .await;
}

/// A picked item with nothing to read gives its number back as a merge's does, whichever driver
/// had it: a file somebody puts at the name later isn't this operation's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_file_that_never_landed_gives_its_number_back() {
    // One picked item takes the copy's serial driver, three its concurrent one.
    for picked in [&["/a.txt"][..], &["/a.txt", "/y.txt", "/z.txt"][..]] {
        for run_as in RUNS {
            let batch = Batch {
                files: picked,
                picked,
                without_content: Some("/a.txt"),
                there: &["a.txt"],
                ..KEEP_BOTH
            };
            let (landed, _, state) = run_and_look_back(run_as, &batch).await;
            assert_eq!(landed.get("a (1).txt"), None, "{run_as:?}");
            assert_eq!(landed.len(), picked.len(), "{run_as:?}: {landed:?}");
            let pick = state.claimed_names.picked_on_volume(app("/inbox/a (1).txt")).await;
            assert!(pick.is_none(), "{run_as:?}, {} picked: {pick:?}", picked.len());
        }
    }
}

/// The second folder's file was skipped over a number whose own file then had nothing to read:
/// both count as skipped, and nothing is at the name. Onto the volume that runs both folders at
/// once on every OS.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_skipped_over_a_number_that_was_given_back_is_counted() {
    let batch = Batch {
        without_content: Some("/x/album/a.txt"),
        policy: ConflictResolution::Stop,
        ..TWO_FOLDERS
    };
    let (landed, asked, state) = run_and_look_back((Kind::Copy, Onto::NoLocalPath), &batch).await;
    let names: Vec<&str> = landed.keys().map(String::as_str).collect();
    assert_eq!(names, ["album/a.txt", "album/b.txt", "z.txt"]);
    assert_eq!((asked, state.skipped_totals().0), (1, 2));
}

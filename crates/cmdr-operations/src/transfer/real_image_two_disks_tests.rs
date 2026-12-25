//! Between two real drives, one that tells capitals apart and one that doesn't: a move and its
//! undo (#2453), and two picked items whose names differ only in capitals or accent form (#2454).
//! Each cell runs through the engine's own starts, journaled, both with a volume per drive (how a
//! pane sends it) and with both drives under `root`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::disk_images::{DiskImage, DiskImageSession, ImageSpec};
use cmdr_fs::testing::{symlink, wait_until_async};
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::BulkRenameRow;
use crate::SourceFingerprint;
use crate::host::OperationEventSink;
use crate::host::testing::pane_order_host;
use crate::testing::app_path_of;
use crate::types::{CancelRollbackOutcome, ConflictResolution, StartAnswers};
use crate::undo_test_support::{Clicks, Journaled, Overwrites, Route, landed};

/// The two drives, by the volume id each has here.
const TELLS_CAPITALS_APART: &str = "vol-sensitive";
const TAKES_THEM_FOR_ONE: &str = "vol-plain";

struct Drives {
    sensitive: DiskImage,
    plain: DiskImage,
}

impl Drives {
    fn attach() -> Self {
        let session = DiskImageSession::acquire();
        let attach = |spec| DiskImage::attach(&session, spec).expect("the drive attaches");
        let drives = Self {
            sensitive: attach(ImageSpec::ApfsCaseSensitive),
            plain: attach(ImageSpec::Apfs),
        };
        for (id, apart) in [(TELLS_CAPITALS_APART, true), (TAKES_THEM_FOR_ONE, false)] {
            let root = drives.root(id);
            std::fs::write(root.join("probe"), b"").expect("write"); // allowed-std-join: a disk image's native mount
            assert_eq!(!root.join("PROBE").exists(), apart, "{id}"); // allowed-std-join: a disk image's native mount
        }
        drives
    }

    fn root(&self, id: &str) -> PathBuf {
        let image = if id == TELLS_CAPITALS_APART {
            &self.sensitive
        } else {
            &self.plain
        };
        image.volumes()[0].mount_point.clone()
    }

    /// A folder of its own on the drive `id`.
    fn folder(&self, id: &str, name: &str) -> PathBuf {
        let folder = self.root(id).join(name); // allowed-std-join: a disk image's native mount
        std::fs::create_dir_all(&folder).expect("mkdir");
        folder
    }

    fn know(&self, rig: &Journaled) {
        for id in [TELLS_CAPITALS_APART, TAKES_THEM_FOR_ONE] {
            let volume = LocalVolume::local_folder(id, self.root(id), pane_order_host());
            rig.engine.volumes().register(id, Arc::new(volume));
        }
    }
}

fn write(folder: &Path, rel: &str, content: &str) {
    let at = folder.join(rel); // allowed-std-join: a disk image's native mount
    std::fs::create_dir_all(at.parent().expect("a parent")).expect("mkdir");
    std::fs::write(at, content).expect("write");
}

/// Everything below `folder`, sorted: a folder as `x/`, a link as `x -> y`, a file as `x: content`.
fn tree(folder: &Path) -> Vec<String> {
    fn walk(top: &Path, folder: &Path, seen: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).expect("lists") {
            let path = entry.expect("an entry").path();
            let name = path.strip_prefix(top).expect("below").display().to_string();
            let meta = std::fs::symlink_metadata(&path).expect("reads");
            if meta.is_symlink() {
                seen.push(format!(
                    "{name} -> {}",
                    std::fs::read_link(&path).expect("reads").display()
                ));
            } else if meta.is_dir() {
                seen.push(format!("{name}/"));
                walk(top, &path, seen);
            } else {
                seen.push(format!("{name}: {}", std::fs::read_to_string(&path).expect("reads")));
            }
        }
    }
    let mut seen = Vec::new();
    walk(folder, folder, &mut seen);
    seen.sort();
    seen
}

/// Both directions, with a volume per drive and with both under `root`.
fn routes() -> [(&'static str, &'static str, Route); 4] {
    let (apart, one) = (TELLS_CAPITALS_APART, TAKES_THEM_FOR_ONE);
    let own = |from, to| Route {
        is_move: true,
        from,
        to,
    };
    [
        (apart, one, own(apart, one)),
        (one, apart, own(one, apart)),
        (apart, one, Route::on_the_disk(true)),
        (one, apart, Route::on_the_disk(true)),
    ]
}

async fn send(
    rig: &Journaled,
    route: Route,
    picked: &[PathBuf],
    to: &Path,
    policy: ConflictResolution,
    sink: Arc<dyn OperationEventSink>,
) -> OperationId {
    let sources = picked.iter().map(|path| app_path_of(path)).collect();
    rig.transfer(route, sources, &app_path_of(to), policy, sink).await
}

/// `album` (a file, a link to it, a link to nothing, an empty folder, one in a folder of its own),
/// and an empty folder and a link picked by themselves.
fn seed_album(from: &Path) -> Vec<PathBuf> {
    write(from, "album/a.txt", "a");
    write(from, "album/in/b.txt", "b");
    for empty in ["album/empty", "album/deep/empty", "bare"] {
        std::fs::create_dir_all(from.join(empty)).expect("mkdir"); // allowed-std-join: a disk image's native mount
    }
    for (link, target) in [
        ("album/link", "a.txt"),
        ("album/nowhere", "gone.txt"),
        ("link", "album"),
    ] {
        symlink(target, from.join(link)).expect("a link"); // allowed-std-join: a disk image's native mount
    }
    picked(from, &["album", "bare", "link"])
}

fn picked(from: &Path, names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|name| from.join(name)).collect() // allowed-std-join: a disk image's native mount
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches two real APFS disk images; run with --run-ignored"]
async fn a_move_between_two_drives_and_its_undo_bring_links_and_empty_folders_along() {
    let drives = Drives::attach();
    for (at, (from_id, to_id, route)) in routes().into_iter().enumerate() {
        let what = format!("{route:?} from {from_id}");
        let rig = Journaled::new();
        drives.know(&rig);
        let from = drives.folder(from_id, &format!("from{at}"));
        let to = drives.folder(to_id, &format!("to{at}"));
        let items = seed_album(&from);
        let before = tree(&from);

        let id = send(&rig, route, &items, &to, ConflictResolution::Skip, rig.events.clone()).await;

        assert_eq!(tree(&to), before, "{what}: all of it arrived");
        assert!(tree(&from).is_empty(), "{what}: {:?}", tree(&from));
        let report = rig.undo(&id).await;
        assert_eq!(report.skipped, 0, "{what}: {report:?}");
        assert_eq!(tree(&from), before, "{what}: all of it is home: {report:?}");
        assert!(tree(&to).is_empty(), "{what}: nothing stays: {:?}", tree(&to));
    }
}

/// Somebody put a file into a moved empty folder: it stays, and no folder is made at home for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches two real APFS disk images; run with --run-ignored"]
async fn an_undo_between_two_drives_leaves_a_folder_that_holds_something_by_now() {
    let drives = Drives::attach();
    for (at, (from_id, to_id, route)) in routes().into_iter().enumerate() {
        let what = format!("{route:?} from {from_id}");
        let rig = Journaled::new();
        drives.know(&rig);
        let from = drives.folder(from_id, &format!("from{at}"));
        let to = drives.folder(to_id, &format!("to{at}"));
        std::fs::create_dir_all(from.join("trip/empty")).expect("mkdir"); // allowed-std-join: a disk image's native mount

        let items = picked(&from, &["trip"]);
        let id = send(&rig, route, &items, &to, ConflictResolution::Skip, rig.events.clone()).await;
        write(&to, "trip/empty/new.txt", "somebody's");
        let report = rig.undo(&id).await;

        assert!(report.skipped > 0, "{what}: {report:?}");
        assert!(
            tree(&to).contains(&"trip/empty/new.txt: somebody's".to_string()),
            "{what}"
        );
        assert!(tree(&from).is_empty(), "{what}: left at home: {:?}", tree(&from));
    }
}

/// Four files merging into a folder that's there, stopped at one of them; and stopped with
/// Rollback while they're still being copied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches two real APFS disk images; run with --run-ignored"]
async fn a_folder_merge_between_two_drives_stopped_halfway_loses_nothing_and_its_undo_says_so() {
    let drives = Drives::attach();
    let names = ["one", "two", "three", "four"];
    for rollback in [false, true] {
        for (at, (from_id, to_id, route)) in routes().into_iter().enumerate() {
            let what = format!("{route:?} from {from_id}, rollback {rollback}");
            let rig = if rollback {
                Journaled::new()
            } else {
                Journaled::stopping_at(|path| path.ends_with("album/three"))
            };
            drives.know(&rig);
            let from = drives.folder(from_id, &format!("from-{rollback}-{at}"));
            let to = drives.folder(to_id, &format!("to-{rollback}-{at}"));
            for name in names {
                write(&from, &format!("album/{name}"), name);
            }
            write(&to, "album/theirs", "theirs");
            let (home, there) = (tree(&from), tree(&to));

            let sink: Arc<dyn OperationEventSink> = if rollback {
                Arc::new(Clicks::on(&rig).then_cancel(landed(2), true))
            } else {
                rig.events.clone()
            };
            let items = picked(&from, &["album"]);
            let id = send(&rig, route, &items, &to, ConflictResolution::Skip, sink).await;

            let outcome = rig
                .events
                .cancelled
                .lock_ignore_poison()
                .iter()
                .map(|event| event.rollback.outcome)
                .collect::<Vec<_>>();
            assert_eq!(outcome.len(), 1, "{what}: one write-cancelled");
            // Every original is still home, whatever landed beside it.
            assert_eq!(tree(&from), home, "{what}");
            let landed = tree(&to);
            assert!(landed.contains(&"album/theirs: theirs".to_string()), "{what}");
            if rollback {
                assert_eq!(outcome, [CancelRollbackOutcome::RolledBack], "{what}");
                assert_eq!(landed, there, "{what}");
            }

            let report = rig.undo(&id).await;

            assert_eq!(tree(&from), home, "{what}: {report:?}");
            let left = tree(&to);
            assert!(left.contains(&"album/theirs: theirs".to_string()), "{what}: {report:?}");
            let refused = report.operations[0].refusal.is_some();
            assert!(
                left == there || refused || report.skipped > 0,
                "{what}: it said all went well and left {left:?}: {report:?}"
            );
        }
    }
}

const ANSWERS: [ConflictResolution; 6] = [
    ConflictResolution::Skip,
    ConflictResolution::Overwrite,
    ConflictResolution::Rename,
    ConflictResolution::OverwriteSmaller,
    ConflictResolution::OverwriteOlder,
    // Asked, and answered with Overwrite.
    ConflictResolution::Stop,
];

/// Two picked items, one name but for its capitals or its accents, into one folder: with every
/// answer, between and within both drives, with and without a third one there already.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches two real APFS disk images; run with --run-ignored"]
async fn two_picked_items_that_share_a_name_on_one_drive_are_both_still_there() {
    let drives = Drives::attach();
    let ids = [TELLS_CAPITALS_APART, TAKES_THEM_FOR_ONE];
    let capitals = ["Notes.txt", "notes.txt", "NOTES.txt"];
    let accents = ["caf\u{e9}.txt", "cafe\u{301}.txt", "caf\u{e9}.txt"];
    let mut at = 0;
    for (from_id, to_id) in ids.iter().flat_map(|from| ids.iter().map(move |to| (*from, *to))) {
        for [first, second, third] in [capitals, accents] {
            // No APFS tells accent forms apart.
            let apart = first == capitals[0] && to_id == TELLS_CAPITALS_APART;
            for (is_move, with_third) in [(true, false), (true, true), (false, false), (false, true)] {
                for answer in ANSWERS {
                    at += 1;
                    let what =
                        format!("{first} from {from_id} to {to_id}, move {is_move}, third {with_third}, {answer:?}");
                    let rig = Journaled::new();
                    drives.know(&rig);
                    let from = drives.folder(from_id, &format!("from{at}"));
                    let to = drives.folder(to_id, &format!("to{at}"));
                    write(&from, &format!("a/{first}"), "the first one");
                    write(&from, &format!("b/{second}"), "the second");
                    if with_third {
                        write(&to, third, "theirs");
                    }
                    let holds = |content: &str| {
                        let all = [tree(&from), tree(&to)].concat();
                        all.iter().any(|line| line.ends_with(&format!(": {content}")))
                    };
                    let sink: Arc<dyn OperationEventSink> = match answer {
                        ConflictResolution::Stop => Overwrites::on(&rig),
                        _ => rig.events.clone(),
                    };
                    let route = Route {
                        is_move,
                        from: from_id,
                        to: to_id,
                    };
                    let items = picked(&from, &[&format!("a/{first}"), &format!("b/{second}")]);

                    let id = send(&rig, route, &items, &to, answer, sink).await;

                    assert!(rig.events.errors.lock_ignore_poison().is_empty(), "{what}");
                    let landed = tree(&to);
                    for content in ["the first one", "the second"] {
                        assert!(holds(content), "{what}: {content} is lost, {landed:?}");
                    }
                    let may_go = !matches!(answer, ConflictResolution::Skip | ConflictResolution::Rename);
                    if with_third && (apart || !may_go) {
                        assert!(holds("theirs"), "{what}: the third one is lost, {landed:?}");
                    }
                    if apart {
                        let arrived = [format!("{first}: the first one"), format!("{second}: the second")];
                        assert!(
                            arrived.iter().all(|line| landed.contains(line)),
                            "{what}: nothing stands in their way, {landed:?}"
                        );
                    }

                    let report = rig.undo(&id).await;

                    for content in ["the first one", "the second"] {
                        assert!(
                            holds(content),
                            "{what}: the undo lost {content}, {:?}, {report:?}",
                            tree(&to)
                        );
                    }
                    if with_third && landed.iter().any(|line| line.ends_with(": theirs")) {
                        assert!(holds("theirs"), "{what}: the undo lost the third one, {report:?}");
                    }
                }
            }
        }
    }
}

/// `notes.txt` to `Notes.txt`: one and the same file on a drive that takes both names for one, and
/// on the other a file of its own may be there, which stays. A person's rename and an agent's,
/// which can run as a move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches two real APFS disk images; run with --run-ignored"]
async fn a_rename_to_other_capitals_works_on_both_drives_and_takes_nothing() {
    let drives = Drives::attach();
    for (id, taken) in [
        (TELLS_CAPITALS_APART, false),
        (TELLS_CAPITALS_APART, true),
        (TAKES_THEM_FOR_ONE, false),
    ] {
        for answers in [None, Some(StartAnswers::skipping_clashes())] {
            let what = format!("on {id}, taken {taken}, agent {}", answers.is_some());
            let rig = Journaled::new();
            drives.know(&rig);
            let folder = drives.folder(id, &format!("{taken}-{}", answers.is_some()));
            write(&folder, "notes.txt", "mine");
            if taken {
                write(&folder, "Notes.txt", "the other");
            }
            let before = tree(&folder);
            let ends = picked(&folder, &["notes.txt", "Notes.txt"]);
            let row = BulkRenameRow {
                row_id: "0".into(),
                expected_fingerprint: SourceFingerprint::capture_local(&ends[0]).expect("a fingerprint"),
                source: app_path_of(&ends[0]),
                destination: app_path_of(&ends[1]),
            };

            let started = rig
                .engine
                .start_renames(rig.events.clone(), id.to_owned(), vec![row], Initiator::User, answers)
                .await;

            if started.is_ok() {
                wait_until_async(Duration::from_secs(10), "the rename to settle", || {
                    !rig.events.settled.lock_ignore_poison().is_empty()
                })
                .await;
            }
            if taken {
                assert_eq!(tree(&folder), before, "{what}");
            } else {
                assert!(started.is_ok(), "{what}: {:?}", started.err());
                assert_eq!(tree(&folder), ["Notes.txt: mine"], "{what}");
            }
        }
    }
}

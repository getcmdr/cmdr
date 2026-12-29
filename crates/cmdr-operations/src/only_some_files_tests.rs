//! A copy that takes only some files (#707), through the engine's own starts: what lands, what every
//! count says, and what the source and destination keep. Each cell runs on the local disk, whose
//! engine walks once, and between two volumes, whose engine lists a second time as it copies, so
//! neither can leave out something the other takes.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_filter::NameFilter;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, LeftOutFiles, Volume, VolumeId};
use cmdr_operation_log::rollback::VolumeLookup as _;
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::event_sinks::CollectorScanPreviewSink;

use crate::testing::app_path_of;
use crate::types::{
    ConflictResolution, ScanPreviewCompleteEvent, ScanPreviewPurpose, VolumeCopyConfig, WriteCompleteEvent,
    WriteOperationError,
};
use crate::undo_test_support::{Journaled, Overwrites};

/// What a person selects: a file that matches, one that doesn't, a Mac companion of each, and
/// folders holding both, neither, and nothing.
const FILES: [(&str, &str); 8] = [
    ("a.jpg", "picture"),
    ("b.txt", "words"),
    ("._a.jpg", "tags of a picture"),
    ("._b.txt", "tags of words"),
    ("album/c.JPG", "loud picture"),
    ("album/d.txt", "more words"),
    ("album/deep/e.jpg", "deep picture"),
    ("notes/f.md", "a note"),
];
const EMPTY_FOLDER: &str = "empty";
const SELECTED: [&str; 7] = ["a.jpg", "b.txt", "._a.jpg", "._b.txt", "album", "notes", EMPTY_FOLDER];

/// What `*.jpg` lands of it.
const PICTURES: [&str; 4] = ["a.jpg", "._a.jpg", "album/c.JPG", "album/deep/e.jpg"];
const FOLDERS: [&str; 4] = ["album", "album/deep", "notes", EMPTY_FOLDER];

fn only(include: &str) -> NameFilter {
    NameFilter {
        include: vec![include.to_owned()],
        exclude: Vec::new(),
    }
}

/// A place to copy from and one to copy to.
struct Rig {
    engine: Journaled,
    from: (VolumeId, AppPathBuf),
    to: (VolumeId, AppPathBuf),
    _disk: Option<TestDir>,
}

impl Rig {
    fn on_the_disk() -> Self {
        let engine = Journaled::new();
        let disk = TestDir::new("only_some_files");
        let side = |name: &str| {
            std::fs::create_dir(disk.join(name)).expect("mkdir");
            (test_volume_id("root"), app_path_of(&disk.join(name)))
        };
        let (from, to) = (side("from"), side("to"));
        Self {
            engine,
            from,
            to,
            _disk: Some(disk),
        }
    }

    async fn between_volumes() -> Self {
        let engine = Journaled::new();
        let side = |name: &str| {
            let volume = InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000);
            let id = test_volume_id(&format!("only-{name}"));
            engine.engine.volumes().register(&id, Arc::new(volume));
            (id, at(&format!("/{name}")).to_owned())
        };
        let (from, to) = (side("from"), side("to"));
        let rig = Self {
            engine,
            from,
            to,
            _disk: None,
        };
        for side in [&rig.from, &rig.to] {
            rig.volume(side).create_directory(&side.1).await.expect("mkdir");
        }
        rig
    }

    async fn both() -> [Self; 2] {
        let rigs = [Self::on_the_disk(), Self::between_volumes().await];
        for rig in &rigs {
            for folder in FOLDERS {
                rig.mkdir(&rig.from, folder).await;
            }
            for (file, text) in FILES {
                rig.write(&rig.from, file, text).await;
            }
        }
        rigs
    }

    fn volume(&self, side: &(VolumeId, AppPathBuf)) -> Arc<dyn Volume> {
        self.engine.engine.volumes().get(&side.0).expect("registered")
    }

    async fn mkdir(&self, side: &(VolumeId, AppPathBuf), path: &str) {
        self.volume(side)
            .create_directory(&under(&side.1, path))
            .await
            .expect("mkdir");
    }

    async fn write(&self, side: &(VolumeId, AppPathBuf), path: &str, text: &str) {
        self.volume(side)
            .create_file(&under(&side.1, path), text.as_bytes())
            .await
            .expect("write");
    }

    /// Everything below `side`, folders with a trailing `/`.
    async fn tree(&self, side: &(VolumeId, AppPathBuf)) -> BTreeSet<String> {
        let volume = self.volume(side);
        let mut found = BTreeSet::new();
        let mut folders = vec![String::new()];
        while let Some(folder) = folders.pop() {
            let listed = volume
                .list_directory(&under(&side.1, &folder), None)
                .await
                .expect("list");
            for entry in listed {
                let path = format!("{folder}{}", entry.name.wire());
                if entry.is_directory {
                    folders.push(format!("{path}/"));
                    found.insert(format!("{path}/"));
                } else {
                    found.insert(path);
                }
            }
        }
        found
    }

    fn selected(&self, names: &[&str]) -> Vec<AppPathBuf> {
        names.iter().map(|name| under(&self.from.1, name)).collect()
    }

    /// The dialog's preview of `names` with `filter`, to its end.
    async fn preview(&self, id: &str, names: &[&str], filter: &NameFilter) -> ScanPreviewCompleteEvent {
        let sink = Arc::new(CollectorScanPreviewSink::new());
        self.engine
            .engine
            .start_scan_preview(
                Arc::clone(&sink) as _,
                id.to_owned(),
                self.selected(names),
                self.from.0.clone(),
                50,
                ScanPreviewPurpose::Transfer,
                LeftOutFiles::of_copy(Default::default(), filter),
            )
            .await
            .expect("the preview starts");
        wait_until_async(Duration::from_secs(10), "the preview completes", || {
            !sink.complete.lock_ignore_poison().is_empty()
        })
        .await;
        sink.complete.lock_ignore_poison()[0].clone()
    }

    /// Copies `names` to its end, answering any clash it asks about with Overwrite.
    async fn copy(&self, names: &[&str], config: VolumeCopyConfig) -> (OperationId, WriteCompleteEvent) {
        let events = &self.engine.events;
        events.settled.lock_ignore_poison().clear();
        events.complete.lock_ignore_poison().clear();
        let started = self
            .engine
            .engine
            .start_volume_copy(
                Overwrites::on(&self.engine) as _,
                self.from.0.clone(),
                self.selected(names),
                self.to.0.clone(),
                self.to.1.wire().into_owned(),
                config,
                Initiator::User,
                None,
            )
            .await
            .expect("the copy starts");
        wait_until_async(Duration::from_secs(10), "the copy settles", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        self.engine.log.writer().flush_blocking().expect("the journal drains");
        let complete = events.complete.lock_ignore_poison().first().cloned();
        (
            OperationId::from_wire(started.operation_id),
            complete.expect("the copy completes"),
        )
    }
}

fn at(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical path")
}

fn under(folder: &AppPath, path: &str) -> AppPathBuf {
    let text = format!("{}/{path}", folder.wire());
    at(text.trim_end_matches('/')).to_owned()
}

fn taking(filter: &NameFilter) -> VolumeCopyConfig {
    VolumeCopyConfig {
        only_files: filter.clone(),
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    }
}

fn pictures_and_every_folder() -> BTreeSet<String> {
    let folders = FOLDERS.iter().map(|folder| format!("{folder}/"));
    PICTURES.iter().map(|file| (*file).to_owned()).chain(folders).collect()
}

fn bytes_of(files: &[&str]) -> u64 {
    let size = |file: &&str| FILES.iter().find(|(name, _)| name == file).expect("seeded").1.len() as u64;
    files.iter().map(size).sum()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_filtered_copy_lands_the_matches_and_every_folder_and_counts_the_rest() {
    for rig in Rig::both().await {
        let before = rig.tree(&rig.from).await;
        let (_, complete) = rig.copy(&SELECTED, taking(&only("*.jpg"))).await;

        assert_eq!(rig.tree(&rig.to).await, pictures_and_every_folder());
        assert_eq!(rig.tree(&rig.from).await, before, "a copy never touches the source");
        assert_eq!(complete.files_processed, PICTURES.len());
        assert_eq!(complete.bytes_processed, bytes_of(&PICTURES));
        assert_eq!(complete.left_out_by_filter, FILES.len() - PICTURES.len());
        assert_eq!(complete.files_skipped, 0, "left out is not a skip to report");
        assert!(complete.skip_reasons.is_empty());
    }
}

/// The dialog's numbers are the copy's, whether the copy takes over the preview's walk or not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preview_says_what_the_copy_then_does() {
    for rig in Rig::both().await {
        let filter = only("*.jpg");
        let preview = rig.preview("same", &SELECTED, &filter).await;
        assert_eq!(preview.files_total, PICTURES.len());
        assert_eq!(preview.bytes_total, bytes_of(&PICTURES));
        assert_eq!(preview.dirs_total, FOLDERS.len());
        assert_eq!(preview.left_out_by_filter, FILES.len() - PICTURES.len());

        let config = VolumeCopyConfig {
            preview_id: Some("same".to_owned()),
            ..taking(&filter)
        };
        let (_, complete) = rig.copy(&SELECTED, config).await;
        assert_eq!(rig.tree(&rig.to).await, pictures_and_every_folder());
        assert_eq!(complete.files_processed, preview.files_total);
        assert_eq!(complete.bytes_processed, preview.bytes_total);
        assert_eq!(complete.left_out_by_filter, preview.left_out_by_filter);
    }
}

/// A preview made for another filter answers for another copy: it's walked again, both ways round.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_preview_with_another_filter_is_never_taken_over() {
    for (previewed, copied) in [
        (NameFilter::default(), only("*.jpg")),
        (only("*.txt"), only("*.jpg")),
        (only("*.jpg"), NameFilter::default()),
    ] {
        for rig in Rig::both().await {
            rig.preview("other", &SELECTED, &previewed).await;
            let config = VolumeCopyConfig {
                preview_id: Some("other".to_owned()),
                ..taking(&copied)
            };
            let (_, complete) = rig.copy(&SELECTED, config).await;
            if copied == NameFilter::default() {
                assert_eq!(rig.tree(&rig.to).await, rig.tree(&rig.from).await);
                assert_eq!(complete.left_out_by_filter, 0);
            } else {
                assert_eq!(rig.tree(&rig.to).await, pictures_and_every_folder());
                assert_eq!(complete.left_out_by_filter, FILES.len() - PICTURES.len());
            }
        }
    }
}

/// A leading `!` leaves names out of an otherwise whole copy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_exclusion_takes_everything_else() {
    for rig in Rig::both().await {
        let filter = NameFilter {
            include: Vec::new(),
            exclude: vec!["*.TXT".to_owned()],
        };
        let (_, complete) = rig.copy(&SELECTED, taking(&filter)).await;
        let mut expected = rig.tree(&rig.from).await;
        expected.retain(|path| !path.ends_with(".txt"));
        assert_eq!(rig.tree(&rig.to).await, expected);
        assert_eq!(complete.left_out_by_filter, 3);
    }
}

/// The dialog won't start this one, but a script can: folders land, and it ends cleanly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_nothing_matches_still_ends_cleanly() {
    for rig in Rig::both().await {
        let preview = rig.preview("none", &["b.txt", "a.jpg"], &only("*.raw")).await;
        assert_eq!((preview.files_total, preview.left_out_by_filter), (0, 2));
        let config = VolumeCopyConfig {
            preview_id: Some("none".to_owned()),
            ..taking(&only("*.raw"))
        };
        let (_, complete) = rig.copy(&["b.txt", "a.jpg"], config).await;
        assert_eq!((complete.files_processed, complete.left_out_by_filter), (0, 2));
        assert_eq!(rig.tree(&rig.to).await, BTreeSet::new());

        let (_, complete) = rig.copy(&SELECTED, taking(&only("*.raw"))).await;
        assert_eq!(
            (complete.files_processed, complete.left_out_by_filter),
            (0, FILES.len())
        );
        assert_eq!(rig.tree(&rig.to).await.len(), FOLDERS.len());
    }
}

/// A file left out never reaches its namesake at the destination, whatever the clash policy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_left_out_never_touches_its_namesake() {
    for rig in Rig::both().await {
        rig.mkdir(&rig.to, "album").await;
        for kept in ["b.txt", "album/d.txt"] {
            rig.write(&rig.to, kept, "mine, and longer than the other").await;
        }
        let config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..taking(&only("*.jpg"))
        };
        let (_, complete) = rig.copy(&SELECTED, config).await;
        assert_eq!(complete.files_processed, PICTURES.len());
        for kept in ["b.txt", "album/d.txt"] {
            let place = under(&rig.to.1, kept);
            let size = rig
                .volume(&rig.to)
                .get_metadata(&place)
                .await
                .expect("still there")
                .size;
            assert_eq!(size, Some(31), "{kept} was written over");
        }
    }
}

/// Undo takes away what the filtered copy made, and nothing else on either side.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_filtered_copy_takes_away_only_what_it_made() {
    for rig in Rig::both().await {
        rig.write(&rig.to, "b.txt", "mine").await;
        let before = rig.tree(&rig.from).await;
        let (id, _) = rig.copy(&SELECTED, taking(&only("*.jpg"))).await;
        let undone = rig.engine.undo(&id).await;
        assert_eq!(undone.skipped, 0);
        assert_eq!(rig.tree(&rig.to).await, BTreeSet::from(["b.txt".to_owned()]));
        assert_eq!(rig.tree(&rig.from).await, before);
    }
}

/// "Keep both" numbers only what lands, and Skip counts only what the filter takes, also from a clash
/// list the dialog made before the filter was typed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keep_both_and_skip_settle_only_the_files_that_go() {
    for (policy, landed, skipped) in [
        (ConflictResolution::Rename, Some("a (1).jpg"), 0),
        (ConflictResolution::Skip, None, 1),
    ] {
        for rig in Rig::both().await {
            for theirs in ["a.jpg", "b.txt"] {
                rig.write(&rig.to, theirs, "mine").await;
            }
            let config = VolumeCopyConfig {
                conflict_resolution: policy,
                pre_known_conflicts: vec!["a.jpg".to_owned(), "b.txt".to_owned()],
                ..taking(&only("*.jpg"))
            };
            let (_, complete) = rig.copy(&["a.jpg", "b.txt"], config).await;
            let expected = ["a.jpg", "b.txt"].into_iter().chain(landed).map(str::to_owned);
            assert_eq!(rig.tree(&rig.to).await, expected.collect(), "{policy:?}");
            assert_eq!(complete.files_skipped, skipped, "{policy:?}");
            assert_eq!(complete.left_out_by_filter, 1, "{policy:?}");
        }
    }
}

/// A copy into the folder the items are in makes a second one of what matches, under a free name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_filtered_duplicate_holds_the_matches_alone() {
    for mut rig in Rig::both().await {
        rig.to = rig.from.clone();
        let before = rig.tree(&rig.from).await;
        let (_, complete) = rig.copy(&["album", "b.txt"], taking(&only("*.jpg"))).await;
        let made: BTreeSet<String> = rig.tree(&rig.to).await.difference(&before).cloned().collect();
        let expected = [
            "album (1)/",
            "album (1)/c.JPG",
            "album (1)/deep/",
            "album (1)/deep/e.jpg",
        ];
        assert_eq!(made, expected.map(str::to_owned).into());
        assert!(before.is_subset(&rig.tree(&rig.from).await), "the originals stay");
        assert_eq!(complete.left_out_by_filter, 2);
    }
}

/// A selected file left out isn't told off the selection as done or as skipped: it has no result.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_file_left_out_is_never_reported_done() {
    for rig in Rig::both().await {
        rig.copy(&["a.jpg", "b.txt"], taking(&only("*.jpg"))).await;
        let done = rig.engine.events.source_items_done.lock_ignore_poison();
        let names: Vec<_> = done
            .iter()
            .map(|event| event.source_path.rsplit(['/', '\\']).next())
            .collect();
        assert_eq!(names, [Some("a.jpg")]);
    }
}

/// Only a copy to a folder can hold a filter. Every other start says no before it touches anything,
/// since dropping one silently would pack or move what the person left out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_a_compress_and_an_extract_refuse_a_filter() {
    for rig in Rig::both().await {
        let before = rig.tree(&rig.from).await;
        let engine = &rig.engine.engine;
        let into = rig.to.1.wire().into_owned();
        let moved = engine
            .start_volume_move(
                rig.engine.events.clone(),
                rig.from.0.clone(),
                rig.selected(&SELECTED),
                rig.to.0.clone(),
                into.clone(),
                taking(&only("*.jpg")),
                Initiator::User,
                None,
            )
            .await;
        let packed = engine
            .start_volume_compress(
                rig.engine.events.clone(),
                rig.from.0.clone(),
                rig.selected(&SELECTED),
                rig.to.0.clone(),
                format!("{into}/out.zip"),
                taking(&only("*.jpg")),
                None,
                Initiator::User,
            )
            .await;
        let extracted = engine
            .start_extract(
                rig.engine.events.clone(),
                rig.from.0.clone(),
                under(&rig.from.1, "a.jpg"),
                rig.to.0.clone(),
                into.clone(),
                crate::types::ExtractLanding::Loose,
                taking(&only("*.jpg")),
                Initiator::User,
            )
            .await;
        for refused in [moved, packed, extracted] {
            assert!(
                matches!(refused, Err(WriteOperationError::IoError { .. })),
                "{refused:?}"
            );
        }
        assert_eq!(rig.tree(&rig.from).await, before);
        assert_eq!(rig.tree(&rig.to).await, BTreeSet::new());
    }
}

/// A folder with nothing to land, meeting a FILE of its name. An Overwrite for everything leaves the
/// file, as it does whenever the two are of different kinds. An Overwrite answered for this very
/// clash gives the name to the folder between volumes; the disk never asks about an empty folder,
/// so the file stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_nothing_matches_in_replaces_a_file_only_when_that_clash_was_answered() {
    for (policy, on_the_disk, between_volumes) in [
        (ConflictResolution::Overwrite, "notes", "notes"),
        (ConflictResolution::Stop, "notes", "notes/"),
    ] {
        for (rig, landed) in Rig::both().await.into_iter().zip([on_the_disk, between_volumes]) {
            rig.write(&rig.to, "notes", "a file of theirs").await;
            let config = VolumeCopyConfig {
                conflict_resolution: policy,
                ..taking(&only("*.jpg"))
            };
            let (_, complete) = rig.copy(&["notes"], config).await;
            assert_eq!(
                rig.tree(&rig.to).await,
                BTreeSet::from([landed.to_owned()]),
                "{policy:?}"
            );
            assert_eq!(complete.left_out_by_filter, 1);
        }
    }
}

/// Copying into a zip rewrites it from a walk of its own, which no filter reaches.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_into_a_zip_refuses_a_filter() {
    let rig = Rig::between_volumes().await;
    rig.write(&rig.from, "b.txt", "words").await;
    rig.write(&rig.to, "box.zip", "a zip, to the route").await;
    let zip = under(&rig.to.1, "box.zip");
    rig.engine.engine.volumes().route(
        &zip,
        cmdr_fs::volume::RoutedKind::Archive,
        Arc::new(InMemoryVolume::new("box").with_root("/to/box.zip")),
    );
    let before = rig.tree(&rig.to).await;
    let refused = rig
        .engine
        .engine
        .start_volume_copy(
            rig.engine.events.clone(),
            rig.from.0.clone(),
            rig.selected(&["b.txt"]),
            rig.to.0.clone(),
            zip.wire().into_owned(),
            taking(&only("*.jpg")),
            Initiator::User,
            None,
        )
        .await;
    assert!(
        matches!(refused, Err(WriteOperationError::IoError { .. })),
        "{refused:?}"
    );
    assert_eq!(rig.tree(&rig.to).await, before);
}

#[cfg(unix)]
mod links {
    use super::*;
    use cmdr_fs::testing::symlink;

    /// A link is judged by its own name, ❌ never by what it leads to: picked or inside a folder,
    /// to a file or to a folder, on the disk's engine and off it to a volume that holds links.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_link_is_judged_by_its_own_name() {
        // A volume without links gets what the ones that go point at, and nothing behind the others.
        for destination in ["the disk", "holds links", "has no links"] {
            let mut rig = Rig::on_the_disk();
            if destination != "the disk" {
                let mut volume = InMemoryVolume::new("links").with_space_info(10_000_000, 10_000_000);
                if destination == "holds links" {
                    volume = volume.with_links();
                }
                rig.to = (test_volume_id("only-links"), at("/to").to_owned());
                rig.engine.engine.volumes().register(&rig.to.0, Arc::new(volume));
                rig.volume(&rig.to).create_directory(&rig.to.1).await.expect("mkdir");
            }
            let from = rig.from.1.to_native().expect("a path on this disk");
            std::fs::create_dir_all(from.join("real/inside")).expect("mkdir");
            std::fs::write(from.join("real/words.txt"), "words").expect("write");
            std::fs::write(from.join("real/inside/p.jpg"), "picture").expect("write");
            symlink("real/words.txt", from.join("shown.jpg")).expect("link");
            symlink("real/inside/p.jpg", from.join("hidden")).expect("link");
            symlink("real/inside", from.join("folder-link")).expect("link");
            symlink("words.txt", from.join("real/nested.jpg")).expect("link");
            symlink("inside", from.join("real/nested-folder")).expect("link");

            let names = ["real", "shown.jpg", "hidden", "folder-link"];
            let filter = only("*.jpg");
            let expected: BTreeSet<String> = [
                "real/",
                "real/inside/",
                "real/inside/p.jpg",
                "real/nested.jpg",
                "shown.jpg",
            ]
            .map(str::to_owned)
            .into();
            for preview_id in [None, Some("links".to_owned())] {
                if let Some(id) = &preview_id {
                    rig.preview(id, &names, &filter).await;
                }
                let config = VolumeCopyConfig {
                    preview_id,
                    conflict_resolution: ConflictResolution::Overwrite,
                    ..taking(&filter)
                };
                let (_, complete) = rig.copy(&names, config).await;
                assert_eq!(rig.tree(&rig.to).await, expected, "{destination}");
                assert_eq!(complete.left_out_by_filter, 4, "{destination}");
            }
        }
    }

    /// The preview judges a picked link to a folder by its name too, where only the volume's own scan
    /// can answer and would walk what the link leads to.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_preview_never_walks_behind_a_link_left_out() {
        let mut rig = Rig::between_volumes().await;
        let source = InMemoryVolume::new("linked").with_links();
        source.create_directory(&rig.from.1).await.expect("mkdir");
        source.plant_symlink("/from/cache.tmp".as_ref(), "/from/real".as_ref());
        rig.from.0 = test_volume_id("only-linked");
        rig.engine.engine.volumes().register(&rig.from.0, Arc::new(source));
        rig.mkdir(&rig.from, "real").await;
        rig.write(&rig.from, "real/p.jpg", "picture").await;

        let filter = NameFilter {
            include: Vec::new(),
            exclude: vec!["*.tmp".to_owned()],
        };
        let names = ["cache.tmp", "real"];
        let preview = rig.preview("links", &names, &filter).await;
        assert_eq!((preview.files_total, preview.left_out_by_filter), (1, 1));
        for preview_id in [None, Some("links".to_owned())] {
            let config = VolumeCopyConfig {
                preview_id,
                conflict_resolution: ConflictResolution::Overwrite,
                ..taking(&filter)
            };
            let (_, complete) = rig.copy(&names, config).await;
            assert_eq!(complete.left_out_by_filter, 1);
            let landed = ["real/", "real/p.jpg"].map(str::to_owned);
            assert_eq!(rig.tree(&rig.to).await, BTreeSet::from(landed));
        }
    }

    /// F5 out of an open archive is an ordinary copy, but its links land in a pass of their own at the
    /// end: that pass leaves out what the filter does too, picked or in a folder.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_copy_out_of_an_archive_takes_only_the_matches() {
        use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, links_archive};
        for preview_id in [None, Some("archive".to_owned())] {
            let mut rig = Rig::on_the_disk();
            let disk = rig.from.1.to_native().expect("a path on this disk");
            let items = [
                LinkItem::Dir("album"),
                LinkItem::File("album/in.JPG", b"picture"),
                LinkItem::File("album/in.txt", b"words"),
                LinkItem::Link("album/shown.jpg", b"in.JPG"),
                LinkItem::Link("album/hidden", b"in.JPG"),
                LinkItem::File("loose.jpg", b"loose"),
                LinkItem::File("loose.txt", b"words"),
                LinkItem::Link("link.jpg", b"loose.jpg"),
                LinkItem::Link("link", b"loose.jpg"),
            ];
            std::fs::write(disk.join("box.zip"), links_archive(LinksFormat::Zip, &items)).expect("write");
            let zip = under(&rig.from.1, "box.zip");
            let inside = cmdr_archive::ArchiveVolume::new_at(
                rig.volume(&rig.from),
                zip.clone(),
                cmdr_archive::ArchiveFormat::Zip,
                cmdr_fs::volume::host::VolumeHost::detached(),
            );
            let volumes = rig.engine.engine.volumes();
            volumes.route(&zip, cmdr_fs::volume::RoutedKind::Archive, Arc::new(inside));
            rig.from.1 = zip;

            let names = ["album", "loose.jpg", "loose.txt", "link.jpg", "link"];
            let filter = only("*.jpg");
            if let Some(id) = &preview_id {
                let preview = rig.preview(id, &names, &filter).await;
                assert_eq!((preview.files_total, preview.left_out_by_filter), (4, 4));
            }
            let config = VolumeCopyConfig {
                preview_id,
                ..taking(&filter)
            };
            let (_, complete) = rig.copy(&names, config).await;
            let expected = ["album/", "album/in.JPG", "album/shown.jpg", "link.jpg", "loose.jpg"];
            assert_eq!(rig.tree(&rig.to).await, expected.map(str::to_owned).into());
            assert_eq!((complete.files_processed, complete.left_out_by_filter), (4, 4));
        }
    }

    /// Two names of one file, one of them left out: the other lands whole and is counted whole,
    /// whichever the walk meets first.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_kept_name_of_a_hard_link_is_counted_whole() {
        for (kept, left) in [("a.jpg", "z.txt"), ("z.jpg", "a.txt")] {
            let rig = Rig::on_the_disk();
            let from = rig.from.1.to_native().expect("a path on this disk");
            std::fs::write(from.join(left), "one file, two names").expect("write");
            std::fs::hard_link(from.join(left), from.join(kept)).expect("link");
            let (_, complete) = rig.copy(&[left, kept], taking(&only("*.jpg"))).await;
            assert_eq!(rig.tree(&rig.to).await, BTreeSet::from([kept.to_owned()]));
            assert_eq!(complete.bytes_processed, 19);
            assert_eq!(complete.left_out_by_filter, 1);
        }
    }
}

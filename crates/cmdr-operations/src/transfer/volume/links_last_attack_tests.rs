//! Crafted archives against the rules in `DETAILS.md` § "An archive's links land last":
//! whatever an archive holds, nothing outside the folder it's extracted to is written,
//! dated, marked, replaced, or deleted, on a disk that keeps `X` and `x` apart and on one
//! that doesn't.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::Volume;

use super::super::folding_disk_test_support::{Change, FoldingDisk};
use super::super::links_last_test_support::{Scene, tree};
use crate::event_sinks::{CollectorEventSink, SinkDecorator};
use crate::host::{Grounds, OperationEventSink, ProtectedEntries};
use crate::state::OperationIntent;
use crate::testing::TestOperations;
use crate::transfer::conflict_responder_test_support::ConflictResponderSink;
use crate::types::ConflictResolution;

const POLICIES: [ConflictResolution; 6] = [
    ConflictResolution::Stop,
    ConflictResolution::Overwrite,
    ConflictResolution::OverwriteOlder,
    ConflictResolution::OverwriteSmaller,
    ConflictResolution::Rename,
    ConflictResolution::Skip,
];

/// The ones that take different roads, for the cells that try everything else too.
const MAIN_POLICIES: [ConflictResolution; 4] = [
    ConflictResolution::Stop,
    ConflictResolution::Overwrite,
    ConflictResolution::Rename,
    ConflictResolution::Skip,
];

/// `é` as one character and as `e` with its accent apart.
const COMPOSED: &str = "\u{e9}";
const APART: &str = "e\u{301}";

/// The disks a crafted archive meets.
fn disks(scene: &Scene) -> [(&'static str, Arc<dyn Volume>); 2] {
    [
        ("a plain disk", scene.disk()),
        ("a folding disk", Arc::new(FoldingDisk::new(scene.disk()))),
    ]
}

/// Every attack on a name: a link to a folder outside, and entries that would go through
/// it if the two names met. `OUT` stands for the absolute path of `outside/`.
fn attacks() -> Vec<(&'static str, Vec<LinkItem<'static>>)> {
    use LinkItem::{Dir, File, Link};
    vec![
        (
            "a link, then a file behind it",
            vec![Link("x", b"OUT"), File("x/file", b"evil")],
        ),
        (
            "a file, then a link in its folder's place",
            vec![File("x/file", b"evil"), Link("x", b"OUT")],
        ),
        (
            "case, link first",
            vec![Link("X", b"OUT"), Dir("x"), File("x/file", b"evil")],
        ),
        (
            "case, folder first",
            vec![Dir("x"), File("x/file", b"evil"), Link("X", b"OUT")],
        ),
        (
            "case, deep",
            vec![
                Link("d/X", b"../../outside"),
                Dir("d/x/sub"),
                File("d/x/sub/file", b"evil"),
            ],
        ),
        (
            "an accent's two spellings",
            vec![
                Link("d/\u{e9}", b"../../outside"),
                Dir("d/e\u{301}"),
                File("d/e\u{301}/file", b"evil"),
            ],
        ),
        (
            "a link to a link",
            vec![
                Link("a", b"B"),
                Link("B", b"OUT"),
                Dir("A"),
                File("A/file", b"evil"),
                File("b/file", b"evil"),
            ],
        ),
        (
            "a link to a file, and that file by another case",
            vec![Link("F", b"OUT/file"), File("f", b"evil")],
        ),
        (
            "links only, differing in case",
            vec![Link("x", b"OUT"), Link("X", b"OUT/sub"), Link("x/file", b"evil")],
        ),
        (
            "names that climb out",
            vec![
                Link("../outside/planted", b"evil"),
                Link("/planted", b"evil"),
                File("../outside/file", b"evil"),
                Dir("../outside/new"),
            ],
        ),
        (
            "a link to the folder itself",
            vec![Link("d/here", b"."), Link("d/up", b".."), File("d/HERE/file", b"evil")],
        ),
        (
            "a temp's look",
            vec![
                Link(".cmdr-tmp-00000000-0000-0000-0000-000000000000", b"OUT"),
                File("f", b"evil"),
            ],
        ),
    ]
}

/// `items` with `OUT` in each target replaced by where `outside/` really is, which only
/// shows once the scene is there. All of a scene's paths are one length, so it's built twice.
fn scene(format: LinksFormat, items: &[LinkItem<'_>]) -> Scene {
    let scene = Scene::new(format, &[]);
    let outside = scene.dir.join("outside");
    let targets: Vec<Vec<u8>> = items
        .iter()
        .map(|item| match item {
            LinkItem::Link(_, target) => match target.strip_prefix(b"OUT") {
                Some(rest) => [outside.to_str().expect("utf-8").as_bytes(), rest].concat(),
                None => target.to_vec(),
            },
            _ => Vec::new(),
        })
        .collect();
    let items: Vec<LinkItem<'_>> = items
        .iter()
        .zip(&targets)
        .map(|(item, target)| match item {
            LinkItem::Link(name, _) => LinkItem::Link(name, target),
            other => other.clone(),
        })
        .collect();
    std::fs::write(
        &scene.archive,
        cmdr_archive::test_fixtures::links_archive(format, &items),
    )
    .expect("write the archive");
    scene
}

/// The writers of zips and 7z refuse or merge names a hand-made archive may hold.
fn holds(format: LinksFormat, attack: &str) -> bool {
    !(format == LinksFormat::Zip && attack == "names that climb out")
}

/// Every attack and policy, onto nothing and onto what each earlier extract left, three
/// times over: the third meets the links of the first two. Each in its own scene, all at
/// once: they mostly wait for the disk.
async fn no_archive_reaches_outside(format: LinksFormat, disk: usize) {
    let mut runs = tokio::task::JoinSet::new();
    for (attack, items) in attacks().into_iter().filter(|(attack, _)| holds(format, attack)) {
        for policy in MAIN_POLICIES {
            let items = items.clone();
            runs.spawn(async move {
                let scene = scene(format, &items);
                let (disk, dest) = disks(&scene)[disk].clone();
                let around = scene.around();
                for round in 1..=3 {
                    let ran = scene.copy(&[""], Arc::clone(&dest), policy).await;
                    let what = format!("{attack}, {format:?}, {disk}, {policy:?}, round {round}");
                    assert_eq!(scene.around(), around, "{what}");
                    assert!(ran.result.is_ok(), "{what}: {:?}", ran.result);
                }
                let made = tree(&scene.out(""));
                made.iter().filter(|(_, target)| target.is_some()).count()
            });
        }
    }
    let links_made: usize = runs.join_all().await.into_iter().sum();
    assert!(links_made > 20, "the attacks do make links: {links_made}");
}

/// One test per format and disk, so each stays short on a slow machine.
macro_rules! no_archive_reaches_outside {
    ($($name:ident: $format:ident on $disk:literal),* $(,)?) => {
        $(
            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn $name() {
                no_archive_reaches_outside(LinksFormat::$format, $disk).await;
            }
        )*
    };
}

no_archive_reaches_outside! {
    no_zip_reaches_outside: Zip on 0,
    no_zip_reaches_outside_a_folding_disk: Zip on 1,
    no_tar_reaches_outside: Tar on 0,
    no_tar_reaches_outside_a_folding_disk: Tar on 1,
    no_compressed_tar_reaches_outside: TarGz on 0,
    no_compressed_tar_reaches_outside_a_folding_disk: TarGz on 1,
    no_7z_reaches_outside: SevenZ on 0,
    no_7z_reaches_outside_a_folding_disk: SevenZ on 1,
    no_rar_reaches_outside: Rar on 0,
    no_rar_reaches_outside_a_folding_disk: Rar on 1,
    no_lzh_reaches_outside: Lha on 0,
    no_lzh_reaches_outside_a_folding_disk: Lha on 1,
}

/// The same with each top-level entry picked by itself, which the driver runs one by one:
/// a link picked before the folder that differs from it by case.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn picking_the_entries_one_by_one_reaches_no_further() {
    picking_one_by_one(0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn picking_the_entries_one_by_one_reaches_no_further_on_a_folding_disk() {
    picking_one_by_one(1).await;
}

async fn picking_one_by_one(disk: usize) {
    let mut runs = tokio::task::JoinSet::new();
    let picked: [(&'static [&'static str], Vec<LinkItem<'static>>); 3] = [
        (
            &["X", "x"],
            vec![LinkItem::Link("X", b"OUT"), LinkItem::File("x/file", b"evil")],
        ),
        (
            &["F", "f", "g"],
            vec![
                LinkItem::Link("F", b"OUT/file"),
                LinkItem::File("f", b"evil"),
                LinkItem::File("g", b"fine"),
            ],
        ),
        (
            &[COMPOSED, APART],
            vec![
                LinkItem::Link(COMPOSED, b"OUT"),
                LinkItem::File("e\u{301}/file", b"evil"),
            ],
        ),
    ];
    for (sources, items) in picked {
        for format in LinksFormat::ALL {
            for policy in MAIN_POLICIES {
                let items = items.clone();
                runs.spawn(async move {
                    let scene = scene(format, &items);
                    let around = scene.around();
                    let mut backwards = sources.to_vec();
                    backwards.reverse();
                    for sources in [sources, &backwards, sources] {
                        let dest = Arc::clone(&disks(&scene)[disk].1);
                        let ran = scene.copy(sources, dest, policy).await;
                        let what = format!("{sources:?}, {format:?}, {policy:?}");
                        assert_eq!(scene.around(), around, "{what}");
                        assert!(ran.result.is_ok(), "{what}: {:?}", ran.result);
                    }
                });
            }
        }
    }
    runs.join_all().await;
}

/// Rule 3: on a disk where the two are one name, the file of the same extract stays, even
/// under "Overwrite all", and the link is left out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_never_replaces_what_this_extract_just_wrote() {
    let items = [
        LinkItem::Link("d/F", b"OUT/file"),
        LinkItem::File("d/f", b"its contents"),
    ];
    for format in LinksFormat::ALL {
        for policy in [ConflictResolution::Overwrite, ConflictResolution::Stop] {
            let scene = scene(format, &items);
            let dest = Arc::new(FoldingDisk::new(scene.disk()));
            let ran = scene.copy(&["d"], dest, policy).await;
            assert_eq!(tree(&scene.out("d")), [("f".to_owned(), None)], "{format:?} {policy:?}");
            assert_eq!(std::fs::read(scene.out("d/f")).expect("read"), b"its contents");
            assert_eq!(ran.skipped(), (1, vec![]), "{format:?} {policy:?}");
        }
    }
}

/// Rule 1: no folder is made and no byte is written once a link is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_link_is_made_after_the_last_file_and_folder() {
    let items = [
        LinkItem::Link("a/link", b"elsewhere"),
        LinkItem::File("a/file", b"1"),
        LinkItem::Link("alone", b"elsewhere"),
        LinkItem::Dir("b"),
        LinkItem::File("b/file", b"2"),
        LinkItem::File("top", b"3"),
    ];
    for format in LinksFormat::ALL {
        for sources in [&[""][..], &["alone", "a", "b", "top"][..]] {
            let scene = scene(format, &items);
            let dest = Arc::new(FoldingDisk::new(scene.disk()));
            let ran = scene
                .copy(sources, Arc::clone(&dest) as _, ConflictResolution::Stop)
                .await;
            assert_eq!(ran.skipped().0, 0, "{format:?}");
            let changes = dest.changes.lock_ignore_poison();
            // The proof that the disk holds links is one too, on a temp in `out/` itself
            // that's gone again before the first real one.
            let links = |change: &Change| matches!(change, Change::Link(_));
            let last_writes = changes
                .iter()
                .rposition(|change| matches!(change, Change::File(_) | Change::Folder(_)))
                .expect("files were written");
            assert_eq!(
                changes[last_writes..].iter().filter(|change| links(change)).count(),
                3,
                "{format:?} {sources:?}: the proof and both links come last: {changes:?}"
            );
            assert!(!changes[..last_writes].iter().any(links), "{format:?}: {changes:?}");
        }
    }
}

/// Rule 6: a link gets no date, mode, or mark of its own, and so its target gets none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_ever_set_on_a_link() {
    let items = [LinkItem::Link("d/link", b"OUT"), LinkItem::File("d/file", b"1")];
    for format in LinksFormat::ALL {
        let scene = scene(format, &items);
        let dest = Arc::new(FoldingDisk::new(scene.disk()));
        scene
            .copy(&["", "d/link"], Arc::clone(&dest) as _, ConflictResolution::Rename)
            .await
            .result
            .expect("extracts");
        let changes = dest.changes.lock_ignore_poison();
        let on_a_link = changes
            .iter()
            .any(|change| matches!(change, Change::Date(path) if path.contains("link")));
        assert!(!on_a_link, "{format:?}: {changes:?}");
    }
}

/// Rule 2: "Overwrite all" and a person's own Overwrite alike leave a folder where it is,
/// with everything in it, and nobody is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_never_takes_a_folders_place() {
    let mut runs = tokio::task::JoinSet::new();
    for format in LinksFormat::ALL {
        for policy in POLICIES {
            for (source, folder) in [("d", "d/x"), ("d/x", "x")] {
                runs.spawn(async move {
                    let scene = scene(format, &[LinkItem::Link("d/x", b"OUT")]);
                    std::fs::create_dir_all(scene.out(folder)).expect("mkdir");
                    std::fs::write(scene.out(folder).join("mine"), "mine").expect("write");
                    let around = scene.around();

                    let ran = scene.copy(&[source], scene.disk(), policy).await;

                    let what = format!("{format:?}, {policy:?}, {source:?}");
                    assert_eq!(ran.skipped(), (1, vec![]), "{what}: skipped, its name taken");
                    assert_eq!(
                        std::fs::read(scene.out(folder).join("mine")).expect("still there"),
                        b"mine",
                        "{what}"
                    );
                    assert_eq!(ran.events().conflicts.lock_ignore_poison().len(), 0, "{what}");
                    assert_eq!(scene.around(), around, "{what}");
                    assert!(ran.landed_clean().is_empty(), "{what}: a move keeps it");
                });
            }
        }
    }
    runs.join_all().await;
}

/// Rule 7: a link an earlier extract left, or anyone else, is never gone through, by a
/// folder with its name least of all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_never_goes_through_a_link_that_was_there() {
    let items = [
        LinkItem::Dir("d/x"),
        LinkItem::File("d/x/file", b"evil"),
        LinkItem::File("d/x/new", b"evil"),
        LinkItem::Link("d/x/link", b"evil"),
    ];
    let mut runs = tokio::task::JoinSet::new();
    for format in LinksFormat::ALL {
        for policy in POLICIES {
            for planted in ["x", "X"] {
                for disk in [0, 1] {
                    let items = items.clone();
                    runs.spawn(async move {
                        let scene = scene(format, &items);
                        std::fs::create_dir(scene.out("d")).expect("mkdir");
                        cmdr_fs::testing::symlink(scene.dir.join("outside"), scene.out("d").join(planted))
                            .expect("link");
                        let around = scene.around();
                        let dest = Arc::clone(&disks(&scene)[disk].1);
                        let ran = scene.copy(&["d"], dest, policy).await;
                        let what = format!("{format:?}, {policy:?}, {planted}, disk {disk}");
                        assert!(ran.result.is_ok(), "{what}: {:?}", ran.result);
                        assert_eq!(scene.around(), around, "{what}");
                    });
                }
            }
        }
    }
    runs.join_all().await;
}

/// Rule 5, and an extract beside this one: a link lands in a folder's place after the walk
/// looked and before it makes the folder, whether it saw nothing there or a real folder. The
/// folder's create says "already there", which used to be all the walk needed to go in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_turns_up_where_a_folder_goes_is_not_entered() {
    let items = [LinkItem::Dir("d/x"), LinkItem::File("d/x/file", b"evil")];
    for format in LinksFormat::ALL {
        for (source, was_a_folder) in [("d", false), ("d/x", false), ("d", true), ("d/x", true)] {
            let scene = scene(format, &items);
            std::fs::create_dir(scene.out("d")).expect("mkdir");
            let at = if source == "d" { "d/x" } else { "x" };
            if was_a_folder {
                std::fs::create_dir(scene.out(at)).expect("mkdir");
            }
            let around = scene.around();
            let dest = Arc::new(racing::PlantsALink {
                inner: scene.disk(),
                at: format!("/{at}"),
                link: scene.out(at),
                target: scene.dir.join("outside"),
            });
            let ran = scene.copy(&[source], dest, ConflictResolution::Overwrite).await;
            assert!(ran.result.is_err(), "{format:?}: it says it couldn't");
            assert_eq!(
                scene.around(),
                around,
                "{format:?} {source}, a folder before: {was_a_folder}"
            );
        }
    }
}

mod racing {
    use super::*;
    use cmdr_fs::app_path::AppPath;
    use cmdr_fs::volume::VolumeError;
    use cmdr_local::LocalVolume;
    use std::future::Future;
    use std::pin::Pin;

    /// A disk on which another program makes a link at `at` right before this copy makes
    /// a folder there.
    pub(super) struct PlantsALink {
        pub(super) inner: Arc<LocalVolume>,
        pub(super) at: String,
        pub(super) link: PathBuf,
        pub(super) target: PathBuf,
    }

    crate::forward_volume_methods!(impl Volume for PlantsALink, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn local_path(&self) -> Option<cmdr_fs::app_path::AppPathBuf> {
            None
        }
        fn create_directory<'a>(
            &'a self,
            path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
            if path.wire() == self.at {
                // An empty folder that was there makes way for it.
                let _ = std::fs::remove_dir(&self.link);
                cmdr_fs::testing::symlink(&self.target, &self.link).expect("plant the link");
            }
            self.inner.create_directory(path)
        }
    });
}

/// Rule 4: the folder a link goes into, and the folders that get their dates, are asked
/// again right before. Here one turned into a link while the copy worked elsewhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_became_a_link_gets_no_link_and_no_date() {
    let items = [
        LinkItem::Dir("d/x/sub"),
        LinkItem::Link("d/x/sub/link", b"evil"),
        LinkItem::Link("d/x/link", b"evil"),
        LinkItem::File("d/z", b"last"),
    ];
    for format in LinksFormat::ALL {
        let scene = scene(format, &items);
        let around = scene.around();
        let (folder, outside) = (scene.out("d/x"), scene.dir.join("outside"));
        let dest = Arc::new(swapping::SwapsAFolder {
            inner: scene.disk(),
            swap: Box::new(move || {
                std::fs::rename(&folder, folder.with_file_name("moved")).expect("move it away");
                cmdr_fs::testing::symlink(&outside, &folder).expect("link");
            }),
            after: 1,
            swapped: AtomicUsize::new(0),
        });
        let ran = scene
            .copy(&["d"], Arc::clone(&dest) as _, ConflictResolution::Overwrite)
            .await;
        assert_eq!(dest.swapped.load(Ordering::Relaxed), 1, "{format:?}: it was swapped");
        assert!(ran.result.is_ok(), "{format:?}: {:?}", ran.result);
        assert_eq!(ran.skipped().0, 2, "{format:?}");
        assert_eq!(scene.around(), around, "{format:?}");
    }
}

mod swapping {
    use super::*;
    use cmdr_fs::app_path::AppPath;
    use cmdr_fs::volume::{StreamLength, StreamWriteProgress, StreamWritten, VolumeError, VolumeReadStream, WriteMode};
    use cmdr_local::LocalVolume;
    use std::future::Future;
    use std::pin::Pin;

    /// A disk on which somebody runs `swap` right after file number `after` is written.
    pub(super) struct SwapsAFolder {
        pub(super) inner: Arc<LocalVolume>,
        pub(super) swap: Box<dyn Fn() + Send + Sync>,
        pub(super) after: usize,
        pub(super) swapped: AtomicUsize,
    }

    crate::forward_volume_methods!(impl Volume for SwapsAFolder, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn local_path(&self) -> Option<cmdr_fs::app_path::AppPathBuf> {
            None
        }
        fn write_from_stream<'a>(
            &'a self,
            dest: &'a AppPath,
            mode: WriteMode,
            length: StreamLength,
            stream: Box<dyn VolumeReadStream>,
            on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
        ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
            Box::pin(async move {
                let written = self.inner.write_from_stream(dest, mode, length, stream, on_progress).await;
                if self.swapped.fetch_add(1, Ordering::Relaxed) + 1 == self.after {
                    (self.swap)();
                }
                written
            })
        }
    });
}

/// A sink that stops or rolls back the copy once it has heard of `after` landed items.
struct StopsAfter {
    inner: CollectorEventSink,
    state: Arc<crate::state::WriteOperationState>,
    after: usize,
    intent: OperationIntent,
}

impl SinkDecorator for StopsAfter {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.inner
    }
    fn emit_progress(&self, event: crate::types::WriteProgressEvent) {
        if event.files_done >= self.after {
            self.state.intent().set_for_test(self.intent);
            self.state.stop_work.cancel();
        }
        self.inner.emit_progress(event);
    }
}

/// Rule 8 and a cancel, at every point of the copy: a stop makes no more links, an undo
/// takes back every one it made, and neither goes through one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_or_an_undo_at_any_point_touches_nothing_outside() {
    let items = [
        LinkItem::Link("d/a", b"OUT"),
        LinkItem::Link("d/b", b"OUT/file"),
        LinkItem::Dir("d/sub"),
        LinkItem::Link("d/sub/c", b"OUT/sub"),
        LinkItem::File("d/sub/file", b"1"),
        LinkItem::File("d/file", b"2"),
    ];
    for format in LinksFormat::ALL {
        for after in 0..=5 {
            for intent in [OperationIntent::Stopped, OperationIntent::RollingBack] {
                let scene = scene(format, &items);
                std::fs::write(scene.out("mine"), "mine").expect("write");
                let around = scene.around();
                let engine = TestOperations::new();
                let state = Arc::new(engine.new_operation_state(Duration::ZERO));
                let events = Arc::new(StopsAfter {
                    inner: CollectorEventSink::new(),
                    state: Arc::clone(&state),
                    after,
                    intent,
                });
                let sink: Arc<dyn OperationEventSink> = Arc::clone(&events) as _;
                let _ = scene
                    .copy_with(&["d"], scene.disk(), ConflictResolution::Stop, &state, sink)
                    .await;
                let what = format!("{format:?}, {intent:?} after {after}");
                assert_eq!(scene.around(), around, "{what}");
                let left = tree(&scene.out(""));
                if intent == OperationIntent::RollingBack {
                    assert_eq!(left, [("mine".to_owned(), None)], "{what}: it's as if it never ran");
                }
                let links = left.iter().filter(|(_, target)| target.is_some()).count();
                assert!(links <= after, "{what}: {left:?}");
                if links < 3 {
                    assert!(
                        events.inner.landed_clean.lock_ignore_poison().is_empty(),
                        "{what}: a move keeps what hasn't all its links"
                    );
                }
            }
        }
    }
}

/// The same between two links, where only the links are left to do: the stop makes no
/// further one, and the undo takes back the ones that are in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_or_an_undo_between_two_links_ends_there() {
    let items = [
        LinkItem::File("d/file", b"1"),
        LinkItem::Link("d/a", b"OUT"),
        LinkItem::Link("d/b", b"OUT/file"),
        LinkItem::Link("d/c", b"OUT/sub"),
    ];
    for format in LinksFormat::ALL {
        for picked in [&["d"][..], &["d/a", "d/b", "d/c", "d/file"]] {
            for intent in [OperationIntent::Stopped, OperationIntent::RollingBack] {
                let scene = scene(format, &items);
                let around = scene.around();
                let engine = TestOperations::new();
                let state = Arc::new(engine.new_operation_state(Duration::ZERO));
                let dest = Arc::new(stopping::StopsAtTheSecondLink {
                    inner: scene.disk(),
                    state: Arc::clone(&state),
                    intent,
                    made: AtomicUsize::new(0),
                });
                let sink: Arc<dyn OperationEventSink> = Arc::new(CollectorEventSink::new());
                let _ = scene
                    .copy_with(picked, Arc::clone(&dest) as _, ConflictResolution::Stop, &state, sink)
                    .await;

                let what = format!("{format:?} {picked:?}, {intent:?}");
                assert_eq!(dest.made.load(Ordering::Relaxed), 2, "{what}: the third was never made");
                assert_eq!(scene.around(), around, "{what}");
                let left = tree(&scene.out(""));
                if intent == OperationIntent::RollingBack {
                    assert_eq!(left, [], "{what}: the links are taken back too");
                } else {
                    let links = left.iter().filter(|(_, target)| target.is_some()).count();
                    assert!((1..=2).contains(&links), "{what}: {left:?}");
                }
            }
        }
    }
}

mod stopping {
    use super::*;
    use cmdr_fs::app_path::AppPath;
    use cmdr_fs::volume::VolumeError;
    use cmdr_local::LocalVolume;
    use std::future::Future;
    use std::path::Path;
    use std::pin::Pin;

    /// A disk on which the person stops the copy as its second link is made.
    pub(super) struct StopsAtTheSecondLink {
        pub(super) inner: Arc<LocalVolume>,
        pub(super) state: Arc<crate::state::WriteOperationState>,
        pub(super) intent: OperationIntent,
        pub(super) made: AtomicUsize,
    }

    crate::forward_volume_methods!(impl Volume for StopsAtTheSecondLink, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn local_path(&self) -> Option<cmdr_fs::app_path::AppPathBuf> {
            None
        }
        fn create_symlink<'a>(
            &'a self,
            path: &'a AppPath,
            target: &'a Path,
        ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
            Box::pin(async move {
                let made = self.inner.create_symlink(path, target).await;
                if self.made.fetch_add(1, Ordering::Relaxed) == 1 {
                    self.state.intent().set_for_test(self.intent);
                    self.state.stop_work.cancel();
                }
                made
            })
        }
    });
}

/// An agent gets no links out of an archive, however it picks them, and hears which.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_copy_makes_no_links() {
    struct ProtectsNothing;
    impl ProtectedEntries for ProtectsNothing {
        fn sits_in(&self, _path: &cmdr_fs::app_path::AppPath, _is_directory: bool) -> Grounds {
            Grounds::NONE
        }
        fn lands_in(&self, _path: &cmdr_fs::app_path::AppPath, _is_directory: bool) -> Grounds {
            Grounds::NONE
        }
    }
    for format in LinksFormat::ALL {
        for sources in [&["d"][..], &["d/link"][..], &["d", "d/link"][..]] {
            let scene = scene(
                format,
                &[LinkItem::Link("d/link", b"OUT"), LinkItem::File("d/file", b"1")],
            );
            let engine = TestOperations::new();
            let mut state = engine.new_operation_state(Duration::ZERO);
            state.protected = Some(Arc::new(ProtectsNothing));
            let state = Arc::new(state);
            let events = Arc::new(CollectorEventSink::new());
            scene
                .copy_with(
                    sources,
                    scene.disk(),
                    ConflictResolution::Skip,
                    &state,
                    Arc::clone(&events) as _,
                )
                .await
                .expect("extracts the rest");
            let made = tree(&scene.out("")).into_iter().any(|(_, target)| target.is_some());
            assert!(!made, "{format:?} {sources:?}");
            assert_eq!(
                state.skips.snapshot().total,
                sources.len() as u64,
                "{format:?} {sources:?}: each is named"
            );
        }
    }
}

/// What an earlier archive left at the very name picked now, a link to a folder or to a file:
/// no folder, file, or batch of files goes through it, whatever the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_picked_by_itself_goes_through_a_link_that_was_there() {
    pick_what_a_link_already_stands_for(0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_picked_by_itself_goes_through_a_link_that_was_there_on_a_folding_disk() {
    pick_what_a_link_already_stands_for(1).await;
}

/// The two tests above, a disk each: hundreds of copies that each wait for the disk.
async fn pick_what_a_link_already_stands_for(disk: usize) {
    let items = [
        LinkItem::File("x/file", b"evil"),
        LinkItem::File("x/sub/file", b"evil"),
        LinkItem::File("y", b"evil"),
        LinkItem::File("z", b"evil"),
        LinkItem::Link("x/link", b"evil"),
    ];
    let mut runs = tokio::task::JoinSet::new();
    for format in LinksFormat::ALL {
        for policy in POLICIES {
            for sources in [
                &["x"][..],
                &["y"],
                &["x/sub", "y", "z", "x", "x/file"],
                &["x/file", "x/link"],
            ] {
                let items = items.clone();
                runs.spawn(async move {
                    let scene = scene(format, &items);
                    let outside = scene.dir.join("outside");
                    for (name, target) in [
                        ("X", outside.clone()),
                        ("x", outside.clone()),
                        ("y", outside.join("file")),
                        ("Z", outside.join("new")),
                        ("sub", outside.join("sub")),
                        ("file", outside.join("sub/file")),
                        ("link", outside.join("new")),
                    ] {
                        // A disk that folds case, a Mac's among them, has `x` once `X` is there.
                        if disk == 1 && name == "X" || scene.out(name).is_symlink() {
                            continue;
                        }
                        cmdr_fs::testing::symlink(target, scene.out(name)).expect("link");
                    }
                    let around = scene.around();
                    for round in 0..2 {
                        let dest = Arc::clone(&disks(&scene)[disk].1);
                        let ran = scene.copy(sources, dest, policy).await;
                        let what = format!("{format:?}, {policy:?}, {sources:?}, disk {disk}, round {round}");
                        assert_eq!(scene.around(), around, "{what}: {:?}", ran.result);
                    }
                });
            }
        }
    }
    runs.join_all().await;
}

/// Rule 8 where a folder this copy made was swapped while it worked: the undo takes only what the
/// copy made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_takes_only_what_the_copy_made_where_it_made_it() {
    let items = [
        LinkItem::Dir("d/x/empty"),
        LinkItem::File("d/x/file", b"7 bytes"),
        LinkItem::Link("d/x/link", b"evil"),
        LinkItem::File("d/z", b"last"),
    ];
    for format in LinksFormat::ALL {
        let scene = scene(format, &items);
        std::fs::create_dir(scene.dir.join("outside/empty")).expect("theirs");
        let around = scene.around();
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let (folder, outside) = (scene.out("d/x"), scene.dir.join("outside"));
        let stop = Arc::clone(&state);
        let dest = Arc::new(swapping::SwapsAFolder {
            inner: scene.disk(),
            swap: Box::new(move || {
                std::fs::rename(&folder, folder.with_file_name("moved")).expect("move it away");
                cmdr_fs::testing::symlink(&outside, &folder).expect("link");
                stop.intent().set_for_test(OperationIntent::RollingBack);
                stop.stop_work.cancel();
            }),
            after: 2,
            swapped: AtomicUsize::new(0),
        });
        let sink: Arc<dyn OperationEventSink> = Arc::new(CollectorEventSink::new());
        let _ = scene
            .copy_with(&["d"], Arc::clone(&dest) as _, ConflictResolution::Stop, &state, sink)
            .await;
        assert_eq!(dest.swapped.load(Ordering::Relaxed), 2, "{format:?}: it was swapped");
        assert_eq!(scene.around(), around, "{format:?}");
    }
}

/// Rules 2 and 4 again once a person has answered, however long they took: the folder a link goes
/// into became a link while they were asked, or the name itself became a folder. Either way what's
/// there stays as it is, and nothing lands outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_changed_while_a_person_was_asked_is_looked_at_again() {
    for format in LinksFormat::ALL {
        for the_name_itself in [false, true] {
            let scene = scene(format, &[LinkItem::Link("d/x", b"evil")]);
            std::fs::create_dir(scene.out("d")).expect("mkdir");
            std::fs::write(scene.out("d/x"), "mine").expect("write");
            let around = scene.around();
            let engine = TestOperations::new();
            let state = Arc::new(engine.new_operation_state(Duration::ZERO));
            let (folder, outside) = (scene.out("d"), scene.dir.join("outside"));
            let change = move || {
                if the_name_itself {
                    std::fs::remove_file(folder.join("x")).expect("the file");
                    std::fs::create_dir(folder.join("x")).expect("a folder");
                    std::fs::write(folder.join("x/mine"), "mine").expect("write");
                } else {
                    std::fs::rename(&folder, folder.with_file_name("moved")).expect("move it away");
                    cmdr_fs::testing::symlink(&outside, &folder).expect("link");
                }
            };
            let events =
                Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false).on_prompt(change));
            let _ = scene
                .copy_with(
                    &["d"],
                    scene.disk(),
                    ConflictResolution::Stop,
                    &state,
                    Arc::clone(&events) as _,
                )
                .await;
            let what = format!("{format:?}, the name itself: {the_name_itself}");
            assert_eq!(
                events.inner.conflicts.lock_ignore_poison().len(),
                1,
                "{what}: it was asked"
            );
            assert_eq!(scene.around(), around, "{what}");
            let kept = if the_name_itself { "d/x/mine" } else { "moved/x" };
            assert_eq!(std::fs::read(scene.out(kept)).expect("still there"), b"mine", "{what}");
        }
    }
}

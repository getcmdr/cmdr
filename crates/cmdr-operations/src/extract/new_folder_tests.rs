//! The folder an extract makes is always a new one, whatever happens between picking its name
//! and making it, and whatever the destination says of the name.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, links_archive};
use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{EntryKind, InMemoryVolume, SpaceInfo, Volume, VolumeError};

use super::test_support::{Scene, WITHIN, refusal, settled};
use crate::event_sinks::CollectorEventSink;
use crate::fat_on_linux_test_support::FatOnLinux;
use crate::testing::{TestOperationLog, app_path_buf};
use crate::types::{ConflictResolution, ExtractLanding, VolumeCopyConfig, WriteOperationError};

/// When [`MeddledDisk`] meddles, once.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    /// As the extract measures the room, before it looks for a free name.
    Measuring,
    /// As it makes its folder, after the look said the name is free.
    Making,
}

/// What somebody else does to the disk, once.
type Meddle = Box<dyn FnOnce() + Send>;

/// A disk on which something happens at one moment of the extract, and which can refuse a
/// letter in every name, in its own words.
struct MeddledDisk {
    inner: Arc<dyn Volume>,
    meddle: Mutex<Option<(When, Meddle)>>,
    refuses: Option<char>,
    makes: Makes,
}

/// What comes of making a folder on a [`MeddledDisk`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Makes {
    TheFolder,
    /// "Already there", with nothing there: a WebDAV server that doesn't do MKCOL answers the
    /// 405 of a taken name.
    Nothing,
    /// "Already there", since somebody made one of that name right before, every time.
    SomebodyElses,
}

impl MeddledDisk {
    fn now(&self, when: When) {
        let mut waiting = self.meddle.lock_ignore_poison();
        let due = waiting.take_if(|(at, _)| *at == when);
        drop(waiting);
        if let Some((_, meddle)) = due {
            meddle();
        }
    }

    fn takes(&self, path: &AppPath) -> Result<(), VolumeError> {
        let name = path
            .file_name()
            .map(|name| name.wire().into_owned())
            .unwrap_or_default();
        match self.refuses {
            Some(letter) if name.contains(letter) => Err(VolumeError::InvalidName("not here".into())),
            _ => Ok(()),
        }
    }
}

type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>>;

crate::forward_volume_methods!(impl Volume for MeddledDisk, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn get_space_info_at<'a>(&'a self, path: &'a AppPath) -> Answer<'a, SpaceInfo> {
        self.now(When::Measuring);
        self.inner.get_space_info_at(path)
    }
    fn entry_kind<'a>(&'a self, path: &'a AppPath) -> Answer<'a, EntryKind> {
        Box::pin(async move {
            self.takes(path)?;
            self.inner.entry_kind(path).await
        })
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Answer<'a, FileEntry> {
        Box::pin(async move {
            self.takes(path)?;
            self.inner.get_metadata(path).await
        })
    }
    fn create_directory<'a>(&'a self, path: &'a AppPath) -> Answer<'a, ()> {
        Box::pin(async move {
            self.takes(path)?;
            self.now(When::Making);
            match self.makes {
                Makes::TheFolder => return self.inner.create_directory(path).await,
                Makes::Nothing => {}
                Makes::SomebodyElses => self.inner.create_directory(path).await?,
            }
            Err(VolumeError::AlreadyExists(path.as_str().to_string()))
        })
    }
});

/// Registers a [`MeddledDisk`] over the scene's disk as `meddled`.
fn meddle(scene: &Scene, when: When, what: impl FnOnce() + Send + 'static) {
    let disk = MeddledDisk {
        inner: Arc::clone(&scene.disk),
        meddle: Mutex::new(Some((when, Box::new(what)))),
        refuses: None,
        makes: Makes::TheFolder,
    };
    scene
        .engine
        .volumes()
        .register(&test_volume_id("meddled"), Arc::new(disk));
}

/// What the person has at the extract's name by then: a folder with a file the archive has too.
fn someone_makes_a_folder(scene: &Scene, name: &str) -> impl FnOnce() + Send + use<> {
    let folder = scene.out(name);
    move || {
        std::fs::create_dir(&folder).expect("a folder");
        std::fs::write(folder.join("a.txt"), "mine").expect("a file");
    }
}

/// The clash policy that would do the most harm.
fn overwriting() -> VolumeCopyConfig {
    VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Overwrite,
        ..VolumeCopyConfig::default()
    }
}

/// Paused once the archive is read, for as long as it takes to make a folder of that name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_made_while_the_extract_is_paused_is_left_alone() {
    let scene = Scene::new();
    let items = [LinkItem::File("a.txt", b"a"), LinkItem::File("b.txt", b"b")];
    scene.archive("photos.zip", &links_archive(LinksFormat::Zip, &items));
    let engine = scene.engine.clone();
    let (paused, is_paused) = tokio::sync::oneshot::channel();
    meddle(&scene, When::Measuring, move || {
        engine.pause_all();
        paused.send(()).expect("the test waits for it");
    });
    let events = Arc::new(CollectorEventSink::new());
    let out = scene.out("").display().to_string();
    let started = scene
        .start_onto(
            "meddled",
            out,
            "photos.zip",
            ExtractLanding::OwnFolder,
            overwriting(),
            &events,
        )
        .await;
    started.expect("the extract starts");
    is_paused.await.expect("the extract is paused");
    someone_makes_a_folder(&scene, "photos")();
    scene.engine.resume_all();
    settled(&events).await;

    assert_eq!(
        scene.landed(),
        [
            "photos (1)/",
            "photos (1)/a.txt: a",
            "photos (1)/b.txt: b",
            "photos/",
            "photos/a.txt: mine",
        ]
    );
}

/// The very last moment: the name was free when the extract looked, and is taken as it makes the
/// folder. In a format read entry by entry and in one read in a single pass, and the undo still
/// knows which folder is the extract's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_made_right_before_the_extracts_own_is_left_alone() {
    let flat = [LinkItem::File("a.txt", b"a"), LinkItem::Link("latest", b"a.txt")];
    let folder = [
        LinkItem::Dir("Trip"),
        LinkItem::File("Trip/a.txt", b"a"),
        LinkItem::Link("Trip/latest", b"a.txt"),
    ];
    for (items, name) in [(&flat[..], "photos"), (&folder[..], "Trip")] {
        for (format, archive) in [(LinksFormat::Zip, "photos.zip"), (LinksFormat::TarGz, "photos.tar.gz")] {
            let log = TestOperationLog::new("extract-new-folder");
            let scene = Scene::journaling_into(&log);
            scene.archive(archive, &links_archive(format, items));
            meddle(&scene, When::Making, someone_makes_a_folder(&scene, name));
            let events = Arc::new(CollectorEventSink::new());
            let out = scene.out("").display().to_string();
            let started = scene
                .start_onto(
                    "meddled",
                    out,
                    archive,
                    ExtractLanding::OwnFolder,
                    overwriting(),
                    &events,
                )
                .await;
            let operation = started.expect("the extract starts");
            settled(&events).await;

            let mine = [format!("{name}/"), format!("{name}/a.txt: mine")];
            let theirs = [
                format!("{name} (1)/"),
                format!("{name} (1)/a.txt: a"),
                format!("{name} (1)/latest -> a.txt"),
            ];
            assert_eq!(scene.landed(), [&theirs[..], &mine[..]].concat(), "{archive}");
            assert_eq!(scene.undo(&log, &operation).await, 0, "{archive}");
            assert_eq!(scene.landed(), mine, "{archive}");
        }
    }
}

/// Stopped with "roll back" once its own folder is made: that one goes, and the person's folder of
/// the name it wanted stays as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rollback_midway_takes_only_the_extracts_own_folder() {
    let scene = Scene::new();
    someone_makes_a_folder(&scene, "photos")();
    let items = [LinkItem::File("a.txt", b"a"), LinkItem::File("b.txt", b"b")];
    scene.archive("photos.zip", &links_archive(LinksFormat::Zip, &items));
    let engine = scene.engine.clone();
    // Paused as it makes the folder, so it waits right after, before the first file.
    meddle(&scene, When::Making, move || {
        engine.pause_all();
    });
    let events = Arc::new(CollectorEventSink::new());
    let out = scene.out("").display().to_string();
    let landing = ExtractLanding::OwnFolder;
    let started = scene
        .start_onto("meddled", out, "photos.zip", landing, overwriting(), &events)
        .await;
    let operation = started.expect("the extract starts");
    let own = scene.out("photos (1)");
    wait_until_async(WITHIN, "the extract makes its folder", || own.exists()).await;
    scene.engine.cancel_write_operation(&operation, true);
    settled(&events).await;

    assert_eq!(events.cancelled.lock_ignore_poison().len(), 1);
    assert_eq!(scene.landed(), ["photos/", "photos/a.txt: mine"]);
}

const REFUSED: &[LinkItem<'_>] = &[LinkItem::Dir("Trip: Rome"), LinkItem::File("Trip: Rome/a.txt", b"a")];

/// A stick for Windows takes no `:`. What's in the archive's own folder still lands, in one named
/// after the archive, whether the rules for its file system say so or the drive itself does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_own_folder_the_destination_refuses_takes_the_archives_name() {
    for by_rule in [true, false] {
        let scene = Scene::new();
        let memory = InMemoryVolume::new("Share").with_space_info(1_000_000, 900_000);
        let share: Arc<dyn Volume> = if by_rule {
            Arc::new(FatOnLinux::over(memory))
        } else {
            Arc::new(MeddledDisk {
                inner: Arc::new(memory),
                meddle: Mutex::new(None),
                refuses: Some(':'),
                makes: Makes::TheFolder,
            })
        };
        scene
            .engine
            .volumes()
            .register(&test_volume_id("share"), Arc::clone(&share));
        scene.archive("trip.zip", &links_archive(LinksFormat::Zip, REFUSED));
        let events = Arc::new(CollectorEventSink::new());
        let config = VolumeCopyConfig::default();
        let into = "/new".to_string();
        let started = scene
            .start_onto("share", into, "trip.zip", ExtractLanding::OwnFolder, config, &events)
            .await;
        started.expect("the extract starts");
        settled(&events).await;
        assert!(
            share.exists(&app_path_buf("/new/trip/a.txt")).await,
            "{by_rule}: {:?}",
            events.errors.lock_ignore_poison()
        );
    }
}

/// With the archive's name refused too there's nothing left to try, so the person is asked, as
/// about any name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archives_name_the_destination_refuses_too_is_asked_about() {
    let scene = Scene::new();
    let memory = InMemoryVolume::new("Share").with_space_info(1_000_000, 900_000);
    let share: Arc<dyn Volume> = Arc::new(MeddledDisk {
        inner: Arc::new(memory),
        meddle: Mutex::new(None),
        refuses: Some(':'),
        makes: Makes::TheFolder,
    });
    scene
        .engine
        .volumes()
        .register(&test_volume_id("share"), Arc::clone(&share));
    scene.archive("a: trip.zip", &links_archive(LinksFormat::Zip, REFUSED));
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig::default();
    let into = "/new".to_string();
    let started = scene
        .start_onto("share", into, "a: trip.zip", ExtractLanding::OwnFolder, config, &events)
        .await;
    let operation = started.expect("the extract starts");
    wait_until_async(WITHIN, "the question comes", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    let asked = events.conflicts.lock_ignore_poison()[0].clone();
    assert!(asked.refused_name.is_some(), "{asked:?}");
    assert!(asked.destination_path.ends_with("/a: trip"), "{asked:?}");
    scene.engine.cancel_operation(&operation);
    settled(&events).await;
    let listed = share.list_directory(&app_path_buf("/new"), None).await;
    assert_eq!(listed.expect("the folder").len(), 0);
}

/// "Already there" for every name ends the extract, ❌ never a hunt through (1), (2), (3)…: at once
/// where nothing is there, and after a while where something always is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disk_that_takes_no_new_folder_ends_the_extract() {
    for (makes, most) in [(Makes::Nothing, 0), (Makes::SomebodyElses, 100)] {
        let scene = Scene::new();
        let share: Arc<dyn Volume> = Arc::new(MeddledDisk {
            inner: Arc::new(InMemoryVolume::new("Share").with_space_info(1_000_000, 900_000)),
            meddle: Mutex::new(None),
            refuses: None,
            makes,
        });
        scene
            .engine
            .volumes()
            .register(&test_volume_id("share"), Arc::clone(&share));
        scene.archive(
            "photos.zip",
            &links_archive(LinksFormat::Zip, &[LinkItem::File("a.txt", b"a")]),
        );
        let events = Arc::new(CollectorEventSink::new());
        let into = "/new".to_string();
        let started = scene
            .start_onto(
                "share",
                into,
                "photos.zip",
                ExtractLanding::OwnFolder,
                overwriting(),
                &events,
            )
            .await;
        started.expect("the extract starts");
        settled(&events).await;
        let why = refusal(&events);
        assert!(
            matches!(why, WriteOperationError::DestinationExists { .. }),
            "{makes:?}: {why:?}"
        );
        let listed = share.list_directory(&app_path_buf("/new"), None).await;
        let left = listed.expect("the folder").len();
        assert!(left <= most, "{makes:?}: {left}");
    }
}

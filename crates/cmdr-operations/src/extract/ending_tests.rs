//! How an extract that can't go through ends, and what its Retry does.

use std::sync::{Arc, Condvar, Mutex};

use cmdr_archive::test_fixtures::{
    build_encrypted_7z, build_tar_gz, build_zip, build_zipcrypto_zip, encrypted_entry, stored,
};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume as _};
use cmdr_operation_log::types::OperationId;

use super::test_support::{DISK, Scene, WITHIN, refusal, settled};
use crate::RetryOutcome;
use crate::carry_on_retry_tests::refusing_names_once;
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperationLog, TestOperations, app_path_buf};
use crate::types::{ExtractLanding, VolumeCopyConfig, WriteOperationError};

const PASSWORD: &str = "test-password";

/// Ends asking for the password, and starts again once it's set (no row waits in the queue
/// for it, `OperationManager::retain_failure`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_locked_archive_asks_and_extracts_once_its_password_is_set() {
    let files: &[(&str, &[u8])] = &[("a.txt", b"a"), ("b.txt", b"b")];
    let entries = [encrypted_entry("a.txt", "a"), encrypted_entry("b.txt", "b")];
    for (case, name, bytes) in [
        ("contents", "photos.zip", build_zipcrypto_zip(&entries, PASSWORD)),
        ("contents", "photos.7z", build_encrypted_7z(files, PASSWORD, false)),
        ("names", "photos.7z", build_encrypted_7z(files, PASSWORD, true)),
    ] {
        let scene = Scene::new();
        let archive = scene.archive(name, &bytes);
        let events = scene.extract(name, ExtractLanding::OwnFolder).await;
        let why = refusal(&events);
        assert!(
            matches!(why, WriteOperationError::ArchiveNeedsPassword { .. }),
            "{case} of {name}: {why:?}"
        );
        archive.set_password("a-wrong-password".to_string());
        let events = scene.extract(name, ExtractLanding::OwnFolder).await;
        let why = refusal(&events);
        assert!(
            matches!(why, WriteOperationError::ArchiveNeedsPassword { .. }),
            "{case} of {name}, wrong: {why:?}"
        );
        assert_eq!(scene.landed(), [""; 0], "{case} of {name}: no folder left behind");

        archive.set_password(PASSWORD.to_string());
        scene.extract(name, ExtractLanding::OwnFolder).await;
        let landed = ["photos/", "photos/a.txt: a", "photos/b.txt: b"];
        assert_eq!(scene.landed(), landed, "{case} of {name}");
    }
}

/// ❌ Never copies the archive file, which is what its recipe names, and keeps the landing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_extracts_again() {
    for (landing, landed) in [
        (
            ExtractLanding::OwnFolder,
            &["photos/", "photos/a.txt: a", "photos/b.txt: b"][..],
        ),
        (ExtractLanding::Loose, &["a.txt: a", "b.txt: b"][..]),
    ] {
        let scene = Scene::new();
        scene.archive("photos.zip", b"half a download");
        let events = Arc::new(CollectorEventSink::new());
        let started = scene
            .start("photos.zip", landing, VolumeCopyConfig::default(), &events)
            .await;
        let id = started.expect("the extract starts");
        settled(&events).await;
        assert_eq!(scene.landed(), [""; 0]);

        let whole = build_zip(&[stored("a.txt", "a"), stored("b.txt", "b")]);
        std::fs::write(scene.dir.join("photos.zip"), whole).expect("the whole download");
        let outcome = scene
            .engine
            .retry_failed_operation(&id)
            .await
            .expect("the retry starts");
        assert!(matches!(outcome, RetryOutcome::Started { .. }), "{outcome:?}");
        wait_until_async(WITHIN, "the retry settles", || {
            events.settled.lock_ignore_poison().len() == 2
        })
        .await;
        assert_eq!(scene.landed(), landed);
    }
}

/// ❗ Of an extract that left files behind, only those come out: into the folder this extract made, and
/// ❌ never a second one beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_extracts_just_what_stayed_into_the_folder_that_was_made() {
    let entries = ["a.txt", "b.txt", "deep/c.txt", "deep/d.txt"].map(|name| stored(name, name));
    for (landing, folder) in [(ExtractLanding::OwnFolder, "/photos (1)"), (ExtractLanding::Loose, "")] {
        let scene = Scene::carrying_on();
        scene.archive("photos.zip", &build_zip(&entries));
        let other = Arc::new(InMemoryVolume::new("other").with_space_info(10_000_000, 10_000_000));
        let at = |name: &str| app_path_buf(&format!("{folder}/{name}"));
        let theirs = other.create_directory(&app_path_buf("/photos")).await;
        theirs.expect("a folder of theirs");
        let refused = ["a.txt", "deep/c.txt"].map(|name| at(name).wire().into_owned());
        let faulty = refusing_names_once(&other, [&refused[0], &refused[1]]);
        (scene.engine.volumes()).register(&test_volume_id("other"), faulty);
        let events = Arc::new(CollectorEventSink::new());
        let config = VolumeCopyConfig::default();
        let started = scene.start_onto("other", "/".to_owned(), "photos.zip", landing, config, &events);
        let id = started.await.expect("the extract starts");
        settled(&events).await;
        let list = events.complete.lock_ignore_poison()[0].not_transferred.clone();
        assert_eq!(list.map(|list| list.files), Some(2), "{landing:?}");
        let mut rows = scene.engine.list_operations().into_iter();
        let row = rows.find(|row| row.operation_id == id.as_str());
        assert!(row.expect("its row stays").can_retry, "❗ {landing:?}");
        other.delete(&at("b.txt")).await.expect("the person takes it away");

        let outcome = scene.engine.retry_failed_operation(&id).await;

        assert!(matches!(outcome, Ok(RetryOutcome::Started { .. })), "{outcome:?}");
        wait_until_async(WITHIN, "the retry settles", || {
            events.settled.lock_ignore_poison().len() == 2
        })
        .await;
        let complete = events.complete.lock_ignore_poison()[1].clone();
        assert!(complete.not_transferred.is_none(), "{landing:?}: {complete:?}");
        for (name, landed) in [
            ("a.txt", true),
            ("b.txt", false),
            ("deep/c.txt", true),
            ("deep/d.txt", true),
        ] {
            assert_eq!(
                other.entry_kind(&at(name)).await.is_ok(),
                landed,
                "❗ {landing:?}: {name}"
            );
        }
        let second = other.entry_kind(&app_path_buf("/photos (2)")).await;
        assert!(second.is_err(), "❗ {landing:?}: a second folder");
        let theirs = other.list_directory(&app_path_buf("/photos"), None).await;
        assert!(theirs.expect("lists").is_empty(), "❗ {landing:?}: theirs");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_archive_is_refused_as_that_file() {
    let whole = build_tar_gz(&[("a.txt", b"a"), ("b.txt", b"b")]);
    let cut = &whole[..whole.len() / 2];
    for (name, bytes) in [("photos.tar.gz", cut), ("photos.zip", &b"not a zip at all"[..])] {
        let scene = Scene::new();
        scene.archive(name, bytes);
        let events = scene.extract(name, ExtractLanding::OwnFolder).await;
        let why = refusal(&events);
        let WriteOperationError::ArchiveEntryDamaged { path, .. } = &why else {
            panic!("{name}: {why:?}");
        };
        assert!(path.ends_with(name), "names the archive: {path}");
        assert_eq!(scene.landed(), [""; 0], "{name}: no empty folder either");
    }
}

/// Said as any transfer whose sources left while it waited: nothing to do, ❌ never a failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_deleted_in_the_queue_ends_quietly() {
    let scene = Scene::new();
    scene.archive("photos.zip", &build_zip(&[stored("a.txt", "a")]));
    let disk = scene.hold_the_disk().await;
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig::default();
    let started = scene
        .start("photos.zip", ExtractLanding::OwnFolder, config, &events)
        .await;
    started.expect("the extract waits its turn");
    std::fs::remove_file(scene.dir.join("photos.zip")).expect("delete");
    disk.send(()).expect("the placeholder still holds the disk");
    settled(&events).await;
    assert!(events.errors.lock_ignore_poison().is_empty(), "{:?}", events.errors);
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1);
    assert!(complete[0].nothing_left, "{complete:?}");
    assert_eq!(scene.landed(), [""; 0]);
}

/// A door a read waits at, open from the start or opened later, so no test leaves a thread.
struct Door(Mutex<(bool, bool)>, Condvar);

impl Door {
    fn wait(&self) {
        let mut at = self.0.lock_ignore_poison();
        at.1 = true;
        while !at.0 {
            at = self.1.wait(at).expect("the door");
        }
    }
    fn open(&self) {
        self.0.lock_ignore_poison().0 = true;
        self.1.notify_all();
    }
}

/// A cancel doesn't wait for the read, and it's said once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_the_archive_is_read_ends_right_there() {
    let scene = Scene::new();
    let door = Arc::new(Door(Mutex::new((false, false)), Condvar::new()));
    let held = Arc::clone(&door);
    scene.archive_tuned("photos.tar.gz", &build_tar_gz(&[("a.txt", b"a")]), |volume| {
        volume.with_read_hook(Arc::new(move || held.wait()))
    });
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig::default();
    let started = scene
        .start("photos.tar.gz", ExtractLanding::OwnFolder, config, &events)
        .await;
    let id: OperationId = started.expect("the extract starts");
    wait_until_async(WITHIN, "the archive is being read", || door.0.lock_ignore_poison().1).await;

    scene.engine.cancel_write_operation(&id, false);
    settled(&events).await;
    door.open();

    assert_eq!(events.cancelled.lock_ignore_poison().len(), 1);
    assert!(events.errors.lock_ignore_poison().is_empty());
    assert_eq!(scene.landed(), [""; 0]);
}

/// The start's own refusals: no such file, a file that's no archive, and a destination inside
/// an archive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_refuses_what_it_can_see() {
    let scene = Scene::new();
    std::fs::write(scene.dir.join("notes.txt"), "hello").expect("a file");
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig::default;
    let gone = scene
        .start("gone.zip", ExtractLanding::OwnFolder, config(), &events)
        .await;
    assert!(
        matches!(gone, Err(WriteOperationError::SourceNotFound { .. })),
        "{gone:?}"
    );
    let plain = scene
        .start("notes.txt", ExtractLanding::OwnFolder, config(), &events)
        .await;
    assert!(
        matches!(plain, Err(WriteOperationError::ArchiveEntryDamaged { .. })),
        "{plain:?}"
    );

    scene.archive("photos.zip", &build_zip(&[stored("a.txt", "a")]));
    scene.archive("out/box.zip", &build_zip(&[]));
    let inside = scene
        .engine
        .start_extract(
            events.clone(),
            test_volume_id(DISK),
            scene.path("photos.zip"),
            test_volume_id(DISK),
            scene.dir.join("out/box.zip").display().to_string(),
            ExtractLanding::OwnFolder,
            config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await;
    assert!(
        matches!(inside, Err(WriteOperationError::ReadOnlyDevice { .. })),
        "{inside:?}"
    );
    assert!(events.settled.lock_ignore_poison().is_empty(), "nothing was registered");
}

/// An extract's row reads as a copy of one file, yet its files land one by one, so the message after a
/// crash has to know it for what it is (#2670).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_extract_is_told_as_one() {
    let log = TestOperationLog::opened("extract-cut-off");
    let scene = Scene::journaling_into(&log);
    scene.archive("photos.zip", &build_zip(&[stored("a.txt", b"a".to_vec())]));
    scene.extract("photos.zip", ExtractLanding::OwnFolder).await;
    log.writer().flush_blocking().expect("flush");
    let conn = cmdr_fs::sqlite_util::open(log.db()).expect("a connection");
    conn.execute(
        "UPDATE operations SET execution_status = 'running', ended_at = NULL",
        [],
    )
    .expect("as a crash leaves it");

    let next = TestOperations::journaling_into(&log.after_a_crash("extract-cut-off-next"));
    let jobs = next.take_interrupted_jobs();
    assert_eq!((jobs.len(), jobs[0].extracts), (1, true));
    let items = jobs[0].summary.items.as_ref().expect("items");
    assert_eq!(
        (items.names.as_slice(), items.extracts),
        (&["photos.zip".to_string()][..], true)
    );
}

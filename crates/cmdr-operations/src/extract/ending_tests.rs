//! How an extract that can't go through ends, and what its Retry does.

use std::sync::{Arc, Condvar, Mutex};

use cmdr_archive::test_fixtures::{
    build_encrypted_7z, build_tar_gz, build_zip, build_zipcrypto_zip, encrypted_entry, stored,
};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_operation_log::types::OperationId;

use super::test_support::{Scene, WITHIN, refusal, settled};
use crate::RetryOutcome;
use crate::event_sinks::CollectorEventSink;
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
            super::test_support::DISK.to_string(),
            scene.path("photos.zip"),
            super::test_support::DISK.to_string(),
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

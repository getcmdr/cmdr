//! Which name a parked item gets back, one cell per state its folder can be in. The deaths that
//! leave one are `rename/batch_order_tests/cut_off_tests.rs`'s.

use std::sync::Arc;

use super::super::super::{ItemHome, Ledger, OperationLog, Record};
use super::super::{ItemKind, Outcome, RecordPath, TrackedItem, settle_and_record};
use super::settle;
use crate::RenamedItemBack;
use crate::in_flight_temps::SweepTally;
use crate::testing::TestOperations;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX;
use cmdr_fs::testing::TestDir;

/// A folder with an item parked under `private`, on its way from `Photos` to `Trip`.
struct Fixture {
    dir: TestDir,
    engine: TestOperations,
    ledger: Ledger,
    item: TrackedItem,
    private: String,
}

impl Fixture {
    fn new() -> Self {
        Self::parked_as(format!("{BULK_RENAME_TEMP_PREFIX}7-{}", uuid::Uuid::new_v4()))
    }

    fn parked_as(private: String) -> Self {
        let dir = TestDir::new("sweep-parked");
        std::fs::create_dir(dir.join(&private)).expect("seed");
        std::fs::write(dir.join(&private).join("1.jpg"), "a photo").expect("seed");
        let native = |name: &str| RecordPath::Native(dir.join(name));
        let item = TrackedItem {
            hidden_link: false,
            kind: ItemKind::Parked {
                destination: native("Photos"),
                onward: native("Trip"),
            },
            home: ItemHome::Local,
            path: native(&private),
        };
        Self {
            dir,
            engine: TestOperations::new(),
            ledger: Ledger::new(OperationLog::detached()),
            item,
            private,
        }
    }

    fn holding(self, name: &str) -> Self {
        std::fs::write(self.dir.join(name), "another's").expect("seed");
        self
    }

    async fn settle(&self) -> Outcome {
        settle(&self.ledger, self.engine.host(), &self.item).await
    }

    fn has_the_photo(&self, name: &str) -> bool {
        std::fs::read(self.dir.join(name).join("1.jpg")).is_ok_and(|bytes| bytes == b"a photo")
    }

    fn untouched(&self, name: &str) -> bool {
        std::fs::read(self.dir.join(name)).is_ok_and(|bytes| bytes == b"another's")
    }

    fn told(&self) -> Vec<RenamedItemBack> {
        self.engine.events().renamed_items_back.lock_ignore_poison().clone()
    }
}

fn from_photos_to(name_now: &str) -> Vec<RenamedItemBack> {
    vec![RenamedItemBack {
        name_before: "Photos".to_string(),
        name_now: name_now.to_string(),
    }]
}

#[tokio::test]
async fn it_goes_back_to_its_old_name_when_both_are_free() {
    let fixture = Fixture::new();
    assert_eq!(fixture.settle().await, Outcome::Restored);
    assert!(fixture.has_the_photo("Photos"));
    assert_eq!(fixture.told(), from_photos_to("Photos"));
}

#[tokio::test]
async fn it_takes_its_new_name_when_the_old_one_is_taken() {
    let fixture = Fixture::new().holding("Photos");
    assert_eq!(fixture.settle().await, Outcome::Restored);
    assert!(fixture.has_the_photo("Trip") && fixture.untouched("Photos"));
    assert_eq!(fixture.told(), from_photos_to("Trip"));
}

/// ❗ Nothing is replaced, a ` (recovered)` name that's taken too included.
#[tokio::test]
async fn it_gets_a_recovered_name_when_both_are_taken() {
    let fixture = Fixture::new().holding("Photos").holding("Trip");
    assert_eq!(fixture.settle().await, Outcome::Recovered);
    assert!(fixture.has_the_photo("Photos (recovered)"));
    assert!(fixture.untouched("Photos") && fixture.untouched("Trip"));
    assert_eq!(fixture.told(), from_photos_to("Photos (recovered)"));

    let fixture = Fixture::new()
        .holding("Photos")
        .holding("Trip")
        .holding("Photos (recovered)");
    assert_eq!(fixture.settle().await, Outcome::Recovered);
    assert!(fixture.untouched("Photos (recovered)"));
    assert_eq!(fixture.told().len(), 1);
    assert!(fixture.has_the_photo(&fixture.told()[0].name_now));
}

/// One that never moved, or left in time, is nothing to tell anyone about.
#[tokio::test]
async fn one_that_isnt_there_says_nothing() {
    let fixture = Fixture::new();
    std::fs::rename(fixture.dir.join(&fixture.private), fixture.dir.join("Photos")).expect("it left");
    assert_eq!(fixture.settle().await, Outcome::AlreadyGone);
    assert_eq!(fixture.told(), []);
}

/// ❗ A folder that isn't there says nothing about what's in it (a drive under the startup
/// disk's own path): the record stays for the next launch.
#[tokio::test]
async fn it_waits_while_its_folder_isnt_there() {
    let mut fixture = Fixture::new();
    fixture.item.path = RecordPath::Native(fixture.dir.join("not mounted").join(&fixture.private));
    let record = Record::Tracked(fixture.item.clone());

    let mut tally = SweepTally::default();
    settle_and_record(&fixture.ledger, fixture.engine.host(), &record, &mut tally).await;

    assert_eq!(tally.left_alone, 1);
    assert_eq!(fixture.ledger.live_paths().len(), 1, "still recorded");
    assert_eq!(fixture.told(), []);
}

/// ❗ The same on a drive that can leave: another one may be there under its id (an id made from the
/// place it's mounted at), and then "not there" would drop the only trace of the item.
#[tokio::test]
async fn it_waits_when_the_drive_with_its_id_has_no_such_folder() {
    let mut fixture = Fixture::new();
    let volumes = fixture.engine.volumes();
    volumes.register("path-stick", crate::host::testing::scratch_disk_root());
    fixture.item.home = ItemHome::Mount {
        volume_id: "path-stick".to_string(),
    };
    fixture.item.path = RecordPath::Native(fixture.dir.join("not on this one").join(&fixture.private));

    assert_eq!(fixture.settle().await, Outcome::Deferred);
    assert_eq!(fixture.told(), []);
}

/// ❗ On a disk that takes two spellings for one name, a look-alike made meanwhile holds both of
/// the item's names, and stays as it is.
#[cfg(target_os = "macos")] // The disk has to ignore case and accent forms, as APFS does.
#[tokio::test]
async fn a_look_alike_made_meanwhile_is_never_replaced() {
    for (before, onward, newcomer) in [
        ("Photos", "photos", "PHOTOS"),
        ("caf\u{e9}", "CAF\u{e9}", "cafe\u{301}"),
    ] {
        let mut fixture = Fixture::new().holding(newcomer);
        fixture.item.kind = ItemKind::Parked {
            destination: RecordPath::Native(fixture.dir.join(before)),
            onward: RecordPath::Native(fixture.dir.join(onward)),
        };

        assert_eq!(fixture.settle().await, Outcome::Recovered, "{newcomer}");

        assert!(fixture.untouched(newcomer), "{newcomer}");
        assert!(fixture.has_the_photo(&format!("{before} (recovered)")), "{newcomer}");
    }
}

/// ❗ A record may only ever move what a batch rename parked: a damaged one, or one written by
/// hand, touches nothing else.
#[tokio::test]
async fn a_record_of_any_other_name_moves_nothing() {
    for name in [
        "Holiday".to_string(),
        format!("{BULK_RENAME_TEMP_PREFIX}notes"),
        format!("Holiday{BULK_RENAME_TEMP_PREFIX}7-{}", uuid::Uuid::new_v4()),
        format!("{BULK_RENAME_TEMP_PREFIX}7-{}.txt", uuid::Uuid::new_v4()),
    ] {
        let fixture = Fixture::parked_as(name.clone());
        assert_eq!(fixture.settle().await, Outcome::LeftAlone, "{name}");
        assert!(fixture.has_the_photo(&name), "{name}");
    }
}

/// ❗ The same on a server: the share under its id may be another one, or have lost the folder for a
/// while, and the record waits there too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_waits_when_a_server_has_no_such_folder() {
    use cmdr_fs::app_path::AppPath;
    use cmdr_fs::volume::{InMemoryVolume, Volume};

    let app = |path: &str| RecordPath::App(AppPath::from_normalized(path).expect("canonical").to_owned());
    let mut fixture = Fixture::new();
    let share = Arc::new(InMemoryVolume::new("share"));
    fixture.engine.volumes().register("share", share as Arc<dyn Volume>);
    fixture.item = TrackedItem {
        hidden_link: false,
        kind: ItemKind::Parked {
            destination: app("/d/Photos"),
            onward: app("/d/Trip"),
        },
        home: ItemHome::VolumeSpace {
            volume_id: "share".to_string(),
        },
        path: app(&format!("/d/{}", fixture.private)),
    };

    assert_eq!(fixture.settle().await, Outcome::Deferred);
    assert_eq!(fixture.told(), []);
}

/// A drive that can't say what's at a name moves nothing there, and is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drive_that_cant_say_is_asked_again_later() {
    use crate::transfer::volume::{FaultyOp, FaultyVolume};
    use cmdr_fs::app_path::AppPath;
    use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};

    let at = |path: &str| AppPath::from_normalized(path).expect("canonical").to_owned();
    let private = format!("/d/{BULK_RENAME_TEMP_PREFIX}7-{}", uuid::Uuid::new_v4());
    for (op, path) in [
        (FaultyOp::GetMetadata, private.as_str()),
        (FaultyOp::GetMetadata, "/d/Photos"),
        (FaultyOp::RenameFrom, private.as_str()),
    ] {
        let volume = Arc::new(InMemoryVolume::new("drive"));
        volume.create_directory(&at("/d")).await.expect("seed");
        volume.create_file(&at(&private), b"a photo").await.expect("seed");
        let refusal = VolumeError::PermissionDenied {
            path: path.to_string(),
            raw_os_error: None,
        };
        let faulty = FaultyVolume::wrapping(Arc::clone(&volume)).failing_call_at(op, path, 1, refusal);
        let engine = TestOperations::new();
        engine.volumes().register("drive", faulty.arc() as Arc<dyn Volume>);
        let app = |path: &str| RecordPath::App(at(path));
        let record = Record::Tracked(TrackedItem {
            hidden_link: false,
            kind: ItemKind::Parked {
                destination: app("/d/Photos"),
                onward: app("/d/Trip"),
            },
            home: ItemHome::VolumeSpace {
                volume_id: "drive".to_string(),
            },
            path: app(&private),
        });
        let ledger = Ledger::new(OperationLog::detached());

        let mut tally = SweepTally::default();
        settle_and_record(&ledger, engine.host(), &record, &mut tally).await;
        assert!(volume.exists(&at(&private)).await, "{op:?} at {path}: it stays");
        assert_eq!(ledger.pending_paths().len(), 1, "{op:?} at {path}: and waits");

        settle_and_record(&ledger, engine.host(), &record, &mut tally).await;
        assert!(
            volume.exists(&at("/d/Photos")).await,
            "{op:?} at {path}: next time it's home"
        );
        assert_eq!(ledger.live_paths().len(), 0);
    }
}

//! The real thing behind `mounted_dates.rs`: files written through a share that macOS mounted, moved
//! right away and by every route that removes originals (#2538). A played mount answers for each route
//! in the other cells; this one says whether macOS still behaves as they play it.
//!
//! ❗ HAND-RUN: no lane mounts a share. Use the SMB fixture, ❌ never a real server, and unmount after:
//!
//! ```sh
//! apps/desktop/test/smb-servers/start.sh minimal
//! mkdir /tmp/dates && mount_smbfs -N -o nobrowse //guest@127.0.0.1:11480/public /tmp/dates
//! CMDR_MOUNTED_SHARE=/private/tmp/dates cargo nextest run -p cmdr-operations --run-ignored ignored-only \
//!   -E 'test(mounted_dates_mount_test::)'
//! umount /tmp/dates
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_operation_log::types::Initiator;

use super::mounted_dates_tests::{completed, engine, move_into_a_new_archive};
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperations, app_path_of};
use crate::types::{AppearedDuringMove, ConflictResolution, VolumeCopyConfig};

const FILES: usize = 40;

/// A folder of files written a moment ago on the mounted share.
fn just_written() -> (TestDir, PathBuf) {
    let share = std::env::var("CMDR_MOUNTED_SHARE").expect("CMDR_MOUNTED_SHARE names the mounted share");
    let dir = TestDir::new_in("mounted-dates", Path::new(&share));
    let docs = dir.join("docs");
    std::fs::create_dir(&docs).expect("mkdir");
    for file in 0..FILES {
        std::fs::write(docs.join(format!("{file}.txt")), b"old!").expect("write");
    }
    (dir, docs)
}

fn dates(docs: &Path) -> Vec<SystemTime> {
    let date = |file| {
        let row = std::fs::symlink_metadata(docs.join(format!("{file}.txt"))).expect("there");
        row.modified().expect("dated")
    };
    (0..FILES).map(date).collect()
}

/// ❗ What all of this rests on. Fails once macOS stops doing it.
#[test]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
fn an_open_brings_the_real_date_and_shows_a_save() {
    let (_dir, docs) = just_written();
    // Asked right after each write, before macOS asks the server by itself.
    let written: Vec<SystemTime> = (0..FILES)
        .map(|file| {
            let file = docs.join(format!("{file}.txt"));
            std::fs::write(&file, b"old!").expect("write");
            std::fs::symlink_metadata(&file)
                .expect("there")
                .modified()
                .expect("dated")
        })
        .collect();
    let open_all =
        || (0..FILES).for_each(|file| drop(std::fs::File::open(docs.join(format!("{file}.txt"))).expect("open")));
    open_all();
    let opened = dates(&docs);
    assert_ne!(written, opened, "an untouched file's date moves");
    (0..FILES).for_each(|file| drop(std::fs::read(docs.join(format!("{file}.txt"))).expect("read")));
    assert_eq!(opened, dates(&docs), "and stays put from then on");

    use std::io::Write as _;
    for file in 0..FILES {
        let mut file = std::fs::File::options()
            .write(true)
            .open(docs.join(format!("{file}.txt")))
            .expect("open");
        file.write_all(b"new!").expect("save");
    }
    open_all();
    let changed = dates(&docs)
        .iter()
        .zip(&opened)
        .filter(|(now, before)| now != before)
        .count();
    assert_eq!(changed, FILES, "every save shows once its file is opened");
}

async fn moved(engine: &TestOperations, docs: &Path, to: (&str, &str)) -> Option<AppearedDuringMove> {
    let events = Arc::new(CollectorEventSink::new());
    engine
        .start_volume_move(
            events.clone(),
            "root".to_string(),
            vec![app_path_of(docs)],
            to.0.to_string(),
            to.1.to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("start the move");
    completed(&events).await.appeared_during_move
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn files_just_written_to_a_mounted_share_all_move_away() {
    let engine = engine();
    let here = TestDir::new("mounted-dates-here");
    let server = InMemoryVolume::new("Server").with_space_info(10_000_000, 10_000_000);
    engine.volumes().register("server", Arc::new(server));

    let (_dir, docs) = just_written();
    let stayed = moved(&engine, &docs, ("root", &here.to_string_lossy())).await;
    assert!(stayed.is_none() && !docs.exists(), "to a local disk: {stayed:?}");

    let (_dir, docs) = just_written();
    let stayed = moved(&engine, &docs, ("server", "/")).await;
    assert!(stayed.is_none() && !docs.exists(), "to a server: {stayed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn files_just_written_to_a_mounted_share_all_move_into_archives() {
    let engine = engine();
    let here = TestDir::new("mounted-dates-here");

    let (_dir, docs) = just_written();
    // The files, for a folder stays while macOS's `._docs` beside it is younger than ten seconds.
    let sources: Vec<AppPathBuf> = (0..FILES)
        .map(|file| app_path_of(&docs.join(format!("{file}.txt"))))
        .collect();
    // A compress keeps a file saved so shortly before that a later save could share its tick.
    // allowed-test-sleep: hand-run, and the share's own clock has to move on
    std::thread::sleep(Duration::from_secs(3));
    let done = move_into_a_new_archive(&engine, &sources, &here.join("out.zip"), || {}).await;
    let stayed = done.appeared_during_move;
    let left = std::fs::read_dir(&docs).expect("list").count();
    assert!(
        stayed.is_none() && left == 0,
        "into an archive: {left} left, {stayed:?}"
    );

    let (_dir, docs) = just_written();
    let events = Arc::new(CollectorEventSink::new());
    let share = crate::local_disk::folder_volume(
        "Share",
        docs.parent().expect("a parent").to_path_buf(),
        crate::host::testing::pane_order_host(),
    );
    engine
        .route_archive_copy_into(
            events.clone(),
            share,
            vec![docs.clone()],
            here.join("out.zip"),
            "a-lane".to_string(),
            ConflictResolution::Overwrite,
            0,
            true,
            None,
            None,
        )
        .await
        .expect("start the move into the zip");
    let stayed = completed(&events).await.appeared_during_move;
    assert!(
        stayed.is_none() && !docs.exists(),
        "into a zip that's there: {stayed:?}"
    );
}

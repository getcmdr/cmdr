//! Bringing files home between two of this computer's own drives, through the local engine's copy step
//! (`transfer/volume/move_file_native.rs`, #2423). ❗ A moved copy goes only once the drive at home
//! said that its file is on it, and only while it holds nothing the file at home lacks.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::testing::{TestDir, test_volume_id};
use cmdr_fs::volume::Volume;
use cmdr_local::LocalVolume;
use cmdr_operation_log::rollback::RollbackReport;
use cmdr_operation_log::types::{OpKind, RollbackState, SkipReason};
use cmdr_operation_log::writer::JournalItem;

use super::test_support::*;
use crate::host::testing::pane_order_host;
use crate::rollback::Reversal;
use crate::transfer::volume::stream_disk::StreamDisk;

/// Files moved from `home/` and `second/`, two drives, to `there/`, a third.
struct Moved {
    rig: Rig,
    dir: TestDir,
    files: Vec<PathBuf>,
}

impl Moved {
    /// `files`: each by its home drive and its name.
    fn files(files: &[(&str, &str)]) -> Self {
        let dir = TestDir::new("between_local_drives");
        let rig = Rig::with(|builder| builder.items_on_another_disk(|_| true));
        let disk = |name: &str| {
            std::fs::create_dir(dir.join(name)).expect("a drive");
            let root = dir.join(name);
            Arc::new(LocalVolume::local_folder(name, root, pane_order_host()))
        };
        for id in ["home", "second"] {
            rig.vm.register(&test_volume_id(id), disk(id) as Arc<dyn Volume>);
        }
        rig.vm
            .register(&test_volume_id("there"), StreamDisk::over(disk("there")));
        let text = |path: &Path| crate::testing::app_path_of(path).wire().into_owned();
        let mut rows = Vec::new();
        for (seq, (drive, name)) in (0i64..).zip(files) {
            let moved = dir.join("there").join(name);
            std::fs::write(&moved, name).expect("a file");
            let saved = std::fs::metadata(&moved)
                .and_then(|meta| meta.modified())
                .expect("a date");
            let saved = saved
                .duration_since(std::time::UNIX_EPOCH)
                .expect("since then")
                .as_secs();
            let home = dir.join(drive).join(name);
            rows.push(JournalItem {
                mtime: i64::try_from(saved).ok(),
                ..file_unit(
                    seq,
                    drive,
                    &text(&home),
                    "there",
                    &text(&moved),
                    i64::try_from(name.len()).expect("short"),
                )
            });
        }
        rig.seed(
            "op",
            OpKind::Move,
            "home",
            Some("there"),
            RollbackState::Rollbackable,
            rows,
        );
        let files = files.iter().map(|(drive, name)| dir.join(drive).join(name)).collect();
        Self { rig, dir, files }
    }

    /// Undoes the move as the `nth` try, once `prepare` had its say about what the disks answer.
    async fn undo(&self, nth: usize, prepare: impl FnOnce(&Reversal)) -> RollbackReport {
        let reversal = self.rig.reversal(&format!("rollback-{nth}"));
        prepare(&reversal);
        self.rig
            .rollback_driven_by("op", &format!("inv-{nth}"), &reversal)
            .await
    }

    fn moved_copy(&self, name: &str) -> PathBuf {
        self.dir.join("there").join(name)
    }
}

fn reasons(report: &RollbackReport) -> Vec<(SkipReason, u64)> {
    report.skips.iter().map(|skip| (skip.reason, skip.count)).collect()
}

/// The moved copies called `tagged…` hold another program's data, and nothing at home does.
fn only_the_moved_ones(item: &Path) -> io::Result<bool> {
    let name = item.file_name().unwrap_or_default().to_string_lossy();
    Ok(name.contains("tagged") && item.components().any(|part| part.as_os_str() == "there"))
}

/// ❗ The next undo finds two files of the same bytes, and that's not enough either: the data is only
/// on the moved one. Once it's gone from there, that copy goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moved_copy_that_holds_more_than_what_came_home_stays_and_the_history_says_why() {
    let moved = Moved::files(&[("home", "tagged.txt"), ("home", "plain.txt")]);
    let streams = |reversal: &Reversal| {
        reversal
            .state()
            .destination_streams
            .pretend_for_test(only_the_moved_ones);
    };

    for nth in 1..=2 {
        let report = moved.undo(nth, streams).await;
        assert_eq!(reasons(&report), [(SkipReason::MovedCopyHoldsMore, 1)], "try {nth}");
        assert!(moved.moved_copy("tagged.txt").exists(), "try {nth}");
        assert!(!moved.moved_copy("plain.txt").exists(), "try {nth}");
        for home in &moved.files {
            assert!(home.exists(), "try {nth}: {home:?}");
        }
    }

    let report = moved.undo(3, |_| {}).await;

    assert!(report.skips.is_empty(), "{:?}", reasons(&report));
    assert!(!moved.moved_copy("tagged.txt").exists());
    assert_eq!(std::fs::read(&moved.files[0]).expect("home"), b"tagged.txt");
}

/// ❗ The local engine's copies are owed to the operation's own barriers, which say a refusal once. So
/// one from the second drive has to reach the files on it, though the first drive is asked first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moved_copy_stays_when_the_drive_at_home_refused_its_bytes() {
    for refusing in ["home", "second"] {
        let moved = Moved::files(&[("home", "a.txt"), ("second", "b.txt")]);
        let report = moved
            .undo(1, |reversal| {
                reversal.state().barriers.script_syncs(move |path| {
                    let is_there = path.components().any(|part| part.as_os_str() == refusing);
                    is_there
                        .then(|| OsErrorClass::Io.host_code().map(io::Error::from_raw_os_error))
                        .flatten()
                });
            })
            .await;

        let on_it = if refusing == "home" { "a.txt" } else { "b.txt" };
        assert!(moved.moved_copy(on_it).exists(), "{refusing}: {:?}", reasons(&report));
        assert_ne!(report.final_state, RollbackState::RolledBack, "{refusing}");

        // The bytes at home read back whole from memory, which proves nothing.
        moved.undo(2, |_| {}).await;
        assert!(
            moved.moved_copy(on_it).exists() || moved.dir.join(refusing).join(on_it).exists(),
            "{refusing}: it's somewhere"
        );
    }
}

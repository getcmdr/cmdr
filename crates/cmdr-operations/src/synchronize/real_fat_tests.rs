//! `dir.` against the REAL driver of a mounted stick (Linux, #2296): what the driver does with
//! it, and that a sync, a copy, and a move leave the user's `dir` alone. A driver that keeps the
//! period (ntfs3) takes the files into a `dir.` of its own, with no question.
//!
//! `#[ignore]`d: it needs a writable vfat, exfat, or ntfs3 mount, named in `CMDR_STICK_MOUNT`.
//! How to get one where the kernel has no such driver, and what each answered:
//! `docs/notes/fat-folder-names-on-linux-2026-12-23.md`. By hand on a mounted image:
//! `CMDR_STICK_MOUNT=/mnt/stick cargo nextest run -p cmdr-operations --run-ignored only real_fat_tests`.
#![cfg(target_os = "linux")] // Linux's own FAT drivers are the subject.
#![allow(
    clippy::print_stdout,
    reason = "a hand run reads what the driver did, a passing one too"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_operation_log::types::{Initiator, OperationId};

use super::SyncSide::{Left, Right};
use super::SyncStep;
use super::test_support::{Rig, WAIT, settled};
use crate::event_sinks::CollectorEventSink;
use crate::target_binding::TargetExpectation;
use crate::testing::{TestOperations, app_path_of};
use crate::types::{ConflictResolution, WriteOperationConfig, WriteOperationError};

const THEIRS: &str = "the user's own bytes";

/// A fresh folder on the stick, with the user's `dir` in it or without.
fn on_the_stick(label: &str, with_dir: bool) -> TestDir {
    let mount = std::env::var_os("CMDR_STICK_MOUNT").expect("CMDR_STICK_MOUNT names a mounted stick");
    let folder = TestDir::new_in(label, Path::new(&mount));
    if with_dir {
        std::fs::create_dir(folder.join("dir")).unwrap();
        std::fs::write(folder.join("dir/a.txt"), THEIRS).unwrap();
    }
    folder
}

/// Every path below `folder`, as its listings name them.
fn names_below(folder: &Path) -> Vec<String> {
    let (mut found, mut open) = (Vec::new(), vec![PathBuf::from(folder)]);
    while let Some(at) = open.pop() {
        for row in cmdr_fs::dir_read::read_dir(&at).expect("opened") {
            let path = row.expect("a row").path();
            if path.is_dir() {
                open.push(path.clone());
            }
            found.push(path.strip_prefix(folder).expect("below").to_string_lossy().into_owned());
        }
    }
    found.sort();
    found
}

/// Whether the driver holds `dir.` and `dir` as two folders (ntfs3 does, vfat and exfat don't).
fn keeps_the_period(folder: &Path) -> bool {
    std::fs::create_dir(folder.join("probe")).unwrap();
    let _ = std::fs::create_dir(folder.join("probe."));
    let kept = names_below(folder).contains(&"probe.".to_string());
    let _ = std::fs::remove_dir(folder.join("probe."));
    let _ = std::fs::remove_dir(folder.join("probe"));
    kept
}

/// `before` plus `rows` and the folders they're in: what a driver that keeps the period ends with.
fn with_the_new(before: &[String], rows: &[&str]) -> Vec<String> {
    let mut names = before.to_vec();
    for row in rows {
        names.extend(row.match_indices('/').map(|(end, _)| row[..end].to_string()));
        names.push((*row).to_string());
    }
    names.sort();
    names.dedup();
    names
}

/// Two loose files of a `dir.` the comparison took a file out of, synchronized with a Skip for
/// whatever the run asks.
async fn sync_loose_rows(stick: &TestDir, rows: &[&str]) -> Vec<String> {
    let mut rig = Rig::mem_mem().await;
    let disk = crate::host::testing::scratch_disk_root();
    rig.engine.volumes().register("right", Arc::clone(&disk));
    (rig.right, rig.right_root) = (disk, app_path_of(stick));
    let mut steps = Vec::new();
    for rel in rows {
        rig.file(Left, rel, b"incoming").await;
        steps.push(SyncStep::Copy {
            from: Left,
            rel_path: (*rel).to_string(),
            landing_rel_path: None,
            overwrite: false,
            source: rig.fingerprint(Left, rel).await,
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: None,
        });
    }
    let (events, started) = rig.start(steps).await;
    wait_until_async(WAIT, "a question or an ending", || {
        !events.conflicts.lock_ignore_poison().is_empty() || !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let asked: Vec<_> = events.conflicts.lock_ignore_poison().clone();
    if let Some(question) = asked.first() {
        let id = OperationId::from_wire(started.operation_id);
        rig.engine
            .resolve_write_conflict(&id, question.conflict_id, ConflictResolution::Skip, false);
    }
    settled(&events).await;
    assert!(rig.right.exists(&rig.path(Right, "")).await);
    asked.into_iter().map(|question| question.destination_path).collect()
}

/// A copy or move of one file on the stick into `dest`, a folder path a person typed.
async fn transfer_into(dest: &Path, moving: bool) -> Option<WriteOperationError> {
    let source = on_the_stick("source", false);
    std::fs::write(source.join("typed.txt"), b"incoming").unwrap();
    let (engine, events) = (TestOperations::new(), Arc::new(CollectorEventSink::new()));
    let file = source.join("typed.txt");
    let (sink, config) = (Arc::clone(&events) as _, WriteOperationConfig::default());
    let started = if moving {
        engine
            .move_files_start(
                sink,
                vec![app_path_of(&file)],
                app_path_of(dest),
                config,
                vec![],
                None,
                Initiator::User,
                None,
                None,
            )
            .await
    } else {
        engine
            .copy_files_start(
                sink,
                vec![file],
                dest.to_path_buf(),
                config,
                vec![],
                None,
                Initiator::User,
                None,
                None,
            )
            .await
    };
    started.expect("the transfer starts");
    settled(&events).await;
    events.errors.lock_ignore_poison().first().map(|e| e.error.clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a mounted stick, named in CMDR_STICK_MOUNT"]
async fn a_sync_never_puts_the_files_of_dir_period_into_dir() {
    let mut strayed = Vec::new();
    for with_dir in [true, false] {
        for (label, rows) in [
            ("rows", ["dir./new.txt", "dir./other.txt"]),
            ("below", ["dir./sub/new.txt", "dir./sub/other.txt"]),
        ] {
            let stick = on_the_stick(label, with_dir);
            let kept = keeps_the_period(&stick);
            let before = names_below(&stick);
            let asked = sync_loose_rows(&stick, &rows).await;
            let after = names_below(&stick);
            println!("SYNC {label}, asked {asked:?}: {before:?} -> {after:?}");
            let right = if kept {
                asked.is_empty() && after == with_the_new(&before, &rows)
            } else {
                after == before && matches!(&asked[..], [folder] if folder.ends_with("/dir."))
            };
            if !right {
                strayed.push((label, with_dir));
            }
        }
    }
    assert!(strayed.is_empty(), "{strayed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a mounted stick, named in CMDR_STICK_MOUNT"]
async fn a_transfer_into_a_typed_dir_period_lands_nowhere_else() {
    let mut strayed = Vec::new();
    let links = TestDir::new("links-to-the-stick");
    for (moving, through_a_link) in [(false, false), (true, false), (false, true), (true, true)] {
        for typed in ["dir.", "dir./sub", "new."] {
            let stick = on_the_stick("typed", true);
            let kept = keeps_the_period(&stick);
            let before = names_below(&stick);
            // The mount table knows only the mount's own path, so a link to it hides the driver.
            let link = links.join(format!("{typed}-{moving}").replace('/', "-"));
            let folder: &Path = if through_a_link {
                std::os::unix::fs::symlink(&*stick, &link).unwrap();
                &link
            } else {
                &stick
            };
            let error = transfer_into(&folder.join(typed), moving).await;
            let after = names_below(&stick);
            println!("TYPED {typed}, moving {moving}, link {through_a_link}: {before:?} -> {after:?}, {error:?}");
            let right = if kept {
                error.is_none() && after == with_the_new(&before, &[&format!("{typed}/typed.txt")])
            } else {
                after == before && matches!(error, Some(WriteOperationError::InvalidName { .. }))
            };
            if !right {
                strayed.push((typed, moving, through_a_link));
            }
        }
    }
    assert!(strayed.is_empty(), "{strayed:?}");
}

/// Where the driver does keep the period, a `dir.` that's already there takes its files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a mounted stick, named in CMDR_STICK_MOUNT"]
async fn a_dir_period_really_there_takes_its_files() {
    let stick = on_the_stick("own", true);
    let kept = keeps_the_period(&stick);
    println!("DRIVER keeps the period: {kept}");
    if !kept {
        return;
    }
    std::fs::create_dir(stick.join("dir.")).unwrap();
    assert!(sync_loose_rows(&stick, &["dir./new.txt"]).await.is_empty());
    let error = transfer_into(&stick.join("dir."), false).await;
    assert!(error.is_none(), "{error:?}");
    let after = names_below(&stick);
    println!("OWN {after:?}");
    assert_eq!(after, ["dir", "dir.", "dir./new.txt", "dir./typed.txt", "dir/a.txt"]);
}

//! Tests for the one-pass read of a sequential archive's members: one extract for the
//! batch, the same rows as reading each alone, and the runner's fallback when a pass
//! stalls or leaves members out.

#![cfg(unix)] // `LocalPosixVolume` as the parent of the on-demand archive volume.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_archive::test_fixtures::build_solid_7z;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_local::LocalPosixVolume;

use cmdr_fs::app_path::AppPath;
use cmdr_tools::testing::read::inspect::one_pass::{PassSeams, groups, run_pass};
use cmdr_tools::testing::read::inspect::runner::{InspectFn, MemberRead, Passes, RunnerConfig, run_paths};
use cmdr_tools::testing::read::inspect::*;

use crate::file_viewer::materialize::{PREVIEW_CAP_BYTES, extract_if_routed_with};
use crate::test_support::TestDir;
use crate::volume_registry::get_volume_manager;
use cmdr_fs::volume::{SequentialExtract, Volume, VolumeError};

/// Registers a real local-FS "root" volume so `resolve("root", …)` finds a parent for the
/// on-demand `ArchiveVolume`. Idempotent; the shape `archive_tests.rs` uses.
fn ensure_root_volume() {
    get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(LocalPosixVolume::local_folder(
            "Test root",
            "/",
            crate::volume_host::host(),
        )),
    );
}

fn config() -> RunnerConfig {
    RunnerConfig {
        path_timeout: Duration::from_secs(5),
        cancel_grace: Duration::from_secs(1),
        call_timeout: Duration::from_secs(20),
        concurrency: 4,
    }
}

fn app_text(path: impl AsRef<Path>) -> String {
    crate::test_support::native_app_path(path.as_ref()).wire().into_owned()
}

fn temps_in(dir: &Path) -> Vec<PathBuf> {
    match cmdr_fs::dir_read::read_dir(dir) {
        Ok(entries) => entries.map(|e| e.unwrap().path()).collect(),
        Err(_) => Vec::new(),
    }
}

/// The per-path read with its extract pointed at `dir`, counting the extracts it makes.
fn counting_inspect(dir: PathBuf, extracts: Arc<AtomicUsize>) -> InspectFn {
    Arc::new(move |path, cancel| {
        let extract = |requested: &AppPath, volume_id: &str, _cancel: &AtomicBool| {
            let made = extract_if_routed_with(requested, volume_id, &dir, PREVIEW_CAP_BYTES)?;
            if made.is_some() {
                extracts.fetch_add(1, Ordering::Relaxed);
            }
            Ok(made)
        };
        inspect_path_with(
            path,
            &Ask::from(TextAsk::Window(WindowOpts::default())),
            cancel,
            &extract,
        )
    })
}

/// The production pass with its temps in `dir` and its opens counted.
fn counting_passes(paths: &[String], dir: PathBuf, opens: Arc<AtomicUsize>) -> Passes {
    let open = move |volume: &dyn Volume, entries: &[AppPathBuf]| -> Result<Box<dyn SequentialExtract>, VolumeError> {
        opens.fetch_add(1, Ordering::Relaxed);
        tauri::async_runtime::block_on(volume.open_sequential_extract(entries))
    };
    Passes {
        groups: groups(paths),
        run: Arc::new(move |paths, cancel, deliver| {
            let seams = PassSeams {
                open: &open,
                temp_dir: dir.clone(),
                cap: PREVIEW_CAP_BYTES,
            };
            run_pass(
                paths,
                &Ask::from(TextAsk::Window(WindowOpts::default())),
                cancel,
                deliver,
                &seams,
            );
        }),
    }
}

#[tokio::test]
async fn a_batch_over_a_solid_7z_opens_one_extract_and_answers_what_reading_alone_does() {
    ensure_root_volume();
    let dir = TestDir::new("inspect_one_pass_solid");
    let archive = dir.join("bundle.7z");
    std::fs::write(
        &archive,
        build_solid_7z(&[
            ("first.txt", b"one\n"),
            ("docs/second.txt", b"two\nlines\n"),
            ("third.md", b"# three\n"),
        ]),
    )
    .unwrap();
    // Out of archive order, with the archive itself, a folder in it, and a missing member
    // mixed in: the pass takes the three files, the rest read alone.
    let paths: Vec<String> = ["third.md", "", "first.txt", "docs", "nope.txt", "docs/second.txt"]
        .iter()
        .map(|inner| match inner.is_empty() {
            true => app_text(&archive),
            false => app_text(archive.join(inner)),
        })
        .collect();
    let temps = dir.join("temps");

    let alone_extracts = Arc::new(AtomicUsize::new(0));
    let alone = run_paths(
        &paths,
        &config(),
        counting_inspect(temps.clone(), alone_extracts.clone()),
        Passes::none(),
    )
    .await;
    assert_eq!(
        alone_extracts.load(Ordering::Relaxed),
        3,
        "alone, each file is its own extract"
    );

    let opens = Arc::new(AtomicUsize::new(0));
    let fallback_extracts = Arc::new(AtomicUsize::new(0));
    let shared = run_paths(
        &paths,
        &config(),
        counting_inspect(temps.clone(), fallback_extracts.clone()),
        counting_passes(&paths, temps.clone(), opens.clone()),
    )
    .await;
    assert_eq!(opens.load(Ordering::Relaxed), 1, "one decode for the whole batch");
    assert_eq!(
        fallback_extracts.load(Ordering::Relaxed),
        0,
        "no member was extracted alone"
    );
    assert_eq!(shared, alone, "the same row for every path either way");
    assert!(matches!(shared[4], Some(FileRow::Missing { .. })));
    match &shared[5] {
        Some(FileRow::Ok(file)) => match &file.content {
            Content::Text(text) => {
                assert_eq!(text.window.as_ref().unwrap().content, "two\nlines\n")
            }
            other => panic!("expected text, got {other:?}"),
        },
        other => panic!("expected an ok row, got {other:?}"),
    }
    assert!(
        temps_in(&temps).is_empty(),
        "every temp is gone: {:?}",
        temps_in(&temps)
    );
}

#[test]
fn only_two_or_more_members_of_one_sequential_named_archive_group() {
    let paths: Vec<String> = [
        "/d/a.7z/x.txt",
        "/d/b.zip/x.txt",
        "/d/a.7z/y/z.txt",
        "/d/b.zip/y.txt",
        "/d/c.tar.gz/one",
        "/d/a.7z",
        "/d/plain.txt",
        "/d/c.tar.gz/two",
        "/d/lone.rar/only.txt",
    ]
    .iter()
    .map(|p| p.to_string())
    .collect();
    // A zip reads members at random, the archive itself is a listing, and a lone member
    // gains nothing from a pass.
    assert_eq!(groups(&paths), vec![vec![0, 2], vec![4, 7]]);
}

fn quick_config() -> RunnerConfig {
    RunnerConfig {
        path_timeout: Duration::from_millis(80),
        cancel_grace: Duration::from_millis(30),
        call_timeout: Duration::from_secs(5),
        concurrency: 4,
    }
}

fn ok_text(path: &str, body: &str) -> FileRow {
    FileRow::Ok(Box::new(InspectedFile {
        path: path.to_string(),
        name: body.to_string(),
        extension: None,
        size_bytes: None,
        size_human: None,
        modified: None,
        modified_human: None,
        mime: None,
        content: Content::Empty {},
    }))
}

fn name_of(row: &Option<FileRow>) -> &str {
    match row {
        Some(FileRow::Ok(file)) => &file.name,
        other => panic!("expected an ok row, got {other:?}"),
    }
}

#[tokio::test]
async fn a_pass_that_stalls_after_one_member_leaves_the_rest_to_read_alone() {
    // Hands over the first member, then wedges as a dead mount would: the second member
    // gets a path's budget, then reads alone.
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let stalls = Passes {
        groups: vec![vec![0, 1]],
        run: Arc::new(move |paths, _cancel, deliver| {
            let path = paths[0].clone();
            let read: MemberRead = Box::new(move |_| ok_text(&path, "from the pass"));
            deliver(0, read);
            let _ = release_rx.lock().unwrap().recv();
        }),
    };
    let alone: InspectFn = Arc::new(|path, _| ok_text(path, "alone"));
    let paths = vec!["/a.7z/one".to_string(), "/a.7z/two".to_string()];
    let rows = run_paths(&paths, &quick_config(), alone, stalls).await;
    assert_eq!(name_of(&rows[0]), "from the pass");
    assert_eq!(name_of(&rows[1]), "alone");
    drop(release_tx);
}

#[tokio::test]
async fn a_member_the_pass_hands_over_still_has_its_own_path_deadline() {
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let wedged_read = Passes {
        groups: vec![vec![0, 1]],
        run: Arc::new(move |_paths, _cancel, deliver| {
            let release_rx = release_rx.clone();
            let read: MemberRead = Box::new(move |_| {
                let _ = release_rx.lock().unwrap().recv();
                ok_text("/a.7z/one", "never")
            });
            deliver(0, read);
        }),
    };
    let alone: InspectFn = Arc::new(|path, _| ok_text(path, "alone"));
    let paths = vec!["/a.7z/one".to_string(), "/a.7z/two".to_string()];
    let rows = run_paths(&paths, &quick_config(), alone, wedged_read).await;
    assert!(matches!(&rows[0], Some(FileRow::Unreachable { path }) if path == "/a.7z/one"));
    assert_eq!(name_of(&rows[1]), "alone", "the member the pass left out reads alone");
    drop(release_tx);
}

#[tokio::test]
async fn a_pass_past_the_call_deadline_launches_nothing() {
    let ran = Arc::new(AtomicBool::new(false));
    let pass_ran = ran.clone();
    let passes = Passes {
        groups: vec![vec![0, 1]],
        run: Arc::new(move |_, _, _| pass_ran.store(true, Ordering::Relaxed)),
    };
    let cfg = RunnerConfig {
        call_timeout: Duration::ZERO,
        ..quick_config()
    };
    let alone: InspectFn = Arc::new(|path, _| ok_text(path, "alone"));
    let paths = vec!["/a.7z/one".to_string(), "/a.7z/two".to_string()];
    let rows = run_paths(&paths, &cfg, alone, passes).await;
    assert!(rows.iter().all(Option::is_none), "{rows:?}");
    assert!(!ran.load(Ordering::Relaxed));
}

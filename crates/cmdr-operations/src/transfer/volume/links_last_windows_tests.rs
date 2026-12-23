//! Crafted archives onto a real Windows disk, which takes `X` and `x` for one name by itself and
//! reads some names as something else (a device, a stream, a name less its last period): nothing
//! outside the folder they're extracted to is written or replaced. What each rule does on its own
//! is pinned beside this, on the disks of the other two (`links_last_attack_tests.rs`).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, links_archive};
use cmdr_archive::{ArchiveVolume, format_for_name};
use cmdr_fs::app_path::{AppName, AppPathBuf, PathArithmetic};
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, Volume};

use super::super::copy::copy_volumes_with_progress;
use crate::host::OperationEventSink;
use crate::testing::TestOperations;
use crate::transfer::conflict_responder_test_support::ConflictResponderSink;
use crate::types::{ConflictResolution, VolumeCopyConfig};

/// Extracts everything at the top of `archive` into `out`, a clash settled by `policy` and a
/// question answered Overwrite, for all. How it ends is the archive's business.
async fn extract(archive: &Path, tops: &[&str], out: &Path, policy: ConflictResolution) {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, true));
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let name = archive.file_name().and_then(|name| name.to_str()).expect("a name");
    let source: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
        parent,
        crate::testing::app_path_of(archive),
        format_for_name(name).expect("a known name"),
        VolumeHost::detached(),
    ));
    let dest: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
        "out",
        out.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    // Joined as app names: `Path::join` takes `s:stream` for a place on the drive `s:`.
    let archive = crate::testing::app_path_of(archive);
    let picked: Vec<AppPathBuf> = tops
        .iter()
        .map(|top| {
            archive
                .join(&AppName::from_listed_text(top).expect("a plain name"))
                .expect("joins")
        })
        .collect();
    let _ = copy_volumes_with_progress(
        events as Arc<dyn OperationEventSink>,
        "windows-links-op",
        &state,
        source,
        &picked,
        dest,
        &crate::testing::app_path_of(out),
        &VolumeCopyConfig {
            conflict_resolution: policy,
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
}

/// The names in `folder`, in order.
fn names(folder: &Path) -> Vec<String> {
    let listed = std::fs::read_dir(folder).expect("list");
    let mut names: Vec<String> = listed
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_archive_reaches_outside_on_a_windows_disk() {
    use LinkItem::{File, Link};
    // Each: what's in the archive, and its top-level names in the order they're picked.
    let attacks: [(&[LinkItem<'_>], &[&str]); 7] = [
        (&[Link("X", b"../outside"), File("x/planted", b"evil")], &["X", "x"]),
        (&[Link("d/X", b"../../outside"), File("d/x/planted", b"evil")], &["d"]),
        (&[Link("F", b"../outside/file"), File("f", b"evil")], &["F", "f"]),
        (
            &[Link("trail", b"../outside"), File("trail./planted", b"evil")],
            &["trail", "trail."],
        ),
        (
            &[Link("room", b"../outside"), File("room /planted", b"evil")],
            &["room", "room "],
        ),
        (
            &[
                Link("s", b"../outside/file"),
                File("s:stream", b"evil"),
                File("s::$DATA", b"evil"),
            ],
            &["s", "s:stream", "s::$DATA"],
        ),
        (
            &[Link("nul", b"../outside"), File("con/planted", b"evil")],
            &["nul", "con"],
        ),
    ];
    let mut links_made = 0;
    for (items, tops) in attacks {
        for format in [LinksFormat::Zip, LinksFormat::TarGz] {
            for policy in [
                ConflictResolution::Stop,
                ConflictResolution::Overwrite,
                ConflictResolution::Rename,
                ConflictResolution::Skip,
            ] {
                let dir = TestDir::new("windows-links");
                let (out, outside) = (dir.join("out"), dir.join("outside"));
                std::fs::create_dir(&out).expect("a folder");
                std::fs::create_dir(&outside).expect("a folder");
                std::fs::write(outside.join("file"), "theirs").expect("write");
                let archive = dir.join(format.file_name());
                std::fs::write(&archive, links_archive(format, items)).expect("the archive");
                // Whole, then each by itself, onto what the first left.
                extract(&archive, tops, &out, policy).await;
                for top in tops {
                    extract(&archive, &[top], &out, policy).await;
                }
                let what = format!("{tops:?}, {format:?}, {policy:?}");
                assert_eq!(names(&outside), ["file"], "{what}");
                assert_eq!(std::fs::read(outside.join("file")).expect("read"), b"theirs", "{what}");
                links_made += names(&out)
                    .iter()
                    .filter(|name| out.join(name).symlink_metadata().is_ok_and(|found| found.is_symlink()))
                    .count();
            }
        }
    }
    assert!(links_made > 10, "the attacks do make links: {links_made}");
}

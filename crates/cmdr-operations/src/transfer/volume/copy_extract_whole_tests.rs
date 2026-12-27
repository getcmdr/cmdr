//! A whole archive copied out under ONE new name: the source is the archive's root, and
//! `TransferLeaves::single` names the folder it lands as. What `extract/` builds its
//! "own folder" landing on.
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume` (windows-port plan, tasks 35 and 36).

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::TransferLeaves;
use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::volume::InMemoryVolume;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_local::LocalPosixVolume;
use std::path::{Path, PathBuf};

fn archive_at(path: &Path, format: ArchiveFormat) -> Arc<dyn Volume> {
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Parent").with_local_fs_access());
    Arc::new(ArchiveVolume::new_at(
        parent,
        crate::testing::app_path_of(path),
        format,
        VolumeHost::detached(),
    ))
}

const FILES: &[(&str, &[u8])] = &[
    ("readme.txt", b"hello"),
    ("docs/a.txt", b"aaa"),
    ("docs/deep/b.txt", b"bbb"),
];

fn fixtures(dir: &Path) -> Vec<(PathBuf, ArchiveFormat)> {
    use cmdr_archive::test_fixtures::{build_solid_7z, build_tar_gz, build_zip, stored};
    let entries: Vec<_> = FILES
        .iter()
        .map(|(name, bytes)| stored(*name, bytes.to_vec()))
        .collect();
    let made = [
        ("photos.zip", ArchiveFormat::Zip, build_zip(&entries)),
        ("photos.tar.gz", ArchiveFormat::Tar(TarCodec::Gzip), build_tar_gz(FILES)),
        ("photos.7z", ArchiveFormat::SevenZ, build_solid_7z(FILES)),
    ];
    made.into_iter()
        .map(|(name, format, bytes)| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).expect("write archive");
            (path, format)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archives_root_lands_whole_under_the_one_name_it_was_given() {
    let work = tempfile::tempdir().expect("work");
    for (path, format) in fixtures(work.path()) {
        let engine = TestOperations::new();
        let out = tempfile::tempdir().expect("out");
        let disk: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
            "Disk",
            out.path(),
            crate::host::testing::pane_order_host(),
        ));
        let events = Arc::new(CollectorEventSink::new());
        let state = tests::make_state(&engine);
        let result = copy_volumes_with_progress(
            events.clone(),
            &OperationId::from_wire("whole"),
            &state,
            archive_at(&path, format),
            &[crate::testing::app_path_of(&path)],
            disk,
            &crate::testing::app_path_of(out.path()),
            &VolumeCopyConfig {
                leaves: TransferLeaves::single("photos (1)"),
                ..VolumeCopyConfig::default()
            },
        )
        .await;
        let shown = path.display();
        assert!(result.is_ok(), "{shown}: {result:?}");
        for (name, bytes) in FILES {
            let landed = std::fs::read(out.path().join("photos (1)").join(name));
            assert_eq!(landed.ok().as_deref(), Some(*bytes), "{shown}: {name}");
        }
        let top: Vec<_> = std::fs::read_dir(out.path()).expect("list").flatten().collect();
        assert_eq!(top.len(), 1, "{shown}: everything is in the one folder: {top:?}");
        assert_eq!(events.complete.lock().unwrap()[0].files_processed, 3, "{shown}");
    }
}

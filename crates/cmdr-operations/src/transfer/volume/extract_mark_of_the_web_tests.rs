//! Windows' Mark of the Web on extract: a browser marks a downloaded zip with a
//! `Zone.Identifier` stream, and Explorer's "Extract all" copies it onto every FILE it
//! extracts (no folder), so SmartScreen and Office's Protected View still check what
//! came out of it. An extract onto the local disk does the same
//! (`extract_quarantine.rs`, `cmdr_fs::metadata`'s Windows `write_xattrs`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, Volume};

use super::copy_volumes_with_progress;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::VolumeCopyConfig;

const MARK: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/download.zip\r\n";

fn stream_of(path: &Path) -> PathBuf {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    PathBuf::from(stream)
}

fn mark_of(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(stream_of(path)).ok()
}

fn set_mark(path: &Path) {
    std::fs::write(stream_of(path), MARK).expect("mark the archive");
}

/// A zip with a top-level file, an explicit folder, and an implicit one.
fn build_zip(dir: &Path) -> PathBuf {
    use std::io::Write;
    let zip_path = dir.join("download.zip");
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&zip_path).expect("create zip"));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("readme.txt", options).expect("start readme");
    writer.write_all(b"hello").expect("write readme");
    writer.add_directory("docs/", options).expect("add docs dir");
    writer.start_file("docs/a.txt", options).expect("start a");
    writer.write_all(b"aaa").expect("write a");
    writer.start_file("docs/implicit/c.txt", options).expect("start c");
    writer.write_all(b"ccc").expect("write c");
    writer.finish().expect("finish zip");
    zip_path
}

/// A gzip-compressed tar: the one-pass (sequential) extract path.
fn build_targz(dir: &Path) -> PathBuf {
    use std::io::Write;
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in [
        ("top.txt", &b"top"[..]),
        ("docs/a.txt", b"alpha"),
        ("docs/sub/b.txt", b"bravo"),
    ] {
        let mut header = tar::Header::new_ustar();
        header.set_mtime(1_700_000_000);
        header.set_mode(0o644);
        header.set_size(data.len() as u64);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        builder.append_data(&mut header, name, data).expect("append file");
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&builder.into_inner().expect("finish tar"))
        .expect("gz write");
    let path = dir.join("download.tar.gz");
    std::fs::write(&path, gz.finish().expect("gz finish")).expect("write the tar.gz");
    path
}

fn archive_volume(archive: &Path, format: ArchiveFormat) -> Arc<dyn Volume> {
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Parent").with_local_fs_access());
    Arc::new(ArchiveVolume::new(
        parent,
        archive.to_path_buf(),
        format,
        VolumeHost::detached(),
    ))
}

async fn extract(source: &Arc<dyn Volume>, sources: &[PathBuf], dest_dir: &Path) {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    let dest: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
        "Dest",
        dest_dir.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let result = copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "extract-mark-of-the-web-op",
        &state,
        Arc::clone(source),
        &crate::testing::app_paths_of(sources),
        dest,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig {
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
    assert!(result.is_ok(), "the extract should succeed: {result:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extracting_a_marked_zip_marks_every_file_and_no_folder() {
    let tmp = TestDir::new("motw-zip");
    let zip_path = build_zip(&tmp);
    set_mark(&zip_path);
    let dest_dir = TestDir::new("motw-zip-dest");

    let source = archive_volume(&zip_path, ArchiveFormat::Zip);
    extract(
        &source,
        &[zip_path.join("readme.txt"), zip_path.join("docs")],
        &dest_dir,
    )
    .await;

    for landed in ["readme.txt", "docs/a.txt", "docs/implicit/c.txt"] {
        assert_eq!(
            mark_of(&dest_dir.join(landed)).as_deref(),
            Some(MARK),
            "{landed} came out of a marked zip, so it carries the zip's mark"
        );
    }
    for folder in ["docs", "docs/implicit"] {
        assert_eq!(
            mark_of(&dest_dir.join(folder)),
            None,
            "Explorer marks no folder: {folder}"
        );
    }
    assert_eq!(std::fs::read(dest_dir.join("docs/a.txt")).expect("landed"), b"aaa");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extracting_an_unmarked_zip_adds_no_mark() {
    let tmp = TestDir::new("motw-plain-zip");
    let zip_path = build_zip(&tmp);
    let dest_dir = TestDir::new("motw-plain-zip-dest");

    let source = archive_volume(&zip_path, ArchiveFormat::Zip);
    extract(
        &source,
        &[zip_path.join("readme.txt"), zip_path.join("docs")],
        &dest_dir,
    )
    .await;

    for landed in ["readme.txt", "docs/a.txt", "docs/implicit/c.txt"] {
        assert_eq!(mark_of(&dest_dir.join(landed)), None, "{landed} has no mark to inherit");
    }
}

/// The one-pass decode (`sequential_extract.rs`) is its own write path; a member
/// selected on its own streams through the top-level dispatch. Both mark.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extracting_a_marked_tar_gz_marks_every_file() {
    let tmp = TestDir::new("motw-targz");
    let archive = build_targz(&tmp);
    set_mark(&archive);
    let dest_dir = TestDir::new("motw-targz-dest");

    let source = archive_volume(&archive, ArchiveFormat::Tar(TarCodec::Gzip));
    extract(&source, &[archive.join("top.txt"), archive.join("docs")], &dest_dir).await;

    for landed in ["top.txt", "docs/a.txt", "docs/sub/b.txt"] {
        assert_eq!(
            mark_of(&dest_dir.join(landed)).as_deref(),
            Some(MARK),
            "{landed} came out of a marked tar.gz"
        );
    }
}

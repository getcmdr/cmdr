//! An installer package through the `Volume` trait, on a local parent and on a remote one:
//! browsing, the F3 read stream, the copy scan, and the one-pass extract a copy goes through.

use std::sync::Arc;

use super::*;
use crate::testing::at;
use cmdr_fs::app_path;
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::{InMemoryVolume, StreamLength, Volume, VolumeReadStream};

const PRODUCT: &[u8] = include_bytes!("read/pkg/fixtures/product.pkg");

fn local_volume() -> (AppTestDir, ArchiveVolume) {
    let dir = AppTestDir::new("archive-pkg");
    std::fs::write(dir.native().join("tiny.pkg"), PRODUCT).expect("write the fixture");
    let parent = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let path = at(dir.app_path(), "tiny.pkg");
    let volume = ArchiveVolume::new_at(parent, path, ArchiveFormat::Pkg, VolumeHost::detached());
    (dir, volume)
}

async fn remote_volume() -> (Arc<InMemoryVolume>, ArchiveVolume) {
    let parent = Arc::new(InMemoryVolume::new("remote"));
    let path = at(app_path!("/remote"), "tiny.pkg");
    parent.create_file(&path, PRODUCT).await.expect("load the fixture");
    let volume = ArchiveVolume::new_at(
        Arc::clone(&parent) as Arc<dyn Volume>,
        path,
        ArchiveFormat::Pkg,
        VolumeHost::detached(),
    );
    (parent, volume)
}

async fn drain(stream: &mut dyn VolumeReadStream) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("unpacks"));
    }
    out
}

async fn browses_views_and_copies(volume: &ArchiveVolume) {
    let listed: Vec<String> = volume
        .list_directory(&at(volume.root(), "tiny.pkg"), None)
        .await
        .expect("lists")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    assert_eq!(listed, ["Payload", "Scripts", "Bom", "PackageInfo"]);

    let tool = at(volume.root(), "tiny.pkg/Payload/usr/local/bin/tool");
    assert!(volume.extraction_is_sequential(&tool));
    let mut view = volume.open_read_stream(&tool).await.expect("opens");
    assert_eq!(view.total_size(), StreamLength::Known(6));
    assert_eq!(drain(view.as_mut()).await, b"hello\n");

    let payload = at(volume.root(), "tiny.pkg/Payload");
    let scan = volume.scan_for_copy(&payload).await.expect("scans");
    // `tool`, `tool2`, `Über.txt`, `data.bin`, `empty.bin`, and the two links.
    assert_eq!(scan.file_count, 7);

    let script = at(volume.root(), "tiny.pkg/Scripts/postinstall");
    let mut extract = volume
        .open_sequential_extract(&[payload, script.clone()])
        .await
        .expect("opens the extract");
    let (mut landed, mut bytes) = (Vec::new(), 0);
    while let Some(file) = extract.next_file().await.expect("next_file") {
        bytes += drain(extract.current_stream().as_mut()).await.len();
        landed.push(file.source_path);
    }
    assert_eq!((landed.len(), bytes), (6, 40_000 + 6 + 6 + 2 + 17));
    assert!(landed.contains(&script));
}

#[tokio::test]
async fn a_package_browses_views_and_copies_on_a_local_parent() {
    let (_dir, volume) = local_volume();
    browses_views_and_copies(&volume).await;
}

#[tokio::test]
async fn a_package_browses_views_and_copies_through_a_remote_parent() {
    let (parent, volume) = remote_volume().await;
    browses_views_and_copies(&volume).await;
    assert!(!parent.read_range_log().is_empty(), "read past the parent");
}

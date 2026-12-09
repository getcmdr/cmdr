//! An entry name holding a literal escape-range code point (`x\u{10FEE9}.txt`, valid
//! Unicode text) in a zip, a tar, and a 7z: the row spells it through the archive's own
//! alphabet (bytes for zip and tar, UTF-16 units for 7z), ❌ never as the app spelling, which
//! reads the code point as a LIVE escape (byte `E9`, a different name), and the row's path
//! stats, reads, and extracts that same entry (#1225, #1310).

use std::sync::Arc;

use cmdr_fs::app_path::{AppNameBuf, AppPathBuf, Namer, PathArithmetic};
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};

use super::ArchiveVolume;
use crate::ArchiveFormat;
use crate::test_fixtures::{build_solid_7z, build_zip, stored};
use crate::testing::at;

const NAME: &str = "x\u{10FEE9}.txt";
const BODY: &[u8] = b"plane 16";

/// A volume over `bytes` written to a scratch file, read as `format`. The dir is held so the
/// file outlives the volume.
fn volume_over(bytes: Vec<u8>, format: ArchiveFormat) -> (AppTestDir, ArchiveVolume) {
    let dir = AppTestDir::new("archive-escape-names");
    std::fs::write(dir.native().join("fixture.bin"), bytes).expect("write the fixture");
    let app: AppPathBuf = at(dir.app_path(), "fixture.bin");
    let parent = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let volume = ArchiveVolume::new_at(parent, app, format, VolumeHost::detached());
    (dir, volume)
}

fn tar_with(name: &str, body: &[u8]) -> Vec<u8> {
    let mut builder = ::tar::Builder::new(Vec::new());
    let mut header = ::tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(body.len() as u64);
    header.set_entry_type(::tar::EntryType::Regular);
    header.set_cksum();
    builder.append_data(&mut header, name, body).expect("append");
    builder.into_inner().expect("finish the tar")
}

/// The listed row's name is `NAME` through `namer`, its text in that alphabet is `NAME`, and
/// its path stats and reads `BODY`; a sequential archive extracts it under that same path.
async fn assert_round_trips(volume: &ArchiveVolume, namer: Namer) {
    let rows = volume
        .list_directory(volume.root(), None)
        .await
        .expect("the root lists");
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    let spelled = AppNameBuf::from_native_text(NAME, namer).expect("a name");
    assert_eq!(row.name, spelled, "the literal, spelled through the archive's alphabet");
    assert_eq!(row.name.native_text_in(namer).as_deref(), Some(NAME));
    assert_eq!(
        row.path.file_name(),
        Some(row.name.as_app_name()),
        "a row names its own path"
    );

    let stat = volume.get_metadata(&row.path).await.expect("the row's path stats");
    assert_eq!(stat.name, row.name);
    assert_eq!(stat.size, Some(BODY.len() as u64));
    let mut stream = volume.open_read_stream(&row.path).await.expect("the row's path opens");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend_from_slice(&chunk.expect("a chunk"));
    }
    assert_eq!(bytes, BODY);

    // The look-alike a live escape would name (`x\xE9.txt`) is no entry.
    let look_alike = volume
        .root()
        .join(&AppNameBuf::from_native_bytes(b"x\xE9.txt").expect("a name"))
        .expect("a path");
    assert!(matches!(
        volume.get_metadata(&look_alike).await,
        Err(VolumeError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_zip_entry_holding_an_escape_range_code_point_round_trips_as_listed() {
    let (_dir, volume) = volume_over(build_zip(&[stored(NAME, BODY)]), ArchiveFormat::Zip);
    assert_round_trips(&volume, Namer::Bytes).await;
}

#[tokio::test]
async fn a_tar_entry_holding_an_escape_range_code_point_round_trips_as_listed() {
    let (_dir, volume) = volume_over(tar_with(NAME, BODY), ArchiveFormat::Tar(crate::TarCodec::Plain));
    assert_round_trips(&volume, Namer::Bytes).await;
}

#[tokio::test]
async fn a_7z_entry_holding_an_escape_range_code_point_round_trips_as_listed() {
    let (_dir, volume) = volume_over(build_solid_7z(&[(NAME, BODY)]), ArchiveFormat::SevenZ);
    assert_round_trips(&volume, Namer::Units).await;

    // A 7z extracts sequentially: the member comes out under the row's own path.
    let row = volume
        .list_directory(volume.root(), None)
        .await
        .expect("lists")
        .remove(0);
    let mut extract = volume
        .open_sequential_extract(std::slice::from_ref(&row.path))
        .await
        .expect("the extract opens");
    let file = extract.next_file().await.expect("next_file").expect("the one member");
    assert_eq!(file.source_path, row.path, "extracted under the listed path");
}

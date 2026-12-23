//! The real listing, on NTFS.

use super::super::super::volume_keeps_extra_streams;
use super::{holds_extra_stream, holds_extra_stream_at};
use crate::testing::TestDir;

fn write_stream(item: &std::path::Path, name: &str, bytes: &[u8]) {
    let mut stream = item.as_os_str().to_owned();
    stream.push(":");
    stream.push(name);
    std::fs::write(stream, bytes).expect("a named stream");
}

#[test]
fn a_named_stream_shows_on_a_file_and_on_a_folder() {
    let dir = TestDir::new("extra_streams");
    let file = dir.join("ads.txt");
    std::fs::write(&file, "its own bytes").unwrap();
    assert!(!holds_extra_stream_at(&file));
    write_stream(&file, "Zone.Identifier", b"[ZoneTransfer]\r\nZoneId=3\r\n");
    assert!(!holds_extra_stream_at(&file), "the download mark doesn't count");
    write_stream(&file, "extra", b"");
    assert!(holds_extra_stream_at(&file), "an empty stream still counts");
    assert!(holds_extra_stream(&std::fs::File::open(&file).unwrap()));

    let folder = dir.join("folder");
    std::fs::create_dir(&folder).unwrap();
    assert!(!holds_extra_stream_at(&folder), "a folder with no stream");
    write_stream(&folder, "tags", b"red");
    assert!(holds_extra_stream_at(&folder));
    assert!(!holds_extra_stream_at(&dir.join("missing")));
}

/// More streams than the first buffer lists.
#[test]
fn a_long_list_of_streams_is_read_whole() {
    let dir = TestDir::new("extra_streams_many");
    let file = dir.join("many.txt");
    std::fs::write(&file, "x").unwrap();
    for i in 0..60 {
        write_stream(&file, &format!("a stream with quite a long name {i:03}"), b"1");
    }
    assert!(holds_extra_stream_at(&file));
}

#[test]
fn the_system_drive_keeps_streams_and_a_folder_to_come_answers_for_its_parent() {
    let dir = TestDir::new("extra_streams_volume");
    assert_eq!(volume_keeps_extra_streams(&dir), Some(true));
    assert_eq!(
        volume_keeps_extra_streams(&dir.join("to come").join("deeper")),
        Some(true)
    );
}

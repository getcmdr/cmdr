//! The count of an archive too big to parse, held to small ones the parser reads too.

use std::io::Write;

use super::*;
use crate::read::source::BytesSource;
use crate::test_fixtures::{build_zip, dir, stored};

const PLENTY: usize = 64 * 1024;

fn count(bytes: Vec<u8>, format: ArchiveFormat, password: Option<&str>) -> Result<u64, ArchiveError> {
    count_entries(Arc::new(BytesSource::new(bytes)), format, password, PLENTY)
}

fn zip() -> Vec<u8> {
    build_zip(&[
        dir("photos/"),
        stored("photos/beach.jpg", b"sand"),
        stored("photos/dunes.jpg", b"more sand"),
        stored("__MACOSX/photos/._beach.jpg", b"tags"),
    ])
}

/// A zip written as Compress writes one (a stream, so no seeking back), with enough entries for
/// a ZIP64 end record and names long enough that the directory takes several windows.
fn big_zip(entries: usize) -> Vec<u8> {
    let mut writer = ::zip::ZipWriter::new_stream(Vec::new());
    let options = ::zip::write::SimpleFileOptions::default().compression_method(::zip::CompressionMethod::Stored);
    for index in 0..entries {
        writer
            .start_file(format!("folder/a-name-of-some-length-{index}"), options)
            .expect("an entry");
    }
    let mut out = writer.finish().expect("finish").into_inner();
    out.flush().expect("flush");
    out
}

fn seven_z(password: Option<&str>) -> Vec<u8> {
    let mut writer = sevenz_rust2::ArchiveWriter::new(std::io::Cursor::new(Vec::new())).expect("7z writer");
    if let Some(password) = password {
        let aes = sevenz_rust2::encoder_options::AesEncoderOptions::new(password.into());
        writer.set_content_methods(vec![aes.into(), sevenz_rust2::EncoderMethod::LZMA2.into()]);
        writer.set_encrypt_header(true);
    }
    for (name, bytes) in [
        ("docs", None),
        ("docs/a.txt", Some(&b"a"[..])),
        ("docs/b.txt", Some(b"b")),
    ] {
        let entry = match bytes {
            Some(_) => sevenz_rust2::ArchiveEntry::new_file(name),
            None => sevenz_rust2::ArchiveEntry::new_directory(name),
        };
        writer.push_archive_entry(entry, bytes).expect("an entry");
    }
    writer.finish().expect("finish").into_inner()
}

#[test]
fn every_entry_counts_the_hidden_ones_too() {
    assert_eq!(count(zip(), ArchiveFormat::Zip, None).expect("counts"), 4);
    assert_eq!(count(build_zip(&[]), ArchiveFormat::Zip, None).expect("counts"), 0);
    assert_eq!(count(seven_z(None), ArchiveFormat::SevenZ, None).expect("counts"), 3);
    let locked = seven_z(Some("test-secret-1"));
    assert_eq!(
        count(locked.clone(), ArchiveFormat::SevenZ, Some("test-secret-1")).expect("counts"),
        3
    );
    assert!(count(locked, ArchiveFormat::SevenZ, None).is_err());
}

#[test]
fn a_zip64_directory_of_several_windows_counts_whole() {
    let entries = 70_000;
    let bytes = big_zip(entries);
    assert!(
        bytes
            .windows(4)
            .rev()
            .take(200)
            .any(|four| four == ZIP64_LOCATOR.to_le_bytes())
    );
    assert!(entries * 40 > 2 * WINDOW, "more than two windows");
    assert_eq!(count(bytes, ArchiveFormat::Zip, None).expect("counts"), entries as u64);
}

/// The one thing this check is for: an archive that didn't reach its place whole.
#[test]
fn an_archive_cut_short_anywhere_doesnt_count() {
    let bytes = zip();
    for len in 0..bytes.len() {
        assert!(
            count(bytes[..len].to_vec(), ArchiveFormat::Zip, None).is_err(),
            "a zip cut to {len}"
        );
    }
    let bytes = seven_z(None);
    for len in 0..bytes.len() {
        assert!(
            count(bytes[..len].to_vec(), ArchiveFormat::SevenZ, None).is_err(),
            "a 7z cut to {len}"
        );
    }
}

#[test]
fn a_directory_that_says_another_number_doesnt_count() {
    let mut bytes = zip();
    let total_at = bytes.len() - 22 + 10;
    bytes[total_at] += 1;
    assert!(matches!(
        count(bytes, ArchiveFormat::Zip, None),
        Err(ArchiveError::Corrupt(_))
    ));
}
